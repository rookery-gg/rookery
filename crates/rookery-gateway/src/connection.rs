//! Eine Verbindung von der Annahme bis zum Schliessen.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::response::{IntoResponse as _, Response};
use rookery_auth::clock::Clock;
use rookery_auth::store::{SessionStore, UserStore};
use rookery_bus::{Delivery, Interest};
use rookery_chat::{Audience, Visibility};
use rookery_core::{ApiError, Error};
use rookery_id::Snowflake;
use rookery_proto::v1;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::broadcast::Receiver;

use crate::protocol::{self, close_code, Closing, Params};
use crate::resume::{gap_within, Appended, Claim, Lease, Replay};
use crate::state::GatewayState;

/// Nimmt die Verbindung an — oder lehnt sie ab, bevor der Socket steht.
///
/// Die Pruefung der Parameter laeuft im Rumpf und damit erst, nachdem alle
/// Extraktoren durch sind. Ein gewoehnliches GET ohne Upgrade-Koepfe
/// beantwortet darum axum selbst, nicht dieser Handler — die Reihenfolge der
/// Argumente aendert daran nichts, weil der Rumpf nur laeuft, wenn jeder
/// Extraktor zustande kommt. `Option<WebSocketUpgrade>` wuerde das umgehen,
/// erfuellt in axum 0.8 aber `Handler` nicht.
pub async fn upgrade<U, S, C>(
    Query(params): Query<Params>,
    State(state): State<GatewayState<U, S, C>>,
    ws: WebSocketUpgrade,
) -> Response
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    if let Err(e) = params.check() {
        return ApiError(e).into_response();
    }
    ws.on_upgrade(move |socket| async move {
        serve(socket, state).await;
    })
}

/// Fuehrt eine angenommene Verbindung und schliesst sie mit einem Grund.
///
/// Danach klingt die Sitzung weiter, wenn sie darf — siehe [`nachklang`].
async fn serve<U, S, C>(mut socket: WebSocket, state: GatewayState<U, S, C>)
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let beat_ms = u32::try_from(state.heartbeat_interval.as_millis()).unwrap_or(u32::MAX);
    let begruesst = send(&mut socket, &protocol::hello(beat_ms, &state.node)).await;

    // Gelesen wird **vor** dem IDENTIFY, nicht danach. Zwischen dem
    // Abonnieren der Subjects und dem ersten Lesen aus dem Kanal des Knotens
    // darf keine Luecke liegen: eine Nachricht, die genau dort entsteht,
    // wuerde sonst weder in READY stehen noch je zugestellt werden, und der
    // Client haette keinen Anlass, sie nachzuladen.
    //
    // Was dieser Knoten ueberhaupt hoert, entscheidet sich erst beim
    // Anmelden — siehe [`Interest`]. Bis dahin liegt hier nichts an, und
    // genau darum ist die Reihenfolge dort: erst folgen, dann READY.
    let mut events = state.bus.deliveries();

    // Die Sitzung wird hier gehalten und nicht in `betrieb` verbraucht:
    // sie soll den Socket ueberleben. Darum borgt `betrieb` sie nur —
    // auch ein Abbruch mit `?` laesst sie damit zurueck.
    let (closing, sitzung) = match begruesst {
        Err(c) => (c, None),
        Ok(()) => match anmeldung(&mut socket, &state).await {
            Err(c) => (c, None),
            Ok(mut s) => {
                let c = betrieb(&mut socket, &state, &mut s, &mut events)
                    .await
                    .unwrap_or_else(|c| c);
                (c, Some(s))
            }
        },
    };

    tracing::debug!(code = closing.code, grund = %closing.reason, "Verbindung geschlossen");
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code: closing.code,
            reason: closing.reason.clone().into(),
        })))
        .await;
    drop(socket);

    // Erst jetzt. Der Client soll den Grund sofort haben und nicht erst,
    // wenn das Resume-Fenster abgelaufen ist.
    if let Some(sitzung) = sitzung {
        nachklang(&state, sitzung, events, &closing).await;
    }
}

/// Wartet auf den ersten Rahmen und macht daraus eine Sitzung.
///
/// Bis zum IDENTIFY gilt eine eigene, kuerzere Frist. Ein Socket, der sich
/// nie identifiziert, kostet trotzdem einen Dateideskriptor, und das ist
/// der billigste Weg, einen Gateway-Knoten zu fuellen.
async fn anmeldung<U, S, C>(
    socket: &mut WebSocket,
    state: &GatewayState<U, S, C>,
) -> Result<Sitzung, Closing>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    match recv(socket, state.heartbeat_interval).await? {
        Incoming::Frame(frame) => anmelden(socket, state, &frame).await,
        Incoming::Pong => Err(Closing::new(
            close_code::NOT_AUTHENTICATED,
            "IDENTIFY erwartet",
        )),
        Incoming::Closed => Err(Closing::new(1000, "Client hat geschlossen")),
    }
}

