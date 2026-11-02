//! Der geteilte Zustand der Handler.

use std::sync::Arc;

use rookery_auth::clock::Clock;
use rookery_auth::store::{SessionStore, UserStore};
use rookery_auth::Auth;
use rookery_chat::Chat;
use rookery_files::Files;

/// Was jeder Handler zur Hand hat.
///
/// Generisch ueber den Speicher, damit dieselben Handler gegen den Speicher
/// im Arbeitsspeicher und gegen Postgres laufen — die Tests dieses Crates
/// benutzen den ersten.
pub struct AppState<U, S, C> {
    /// Der Anmeldedienst.
    pub auth: Arc<Auth<U, S, C>>,
    /// Gilden, Kanaele, Nachrichten.
    ///
    /// Nicht generisch, anders als `auth`: [`Chat`] haelt seine drei
    /// Speicher hinter `dyn`. Statisch waeren es sechs Typparameter an
    /// jedem Handler, und der virtuelle Aufruf ist neben einer
    /// Datenbankrunde nicht messbar.
    pub chat: Arc<Chat>,
    /// Hochgeladene Dateien.
    ///
    /// Wie `chat` nicht generisch: [`Files`] haelt seinen Speicher hinter
    /// `dyn`.
    pub files: Arc<Files>,
}

impl<U, S, C> AppState<U, S, C>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    /// Baut den Zustand um die drei Dienste.
    #[must_use]
    pub const fn new(auth: Arc<Auth<U, S, C>>, chat: Arc<Chat>, files: Arc<Files>) -> Self {
        Self { auth, chat, files }
    }
}

// Von Hand, weil `derive(Clone)` zusaetzlich `U: Clone` fordern wuerde — und
// geklont wird hier nur der Zeiger.
impl<U, S, C> Clone for AppState<U, S, C> {
    fn clone(&self) -> Self {
        Self {
            auth: Arc::clone(&self.auth),
            chat: Arc::clone(&self.chat),
            files: Arc::clone(&self.files),
        }
    }
}
