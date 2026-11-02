//! Gilden, Kanaele und Nachrichten.
//!
//! Zugeschnitten wie `rookery_auth`: ein Dienst ([`Chat`]) ueber
//! Speicherschnittstellen ([`store`]), dazu ein Modell mit den Pruefungen der
//! Eingaben ([`model`]). Der Unterschied ist [`events`] — der Schreibpfad
//! muss den offenen WebSockets sagen, dass etwas passiert ist.
//!
//! Was hier noch **nicht** steht und wovon es abhaengt:
//!
//! - **Rollen, Overwrites, Rechteberechnung.** Bis dahin ist Mitgliedschaft
//!   die einzige Pruefung: wer in einer Gilde ist, darf dort alles. Der
//!   Rechte-Cache gehoert nach Redis, die Invalidierung ueber NATS.
//! - **Einladungen und Sperren.** Beitreten geht heute mit der Gilden-ID.
//! - **Bearbeiten, Loeschen, Antworten, Anhaenge, Reaktionen, Pins,
//!   Erwaehnungen, Ungelesen-Zaehler.** Jedes davon ist ein eigener Schritt
//!   mit eigener Drahtform; `rookery.v1.Message` hat die Felder schon.
//! - **Direktnachrichten.** Das sind Kanaele ohne Gilde, und daran haengen
//!   `guild_id`-Felder in Modell und Datenbank, die heute nie leer sind.
//! - **Presence, Typing, Voice-States.** Die Subjects dafuer stehen in
//!   der Protokollbeschreibung, die Ereignisse hier noch nicht.
//!
//! Mehr als ein Knoten geht: [`events`] sagt nur, was passiert ist und
//! wen es betrifft, und `rookery-bus` traegt es ueber NATS zu den
//! anderen Prozessen.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod events;
pub mod model;
pub mod store;

mod service;

pub use events::{Audience, Envelope, Event, EventSink, RecordedEvents};
pub use model::{Channel, ChannelAttrs, ChannelKind, Guild, GuildMember, Message, Page};
pub use service::{guild_templates, Chat, GuildTemplate, TemplateCategory};
