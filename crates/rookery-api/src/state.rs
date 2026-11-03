//! Der geteilte Zustand der Handler.

use std::sync::Arc;

use rookery_auth::clock::Clock;
use rookery_auth::store::{SessionStore, UserStore};
use rookery_auth::Auth;
use rookery_chat::Chat;
use rookery_files::{Files, UrlSigner};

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
    /// Das Geheimnis fuer die Adressen privater Dateien.
    ///
    /// Nicht `Option` und nicht im Dateidienst, sondern hier und
    /// verbindlich: eine Auslieferung, die eine Signatur **manchmal**
    /// pruefen kann, ist keine. Dass der Wert dasteht, erzwingt damit der
    /// Typ und nicht eine Zeile in einer Prueffolge — `rookery-server`
    /// bricht beim Start ab, wenn `ROOKERY_FILE_URL_SECRET` fehlt.
    ///
    /// Hier und nicht in [`Files`], weil eine signierte Adresse eine Form
    /// der REST-Schicht ist: der Dateidienst kennt Bytes unter einem Hash
    /// und keine Adressen. Ausgegeben werden die Signaturen spaeter dort,
    /// wo ein Anhang herausgegeben wird — also auch in dieser Schicht und
    /// ausdruecklich **nicht** in einem Gateway-Ereignis, das aus dem
    /// Resume-Puffer schon abgelaufen herauskaeme.
    ///
    /// `Arc`, weil der Zustand je Anfrage geklont wird und das Geheimnis
    /// genau einmal im Speicher liegen soll.
    pub file_signer: Arc<UrlSigner>,
}

impl<U, S, C> AppState<U, S, C>
where
    U: UserStore,
    S: SessionStore,
    C: Clock,
{
    /// Baut den Zustand um die drei Dienste und das Signaturgeheimnis.
    #[must_use]
    pub const fn new(
        auth: Arc<Auth<U, S, C>>,
        chat: Arc<Chat>,
        files: Arc<Files>,
        file_signer: Arc<UrlSigner>,
    ) -> Self {
        Self {
            auth,
            chat,
            files,
            file_signer,
        }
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
            file_signer: Arc::clone(&self.file_signer),
        }
    }
}
