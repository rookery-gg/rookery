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
//! [`Chat`] zieht die Auswertung ein: Mitgliedschaft ist weiterhin die erste
//! Pruefung — wer nicht Mitglied ist, bekommt `404`, **bevor** gerechnet wird,
//! weil die Rechnung „nicht Mitglied" nicht ausdruecken kann —, und danach
//! entscheidet das Recht. Ein fehlendes Recht ist `403`, ein fehlendes
//! `VIEW_CHANNEL` ist `404`; das steht an genau einer Stelle im Dienst.
//!
//! [`visibility`] steht daneben, weil die Frage „welche Kanaele darf dieser
//! Nutzer sehen?" **zwei** Aufrufer hat: die REST-API, die eine Kanalliste
//! filtert, und das Gateway, das eine Zustellung verwirft. [`Visibility`] ist
//! die eine Antwort fuer beide — nur lesend, damit ein reiner Downstream
//! nichts in die Hand bekommt, womit man schreiben kann.
//!
//! Was hier noch **nicht** steht und wovon es abhaengt:
//!
//! - **Kein Rechte-Cache.** `02-datenmodell.md` §2.4 sieht Redis mit 300 s
//!   TTL und gezielte Invalidierung ueber NATS vor. Beides ist nicht gebaut:
//!   jede Pruefung wird den Speicher lesen. Ein Cache mit falscher
//!   Invalidierung ist ein Rechtesystem, das zufaellig funktioniert, und die
//!   Zahl der Abfragen ist bei dieser Groesse kein Problem.
//! - **Der Timeout ist da, der Server-Mute nicht.** Schritt 6 der Rechnung
//!   in §2.4 entzieht einem stummgeschalteten Mitglied Schreib- **und**
//!   Sprechrechte. Die erste Haelfte steht in [`effective`] und damit auf
//!   jedem Schreibpfad: ein laufender Timeout nimmt
//!   [`Permissions::TIMEOUT_ENTZIEHT`], und Lesen bleibt. Die zweite fehlt
//!   weiter, weil es keine Sprachuebertragung gibt, die man stummschalten
//!   koennte. Gesetzt wird der Timeout ueber [`Chat::timeout_member`] und
//!   bewacht von `KICK_MEMBERS`; warum nicht von einem neuen Bit, steht
//!   dort.
//! - **Keine Sprachuebertragung.** Die sechs Sprachrechte in [`Permissions`]
//!   sind definiert, damit ihre Bitnummern stehen; geprueft werden sie von
//!   niemandem.
//! - **Einladungen und Sperren sind da**, und mit ihnen die Verwaltung
//!   eines Servers: Eigentum uebergeben, Regeln, Timeout, Kick, Sperrliste.
//!   Hinein kommt man nur ueber [`Chat::redeem_invite`] — ein Beitritt mit
//!   der Server-ID waere der zweite Weg hinein und ginge an jeder Grenze
//!   einer Einladung vorbei. Was der Verwaltung ausdruecklich fehlt (ein
//!   Audit-Log, ein IP-Ban, ein Praesenzregister, eine Fassung am
//!   Regelwerk), steht an [`Chat`].
//! - **Anhaenge sind da.** Eine Nachricht kann Dateien tragen
//!   ([`NewAttachment`] hinein, [`Attachment`] heraus); hochgeladen wird
//!   im selben Zug, in dem die Nachricht entsteht, und bewacht wird das
//!   von `ATTACH_FILES` -- dem ersten Recht ausserhalb der fuenf, die es
//!   bisher gab. Die Adresse der Bytes steht **nicht** an der Nachricht:
//!   ein Anhang ist privat und wird nur unter einer kurzlebig signierten
//!   Adresse ausgeliefert, die [`Chat::attachment_access`] freigibt. Was
//!   dabei ausdruecklich fehlt (Kontingent, Ratelimit, Aufraeumen, Masse
//!   und Vorschaubilder), steht an [`Chat::send_message`] und an der
//!   REST-Route.
//! - **Bearbeiten, Loeschen, Antworten, Reaktionen,
//!   Ungelesen-Zaehler.** Jedes davon ist ein eigener Schritt mit eigener
//!   Drahtform; `rookery.v1.Message` hat die Felder schon.
//! - **Pins, Erwaehnungen und Stummschalten** sind da, und alle drei fuer
//!   Server-Kanaele wie fuer Kanaele ohne Server — derselbe Code, weil
//!   [`Chat::channel_access`] beides schon traegt. Ein Pin ist ein Feld an
//!   der Nachricht ([`Message::pinned`]) und auf dem Draht das Bit
//!   `MESSAGE_FLAG_PINNED` in `Message.flags`, keine eigene Tabelle. Die
//!   Erwaehnungen liest [`mentions_in`] beim Schreiben aus dem Text; was
//!   dabei ausdruecklich **nicht** geprueft wird und warum nicht, steht
//!   dort. Das Stummschalten ([`ChannelSettings`]) ist eine gespeicherte
//!   Einstellung und **sonst nichts**: es gibt keine
//!   Push-Benachrichtigungen und keine Ungelesen-Zaehler, also serverseitig
//!   nichts, was es unterdruecken koennte — siehe
//!   [`Chat::set_channel_muted`]. Nicht gebaut: ein Erwaehnungszaehler
//!   (haengt am Ungelesen-Zaehler), `@everyone` und Rollen-Erwaehnungen
//!   (haengen an den Rollen) und die Systemnachricht `MESSAGE_KIND_PIN`
//!   (Systemnachrichten haben keinen Schreibpfad).
//! - **Direktnachrichten** sind da: ein Kanal braucht keinen Server
//!   ([`Channel::guild_id`] ist `Option`, in der Datenbank `NULL`), die
//!   Teilnehmer stehen in `channel_recipients`, [`Chat::open_dm`] und
//!   [`Chat::create_group_dm`] legen solche Kanaele an, und verteilt wird je
//!   Teilnehmer statt an eine Gilde. Voraussetzung ist eine
//!   [`Relationship`] im Zustand `Friend` — „oder ein gemeinsamer Server"
//!   braucht die Schnittmenge zweier Mitgliederlisten und kommt mit ihr.
//!   Nicht gebaut und nicht angedeutet: Sprach- und Videoanrufe darin (es
//!   gibt keine Uebertragung) und ein Gruppenbild (haengt an den Uploads).
//! - **Freundschaften** sind da: [`relationship`] traegt das Modell,
//!   [`store::RelationshipStore`] die Uebergaenge. Was es dort
//!   ausdruecklich **nicht** gibt, ist eine Namenssuche — eine Anfrage geht
//!   nur an einen exakten Benutzernamen, und den schlaegt die REST-Schicht
//!   nach, weil dieser Dienst keine Nutzer kennt, sondern nur IDs.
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
pub mod relationship;
pub mod store;
pub mod visibility;

mod service;

pub use events::{Audience, Envelope, Event, EventSink, RecordedEvents};
pub use model::{
    mentions_in, Attachment, Ban, Channel, ChannelAttrs, ChannelKind, ChannelPosition,
    ChannelSettings, Guild, GuildMember, Invite, Message, NewAttachment, Overwrite, OverwriteKind,
    Page, Role, RolePatch,
};
pub use permissions::{effective, PermissionContext, Permissions, Rank, Viewpoint};
pub use relationship::{Relationship, RelationshipState};
pub use service::{guild_templates, Chat, GuildTemplate, InvitePreview, Stores, TemplateCategory};
pub use visibility::Visibility;