/// Der Betrieb nach `READY`: Herzschlaege hin, `DISPATCH` zurueck.
///
/// Gibt in beiden Faellen einen Schliessgrund zurueck; `Ok` heisst nur, dass
/// er nicht aus einem Fehler kommt.
async fn betrieb<U, S, C>(
    socket: &mut WebSocket,
    state: &GatewayState<U, S, C>,
    sitzung: &mut Sitzung,
    events: &mut Receiver<Arc<Delivery>>,
) -> Result<Closing, Closing>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    // Drei verpasste Fristen beendet der Client selbst, der Server wartet
    // darum nur knapp darueber.
    let abstand = state.heartbeat_interval.mul_f32(3.5);
    let mut frist = Instant::now() + abstand;

    loop {
        // Die Frist ist absolut und wird aus dem Zeitpunkt des letzten
        // Lebenszeichens berechnet. Jedes Ereignis in der anderen Richtung
        // verwirft die laufende Leseoperation und baut sie neu auf — mit
        // einer relativen Frist waere sie damit jedes Mal zurueckgestellt,
        // und ein Client, der viel empfaengt und nie schlaegt, haette eine
        // unbegrenzte Verbindung.
        let rest = frist.saturating_duration_since(Instant::now());

        tokio::select! {
            eingang = recv(socket, rest) => {
                frist = Instant::now() + abstand;
                match eingang? {
                    Incoming::Closed => {
                        tracing::debug!(user_id = %sitzung.user_id, "Client hat geschlossen");
                        return Ok(Closing::new(1000, "Client hat geschlossen"));
                    }
                    Incoming::Pong => {}
                    Incoming::Frame(frame) => client_frame(socket, &frame).await?,
                }
                // Jedes Lebenszeichen frischt die Lebensdauer der Sitzung
                // auf. Ohne das haengt sie am letzten Ereignis, und eine
                // untaetige Verbindung waere nach einem Resume-Fenster
                // nicht mehr fortsetzbar, obwohl sie offen ist.
                match state.resume.touch(sitzung.session, sitzung.lease).await {
                    Ok(Appended::Stored | Appended::Gone) => {}
                    Ok(Appended::Superseded) => return Err(uebernommen(sitzung)),
                    Err(e) => {
                        tracing::warn!(
                            fehler = %e,
                            session = %sitzung.session,
                            "Lebensdauer der Sitzung nicht aufgefrischt",
                        );
                    }
                }
            }
            ereignis = events.recv() => match ereignis {
                Ok(geliefert) => {
                    let angenommen = match sitzung.annehmen(&geliefert).await {
                        Ok(angenommen) => angenommen,
                        // Eine Gilde, die dieser Knoten nicht abonnieren
                        // kann, ist das Ende dieser Sitzung und nicht nur
                        // dieses Rahmens: der Nachklang legte danach
                        // lueckenlose Nummern ab und unterschluege alles
                        // aus dieser Gilde. Der Schliesscode wirft sie weg.
                        //
                        // Dasselbe fuer eine Sichtbarkeit, die sich nicht
                        // lesen laesst. Weiterlaufen hiesse, zwischen „zu
                        // viel zeigen" und „stillschweigend zu wenig" zu
                        // waehlen, und beides ist schlimmer als ein
                        // ehrliches Schliessen.
                        Err(e) => return Err(verteilung_weg(e)),
                    };
                    if let Some(frame) = angenommen {
                        // Erst ablegen, dann senden. Die Reihenfolge ist
                        // kein Zufall: hat ein anderer Socket die Sitzung
                        // uebernommen, faellt das hier auf, *bevor* ein
                        // Rahmen mit einer Nummer hinausgeht, die dort
                        // schon anders belegt ist.
                        //
                        // Ein misslungenes Ablegen hindert das Senden
                        // dagegen nicht: der Client bekommt den Rahmen,
                        // nur fortsetzen laesst sich die Sitzung ab hier
                        // nicht mehr lueckenlos. Dass das Loch nicht
                        // stillschweigend durchgeht, sichert `gap_within`
                        // beim Nachspielen.
                        let roh = protocol::encode(&frame);
                        match state
                            .resume
                            .append(sitzung.session, sitzung.lease, sitzung.seq, &roh)
                            .await
                        {
                            Ok(Appended::Stored) => {}
                            Ok(Appended::Gone) => {
                                tracing::debug!(
                                    session = %sitzung.session,
                                    "Sitzung abgelaufen, Verbindung laeuft weiter",
                                );
                            }
                            Ok(Appended::Superseded) => return Err(uebernommen(sitzung)),
                            Err(e) => {
                                tracing::warn!(
                                    fehler = %e,
                                    session = %sitzung.session,
                                    seq = sitzung.seq,
                                    "Rahmen nicht im Resume-Puffer abgelegt",
                                );
                            }
                        }
                        send_raw(socket, roh).await?;
                    }
                }
                Err(RecvError::Lagged(verpasst)) => {
                    // Der Client hat zu langsam gelesen. Der Resume-Puffer
                    // hilft hier nicht, und das ist kein Mangel: er haelt,
                    // was diese Sitzung gesendet hat, und genau diese
                    // Ereignisse hat sie nie gesendet. Verloren gingen sie
                    // vor dem Ablegen, in der Verteilung.
                    //
                    // Darum wird die Sitzung hier weggeworfen und nicht
                    // bloss fuer ungueltig erklaert. Ein Puffer, der ein
                    // INVALID_SESSION ueberlebt, laesst ein Fortsetzen
                    // gelingen, dem Inhalt fehlt — bei lueckenlosen
                    // Nummern, also unsichtbar fuer `gap_within`.
                    tracing::warn!(
                        user_id = %sitzung.user_id,
                        verpasst,
                        "Verbindung hat Ereignisse verpasst",
                    );
                    verwerfen(state, sitzung.session, "Ereignisse verpasst").await;
                    send(socket, &protocol::invalid_session(false)).await?;
                    return Err(Closing::new(
                        close_code::SESSION_LAGGED,
                        format!("{verpasst} Ereignisse verpasst, bitte neu identifizieren"),
                    ));
                }
                Err(RecvError::Closed) => {
                    // Der Sender steckt im geteilten Zustand des Gateways und
                    // lebt laenger als jede Verbindung. Dass er weg ist,
                    // heisst: der Prozess faehrt herunter.
                    tracing::debug!("Ereignisverteilung geschlossen");
                    return Ok(Closing::new(1001, "Server fährt herunter"));
                }
            },
        }
    }
}

/// Der Schliessgrund, wenn ein anderer Socket die Sitzung uebernommen hat.
fn uebernommen(sitzung: &Sitzung) -> Closing {
    tracing::info!(
        user_id = %sitzung.user_id,
        session = %sitzung.session,
        "Sitzung von einer anderen Verbindung uebernommen",
    );
    Closing::new(
        close_code::SESSION_SUPERSEDED,
        "diese Sitzung wird von einer anderen Verbindung gefuehrt",
    )
}

/// Wirft eine Sitzung weg und meldet, wenn das misslingt.
///
/// Misslingt es, bleibt der Puffer bis zum Ablauf seiner Lebensdauer
/// stehen. Dass ein Fortsetzen darauf nichts Falsches ergibt, haengt dann
/// an `gap_within` — bei einem Loch mitten im Puffer greift das, bei
/// Ereignissen, die nie eine Nummer bekamen, nicht. Darum ist das eine
/// Warnung und keine Nebensache.
async fn verwerfen<U, S, C>(state: &GatewayState<U, S, C>, session: Snowflake, grund: &str) {
    if let Err(e) = state.resume.discard(session).await {
        tracing::warn!(fehler = %e, %session, grund, "Sitzung nicht verworfen");
    } else {
        tracing::debug!(%session, grund, "Sitzung verworfen");
    }
}

/// Was mit einer Sitzung geschieht, wenn ihr Socket endet.
#[derive(Debug, PartialEq, Eq)]
enum Ausklang {
    /// Weiterlaufen und ablegen, bis das Resume-Fenster ablaeuft.
    Nachklingen,
    /// Wegwerfen: diese Sitzung ist zu Ende.
    Verwerfen,
    /// Nichts tun. Sie gehoert einem anderen Socket.
    Fremd,
}

/// Was nach dem Schliessen mit der Sitzung zu tun ist.
///
/// [`Ausklang::Nachklingen`] ist zustimmend aufgezaehlt, nicht ablehnend:
/// eine Sitzung, die nicht fortgesetzt werden darf, darf es unter keinen
/// Umstaenden. Ein Schliessgrund, der dort noch nicht steht, wird
/// weggeworfen — der Client bekommt beim Versuch ein ehrliches
/// INVALID_SESSION, und das ist der harmlose Ausgang.
///
/// Nicht im Nachklang und mit Absicht:
///
/// - **1001**, der herunterfahrende Prozess. Nachklingen koennte er nicht
///   (die Verteilung ist zu), und ein Puffer ohne Schreiber ist genau die
///   stille Luecke. Nach einem Deploy identifizieren Clients neu. Das zu
///   verbessern ist Sache von `RECONNECT` und einer Uebergabe zwischen
///   Knoten.
/// - Alles, was der Client falsch gemacht hat, und alles, wo schon ein
///   `INVALID_SESSION` hinausging.
const fn ausklang(code: u16) -> Ausklang {
    match code {
        // Der Client hat sich ordentlich abgemeldet — und kommt doch oft
        // wieder: ein Handy, das in den Hintergrund geht, schliesst sauber.
        1000
        // Senden gescheitert, also der Transport tot. Der haeufigste Fall.
        | close_code::UNKNOWN_ERROR
        // Kein Herzschlag mehr. Der Client ist weg, ohne etwas falsch
        // gemacht zu haben — genau der Mobilfunkwechsel.
        | close_code::SESSION_TIMED_OUT => Ausklang::Nachklingen,
        // Hier darf gerade *nicht* weggeworfen werden: ein anderer Socket
        // fuehrt diese Sitzung weiter, und der braucht ihren Puffer. Dass
        // dieser Fall eine eigene Antwort braucht, hat kein Test gezeigt,
        // sondern ein Blick in die Schluessel von Redis nach einem Lauf
        // gegen den echten Dienst: die Sitzung war weg, obwohl die neue
        // Verbindung noch lief.
        close_code::SESSION_SUPERSEDED => Ausklang::Fremd,
        _ => Ausklang::Verwerfen,
    }
}

