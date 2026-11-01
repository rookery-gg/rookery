//! Die REST-API unter `/api/v1`.
//!
//! Zustandslos: alles, was zwischen zwei Anfragen bestehen bleibt, liegt im
//! Speicher hinter [`rookery_auth`]. Darum kann jede Instanz jede Anfrage
//! beantworten, und darum ist der Router ueber den Speicher generisch.
//!
//! Noch nicht hier, aus der Reihenfolge der Roadmap: Gilden, Kanaele,
//! Nachrichten, Uploads und die Ratelimits. Die Limits brauchen Redis, weil
//! ein Token-Bucket je Instanz kein Limit ist, sondern eines mal Zahl der
//! Instanzen.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod dto;
mod routes;
mod state;

pub use dto::{LoginBody, LoginResponse, RegisterBody, UserBody};
pub use routes::router;
pub use state::AppState;
