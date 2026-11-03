//! Annehmen und Herausgeben von Dateien.

use std::sync::Arc;

use rookery_core::Error;

use crate::model::{self, FileKey, FilePurpose, StoredFile};
use crate::store::FileStore;

/// Der Dateidienst.
///
/// Haelt den Speicher hinter `dyn`, wie `rookery_chat::Chat` seine drei:
/// sonst waere der Typparameter in jedem Handler der REST-API und in
/// `AppState` zu schleppen, und der virtuelle Aufruf ist neben einer
/// Datenbankrunde ueber ein paar Megabyte nicht messbar.
pub struct Files {
    speicher: Arc<dyn FileStore>,
}

impl Files {
    /// Baut den Dienst um einen Speicher.
    #[must_use]
    pub const fn new(speicher: Arc<dyn FileStore>) -> Self {
        Self { speicher }
    }

    /// Prueft eine hochgeladene Datei und legt sie ab.
    ///
    /// Die Reihenfolge der Pruefungen ist Absicht:
    ///
    /// 1. **Groesse** gegen [`FilePurpose::max_bytes`]. Zuerst, weil eine
    ///    Riesen-Nutzlast nicht erst durch Hash und Erkennung soll — das ist
    ///    Arbeit, die ein Angreifer sonst beliebig oft ausloest.
    /// 2. **Art** aus den magischen Bytes, nie aus Endung oder
    ///    `Content-Type`.
    /// 3. **Schluessel** aus dem Inhalt.
    /// 4. **Ablegen**, idempotent.
    ///
    /// Der Zweck entscheidet dabei nicht nur ueber die Grenze, sondern auch
    /// darueber, ob die Datei spaeter ohne Signatur ausgeliefert werden
    /// darf — [`FilePurpose::public_delivery`] wandert mit in die Zeile.
    /// Beim Ausliefern ist nur noch der Schluessel bekannt, und der sagt
    /// nichts darueber, wozu er gehoert.
    ///
    /// # Fehler
    ///
    /// [`Error::PayloadTooLarge`], wenn die Datei fuer diesen Zweck zu gross
    /// ist; [`Error::InvalidArgument`], wenn die Bytes zu keiner erlaubten
    /// Art gehoeren; [`Error::Internal`] bei Speicherfehlern.
    pub async fn store(&self, purpose: FilePurpose, bytes: Vec<u8>) -> Result<StoredFile, Error> {
        let limit = purpose.max_bytes();
        if bytes.len() > limit {
            return Err(Error::PayloadTooLarge {
                size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
                limit: u64::try_from(limit).unwrap_or(u64::MAX),
            });
        }

        let kind = model::sniff(&bytes)?;
        let key = FileKey::from_content(&bytes);
        let file = StoredFile {
            key,
            kind,
            bytes,
            public_delivery: purpose.public_delivery(),
        };
        self.speicher.put(file.clone()).await?;

        // Zurueckgegeben wird, was der Aufrufer uebergeben hat, und nicht,
        // was in der Zeile steht: lag derselbe Inhalt schon oeffentlich,
        // ist er es weiter, und dieses `file` sagt dann „privat". Ein
        // zweites Lesen aus dem Speicher waere die genauere Antwort und
        // eine Datenbankrunde fuer eine Angabe, die kein Aufrufer benutzt —
        // ausgeliefert wird nach der Zeile, nicht nach diesem Wert. Wer ihn
        // je braucht, holt die Datei mit `fetch`.
        tracing::info!(
            key = %file.key,
            art = kind.as_mime(),
            bytes = file.bytes.len(),
            zweck = ?purpose,
            "Datei abgelegt",
        );
        Ok(file)
    }

    /// Holt eine Datei, falls es sie gibt.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn fetch(&self, key: &FileKey) -> Result<Option<StoredFile>, Error> {
        self.speicher.by_key(key).await
    }
}