/// Haelt die Sitzung am Leben, nachdem der Socket weg ist.
///
/// Das ist der Teil, der `RESUME` zu dem macht, was die
/// Protokollbeschreibung verspricht: ohne ihn liesse sich nur nachspielen,
/// was der Server schon geschrieben und der Client nicht mehr gelesen hat.
/// Hier laeuft dasselbe Abonnement weiter und legt ab, was in der
/// Unterbrechung entsteht.
///
/// Das Ende dieser Schleife ist das Ende der Sitzung. Lebte der Puffer
/// laenger als sein Schreiber, wuerde ein Fortsetzen danach gelingen und
/// alles unterschlagen, was in der Zwischenzeit entstand — mit
/// lueckenlosen Sequenznummern. Darum wird am Ende verworfen, ausser die
/// Sitzung lebt bei einem anderen Socket weiter.
async fn nachklang<U, S, C>(
    state: &GatewayState<U, S, C>,
    mut sitzung: Sitzung,
    mut events: Receiver<Arc<Delivery>>,
    closing: &Closing,
) {
    match ausklang(closing.code) {
        Ausklang::Nachklingen => {}
        Ausklang::Verwerfen => {
            verwerfen(state, sitzung.session, "nicht fortsetzbar").await;
            return;
        }
        Ausklang::Fremd => return,
    }

    tracing::debug!(
        user_id = %sitzung.user_id,
        session = %sitzung.session,
        fenster_s = state.resume_window.as_secs(),
        "Sitzung klingt ohne Socket weiter",
    );

    let bis = Instant::now() + state.resume_window;
    let grund = loop {
        let rest = bis.saturating_duration_since(Instant::now());
        if rest.is_zero() {
            break "Resume-Fenster abgelaufen";
        }
        let Ok(ereignis) = tokio::time::timeout(rest, events.recv()).await else {
            break "Resume-Fenster abgelaufen";
        };
        match ereignis {
            Ok(geliefert) => {
                let frame = match sitzung.annehmen(&geliefert).await {
                    Ok(Some(frame)) => frame,
                    Ok(None) => continue,
                    // Dasselbe wie im Betrieb: ab hier waere dieser
                    // Nachklang unvollstaendig, und zwar unsichtbar.
                    Err(e) => {
                        tracing::warn!(
                            fehler = %e,
                            session = %sitzung.session,
                            "Nachklang kann nicht mehr entscheiden, was er ablegen darf",
                        );
                        break "Sitzung kann nicht filtern";
                    }
                };
                let roh = protocol::encode(&frame);
                match state
                    .resume
                    .append(sitzung.session, sitzung.lease, sitzung.seq, &roh)
                    .await
                {
                    Ok(Appended::Stored) => {}
                    // Fortgesetzt, und zwar woanders. Nichts wegwerfen:
                    // die Sitzung gehoert jetzt einem anderen Socket.
                    Ok(Appended::Superseded) => {
                        tracing::debug!(
                            session = %sitzung.session,
                            "Nachklang endet, Sitzung wurde uebernommen",
                        );
                        return;
                    }
                    // Schon weg — abgelaufen oder verworfen. Dann gibt es
                    // auch nichts mehr zu verwerfen.
                    Ok(Appended::Gone) => return,
                    Err(e) => {
                        tracing::warn!(
                            fehler = %e,
                            session = %sitzung.session,
                            seq = sitzung.seq,
                            "Nachklang konnte nicht ablegen",
                        );
                        break "Ablage nicht erreichbar";
                    }
                }
            }
            // Dasselbe wie im Betrieb: was hier verloren geht, bekommt nie
            // eine Nummer, und darum findet es keine Pruefung spaeter.
            Err(RecvError::Lagged(verpasst)) => {
                tracing::warn!(
                    session = %sitzung.session,
                    verpasst,
                    "Nachklang hat Ereignisse verpasst",
                );
                break "Ereignisse im Nachklang verpasst";
            }
            Err(RecvError::Closed) => break "Server fährt herunter",
        }
    };
    verwerfen(state, sitzung.session, grund).await;
}

/// Ein Rahmen vom Client, nach dem `IDENTIFY`.
async fn client_frame(socket: &mut WebSocket, frame: &v1::Frame) -> Result<(), Closing> {
    match frame.op() {
        v1::Opcode::Heartbeat => send(socket, &protocol::bare(v1::Opcode::HeartbeatAck)).await,
        v1::Opcode::Identify => Err(Closing::new(
            close_code::ALREADY_AUTHENTICATED,
            "schon identifiziert",
        )),
        // Ein RESUME setzt eine *neue* Verbindung an eine alte Sitzung an.
        // Auf einer, die schon identifiziert ist, gibt es nichts
        // fortzusetzen.
        v1::Opcode::Resume => Err(Closing::new(
            close_code::ALREADY_AUTHENTICATED,
            "RESUME gehoert auf eine neue Verbindung",
        )),
        // Alles Weitere braucht Dinge, die es noch nicht gibt: SUBSCRIBE und
        // PRESENCE_UPDATE brauchen NATS und ein Presence-Register,
        // VOICE_STATE_UPDATE das Rechtesystem und LiveKit.
        op @ (v1::Opcode::PresenceUpdate
        | v1::Opcode::VoiceStateUpdate
        | v1::Opcode::Subscribe
        | v1::Opcode::RequestMembers) => {
            tracing::debug!(?op, "Opcode noch nicht gebaut");
            Err(Closing::new(
                close_code::UNKNOWN_OPCODE,
                format!("{} ist noch nicht gebaut", op.as_str_name()),
            ))
        }
        // Richtung Server→Client; vom Client ist das ein Fehler.
        op => Err(Closing::new(
            close_code::UNKNOWN_OPCODE,
            format!("{} kommt nicht vom Client", op.as_str_name()),
        )),
    }
}

/// Was eine Lieferung fuer die Sichtbarkeit bedeutet.
///
/// Drei Faelle, und sie entscheiden ueber drei verschiedene Dinge: ein
/// Ereignis mit Kanalinhalt darf nur durch, wenn der Kanal sichtbar ist; ein
/// Ereignis, das Rechte aendert, entwertet die nachgehaltene Menge und geht
/// selbst durch; alles andere beruehrt die Sichtbarkeit nicht.
enum Sicht {
    /// Traegt Inhalt aus genau diesem Kanal.
    Kanal(Snowflake),
    /// Traegt einen Kanal, den die nachgehaltene Menge noch nicht kennen
    /// kann: erst entwerten, dann pruefen.
    ///
    /// Ein frisch angelegter Kanal steht in keiner Menge, die vor ihm
    /// geladen wurde — mit [`Sicht::Kanal`] gepruefte Ereignisse darueber
    /// fielen also bei jedem Socket weg, der in diesem Server schon einmal
    /// Inhalt gesehen hat. Das waere kein Leck, aber eine Kanalliste, die
    /// erst beim Neuladen stimmt.
    KanalFrisch(Snowflake),
    /// Kann die Sichtbarkeit aendern — die Menge dieses Servers ist danach
    /// nicht mehr gueltig.
    Entwertet,
    /// Beruehrt die Sichtbarkeit nicht.
    Egal,
}

