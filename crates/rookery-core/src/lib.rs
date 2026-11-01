//! Was alle Rookery-Dienste gemeinsam brauchen: Konfiguration aus der
//! Umgebung, ein einheitliches Fehlerformat fuer REST und Gateway, und die
//! Tracing-Einrichtung.
//!
//! Der Zuschnitt ist absichtlich schmal. Alles, was nur ein Dienst braucht,
//! gehoert in diesen Dienst.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod config;
pub mod error;
#[cfg(feature = "axum")]
pub mod response;
pub mod telemetry;
pub mod text;

pub use config::{Config, ConfigError};
pub use error::{Error, Problem, Result};
#[cfg(feature = "axum")]
pub use response::ApiError;
