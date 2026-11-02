//! Das WebSocket-Gateway: ein Socket je Client, binaer, Protobuf.
//!
//! Der Ablauf folgt [`protocol`]: `HELLO` vom Server, `IDENTIFY` vom Client,
//! `READY` zurueck, danach Herzschlaege. Das Gateway ist reiner Downstream —
//! Nachrichten werden ueber die REST-API gesendet, nicht hier. Das haelt den
//! Schreibpfad an einer Stelle und den Socket frei von Rechenarbeit.
//!
//! `RESUME` setzt eine neue Verbindung an eine alte Sitzung an und spielt
//! nach, was dem Client fehlt — siehe [`resume`]. Was es dabei *noch nicht*
//! leistet, steht unten.
//!
//! Was noch fehlt und wovon abhaengt:
//!
//! - **Die Sitzung endet mit dem Socket.** Der Puffer wird vom
//!   Verbindungs-Task gefuellt, und zwar beim Senden. Stirbt der Socket,
//!   stirbt der Task, und was danach entsteht, legt niemand ab. Nachspielen
//!   laesst sich damit heute nur, was der Server schon geschrieben hat und
//!   der Client nicht mehr gelesen hat — der haeufigste Fall bei einem
//!   Netzwechsel, aber nicht der einzige. Damit eine Sitzung die
//!   Unterbrechung ueberdauert, muss sie den Socket ueberleben: ein Task,
//!   der das Abonnement das Resume-Fenster lang weiterliest und ablegt. Dass
//!   dabei nicht zwei Knoten gleichzeitig in denselben Puffer schreiben,
//!   braucht eine Absprache in Redis und gehoert zur NATS-Stufe.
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
pub mod resume;
mod state;

pub use protocol::{close_code, Closing, Params};
pub use resume::{MemoryResumeBuffer, Replay, ResumeBuffer};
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