/// Was dieses Ereignis fuer die Sichtbarkeit bedeutet.
///
/// **Ausgeschrieben, ohne `_`-Zweig.** Ein neues Ereignis soll hier ein
/// Uebersetzungsfehler sein und keine stille Zustellung — dasselbe Muster wie
/// `channel_kind` in `rookery-bus` und `ChannelKind` im Modell, und aus
/// demselben Grund, nur teurer: ein neues Ereignis mit Kanalinhalt, das durch
/// einen `_`-Zweig faellt, ist genau die Luecke wieder, die diese Funktion
/// schliesst. Wer eines hinzufuegt, muss hier sagen, ob es einen Kanal
/// traegt.
///
/// Der **Server** steht ausdruecklich nicht hier drin, sondern kommt aus dem
/// Empfaengerkreis der Lieferung — `rookery_bus::Delivery` liest ihn aus dem
/// Subject und nicht aus der Nutzlast. Das ist nicht nur Geschmack:
/// `TypingStart` und `ReactionUpdate` haben auf dem Draht ueberhaupt kein
/// `guild_id`, und ein Filter, der sich auf ein Feld der Nutzlast stuetzte,
/// das manchmal fehlt, waere ein Filter, der manchmal nicht filtert.
const fn sicht(event: &v1::dispatch::Event) -> Sicht {
    use v1::dispatch::Event as E;

    match event {
        E::MessageCreate(m) | E::MessageUpdate(m) => {
            Sicht::Kanal(Snowflake::from_raw(m.channel_id))
        }
        E::MessageDelete(d) => Sicht::Kanal(Snowflake::from_raw(d.channel_id)),
        E::TypingStart(t) => Sicht::Kanal(Snowflake::from_raw(t.channel_id)),
        E::ReactionUpdate(r) => Sicht::Kanal(Snowflake::from_raw(r.channel_id)),
        // 0 heisst „Kanal verlassen" (siehe `VoiceState` im Schema). Das
        // traegt keinen Kanalinhalt und auch keine Auskunft darueber, wo
        // jemand war — gefiltert waere es dagegen ein Zustand, den nichts
        // mehr aufraeumt: der Client zeigte ein Mitglied fuer immer in einem
        // Kanal, den er selbst nicht sieht. Sprachereignisse gibt es noch
        // nicht; wenn sie kommen, ist das der Fall, den sie mitbringen.
        E::VoiceStateUpdate(v) if v.channel_id == 0 => Sicht::Egal,
        E::VoiceStateUpdate(v) => Sicht::Kanal(Snowflake::from_raw(v.channel_id)),
        // Ein neuer oder geaenderter Kanal ist selbst die Auskunft, die
        // verborgen bleiben soll: Name und ID eines Kanals, den dieser
        // Nutzer nicht sehen darf. Gepruefter **und** entwertender Fall,
        // weil ein neuer Kanal in keiner vorher geladenen Menge steht und
        // eine Aenderung seine Ueberschreibungen mitbringen kann.
        E::ChannelCreate(c) => Sicht::KanalFrisch(Snowflake::from_raw(c.id)),
        E::ChannelUpdate(c) => Sicht::KanalFrisch(Snowflake::from_raw(c.id)),
        // Das Loeschen geht **durch**, ungefiltert. Ein geloeschter Kanal
        // steht in keiner neu gerechneten Menge mehr, gefiltert kaeme es
        // also bei niemandem an, und wer ihn offen hatte, saehe fuer immer
        // einen Verlauf zu einem Kanal, den es nicht mehr gibt. Verraten
        // wird dabei nur eine ID und ein Server; wer den Kanal nie sah,
        // entfernt nichts.
        E::ChannelDelete(_) => Sicht::Entwertet,
        // Die fuenf, die eine Rechnung drehen koennen — Rollenrechte,
        // Rollenzuweisungen, Kanal-Ueberschreibungen. Sie gehen **durch**:
        // der Client braucht sie, um Rollen und Rechte anzuzeigen, und keines
        // davon traegt den Inhalt eines Kanals.
        //
        // Entwertet wird grob, ohne zu pruefen, ob dieses Ereignis **diesen**
        // Nutzer angeht: ein `MemberRolesUpdate` fuer jemand anderen wirft
        // seine Menge mit weg, und ein `RoleCreate` ohne Zuweisung aendert
        // ueberhaupt nichts. Das kostet eine Abfrage beim naechsten Inhalt.
        // Die feine Entscheidung waere eine zweite Rechteberechnung, hier,
        // neben der eigentlichen — und ein Fehler darin liesse ein Recht
        // stehen, das jemandem genommen wurde. Genau das soll es nicht geben.
        E::RoleCreate(_)
        | E::RoleUpdate(_)
        | E::RoleDelete(_)
        | E::MemberRolesUpdate(_)
        | E::ChannelOverwritesUpdate(_) => Sicht::Entwertet,
        // Presence haengt am Server und nicht an einem Kanal. `GuildCreate`
        // ist die Aufnahme eines Servers und in `annehmen` schon behandelt;
        // die Menge dieses Servers wird beim ersten Inhalt geladen.
        // Der Server selbst haengt an keinem Kanal: Name, Beschreibung,
        // Logo und Banner sieht jedes Mitglied, und sein Verschwinden muss
        // jedes Mitglied erfahren.
        E::PresenceUpdate(_) | E::GuildCreate(_) | E::GuildUpdate(_) | E::GuildDelete(_) => {
            Sicht::Egal
        }
        // Eine Mitgliedschaft haengt an keinem Kanal: sie traegt keinen
        // Kanalinhalt, und die Mitgliederliste eines Servers sieht jedes
        // Mitglied. Darum `Sicht::Egal` und nicht `Sicht::Kanal`.
        //
        // **Nicht** `Sicht::Entwertet`, und das ist die Entscheidung, auf
        // die es hier ankommt. Ein `MemberUpdate` traegt heute genau eine
        // Aenderung, die Rechte beruehrt — eine Auszeit —, und
        // `Permissions::TIMEOUT_ENTZIEHT` enthaelt **kein**
        // `VIEW_CHANNEL`: eine Auszeit nimmt das Schreiben, nicht das
        // Sehen. Die Menge der sichtbaren Kanaele bleibt also richtig, und
        // sie wegzuwerfen waere ein Nachladen ohne Ergebnis. Kommt einmal
        // ein Feld dazu, das die Sichtbarkeit aendert, gehoert dieser Zweig
        // zu den entwertenden darueber.
        //
        // `MemberRemove` ist schon in `annehmen` behandelt, und zwar
        // schaerfer, als `Sicht::Entwertet` es koennte: dort faellt fuer den
        // Betroffenen der ganze Server aus Filter und Abonnement, nicht nur
        // die Kanalmenge.
        E::MemberAdd(_) | E::MemberUpdate(_) | E::MemberRemove(_) => Sicht::Egal,
        // Ein Pin passiert **in** einem Kanal. Bei einem Server-Kanal geht er
        // auf dessen Kanal-Subject, also genau wie `MessageCreate` -- und
        // genau wie dort darf er nur durch, wenn der Kanal sichtbar ist.
        // Ungefiltert waere er die Auskunft, dass es in diesem Server einen
        // Kanal mit dieser ID gibt und darin eine Nachricht mit jener, an
        // einen Nutzer, der den Kanal nicht sehen darf.
        //
        // Bei einem Kanal **ohne** Server kommt er als Lieferung an einen
        // einzelnen Nutzer und ist in [`Sitzung::durchlaesst`] schon vor
        // dieser Funktion durch: dort ist der Empfaengerkreis die Erlaubnis.
        E::MessagePinUpdate(p) => Sicht::Kanal(Snowflake::from_raw(p.channel_id)),
        // Die fuenf, die **nur** ueber `user.<id>` gehen: zwei Kanaele ohne
        // Server, zwei Beziehungen, eine persoenliche Einstellung. Keines
        // kann auf einem Gilden-Subject ankommen -- eine Direktnachricht und
        // eine Freundschaft haben keinen Server, und eine Stummschaltung geht
        // nur an den, der sie gesetzt hat. `Sicht::Egal` ist darum nicht
        // „ungeprueft", sondern die Feststellung, dass die Pruefung dieser
        // Funktion auf sie nicht anwendbar ist: es gibt keinen Server, dessen
        // Ueberschreibungen zaehlen koennten, und der Dienst hat beim
        // Verteilen entschieden, wer sie bekommt.
        //
        // Kaeme eines davon doch auf einem Gilden-Subject an, waere das ein
        // Fehler beim Verteilen und nicht hier; `subject::tests` in
        // `rookery-bus` haelt fest, dass es nicht passiert.
        E::DmChannelCreate(_)
        | E::DmChannelUpdate(_)
        | E::RelationshipUpdate(_)
        | E::RelationshipDelete(_)
        | E::ChannelSettingsUpdate(_) => Sicht::Egal,
    }
}

