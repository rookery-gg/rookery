//! Eine Verbindung von der Annahme bis zum Schliessen.

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::response::{IntoResponse as _, Response};
use rookery_auth::clock::Clock;
use rookery_auth::store::{SessionStore, UserStore};
use rookery_core::{ApiError, Error};
use rookery_proto::v1;

use crate::protocol::{self, close_code, Closing, Params};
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

    // Bis zum IDENTIFY gilt eine eigene, kuerzere Frist. Ein Socket, der
    // sich nie identifiziert, kostet trotzdem einen Dateideskriptor, und das
    // ist der billigste Weg, einen Gateway-Knoten zu fuellen.
    let user_id = match recv(socket, state.heartbeat_interval).await? {
        Incoming::Frame(frame) => identify(socket, state, &frame).await?,
        Incoming::Pong => {
            return Err(Closing::new(
                close_code::NOT_AUTHENTICATED,
                "IDENTIFY erwartet",
            ))
        }
        Incoming::Closed => return Ok(Closing::new(1000, "Client hat geschlossen")),
    };

    // Nach READY: Herzschlaege. Drei verpasste Fristen beendet der Client
    // selbst, der Server wartet darum nur knapp darueber.
    let deadline = state.heartbeat_interval.mul_f32(3.5);
    loop {
        match recv(socket, deadline).await? {
            Incoming::Closed => {
                tracing::debug!(%user_id, "Client hat geschlossen");
                return Ok(Closing::new(1000, "Client hat geschlossen"));
            }
            Incoming::Pong => {}
            Incoming::Frame(frame) => match frame.op() {
                v1::Opcode::Heartbeat => {
                    send(socket, &protocol::bare(v1::Opcode::HeartbeatAck)).await?;
                }
                v1::Opcode::Identify => {
                    return Err(Closing::new(
                        close_code::ALREADY_AUTHENTICATED,
                        "schon identifiziert",
                    ))
                }
                // Alles Weitere braucht Dinge, die es noch nicht gibt:
                // PRESENCE_UPDATE und SUBSCRIBE brauchen NATS,
                // VOICE_STATE_UPDATE das Rechtesystem und LiveKit.
                op @ (v1::Opcode::PresenceUpdate
                | v1::Opcode::VoiceStateUpdate
                | v1::Opcode::Subscribe
                | v1::Opcode::RequestMembers
                | v1::Opcode::Resume) => {
                    tracing::debug!(?op, "Opcode noch nicht gebaut");
                    return Err(Closing::new(
                        close_code::UNKNOWN_OPCODE,
                        format!("{} ist noch nicht gebaut", op.as_str_name()),
                    ));
                }
                // Richtung Server→Client; vom Client ist das ein Fehler.
                op => {
                    return Err(Closing::new(
                        close_code::UNKNOWN_OPCODE,
                        format!("{} kommt nicht vom Client", op.as_str_name()),
                    ))
                }
            },
        }
    }
}

/// Behandelt den ersten Rahmen und antwortet mit `READY`.
async fn identify<U, S, C>(
    socket: &mut WebSocket,
    state: &GatewayState<U, S, C>,
    frame: &v1::Frame,
) -> Result<rookery_id::Snowflake, Closing>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    match frame.op() {
        v1::Opcode::Identify => {}
        v1::Opcode::Resume => {
            // Der Ringpuffer der letzten Ereignisse liegt in Redis, und den
            // gibt es noch nicht. Ein ehrliches INVALID_SESSION ist besser
            // als ein READY, das vorgibt, nichts verpasst zu haben.
            send(socket, &protocol::invalid_session(false)).await?;
            return Err(Closing::new(
                close_code::NOT_AUTHENTICATED,
                "Resume ist noch nicht gebaut",
            ));
        }
        op => {
            return Err(Closing::new(
                close_code::NOT_AUTHENTICATED,
                format!("IDENTIFY erwartet, {} bekommen", op.as_str_name()),
            ))
        }
    }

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

    // Die Gateway-Sitzung ist nicht die Anmeldesitzung: sie gilt nur fuer
    // diesen Socket und ist der Griff, an dem ein Resume ansetzt.
    let gateway_session = state.auth.ids().next_id();
    let window = u32::try_from(state.resume_window.as_secs()).unwrap_or(u32::MAX);
    send(socket, &protocol::ready(gateway_session, user.id, window)).await?;

    tracing::info!(
        user_id = %user.id,
        session = %gateway_session,
        client = %ident.client_name,
        "Gateway-Sitzung bereit",
    );
    Ok(user.id)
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
async fn recv(socket: &mut WebSocket, within: std::time::Duration) -> Result<Incoming, Closing> {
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
    socket
        .send(Message::Binary(protocol::encode(frame).into()))
        .await
        .map_err(|e| {
            tracing::debug!(fehler = %e, "Senden gescheitert");
            Closing::new(close_code::UNKNOWN_ERROR, "Senden gescheitert")
        })
}
