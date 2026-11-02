//! Eine Verbindung von der Annahme bis zum Schliessen.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::response::{IntoResponse as _, Response};
use rookery_auth::clock::Clock;
use rookery_auth::store::{SessionStore, UserStore};
use rookery_bus::{Delivery, Interest};
use rookery_chat::Audience;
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
                            "Nachklang kann eine Gilde nicht abonnieren",
                        );
                        break "Gilde nicht abonnierbar";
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
    /// # Fehler
    ///
    /// [`Error::Internal`], wenn eine neu dazugekommene Gilde nicht
    /// abonniert werden konnte. Dann hoert diese Sitzung sie nie, und das
    /// ist ein Grund, sie zu beenden — siehe
    /// [`close_code::EVENTS_UNAVAILABLE`].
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
        if let Some(v1::dispatch::Event::GuildCreate(ref guild)) = geliefert.dispatch.event {
            let id = Snowflake::from_raw(guild.id);
            if self.guilds.insert(id) {
                self.interest.follow_guild(id).await?;
            }
        }
        self.seq += 1;
        Ok(Some(protocol::dispatch(
            self.seq,
            geliefert.dispatch.clone(),
        )))
    }
}

/// Der Schliessgrund, wenn dieser Knoten die Subjects einer Sitzung nicht
/// abonnieren kann.
///
/// Geschlossen und nicht weitergelaufen: eine Verbindung, die ihre Gilden
/// nicht hoert, zeigt nichts und weiss es nicht. Der Client merkt am
/// Schliesscode, dass er neu anfangen muss, und das ist der einzige
/// ehrliche Ausgang.
fn verteilung_weg(e: Error) -> Closing {
    tracing::error!(fehler = %e, "Ereignisverteilung nicht erreichbar");
    Closing::new(
        close_code::EVENTS_UNAVAILABLE,
        "Ereignisverteilung nicht erreichbar",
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
    let guilds = state.guilds.for_user(user.id).await.map_err(|e| {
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
    let guilds = state.guilds.for_user(user.id).await.map_err(|e| {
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