/// Was eine identifizierte Verbindung ueber sich weiss.
struct Sitzung {
    /// Die Kennung dieser Gateway-Sitzung — der Griff, an dem ein Resume
    /// ansetzt, und der Schluessel des Puffers.
    session: Snowflake,
    /// Das Schreibrecht an dieser Sitzung. Ein `RESUME` nimmt es mit; an
    /// einer abgelaufenen Marke merkt dieser Socket, dass er nicht mehr
    /// diese Sitzung ist.
    lease: Lease,
    user_id: Snowflake,
    /// Die Gilden dieses Nutzers: der Filter, der entscheidet, welche
    /// Lieferungen des Knotens diese Verbindung betreffen.
    ///
    /// Die grobe Entscheidung traegt das Abonnement — ein Knoten hoert eine
    /// Gilde einmal, egal wie viele seiner Sockets darin sind. Die feine
    /// bleibt hier: welcher dieser Sockets. Beides zusammen ergibt eine
    /// Zustellung je NATS-Gilde statt einer je Client.
    guilds: HashSet<Snowflake>,
    /// Die sichtbaren Kanaele je Server, faul geladen.
    ///
    /// **Das ist ein Cache, und er hat absichtlich keine TTL.**
    /// `02-datenmodell.md` §2.4 sieht fuer Rechte Redis mit 300 s und eine
    /// Invalidierung ueber `perm.invalidate.guild.<id>` vor. Hier ist beides
    /// unnoetig, und das ist der Kern dieses Entwurfs: **diese Verbindung
    /// bekommt die Ereignisse, die Sichtbarkeit aendern, ohnehin selbst** —
    /// Rollen, Rollenzuweisungen, Kanal-Ueberschreibungen laufen durch
    /// dasselbe Abonnement wie die Nachrichten. Invalidiert wird darum ueber
    /// Verursachung und nicht ueber eine Uhr, und damit gibt es kein
    /// Zeitfenster, in dem jemand ein Recht behaelt, das ihm genommen wurde.
    /// Eine Uhr wuerde dieses Fenster erst einbauen.
    ///
    /// Die **entzogene Mitgliedschaft** (Kicken, Bannen) stand hier lange
    /// als Luecke, weil es das Ereignis dazu nicht gab. Jetzt gibt es
    /// `MemberRemove`, und [`Sitzung::annehmen`] raeumt damit beides: diesen
    /// Cache fuer den verlorenen Server **und** `guilds`, den groben Filter.
    /// Das zweite ist das wichtigere — ohne es bliebe die Gildenliste auf
    /// dem Stand des `IDENTIFY`, und der Server ginge dieser Verbindung
    /// weiter durch.
    ///
    /// Was das **nicht** deckt, und zwar jedes Mal, weil es das Ereignis
    /// dazu nicht gibt:
    ///
    /// - **Ein geloeschter Kanal.** Gibt es als Ereignis nicht. Harmlos: eine
    ///   Menge, die eine ID zu viel enthaelt, laesst nur Inhalt durch, den
    ///   niemand mehr schreibt.
    /// - **Ein geloeschter Server.** Dasselbe.
    ///
    /// Der Resume-Puffer ist zum groessten Teil mitgedeckt, und nicht aus
    /// Absicht, sondern weil `append` **hinter** dem Filter steht: in
    /// [`betrieb`] wie in [`nachklang`] wird nur abgelegt, was
    /// [`Sitzung::annehmen`] angenommen hat. Ein `RESUME` spielt damit
    /// nichts nach, was der Filter verworfen hat, und auch nichts aus der
    /// Unterbrechung — der Nachklang bekommt die entwertenden Ereignisse
    /// genauso und filtert mit derselben Menge weiter, denn sie haengt an der
    /// Sitzung und nicht am Socket.
    ///
    /// **Nachtraeglich gefiltert wird der Puffer aber nicht**, und das ist
    /// die eine Luecke, die bleibt: ein Rahmen, der den Filter passierte und
    /// den der Client noch nicht gelesen hatte — weil der Socket zwischen
    /// `append` und `send_raw` starb —, wird nach einem Rechteentzug
    /// nachgespielt. Das Fenster ist das Resume-Fenster, und der Inhalt ist
    /// einer, den dieser Nutzer in dem Augenblick sehen durfte, in dem er
    /// entstand. Zu schliessen waere es nur, indem jeder Rahmen beim
    /// Nachspielen erneut geprueft wird — dafuer muesste der Puffer seinen
    /// Kanal kennen, und er haelt heute Bytes.
    sichtbar: HashMap<Snowflake, HashSet<Snowflake>>,
    /// Woraus die sichtbaren Kanaele kommen.
    ///
    /// An der Sitzung und nicht am Zustand, weil [`Sitzung::annehmen`] den
    /// Zustand nicht sieht — und weil beides zusammengehoert: die Menge und
    /// die Stelle, die sie nachlaedt.
    sicht: Arc<Visibility>,
    /// Woran dieser Knoten fuer diese Sitzung interessiert ist.
    ///
    /// Haengt an der Sitzung und nicht am Socket: ein Nachklang liest
    /// weiter, und erst wenn die Sitzung endet, fallen die Abonnements
    /// zurueck. Dass das von selbst geschieht, ist der Grund fuer einen
    /// Wert mit `Drop` und nicht fuer zwei Aufrufe, die man vergessen kann.
    interest: Interest,
    /// Die Sequenznummer des letzten gesendeten `DISPATCH`.
    seq: u64,
}

