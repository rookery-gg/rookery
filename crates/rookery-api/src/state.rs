//! Der geteilte Zustand der Handler.

use std::sync::Arc;

use rookery_auth::clock::Clock;
use rookery_auth::store::{SessionStore, UserStore};
use rookery_auth::Auth;

/// Was jeder Handler zur Hand hat.
///
/// Generisch ueber den Speicher, damit dieselben Handler gegen den Speicher
/// im Arbeitsspeicher und gegen Postgres laufen — die Tests dieses Crates
/// benutzen den ersten.
pub struct AppState<U, S, C> {
    /// Der Anmeldedienst.
    pub auth: Arc<Auth<U, S, C>>,
}

impl<U, S, C> AppState<U, S, C>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    /// Baut den Zustand um einen Anmeldedienst.
    #[must_use]
    pub const fn new(auth: Arc<Auth<U, S, C>>) -> Self {
        Self { auth }
    }
}

// Von Hand, weil `derive(Clone)` zusaetzlich `U: Clone` fordern wuerde — und
// geklont wird hier nur der Zeiger.
impl<U, S, C> Clone for AppState<U, S, C> {
    fn clone(&self) -> Self {
        Self {
            auth: Arc::clone(&self.auth),
        }
    }
}
