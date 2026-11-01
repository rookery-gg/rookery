//! Registrierung, Anmeldung und Sitzungen.
//!
//! Der Speicher steckt hinter [`store::UserStore`] und
//! [`store::SessionStore`]. Mitgeliefert ist eine Implementierung im
//! Arbeitsspeicher, gegen die sich das ganze Verhalten testen laesst;
//! Postgres tritt an dieselbe Stelle, ohne dass [`Auth`] davon erfaehrt.
//!
//! Was hier noch **nicht** steht: Passkeys, E-Mail-Bestaetigung und
//! Zwei-Faktor. Alle drei brauchen einen E-Mail-Versand und eine
//! Client-Oberflaeche und gehoeren darum in denselben Schritt wie diese.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod clock;
pub mod model;
pub mod password;
pub mod store;
pub mod token;

mod service;

pub use clock::{Clock, SystemClock};
pub use model::{Session, User};
pub use service::{Auth, Register};
pub use token::Token;
