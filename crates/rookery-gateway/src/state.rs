//! Zustand, den alle Verbindungen teilen.

use std::sync::Arc;
use std::time::Duration;

use rookery_auth::clock::Clock;
use rookery_auth::store::{SessionStore, UserStore};
use rookery_auth::Auth;

/// Was jede Verbindung zur Hand hat.
pub struct GatewayState<U, S, C> {
    /// Der Anmeldedienst; prueft das Token aus `IDENTIFY`.
    pub auth: Arc<Auth<U, S, C>>,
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
        heartbeat_interval: Duration,
        resume_window: Duration,
        node: String,
    ) -> Self {
        Self {
            auth,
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
            heartbeat_interval: self.heartbeat_interval,
            resume_window: self.resume_window,
            node: self.node.clone(),
        }
    }
}
