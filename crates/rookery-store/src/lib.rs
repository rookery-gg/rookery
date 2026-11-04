//! Der PostgreSQL-Speicher.
//!
//! Setzt die Speicherschnittstellen der beiden Domaenen um:
//! [`rookery_auth::store::UserStore`] und
//! [`rookery_auth::store::SessionStore`] fuer Identitaet,
//! [`rookery_chat::store::GuildStore`], [`rookery_chat::store::ChannelStore`]
//! und [`rookery_chat::store::MessageStore`] fuer Struktur und
//! Nachrichten, [`rookery_chat::store::RoleStore`] und
//! [`rookery_chat::store::OverwriteStore`] fuer Rollen und Rechte,
//! [`rookery_chat::store::RelationshipStore`] fuer Freundschaften,
//! [`rookery_chat::store::BanStore`] und
//! [`rookery_chat::store::InviteStore`] fuer Sperren und Einladungen,
//! [`rookery_files::store::FileStore`] fuer hochgeladene Dateien.
//! Die Dienste merken den Unterschied zum Speicher im Arbeitsspeicher nicht —
//! das war der Zweck der Interfaces, und hier zahlt er sich aus.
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

mod chat;
mod files;
mod id;
mod pg;

pub use chat::{
    PgBanStore, PgChannelStore, PgGuildStore, PgInviteStore, PgMessageStore, PgOverwriteStore,
    PgRelationshipStore, PgRoleStore,
};
pub use files::PgFileStore;
pub use id::{from_db, to_db, I64_SAFE_UNTIL_MS};
pub use pg::{migrate, PgSessionStore, PgStore, PgUserStore};
