//! Zustand, den alle Verbindungen teilen.

use std::sync::Arc;
use std::time::Duration;

use rookery_auth::clock::Clock;
use rookery_auth::store::{SessionStore, UserStore};
use rookery_auth::Auth;
use rookery_chat::store::GuildStore;
use rookery_chat::LocalEvents;

use crate::resume::ResumeBuffer;

/// Was jede Verbindung zur Hand hat.
pub struct GatewayState<U, S, C> {
    /// Der Anmeldedienst; prueft das Token aus `IDENTIFY`.
    pub auth: Arc<Auth<U, S, C>>,
    /// Die Gilden des Nutzers fuer `READY` — und damit die Entscheidung,
    /// welche Ereignisse diese Verbindung betreffen.
    ///
    /// Nur der Gildenspeicher und nicht der ganze Chat-Dienst: das Gateway
    /// ist reiner Downstream. Es schreibt nichts, also braucht es nichts,
    /// womit man schreiben kann.
    pub guilds: Arc<dyn GuildStore>,
    /// Woraus die `DISPATCH`-Rahmen kommen.
    ///
    /// Reicht genau so weit wie ein Prozess; siehe
    /// `rookery_chat::events`.
    pub events: LocalEvents,
    /// Die Ablage, aus der ein `RESUME` nachspielt.
    ///
    /// Ohne geteilte Ablage gelingt ein Resume nur auf demselben Knoten —
    /// `MemoryResumeBuffer` reicht fuer einen Prozess, die Redis-Fassung
    /// fuer alle. Dass der Zustand nicht entscheidet, welche es ist,
    /// gehoert zum Zweck: der Unterschied darf sich nirgends sonst
    /// bemerkbar machen.
    pub resume: Arc<dyn ResumeBuffer>,
    /// Abstand, den der Server dem Client in `HELLO` nennt.
    pub heartbeat_interval: Duration,
    /// Wie lange ein Resume moeglich waere. Steht in `READY`.
    pub resume_window: Duration,
    /// Name dieses Knotens, fuer Support und Metriken.
    pub node: String,
}

impl<U, S, C> GatewayState<U, S, C>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    /// Baut den Zustand.
    #[must_use]
    pub const fn new(
        auth: Arc<Auth<U, S, C>>,
        guilds: Arc<dyn GuildStore>,
        events: LocalEvents,
        resume: Arc<dyn ResumeBuffer>,
        heartbeat_interval: Duration,
        resume_window: Duration,
        node: String,
    ) -> Self {
        Self {
            auth,
            guilds,
            events,
            resume,
            heartbeat_interval,
            resume_window,
            node,
        }
    }
}

impl<U, S, C> Clone for GatewayState<U, S, C> {
    fn clone(&self) -> Self {
        Self {
            auth: Arc::clone(&self.auth),
            guilds: Arc::clone(&self.guilds),
            events: self.events.clone(),
            resume: Arc::clone(&self.resume),
            heartbeat_interval: self.heartbeat_interval,
            resume_window: self.resume_window,
            node: self.node.clone(),
        }
    }
}
