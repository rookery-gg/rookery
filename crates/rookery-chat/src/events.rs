//! Ereignisse vom Schreibpfad zu den offenen WebSockets.
//!
//! Hier steht nur, **was** passiert ist und **wen** es betrifft. Wie es zu
//! den Sockets kommt, steht in `rookery-bus`: innerhalb eines Prozesses im
//! Arbeitsspeicher, zwischen beliebig vielen ueber NATS. Dieses Crate kennt
//! den Unterschied nicht und soll ihn nicht kennen — es legt in eine
//! [`EventSink`] und ist fertig.
//!
//! Aus [`Audience`] und [`Event`] leitet `rookery-bus` das Subject ab, unter
//! dem verteilt wird; die Formen stehen in
//! `rookery-docs/docs/03-gateway-protokoll.md`, §3.4. Dass die Zuordnung
//! dort und nicht hier liegt, ist Absicht: ein Ereignis weiss, wen es
//! angeht, aber nicht, wie der Transport heisst.

use std::collections::VecDeque;
use std::sync::Mutex;

use async_trait::async_trait;
use rookery_id::Snowflake;

use crate::model::{Channel, Guild, Message, Overwrite, Role};

/// Wen ein Ereignis betrifft.
///
/// Die beiden Faelle sind die beiden Subject-Familien: eine Gilde oder ein
/// einzelner Nutzer auf allen seinen Geraeten.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Audience {
    /// Alle Mitglieder dieser Gilde.
    Guild(Snowflake),
    /// Nur dieser Nutzer, auf allen seinen Geraeten.
    User(Snowflake),
}

/// Was passiert ist.
// Wie [`crate::ChannelKind`] ohne `#[non_exhaustive]`: ein neues Ereignis
// soll den Bus dazu zwingen, eine Drahtform und ein Subject dafuer zu
// nennen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Eine Gilde ist fuer den Empfaenger neu: angelegt oder beigetreten.
    ///
    /// Das ist nicht nur Anzeige. Eine Gateway-Verbindung entscheidet anhand
    /// ihrer Gildenliste, welche Ereignisse sie betreffen, und ein Knoten
    /// abonniert danach seine Subjects; ohne dieses Ereignis bliebe beides
    /// auf dem Stand des `IDENTIFY`, und wer waehrend einer offenen
    /// Verbindung beitritt, saehe in dieser Gilde nichts bis zum naechsten
    /// Verbinden.
    GuildCreate(Guild),
    /// Die Gilde wurde aktualisiert: Name oder Beschreibung.
    GuildUpdate(Guild),
    /// Die Gilde wurde geloescht.
    GuildDelete(Guild),
    /// Ein Kanal ist entstanden.
    ChannelCreate(Channel),
    /// Der Kanal wurde aktualisiert: Name, Thema, Position oder Kategorie.
    ChannelUpdate(Channel),
    /// Der Kanal wurde geloescht.
    ChannelDelete(Channel),
    /// Eine Rolle ist entstanden.
    RoleCreate(Role),
    /// Eine Rolle hat sich geaendert: Name, Farbe, Position oder Rechte.
    ///
    /// Traegt die ganze Rolle und nicht die geaenderten Felder. Welches Feld
    /// sich geaendert hat, interessiert keinen Empfaenger — er zeigt die
    /// Rolle an —, und ein Teilstueck muesste der Client gegen seinen
    /// eigenen Stand verrechnen, den er nach einem verpassten Ereignis nicht
    /// mehr hat.
    RoleUpdate(Role),
    /// Eine Rolle ist verschwunden.
    ///
    /// Nur die beiden IDs: nach dem Loeschen kann ein Client mit ihr nichts
    /// mehr tun, als sie zu vergessen, und die Rolle noch einmal
    /// mitzuschicken hiesse, einen Zustand zu uebertragen, den es nicht mehr
    /// gibt.
    RoleDelete {
        /// Zu welcher Gilde sie gehoerte.
        guild_id: Snowflake,
        /// Welche Rolle.
        role_id: Snowflake,
    },
    /// Die Rollen eines Mitglieds sind jetzt diese.
    ///
    /// Die **ganze** Liste und nicht „dazu" oder „weg": ein Client, der ein
    /// Ereignis verpasst, haette sonst einen Zustand, den kein weiteres
    /// Ereignis heilt — jedes folgende Delta setzt auf dem falschen Stand
    /// auf, und nichts faellt auf. Mit der ganzen Liste macht jedes Ereignis
    /// den Stand wieder richtig, auch wenn das davor verloren ging.
    ///
    /// `@everyone` steht nicht darin: jedes Mitglied hat sie, und eine
    /// Liste, die sie manchmal traegt, waere genau die Mehrdeutigkeit, die
    /// die vollstaendige Form vermeiden soll.
    MemberRolesUpdate {
        /// In welcher Gilde.
        guild_id: Snowflake,
        /// Welches Mitglied.
        user_id: Snowflake,
        /// Seine Rollen, ohne `@everyone`.
        role_ids: Vec<Snowflake>,
    },
    /// Die Ueberschreibungen eines Kanals sind jetzt diese.
    ///
    /// Vollstaendig, aus demselben Grund wie bei [`Event::MemberRolesUpdate`]:
    /// ein verpasstes Delta liesse sich nicht heilen. Hier waere es
    /// schlimmer als bei den Rollen — eine Ueberschreibung entscheidet, ob
    /// ein Kanal ueberhaupt sichtbar ist.
    ChannelOverwritesUpdate {
        /// In welcher Gilde — der Empfaengerkreis, ohne den Kanal
        /// nachschlagen zu muessen.
        guild_id: Snowflake,
        /// Welcher Kanal.
        channel_id: Snowflake,
        /// Alle Ueberschreibungen dieses Kanals.
        overwrites: Vec<Overwrite>,
    },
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

