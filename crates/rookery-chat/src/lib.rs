//! Gilden, Kanaele, Nachrichten und Rollen.
//!
//! Zugeschnitten wie `rookery_auth`: ein Dienst ([`Chat`]) ueber
//! Speicherschnittstellen ([`store`]), dazu ein Modell mit den Pruefungen der
//! Eingaben ([`model`]). Der Unterschied ist [`events`] — der Schreibpfad
//! muss den offenen WebSockets sagen, dass etwas passiert ist.
//!
//! [`permissions`] steht daneben und nicht in [`model`]: ein Recht ist keine
//! gespeicherte Form, sondern eine Rechnung, und die soll genau eine Stelle
//! haben. Dort steht sie: [`effective`] rechnet aus [`PermissionContext`] —
//! `@everyone`, den Rollen eines [`Viewpoint`] und den Ueberschreibungen
//! eines Kanals — das wirksame Recht, und [`Rank`] beantwortet die davon
//! getrennte Frage, wer wen anfassen darf.
//!
//! Was hier noch **nicht** steht und wovon es abhaengt:
//!
//! - **Der Dienst prueft noch kein Recht.** Die Auswertung steht samt
//!   Testmatrix, [`Chat`] benutzt sie aber nicht: Mitgliedschaft ist dort
//!   weiterhin die einzige Pruefung, wer in einer Gilde ist, darf dort
//!   alles. Das ist der naechste Schritt, und er ist einer fuer sich —
//!   eine Rechnung, die niemand aufruft, ist nachpruefbar; eine Pruefung,
//!   die halb eingezogen ist, nicht.
//! - **Kein Rechte-Cache.** `02-datenmodell.md` §2.4 sieht Redis mit 300 s
//!   TTL und gezielte Invalidierung ueber NATS vor. Beides ist nicht gebaut:
//!   jede Pruefung wird den Speicher lesen. Ein Cache mit falscher
//!   Invalidierung ist ein Rechtesystem, das zufaellig funktioniert, und die
//!   Zahl der Abfragen ist bei dieser Groesse kein Problem.
//! - **Kein Timeout und kein Server-Mute.** Schritt 6 der Rechnung in §2.4
//!   entzieht einem stummgeschalteten Mitglied Schreib- und Sprechrechte.
//!   Weder das eine noch das andere gibt es, also fehlt der Schritt — ein
//!   Feld, das heute nie gesetzt waere, ist eine Zusage ohne Deckung. Die
//!   Stelle, an die er gehoert, ist in [`effective`] benannt.
//! - **Keine Sprachuebertragung.** Die sechs Sprachrechte in [`Permissions`]
//!   sind definiert, damit ihre Bitnummern stehen; geprueft werden sie von
//!   niemandem.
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
pub mod permissions;
pub mod store;

mod service;

pub use events::{Audience, Envelope, Event, EventSink, RecordedEvents};
pub use model::{
    Channel, ChannelAttrs, ChannelKind, Guild, GuildMember, Message, Overwrite, OverwriteKind,
    Page, Role, RolePatch,
};
pub use permissions::{effective, PermissionContext, Permissions, Rank, Viewpoint};
pub use service::{guild_templates, Chat, GuildTemplate, TemplateCategory};