impl Sitzung {
    /// Prueft, ob eine Lieferung diese Verbindung betrifft, und baut den
    /// Rahmen dafuer.
    ///
    /// Zwei Filter hintereinander, und sie beantworten zwei verschiedene
    /// Fragen: der Server (ist diese Verbindung dort Mitglied?) und der Kanal
    /// (darf sie ihn sehen?). Der zweite ist der Grund, aus dem es
    /// [`Visibility`] gibt — ohne ihn stellte ein Knoten jede Nachricht eines
    /// Servers zu, auch aus Kanaelen, die die REST-API demselben Nutzer
    /// verbirgt.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`], wenn eine neu dazugekommene Gilde nicht
    /// abonniert werden konnte oder die sichtbaren Kanaele eines Servers
    /// nicht gelesen werden konnten. Beides ist derselbe Fall: diese Sitzung
    /// kann nicht mehr entscheiden, was sie zustellen darf, und das ist ein
    /// Grund, sie zu beenden — siehe [`close_code::EVENTS_UNAVAILABLE`]. Die
    /// Lieferung bloss zu verwerfen waere die schlechtere Haelfte: die
    /// Sequenznummern blieben lueckenlos, der Client haette keinen Anlass
    /// nachzuladen, und niemand saehe es.
    async fn annehmen(&mut self, geliefert: &Delivery) -> Result<Option<v1::Frame>, Error> {
        let betrifft = match geliefert.audience {
            Audience::User(id) => id == self.user_id,
            Audience::Guild(id) => self.guilds.contains(&id),
        };
        if !betrifft {
            return Ok(None);
        }
        // Eine neue Gilde erweitert beides: den Filter dieser Verbindung
        // und die Abonnements dieses Knotens. Ohne das erste waere die
        // Gildenliste auf dem Stand des IDENTIFY; ohne das zweite kaeme
        // aus der neuen Gilde ueberhaupt nichts an, denn niemand hoert
        // sie. Wer waehrend einer offenen Verbindung beitritt, saehe dort
        // nichts bis zum naechsten Verbinden.
        //
        // Die sichtbaren Kanaele dieser Gilde werden hier **nicht** geladen:
        // beim ersten Inhalt daraus geschieht es von selbst, und wer nie
        // etwas aus ihr bekommt, zahlt dafuer auch nichts.
        if let Some(v1::dispatch::Event::GuildCreate(ref guild)) = geliefert.dispatch.event {
            let id = Snowflake::from_raw(guild.id);
            if self.guilds.insert(id) {
                self.interest.follow_guild(id).await?;
            }
        }
        // Das Gegenstueck dazu, und genau so weit gespiegelt: ein verlorener
        // Server verengt beides wieder, den Filter dieser Verbindung und das
        // Abonnement dieses Knotens. Ohne das erste bekaeme ein Gekickter
        // bis zum naechsten Verbinden weiter alles aus einem Server, in dem
        // er nicht mehr ist; ohne das zweite hoerte der Knoten eine Gilde,
        // fuer die er niemanden mehr hat.
        //
        // Nur wenn es **diesen** Nutzer betrifft. Geht ein anderer, aendert
        // sich fuer diese Verbindung nichts ausser der Mitgliederliste, und
        // die ist Sache des Clients.
        //
        // Der Rahmen geht trotzdem hinaus, und das ist der Punkt: er ist
        // die einzige Auskunft, aus der der Client erfaehrt, dass er den
        // Server nicht mehr hat. Ihn hier zu verwerfen, weil die
        // Mitgliedschaft schon weg ist, waere die Nachricht ueber den
        // eigenen Hinauswurf an den einen, den sie angeht, zu
        // unterschlagen.
        if let Some(v1::dispatch::Event::MemberRemove(ref weg)) = geliefert.dispatch.event {
            if Snowflake::from_raw(weg.user_id) == self.user_id {
                let id = Snowflake::from_raw(weg.guild_id);
                let war_drin = self.guilds.remove(&id);
                self.sichtbar.remove(&id);
                self.interest.forget_guild(id);
                // Dieses Ereignis kommt **zweimal** an, denn der Dienst
                // verteilt es an zwei Empfaengerkreise: an die Gilde fuer
                // die Mitgliederliste und an den Betroffenen, der die Gilde
                // in dem Augenblick nicht mehr hoert, in dem er sie
                // verliert. Fuer eine Verbindung, die die Gilde noch hoert,
                // sind beide Lieferungen dieselbe Nachricht.
                //
                // Dass die Mitgliedschaft schon weg ist, ist genau das
                // Zeichen, dass die andere Lieferung sie schon mitgenommen
                // hat — der Umschlag an die Gilde kaeme danach ohnehin nicht
                // mehr durch den groben Filter, der an diesen gerichtete
                // schon. Also hier: einmal sagen, nicht zweimal.
                if !war_drin {
                    return Ok(None);
                }
            }
        }
        if !self.durchlaesst(geliefert).await? {
            return Ok(None);
        }
        self.seq += 1;
        Ok(Some(protocol::dispatch(
            self.seq,
            geliefert.dispatch.clone(),
        )))
    }

    /// Der feine Filter: darf diese Verbindung den Inhalt dieser Lieferung
    /// sehen?
    ///
    /// Haelt dabei die sichtbaren Kanaele nach — laedt sie, wenn sie fehlen,
    /// und wirft sie weg, wenn ein Ereignis sie entwertet. Siehe
    /// [`Sitzung::sichtbar`] fuer die Begruendung dieses Caches und fuer das,
    /// was er nicht deckt.
    async fn durchlaesst(&mut self, geliefert: &Delivery) -> Result<bool, Error> {
        // Ein Ereignis an einen einzelnen Nutzer ist an **diesen** Nutzer
        // gerichtet; der Empfaengerkreis ist die Erlaubnis. Seit den
        // Direktnachrichten traegt es dort auch Kanalinhalt -- eine Nachricht
        // aus einem Kanal ohne Server kommt als je eine Lieferung an jeden
        // Teilnehmer. Gefiltert wird sie trotzdem nicht, und das ist kein
        // Versehen: so ein Kanal haengt an keinem Server, dessen
        // Ueberschreibungen zaehlen koennten, und wer kein Teilnehmer ist,
        // bekommt die Lieferung gar nicht -- `Chat::send_message` verteilt an
        // die Teilnehmerliste und an niemanden sonst.
        let Audience::Guild(server_id) = geliefert.audience else {
            return Ok(true);
        };
        // Eine Lieferung ohne Ereignis traegt keinen Inhalt. Das entsteht,
        // wenn ein neuerer Knoten eine Ereignisart veroeffentlicht, die
        // diese Fassung nicht kennt: prost verwirft das unbekannte Feld beim
        // Lesen, und was hinausgeht, ist ein leerer Rahmen. Nichts zu
        // verbergen, also durch.
        let Some(ref event) = geliefert.dispatch.event else {
            return Ok(true);
        };
        match sicht(event) {
            Sicht::Egal => Ok(true),
            // Das Ereignis selbst geht durch, die Menge nicht mit: beim
            // naechsten Inhalt wird sie neu geladen. Weggeworfen und nicht
            // neu gerechnet, weil ein Rechteereignis billig und haeufig ist,
            // Inhalt aus einem Server dagegen nicht sicher folgt — wer eine
            // Rolle aendert, bezahlt sonst eine Abfrage je Kanal und je
            // offenem Socket, fuer eine Menge, die vielleicht niemand mehr
            // braucht.
            Sicht::Entwertet => {
                self.sichtbar.remove(&server_id);
                Ok(true)
            }
            Sicht::Kanal(kanal_id) => {
                if !self.sichtbar.contains_key(&server_id) {
                    let menge = self.sicht.visible_channels(server_id, self.user_id).await?;
                    self.sichtbar.insert(server_id, menge);
                }
                Ok(self
                    .sichtbar
                    .get(&server_id)
                    .is_some_and(|menge| menge.contains(&kanal_id)))
            }
            // Entwerten **und** pruefen, in dieser Reihenfolge: die alte
            // Menge kann den Kanal nicht kennen, die neue kennt ihn, wenn er
            // sichtbar ist. Die frische Menge bleibt gleich liegen -- sie ist
            // gerade bezahlt, und der Inhalt dieses Kanals folgt meist
            // unmittelbar.
            Sicht::KanalFrisch(kanal_id) => {
                let menge = self.sicht.visible_channels(server_id, self.user_id).await?;
                let sichtbar = menge.contains(&kanal_id);
                self.sichtbar.insert(server_id, menge);
                Ok(sichtbar)
            }
        }
    }
}

/// Der Schliessgrund, wenn dieser Knoten die Subjects einer Sitzung nicht
/// abonnieren kann — oder nicht mehr lesen kann, was sie sehen darf.
///
/// Geschlossen und nicht weitergelaufen: eine Verbindung, die ihre Gilden
/// nicht hoert, zeigt nichts und weiss es nicht. Der Client merkt am
/// Schliesscode, dass er neu anfangen muss, und das ist der einzige
/// ehrliche Ausgang.
///
/// Dieselbe Nummer fuer beide Faelle, weil es derselbe Fall ist: die
/// Verbindung steht, der Client hat nichts falsch gemacht, und der Knoten
/// kann seine Aufgabe trotzdem nicht erfuellen. Eine eigene Nummer waere
/// eine Unterscheidung, mit der ein Client nichts anderes tun koennte.
fn verteilung_weg(e: Error) -> Closing {
    tracing::error!(fehler = %e, "Ereignisse nicht zustellbar");
    Closing::new(
        close_code::EVENTS_UNAVAILABLE,
        "Ereignisse nicht zustellbar",
    )
}