/// Wohin der Schreibpfad seine Ereignisse legt.
///
/// Kein Ergebnis und kein Fehler, und das ist eine Entscheidung: misslingt
/// das Verteilen, ist der Schreibvorgang schon festgeschrieben. Die Anfrage
/// daran scheitern zu lassen waere falsch — der Client wuerde sie
/// wiederholen und die Nachricht doppelt anlegen. Dass gerade niemand
/// zuhoert, ist ohnehin der Normalfall: ein Knoten ohne offene Sockets.
///
/// Die Zustellgarantie des Protokolls ist at-least-once, und zwar bewusst:
/// was hier verloren geht, holt der Client per REST nach. Gemeldet wird es
/// dort, wo es auffaellt — im Log der Verteilung, nicht im Schreibpfad.
#[async_trait]
pub trait EventSink: Send + Sync + 'static {
    /// Legt ein Ereignis in die Verteilung.
    async fn publish(&self, envelope: Envelope);
}

/// Eine Senke, die mitschreibt und nichts weiterreicht.
///
/// Fuer Tests und fuer Werkzeuge, die den Chat-Dienst ohne Verteilung
/// brauchen. Im Server gibt es das nicht: ein Prozess, der schreibt, muss
/// auch verteilen, sonst sieht kein Client, was er geschrieben hat.
#[derive(Debug, Default)]
pub struct RecordedEvents {
    ereignisse: Mutex<VecDeque<Envelope>>,
}

impl RecordedEvents {
    /// Eine leere Mitschrift.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Nimmt das naechste mitgeschriebene Ereignis heraus.
    ///
    /// In der Reihenfolge, in der es gelegt wurde — darum eine Schlange und
    /// kein Stapel: die Reihenfolge ist in den Tests oft der Punkt.
    #[must_use]
    pub fn next(&self) -> Option<Envelope> {
        self.lock().pop_front()
    }

    /// Wie viele noch da sind.
    #[must_use]
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// Ob nichts mehr da ist.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Ein vergifteter Mutex waere ein Fehler in einem Test, kein Zustand,
    /// den dieser Typ behandeln muss.
    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<Envelope>> {
        self.ereignisse.lock().expect("Mitschrift vergiftet")
    }
}

#[async_trait]
impl EventSink for RecordedEvents {
    async fn publish(&self, envelope: Envelope) {
        self.lock().push_back(envelope);
    }
}
