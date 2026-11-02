//! Eine Verbindung von der Annahme bis zum Schliessen.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::response::{IntoResponse as _, Response};
use rookery_auth::clock::Clock;
use rookery_auth::store::{SessionStore, UserStore};
use rookery_chat::{Audience, Envelope, Event};
use rookery_core::{ApiError, Error};
use rookery_id::Snowflake;
use rookery_proto::v1;
use tokio::sync::broadcast::error::RecvError;

use crate::protocol::{self, close_code, Closing, Params};
use crate::resume::{gap_within, Replay};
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
async fn serve<U, S, C>(mut socket: WebSocket, state: GatewayState<U, S, C>)
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let closing = match run(&mut socket, &state).await {
        Ok(closing) => closing,
        Err(closing) => closing,
    };

    tracing::debug!(code = closing.code, grund = %closing.reason, "Verbindung geschlossen");
    let _ = socket
        .send(Message::Close(Some(CloseFrame {
            code: closing.code,
            reason: closing.reason.into(),
        })))
        .await;
}

/// Der Ablauf einer Verbindung.
///
/// Gibt in beiden Faellen einen Schliessgrund zurueck; `Ok` heisst nur, dass
/// er nicht aus einem Fehler kommt.
async fn run<U, S, C>(
    socket: &mut WebSocket,
    state: &GatewayState<U, S, C>,
) -> Result<Closing, Closing>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    let beat_ms = u32::try_from(state.heartbeat_interval.as_millis()).unwrap_or(u32::MAX);
    send(socket, &protocol::hello(beat_ms, &state.node)).await?;

    // Abonniert wird **vor** dem IDENTIFY, nicht danach. Zwischen dem Lesen
    // der Gildenliste und dem ersten Lesen aus der Verteilung darf keine
    // Luecke liegen: eine Nachricht, die genau dort entsteht, wuerde sonst
    // weder in READY stehen noch je zugestellt werden, und der Client haette
    // keinen Anlass, sie nachzuladen.
    let mut events = state.events.subscribe();

    // Bis zum IDENTIFY gilt eine eigene, kuerzere Frist. Ein Socket, der
    // sich nie identifiziert, kostet trotzdem einen Dateideskriptor, und das
    // ist der billigste Weg, einen Gateway-Knoten zu fuellen.
    let mut sitzung = match recv(socket, state.heartbeat_interval).await? {
        Incoming::Frame(frame) => anmelden(socket, state, &frame).await?,
        Incoming::Pong => {
            return Err(Closing::new(
                close_code::NOT_AUTHENTICATED,
                "IDENTIFY erwartet",
            ))
        }
        Incoming::Closed => return Ok(Closing::new(1000, "Client hat geschlossen")),
    };

    // Nach READY: Herzschlaege in der einen Richtung, DISPATCH in der
    // anderen. Drei verpasste Fristen beendet der Client selbst, der Server
    // wartet darum nur knapp darueber.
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
            }
            ereignis = events.recv() => match ereignis {
                Ok(envelope) => {
                    if let Some(frame) = sitzung.annehmen(&envelope) {
                        // Erst ablegen, dann senden, und ein misslungenes
                        // Ablegen hindert das Senden nicht: der Client
                        // bekommt den Rahmen, nur fortsetzen laesst sich
                        // die Sitzung ab hier nicht mehr lueckenlos. Dass
                        // das Loch nicht stillschweigend durchgeht,
                        // sichert `gap_within` beim Nachspielen — nicht
                        // die Annahme, dass hier nichts schiefgeht.
                        let roh = protocol::encode(&frame);
                        if let Err(e) = state
                            .resume
                            .append(sitzung.session, sitzung.seq, &roh)
                            .await
                        {
                            tracing::warn!(
                                fehler = %e,
                                session = %sitzung.session,
                                seq = sitzung.seq,
                                "Rahmen nicht im Resume-Puffer abgelegt",
                            );
                        }
                        send_raw(socket, roh).await?;
                    }
                }
                Err(RecvError::Lagged(verpasst)) => {
                    // Der Client hat zu langsam gelesen. Der Resume-Puffer
                    // hilft hier nicht, und das ist kein Mangel: er haelt,
                    // was diese Sitzung gesendet hat, und genau diese
                    // Ereignisse hat sie nie gesendet. Verloren gingen sie
                    // vor dem Ablegen, in der Verteilung. Ein ehrliches
                    // INVALID_SESSION ist besser als eine Verbindung, die
                    // stillschweigend Nachrichten unterschlaegt: danach
                    // identifiziert der Client neu und laedt per REST nach.
                    tracing::warn!(
                        user_id = %sitzung.user_id,
                        verpasst,
                        "Verbindung hat Ereignisse verpasst",
                    );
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
    user_id: Snowflake,
    /// Die Gilden dieses Nutzers. Der Filter, der entscheidet, welche
    /// Ereignisse diese Verbindung betreffen.
    ///
    /// Mit NATS traegt diese Entscheidung das Abonnement: ein Knoten
    /// abonniert `guild.<id>.*` einmal und verteilt lokal. Bis dahin sieht
    /// jede Verbindung jedes Ereignis des Prozesses und wirft weg, was sie
    /// nicht angeht — bei einem Knoten und wenigen Sockets ist das
    /// vertretbar, bei 50.000 nicht.
    guilds: HashSet<Snowflake>,
    /// Die Sequenznummer des letzten gesendeten `DISPATCH`.
    seq: u64,
}

impl Sitzung {
    /// Prueft, ob ein Ereignis diese Verbindung betrifft, und baut den
    /// Rahmen dafuer.
    fn annehmen(&mut self, envelope: &Envelope) -> Option<v1::Frame> {
        let betrifft = match envelope.audience {
            Audience::User(id) => id == self.user_id,
            Audience::Guild(id) => self.guilds.contains(&id),
        };
        if !betrifft {
            return None;
        }
        // Eine neue Gilde erweitert den Filter. Sonst waere die
        // Gildenliste auf dem Stand des IDENTIFY, und wer waehrend einer
        // offenen Verbindung beitritt, saehe dort nichts bis zum naechsten
        // Verbinden.
        if let Event::GuildCreate(ref guild) = envelope.event {
            self.guilds.insert(guild.id);
        }
        self.seq += 1;
        Some(protocol::dispatch(self.seq, &envelope.event))
    }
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

    // Wem eine Sitzung gehoert, entscheidet der Puffer und nicht der
    // Client. Ohne diese Pruefung koennte jeder mit einem gueltigen Token
    // eine fremde Sitzungskennung fortsetzen und deren Ereignisse
    // mitlesen — die Kennung steht in READY, sie wandert durch Logs und
    // ist kein Geheimnis. In der Protokollbeschreibung steht das nicht;
    // es steht hier.
    let besitzer = state.resume.owner(session).await.map_err(|e| {
        tracing::error!(fehler = %e, "Resume-Puffer nicht lesbar");
        Closing::new(close_code::UNKNOWN_ERROR, "interner Fehler")
    })?;
    if besitzer != Some(user.id) {
        if besitzer.is_some() {
            tracing::warn!(
                user_id = %user.id,
                session = %session,
                "RESUME auf eine fremde Sitzung abgelehnt",
            );
        }
        return ablehnen(socket).await;
    }

    let Replay::Frames(rahmen) = state
        .resume
        .replay(session, wieder.seq)
        .await
        .map_err(|e| {
            tracing::error!(fehler = %e, "Resume-Puffer nicht lesbar");
            Closing::new(close_code::UNKNOWN_ERROR, "interner Fehler")
        })?
    else {
        return ablehnen(socket).await;
    };
    if gap_within(&rahmen, wieder.seq) {
        tracing::warn!(session = %session, seq = wieder.seq, "Loch im Resume-Puffer");
        return ablehnen(socket).await;
    }

    // Die Gildenliste wird frisch gelesen und nicht mitgepuffert: wer
    // waehrend der Unterbrechung beigetreten ist, soll danach seine Gilde
    // sehen. Das GuildCreate dazu liegt im Puffer und erweitert den
    // Filter beim Nachspielen ohnehin — doppelt gelesen ist hier
    // billiger als eine Sitzung, die eine Gilde nicht kennt.
    let guilds = state.guilds.for_user(user.id).await.map_err(|e| {
        tracing::error!(fehler = %e, "Gildenliste fuer RESUME nicht lesbar");
        Closing::new(close_code::UNKNOWN_ERROR, "interner Fehler")
    })?;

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
        user_id: user.id,
        guilds: guilds.into_iter().collect(),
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

    // Die Gildenliste gehoert in READY: der Client soll nach einem Rahmen
    // wissen, was er anzeigen kann, ohne eine REST-Runde zu drehen.
    let guilds = state.guilds.for_user(user.id).await.map_err(|e| {
        tracing::error!(fehler = %e, "Gildenliste fuer READY nicht lesbar");
        Closing::new(close_code::UNKNOWN_ERROR, "interner Fehler")
    })?;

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
    // ehrliches INVALID_SESSION.
    if let Err(e) = state.resume.open(gateway_session, user.id).await {
        tracing::warn!(
            fehler = %e,
            session = %gateway_session,
            "Resume-Puffer nicht eroeffnet, Sitzung ist nicht fortsetzbar",
        );
    }

    tracing::info!(
        user_id = %user.id,
        session = %gateway_session,
        gilden = guilds.len(),
        client = %ident.client_name,
        "Gateway-Sitzung bereit",
    );
    Ok(Sitzung {
        session: gateway_session,
        user_id: user.id,
        guilds: guilds.into_iter().collect(),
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
