//! Das WebSocket-Gateway: ein Socket je Client, binaer, Protobuf.
//!
//! Der Ablauf folgt [`protocol`]: `HELLO` vom Server, `IDENTIFY` vom Client,
//! `READY` zurueck, danach Herzschlaege. Das Gateway ist reiner Downstream —
//! Nachrichten werden ueber die REST-API gesendet, nicht hier. Das haelt den
//! Schreibpfad an einer Stelle und den Socket frei von Rechenarbeit.
//!
//! Eine Sitzung ist nicht derselbe Gegenstand wie ein Socket. Stirbt der
//! Socket, laeuft sie ein Resume-Fenster lang weiter: dasselbe Abonnement,
//! derselbe Zaehler, und abgelegt wird in den Puffer, aus dem ein `RESUME`
//! nachspielt. Erst wenn das Fenster ablaeuft, ist sie zu Ende. Welcher
//! Socket eine Sitzung fuehren darf, entscheidet ein Schreibrecht, das ein
//! `RESUME` mitnimmt — siehe [`resume`].
//!
//! Was das kostet: je getrennte Sitzung ein Abonnement und ein Task,
//! hoechstens ein Resume-Fenster lang. Bei 120 s bezahlt also jeder
//! Abbruch zwei Minuten Speicher — das ist der Preis dafuer, dass ein
//! Netzwechsel keine Nachrichten verliert.
//!
//! Woher die `DISPATCH`-Rahmen kommen, steht in `rookery_bus`: ein Knoten
//! abonniert `guild.<id>.>` einmal je Gilde und verteilt lokal. Welche
//! Lieferung welchen Socket betrifft, entscheidet danach der Filter in der
//! Verbindung. Die Reihenfolge beim Anmelden haengt daran — erst folgen,
//! dann `READY` —, und zwar nicht aus Ordnungsliebe: dazwischen liegt
//! sonst ein Zeitfenster, dessen Nachrichten weder im Abbild des Clients
//! noch in seinem Ereignisstrom stehen.
//!
//! Was noch fehlt und wovon abhaengt:
//!
//! - **Ein Neustart beendet jede Sitzung.** Nachklaenge sind Tasks, und
//!   beim Herunterfahren hoert auch niemand mehr zu; ein Puffer ohne
//!   Schreiber waere genau die stille Luecke. Nach einem Deploy
//!   identifizieren Clients darum neu. Eine Uebergabe an einen anderen
//!   Knoten braucht `RECONNECT` — der Fanout dafuer steht jetzt, das
//!   Schreibrecht traegt den Wechsel ohnehin schon.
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
pub use resume::{Appended, Claim, Lease, MemoryResumeBuffer, Replay, ResumeBuffer};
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