/// Behandelt den ersten Rahmen: `IDENTIFY` oder `RESUME`.
async fn anmelden<U, S, C>(
    socket: &mut WebSocket,
    state: &GatewayState<U, S, C>,
    frame: &v1::Frame,
) -> Result<Sitzung, Closing>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    match frame.op() {
        v1::Opcode::Identify => identify(socket, state, frame).await,
        v1::Opcode::Resume => resume(socket, state, frame).await,
        op => Err(Closing::new(
            close_code::NOT_AUTHENTICATED,
            format!("IDENTIFY erwartet, {} bekommen", op.as_str_name()),
        )),
    }
}

/// Lehnt ein `RESUME` ab: `INVALID_SESSION` und schliessen.
///
/// Immer derselbe Grund, ohne Unterschied zwischen "gibt es nicht",
/// "gehoert einem anderen", "zu alt" und "hat ein Loch". Der Client kann
/// mit der Unterscheidung nichts anfangen — er identifiziert sich in
/// jedem Fall neu und laedt per REST nach —, und wer fremde Kennungen
/// durchprobiert, soll aus der Antwort nicht lernen, welche davon
/// existieren.
///
/// `resumable` ist dabei `false`: ein spaeterer Versuch mit derselben
/// Kennung aendert nichts, denn keiner dieser Gruende heilt von selbst.
async fn ablehnen(socket: &mut WebSocket) -> Result<Sitzung, Closing> {
    send(socket, &protocol::invalid_session(false)).await?;
    Err(Closing::new(
        close_code::NOT_AUTHENTICATED,
        "Sitzung nicht fortsetzbar",
    ))
}

/// Setzt eine Sitzung fort und spielt nach, was dem Client fehlt.
///
/// Es gibt kein `RESUMED` im Schema; dass es geklappt hat, erkennt der
/// Client daran, dass statt `INVALID_SESSION` die fehlenden `DISPATCH`
/// kommen — und wenn ihm nichts fehlt, am ersten `HEARTBEAT_ACK`. Das ist
/// eine Schwaeche der Protokollbeschreibung, keine dieser Fassung.
async fn resume<U, S, C>(
    socket: &mut WebSocket,
    state: &GatewayState<U, S, C>,
    frame: &v1::Frame,
) -> Result<Sitzung, Closing>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let Some(v1::frame::Payload::Resume(wieder)) = &frame.payload else {
        return Err(Closing::new(
            close_code::DECODE_ERROR,
            "RESUME ohne Nutzlast",
        ));
    };
    // Eine unlesbare Kennung ist kein Decodefehler des Rahmens, sondern
    // eine Sitzung, die es nicht gibt.
    let Ok(session) = wieder.session_id.parse::<u64>().map(Snowflake::from_raw) else {
        return ablehnen(socket).await;
    };

    let (user, _) = state
        .auth
        .authenticate(&wieder.token)
        .await
        .map_err(|e| match e {
            Error::Unauthenticated(_) => {
                Closing::new(close_code::AUTHENTICATION_FAILED, "Token abgelehnt")
            }
            other => {
                tracing::error!(fehler = %other, "RESUME an einem Serverfehler gescheitert");
                Closing::new(close_code::UNKNOWN_ERROR, "interner Fehler")
            }
        })?;

    // Abonniert wird **vor** der Uebernahme, und das ist eine Abwaegung.
    //
    // Mit der Uebernahme hoert der alte Schreiber auf; er erfaehrt es an
    // seinem naechsten Ablegen. Laege das Abonnement danach, gaebe es ein
    // Zeitfenster, in dem *niemand* ablegt — der alte darf nicht mehr, der
    // neue hoert noch nicht. Was dort entsteht, bekaeme nie eine
    // Sequenznummer und faellt deshalb keiner Pruefung auf: genau die
    // stille Luecke.
    //
    // Der Preis ist die andere Seite dieses Fensters: ein Ereignis darin
    // kann zweimal beim Client landen, einmal aus dem Puffer und einmal
    // frisch. Doppelt ist zugesagt — die Zustellgarantie ist
    // at-least-once — und am Snowflake erkennbar. Lautlos fehlen ist es
    // nicht.
    //
    // Die Gildenliste wird dafuer frisch gelesen und nicht mitgepuffert:
    // wer waehrend der Unterbrechung beigetreten ist, soll danach seine
    // Gilde sehen und sein Knoten sie hoeren. Das `GuildCreate` dazu liegt
    // im Puffer und erweitert den Filter beim Nachspielen ohnehin —
    // doppelt gelesen ist hier billiger als eine Sitzung, die eine Gilde
    // nicht kennt.
    let guilds = state.visibility.member_guilds(user.id).await.map_err(|e| {
        tracing::error!(fehler = %e, "Gildenliste fuer RESUME nicht lesbar");
        Closing::new(close_code::UNKNOWN_ERROR, "interner Fehler")
    })?;
    let mut interest = Interest::new(Arc::clone(&state.bus));
    interest
        .follow_user(user.id)
        .await
        .map_err(verteilung_weg)?;
    for id in &guilds {
        interest.follow_guild(*id).await.map_err(verteilung_weg)?;
    }

    // Pruefen und Uebernehmen in einem Schritt. Zwei Dinge haengen daran:
    //
    // Wem eine Sitzung gehoert, entscheidet der Puffer und nicht der
    // Client. Ohne diese Pruefung koennte jeder mit einem gueltigen Token
    // eine fremde Sitzungskennung fortsetzen und deren Ereignisse
    // mitlesen — die Kennung steht in READY, sie wandert durch Logs und
    // ist kein Geheimnis.
    //
    // Und das Schreibrecht wandert mit. Ein Nachklang auf diesem oder
    // einem anderen Knoten schreibt noch in denselben Puffer; ab hier
    // nicht mehr, und er erfaehrt es an seinem naechsten Ablegen.
    let marke = match state.resume.claim(session, user.id).await.map_err(|e| {
        tracing::error!(fehler = %e, "Resume-Puffer nicht lesbar");
        Closing::new(close_code::UNKNOWN_ERROR, "interner Fehler")
    })? {
        Claim::Granted(marke) => marke,
        Claim::Foreign => {
            tracing::warn!(
                user_id = %user.id,
                session = %session,
                "RESUME auf eine fremde Sitzung abgelehnt",
            );
            return ablehnen(socket).await;
        }
        Claim::Unknown => return ablehnen(socket).await,
    };

    // Ab hier ist der Besitz bewiesen und das Schreibrecht genommen.
    // Scheitert das Nachspielen jetzt, ist die Sitzung erledigt: der alte
    // Schreiber ist abgeloest, ein neuer kommt nicht, und ein Puffer ohne
    // Schreiber laesst einen zweiten Versuch gelingen, dem Inhalt fehlt.
    // Also wegwerfen, nicht bloss ablehnen.
    let nachspielbar = state
        .resume
        .replay(session, wieder.seq)
        .await
        .map_err(|e| {
            tracing::error!(fehler = %e, "Resume-Puffer nicht lesbar");
            Closing::new(close_code::UNKNOWN_ERROR, "interner Fehler")
        })?;
    let Replay::Frames(rahmen) = nachspielbar else {
        verwerfen(state, session, "Puffer reicht nicht zurueck").await;
        return ablehnen(socket).await;
    };
    if gap_within(&rahmen, wieder.seq) {
        tracing::warn!(session = %session, seq = wieder.seq, "Loch im Resume-Puffer");
        verwerfen(state, session, "Loch im Puffer").await;
        return ablehnen(socket).await;
    }

    let weiter = rahmen.last().map_or(wieder.seq, |(seq, _)| *seq);
    let nachgespielt = rahmen.len();
    for (_, roh) in rahmen {
        send_raw(socket, roh).await?;
    }

    tracing::info!(
        user_id = %user.id,
        session = %session,
        nachgespielt,
        "Gateway-Sitzung fortgesetzt",
    );
    Ok(Sitzung {
        session,
        lease: marke,
        user_id: user.id,
        guilds: guilds.into_iter().collect(),
        // Leer, auch wenn die Sitzung vorher eine Menge hatte: der Puffer
        // haelt Rahmen und keinen Zustand, und ein Fortsetzen laeuft
        // ohnehin auf einem beliebigen Knoten. Frisch geladen beim ersten
        // Inhalt ist hier das Richtige und nicht bloss das Einfachere —
        // waehrend der Unterbrechung kann sich jedes Recht geaendert haben,
        // und das Ereignis dazu liegt dann im Puffer und nicht mehr vor
        // diesem Filter.
        sichtbar: HashMap::new(),
        sicht: Arc::clone(&state.visibility),
        interest,
        seq: weiter,
    })
}

