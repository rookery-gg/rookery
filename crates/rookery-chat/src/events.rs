//! Ereignisse vom Schreibpfad zu den offenen WebSockets.
//!
//! # Hier ist Schluss
//!
//! Diese Verteilung reicht genau so weit wie **ein Prozess**. Sie ist ein
//! `tokio::sync::broadcast` im Arbeitsspeicher: die REST-API legt ein
//! Ereignis hinein, jede Gateway-Verbindung desselben Prozesses liest es.
//! Laufen API und Gateway in zwei Prozessen — und genau dafuer ist der
//! Zustand in PostgreSQL —, dann sieht der zweite Prozess von diesen
//! Ereignissen nichts.
//!
//! Dahinter gehoert NATS, mit den Subjects aus
//! `rookery-docs/docs/03-gateway-protokoll.md`:
//!
//! ```text
//! guild.<guild_id>.channel.<channel_id>   # Nachrichten, Typing, Reaktionen
//! guild.<guild_id>.meta                   # Kanaele, Rollen, Mitglieder
//! user.<user_id>                          # Direktnachrichten, Einstellungen
//! ```
//!
//! Der Punkt dabei ist nicht die Zustellung selbst, sondern dass ein
//! Gateway-Knoten ein Subject **einmal** abonniert, egal wie viele seiner
//! Clients den Kanal offen haben, und lokal verteilt. Bei 50.000 Clients je
//! Knoten ist das der Unterschied zwischen einer und 50.000 Zustellungen.
//! Dafuer muss [`Audience`] zum Subject werden und die Entscheidung "wen
//! betrifft das" vom Abonnement getragen werden, nicht vom Filter in jeder
//! Verbindung. Das ist ein eigener Schritt, so wie Redis fuer den
//! Resume-Puffer und die Ratelimits einer ist.
//!
//! Bis dahin gilt: ein Knoten, ein Prozess, eine Verteilung im
//! Arbeitsspeicher — und die Grenze steht hier und nicht in einem Ticket.

use std::sync::Arc;

use rookery_id::Snowflake;
use tokio::sync::broadcast;

use crate::model::{Channel, Guild, Message};

/// So viele Ereignisse haelt die Verteilung vor, bevor langsame Empfaenger
/// den Anschluss verlieren.
///
/// Verliert eine Verbindung ihn, meldet `broadcast` das als
/// `RecvError::Lagged`. Nachspielen kann das Gateway nichts — der Ringpuffer
/// dafuer liegt in Redis und ist noch nicht gebaut —, also bleibt nur
/// `INVALID_SESSION` und ein Client, der neu identifiziert und per REST
/// nachlaedt. Genau so steht es in der Protokollbeschreibung.
pub const EVENT_BUFFER: usize = 1024;

/// Wen ein Ereignis betrifft.
///
/// Entspricht den NATS-Subjects, die hier spaeter stehen: eine Gilde oder ein
/// einzelner Nutzer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    /// Alle Mitglieder dieser Gilde.
    Guild(Snowflake),
    /// Nur dieser Nutzer, auf allen seinen Geraeten.
    User(Snowflake),
}

/// Was passiert ist.
// Wie [`crate::ChannelKind`] ohne `#[non_exhaustive]`: ein neues Ereignis
// soll das Gateway dazu zwingen, eine Drahtform dafuer zu nennen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Eine Gilde ist fuer den Empfaenger neu: angelegt oder beigetreten.
    ///
    /// Das ist nicht nur Anzeige. Eine Gateway-Verbindung entscheidet anhand
    /// ihrer Gildenliste, welche Ereignisse sie betreffen; ohne dieses
    /// Ereignis bliebe die Liste auf dem Stand des `IDENTIFY`, und wer
    /// waehrend einer offenen Verbindung beitritt, saehe in dieser Gilde
    /// nichts bis zum naechsten Verbinden.
    GuildCreate(Guild),
    /// Ein Kanal ist entstanden.
    ChannelCreate(Channel),
    /// Eine Nachricht ist geschrieben worden.
    MessageCreate(Message),
}

/// Ein Ereignis samt Empfaengerkreis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope {
    /// Wen es betrifft.
    pub audience: Audience,
    /// Was passiert ist.
    pub event: Event,
}

impl Envelope {
    /// Ein Ereignis an alle Mitglieder einer Gilde.
    #[must_use]
    pub const fn to_guild(guild_id: Snowflake, event: Event) -> Self {
        Self {
            audience: Audience::Guild(guild_id),
            event,
        }
    }

    /// Ein Ereignis an einen einzelnen Nutzer.
    #[must_use]
    pub const fn to_user(user_id: Snowflake, event: Event) -> Self {
        Self {
            audience: Audience::User(user_id),
            event,
        }
    }
}

/// Die Verteilung innerhalb eines Prozesses.
///
/// Siehe den Kopf dieses Moduls: mehr als ein Prozess braucht NATS.
#[derive(Debug, Clone)]
pub struct LocalEvents {
    tx: broadcast::Sender<Arc<Envelope>>,
}

impl Default for LocalEvents {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalEvents {
    /// Eine leere Verteilung mit [`EVENT_BUFFER`] Plaetzen.
    #[must_use]
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(EVENT_BUFFER);
        Self { tx }
    }

    /// Legt ein Ereignis hinein.
    ///
    /// Kein Ergebnis und kein Fehler: dass gerade niemand zuhoert, ist der
    /// Normalfall — ein Knoten ohne offene Sockets —, und ein `Result`, das
    /// jeder Aufrufer wegwirft, verschleiert nur, dass es nichts zu
    /// entscheiden gibt. Die Zustellgarantie des Protokolls ist
    /// at-least-once, nachgeladen wird per REST.
    pub fn publish(&self, envelope: Envelope) {
        // Der Rueckgabewert ist die Zahl der Empfaenger; 0 ist in Ordnung.
        let _ = self.tx.send(Arc::new(envelope));
    }

    /// Ein Abonnement fuer eine Verbindung.
    ///
    /// Jede Verbindung filtert selbst, was sie betrifft. Mit NATS wandert
    /// dieser Filter in das Abonnement.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<Arc<Envelope>> {
        self.tx.subscribe()
    }

    /// Wie viele Verbindungen gerade zuhoeren. Fuer Metriken und Tests.
    #[must_use]
    pub fn listeners(&self) -> usize {
        self.tx.receiver_count()
    }
}
