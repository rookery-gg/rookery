//! Das WebSocket-Gateway: ein Socket je Client, binaer, Protobuf.
//!
//! Der Ablauf folgt [`protocol`]: `HELLO` vom Server, `IDENTIFY` vom Client,
//! `READY` zurueck, danach Herzschlaege. Das Gateway ist reiner Downstream —
//! Nachrichten werden ueber die REST-API gesendet, nicht hier. Das haelt den
//! Schreibpfad an einer Stelle und den Socket frei von Rechenarbeit.
//!
//! Was noch fehlt und wovon abhaengt:
//!
//! - **Resume** antwortet `INVALID_SESSION`. Der Ringpuffer der letzten
//!   Ereignisse gehoert nach Redis; ohne den gibt es nichts nachzuspielen.
//! - **`DISPATCH`** braucht NATS. Bis dahin hat niemand etwas zu senden.
//! - **zstd** ist noch nicht eingebaut; `compress` wird gelesen und
//!   abgelehnt, damit ein Client nicht stillschweigend Rohdaten bekommt, wo
//!   er einen Strom erwartet.
//! - **`encoding=json`** ebenso: der Debugpfad braucht eine
//!   JSON-Abbildung des Schemas, die `prost` allein nicht liefert.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod connection;
pub mod protocol;
mod state;

pub use protocol::{close_code, Closing, Params};
pub use state::GatewayState;

use axum::routing::get;
use axum::Router;
use rookery_auth::clock::Clock;
use rookery_auth::store::{SessionStore, UserStore};

/// Baut den Router des Gateways.
///
/// Der Socket liegt auf `/`, wie in der Protokollbeschreibung: ein Client
/// verbindet sich nach `wss://gateway.example.com/?v=1&encoding=proto`.
pub fn router<U, S, C>(state: GatewayState<U, S, C>) -> Router
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    Router::new()
        .route("/", get(connection::upgrade::<U, S, C>))
        .route("/healthz", get(|| async { "ok" }))
        .with_state(state)
}
