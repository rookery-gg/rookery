//! Der PostgreSQL-Speicher.
//!
//! Setzt [`rookery_auth::store::UserStore`] und
//! [`rookery_auth::store::SessionStore`] um. Der Anmeldedienst merkt den
//! Unterschied zum Speicher im Arbeitsspeicher nicht — das war der Zweck der
//! Interfaces, und hier zahlt er sich aus.
//!
//! Die Abfragen benutzen die Laufzeit-API von `sqlx` und nicht die Makros
//! `query!`. Die pruefen das SQL beim Uebersetzen gegen eine echte Datenbank
//! und brauchen dafuer entweder `DATABASE_URL` oder einen eingecheckten
//! `.sqlx`-Zwischenspeicher. Beides macht `cargo build` von etwas abhaengig,
//! das in einem leeren Container nicht da ist; die Pruefung uebernehmen
//! stattdessen die Tests in `tests/pg.rs`, die gegen ein echtes Postgres
//! laufen.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod id;
mod pg;

pub use id::{from_db, to_db, I64_SAFE_UNTIL_MS};
pub use pg::{migrate, PgSessionStore, PgStore, PgUserStore};