/// Behandelt ein `IDENTIFY` und antwortet mit `READY`.
async fn identify<U, S, C>(
    socket: &mut WebSocket,
    state: &GatewayState<U, S, C>,
    frame: &v1::Frame,
) -> Result<Sitzung, Closing>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let Some(v1::frame::Payload::Identify(ident)) = &frame.payload else {
        return Err(Closing::new(
            close_code::DECODE_ERROR,
            "IDENTIFY ohne Nutzlast",
        ));
    };

    let (user, _) = state
        .auth
        .authenticate(&ident.token)
        .await
        .map_err(|e| match e {
            Error::Unauthenticated(_) => {
                Closing::new(close_code::AUTHENTICATION_FAILED, "Token abgelehnt")
            }
            other => {
                tracing::error!(fehler = %other, "IDENTIFY an einem Serverfehler gescheitert");
                Closing::new(close_code::UNKNOWN_ERROR, "interner Fehler")
            }
        })?;

    // Erst folgen, dann lesen, dann READY. Die Reihenfolge ist hier der
    // ganze Punkt, und zwar zweimal:
    //
    // Das persoenliche Subject kommt **vor** die Gildenliste. Tritt der
    // Nutzer zwischen beidem einer Gilde bei, steht sie nicht in READY —
    // aber das `GuildCreate` dazu kommt an und nimmt sie in Filter und
    // Abonnements auf. Umgekehrt waere dieser Beitritt lautlos verloren.
    //
    // Und READY kommt **nach** den Abonnements. Der Client holt sein
    // Abbild per REST, nachdem er READY gesehen hat; liegt das Abonnement
    // davor, schliesst der Ereignisstrom lueckenlos an das Abbild an.
    // Davor gesendet, waere jede Nachricht aus dem Zeitfenster dazwischen
    // weder im Abbild noch im Strom — und der Client haette keinen Anlass,
    // sie nachzuladen.
    let mut interest = Interest::new(Arc::clone(&state.bus));
    interest
        .follow_user(user.id)
        .await
        .map_err(verteilung_weg)?;

    // Die Gildenliste gehoert in READY: der Client soll nach einem Rahmen
    // wissen, was er anzeigen kann, ohne eine REST-Runde zu drehen.
    let guilds = state.visibility.member_guilds(user.id).await.map_err(|e| {
        tracing::error!(fehler = %e, "Gildenliste fuer READY nicht lesbar");
        Closing::new(close_code::UNKNOWN_ERROR, "interner Fehler")
    })?;
    for id in &guilds {
        interest.follow_guild(*id).await.map_err(verteilung_weg)?;
    }

    // Die Gateway-Sitzung ist nicht die Anmeldesitzung: sie gilt nur fuer
    // diesen Socket und ist der Griff, an dem ein Resume ansetzt.
    let gateway_session = state.auth.ids().next_id();
    let window = u32::try_from(state.resume_window.as_secs()).unwrap_or(u32::MAX);
    send(
        socket,
        &protocol::ready(gateway_session, user.id, &guilds, window),
    )
    .await?;

    // Nach dem READY, denn vorher gibt es die Kennung nicht. Misslingt es,
    // laeuft die Verbindung trotzdem — sie ist dann nur nicht
    // fortsetzbar, und das ist unendlich besser, als sie abzuweisen. Der
    // Client merkt es erst, wenn er es versucht, und bekommt dann ein
    // ehrliches INVALID_SESSION. Die Marke 0 vergibt keine Ablage, also
    // schlaegt ab hier jedes Ablegen als `Gone` oder `Superseded` fehl —
    // folgenlos fuer den Socket, aber nicht stillschweigend.
    let marke = match state.resume.open(gateway_session, user.id).await {
        Ok(marke) => marke,
        Err(e) => {
            tracing::warn!(
                fehler = %e,
                session = %gateway_session,
                "Resume-Puffer nicht eroeffnet, Sitzung ist nicht fortsetzbar",
            );
            0
        }
    };

    tracing::info!(
        user_id = %user.id,
        session = %gateway_session,
        gilden = guilds.len(),
        client = %ident.client_name,
        "Gateway-Sitzung bereit",
    );
    Ok(Sitzung {
        session: gateway_session,
        lease: marke,
        user_id: user.id,
        guilds: guilds.into_iter().collect(),
        // Noch nichts geladen. Der Client holt sein Abbild nach READY per
        // REST, und dort filtert `Chat::channels` mit derselben Rechnung;
        // hier beginnt die Menge beim ersten Ereignis mit Kanalinhalt.
        sichtbar: HashMap::new(),
        sicht: Arc::clone(&state.visibility),
        interest,
        seq: protocol::READY_SEQ,
    })
}

/// Was von einem Socket kommen kann.
///
/// Der Rahmen steht in einer Box: `Frame` ist mit allen Nutzlastvarianten
/// ueber 260 Bytes gross, und ohne Box waere jedes `Pong` und jedes `Closed`
/// genauso teuer.
enum Incoming {
    Frame(Box<v1::Frame>),
    Pong,
    Closed,
}

/// Liest den naechsten brauchbaren Rahmen, mit Frist.
async fn recv(socket: &mut WebSocket, within: Duration) -> Result<Incoming, Closing> {
    loop {
        let next = tokio::time::timeout(within, socket.recv())
            .await
            .map_err(|_| {
                Closing::new(
                    close_code::SESSION_TIMED_OUT,
                    "kein Herzschlag innerhalb der Frist",
                )
            })?;

        return match next {
            None | Some(Ok(Message::Close(_))) => Ok(Incoming::Closed),
            Some(Err(e)) => {
                tracing::debug!(fehler = %e, "Socket-Fehler");
                Ok(Incoming::Closed)
            }
            Some(Ok(Message::Binary(bytes))) => {
                Ok(Incoming::Frame(Box::new(protocol::decode(&bytes)?)))
            }
            Some(Ok(Message::Text(_))) => Err(Closing::new(
                close_code::DECODE_ERROR,
                "nur binaere Rahmen, siehe encoding=proto",
            )),
            // Ping beantwortet axum selbst; ein Pong gilt als Lebenszeichen,
            // ersetzt aber keinen HEARTBEAT.
            Some(Ok(Message::Pong(_))) => Ok(Incoming::Pong),
            Some(Ok(Message::Ping(_))) => continue,
        };
    }
}

/// Schickt einen Rahmen.
async fn send(socket: &mut WebSocket, frame: &v1::Frame) -> Result<(), Closing> {
    send_raw(socket, protocol::encode(frame)).await
}

/// Schickt einen schon kodierten Rahmen.
///
/// Zwei Wege brauchen das: ein Rahmen, der auch in den Resume-Puffer
/// geht, soll einmal kodiert werden und nicht zweimal, und was aus dem
/// Puffer nachgespielt wird, liegt ueberhaupt nur in Drahtform vor.
async fn send_raw(socket: &mut WebSocket, bytes: Vec<u8>) -> Result<(), Closing> {
    socket
        .send(Message::Binary(bytes.into()))
        .await
        .map_err(|e| {
            tracing::debug!(fehler = %e, "Senden gescheitert");
            Closing::new(close_code::UNKNOWN_ERROR, "Senden gescheitert")
        })
}
