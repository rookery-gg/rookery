//! Die Speicherschnittstelle fuer Dateien und eine Umsetzung im
//! Arbeitsspeicher.
//!
//! # Wo die Bytes liegen
//!
//! Das ist die Entscheidung dieser Kiste, und sie traegt jeden spaeteren
//! Upload — Serverlogo und -banner heute, Nachrichtenanhaenge, Gruppenbilder
//! und Benutzerbilder spaeter.
//!
//! **Gewaehlt: PostgreSQL, als `bytea`, hinter [`FileStore`].** Gruende, in
//! dieser Reihenfolge:
//!
//! - PostgreSQL ist im Projekt schon das Verbindliche. Es wird schon
//!   gesichert, und wer eine Sicherung zurueckspielt, hat damit auch die
//!   Bilder zurueck — ein zweiter Speicherort muesste in dieselbe Sicherung
//!   aufgenommen werden, und das vergisst man genau einmal.
//! - Es ist schon von allen Knoten aus dasselbe. Damit ist die harte Regel
//!   des Projekts eingehalten — „kein Zustand im Prozess, der auch zwischen
//!   Knoten gelten muss" —, ohne eine neue Abhaengigkeit und ohne einen
//!   weiteren Dienst im Entwicklungsstack.
//! - Fuer zwei kleine Bilder je Server ist das die richtige Groesse. Ein
//!   Logo von 2 MiB und ein Banner von 8 MiB mal der Zahl der Server ist
//!   eine Datenmenge, mit der eine relationale Datenbank keine Muehe hat.
//!
//! **Verworfen: ein Verzeichnis auf der Platte eines Knotens.** Das verletzt
//! genau diese Regel. Der erste Knoten nimmt das Logo an und legt es unter
//! `/var/lib/rookery/files` ab; die naechste Anfrage landet beim
//! Lastverteiler auf dem zweiten Knoten, und der liefert 404 fuer ein Bild,
//! das gerade erfolgreich hochgeladen wurde. Das faellt im Betrieb mit einem
//! Prozess nie auf und mit zwei sofort — die schlechteste Art von Fehler.
//!
//! **Verworfen fuer heute, nicht fuer immer: S3, Garage oder MinIO.** Das ist
//! der Weg des Betriebskonzepts (`rookery-docs/docs/01-architektur.md` fuehrt
//! einen Dienst `files`; `rookery-docs/README.md` nennt ihn ebenso), und fuer
//! Nachrichtenanhaenge wird er auch gebraucht: Anhaenge sind gross, viele und
//! heiss, und so etwas gehoert nicht in eine relationale Datenbank — jede
//! Sicherung traegt sie dann mit, und jeder `SELECT` zieht sie durch den
//! Verbindungspool. Heute kostet es einen HTTP-Client, eine
//! SigV4-Signierung und einen Objektspeicher im Entwicklungsstack, und auf
//! der Baumaschine ist kein Containerwerkzeug vorhanden, um es gegen ein
//! echtes MinIO zu pruefen. Eine ungepruefte Signierung im Betriebspfad waere
//! ein Versprechen ohne Deckung.
//!
//! [`FileStore`] **ist** die Naht, an der das nachgereicht wird: eine weitere
//! Umsetzung neben `PgFileStore`, und kein Aufrufer aendert sich.
//!
//! # Die bewusste Luecke: unreferenzierte Bytes bleiben liegen
//!
//! Wer ein Serverlogo austauscht, laesst die alten Bytes im Speicher stehen.
//! Das ist kein Versehen. Weil der Schluessel der Inhalt ist, koennen zwei
//! Server dasselbe Bild teilen — und dann nimmt ein `delete` beim
//! Austauschen dem anderen Server sein Logo weg. Richtig ist ein Zaehler der
//! Verweise oder ein Durchlauf, der die Verweistabellen gegen den Speicher
//! haelt; beides gehoert dorthin, wo Menge und Kosten entstehen, also zu den
//! Anhaengen. Bis dahin waechst der Speicher um die Bilder, die niemand mehr
//! sieht; bei zwei Dateien je Server ist das bezahlbar, bei Anhaengen nicht.
//!
//! [`FileStore::delete`] steht trotzdem im Trait: der Durchlauf braucht es,
//! und ein Speicher, aus dem nichts herausgeht, waere unvollstaendig.

use std::collections::HashMap;
use std::sync::RwLock;

use async_trait::async_trait;
use rookery_core::Error;

use crate::model::{FileKey, StoredFile};

/// Dateien, abgelegt unter dem Hash ihres Inhalts.
#[async_trait]
pub trait FileStore: Send + Sync + 'static {
    /// Legt eine Datei ab.
    ///
    /// **Idempotent.** Derselbe Inhalt hat denselben Schluessel, und ihn
    /// zweimal abzulegen ist kein Konflikt, sondern dieselbe Datei — anders
    /// als bei `insert` der uebrigen Speicher, wo eine zweite Zeile mit
    /// derselben ID ein Fehler ist. Darum gibt es hier auch keinen
    /// [`Error::Conflict`].
    ///
    /// **Eine Ausnahme von „idempotent heisst nichts schreiben":
    /// `public_delivery` gewinnt nach oben.** Liegt der Inhalt schon und war
    /// er oeffentlich, bleibt er oeffentlich; kommt er neu als oeffentlich
    /// zu einer privaten Zeile, wird die Zeile oeffentlich. Alles andere
    /// bleibt, wie es beim ersten Mal war.
    ///
    /// Das ist die Folge daraus, dass der Schluessel der Inhalt ist: zwei
    /// Zwecke teilen dann eine Zeile. Die Richtung ist nicht willkuerlich.
    /// Umgekehrt — privat gewinnt — koennte jemand einem Serverlogo die
    /// oeffentliche Auslieferung nehmen, indem er dieselben Bytes als
    /// Anhang schickt; jede Einladungsseite waere dann kaputt, und der
    /// Grund waere von aussen nicht zu sehen. So herum ist der Preis, dass
    /// ein privater Anhang ohne Signatur lesbar ist, **wenn** dieselben
    /// Bytes irgendwo in dieser Rookery schon als Logo oder Banner liegen.
    /// Wer das ausnutzen will, muss die Bytes vorher haben, um sie
    /// hochzuladen — er hat die Datei also schon. Und wen es zufaellig
    /// trifft, dessen Anhang ist Byte fuer Byte ein Bild, das hier ohnehin
    /// jeder sehen darf.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn put(&self, file: StoredFile) -> Result<(), Error>;

    /// Sucht eine Datei nach ihrem Schluessel.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn by_key(&self, key: &FileKey) -> Result<Option<StoredFile>, Error>;

    /// Loescht eine Datei und sagt, ob es sie gab.
    ///
    /// Wird heute von keinem Aufrufer benutzt; siehe die Luecke im
    /// Modulkommentar.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn delete(&self, key: &FileKey) -> Result<bool, Error>;
}

// Ein geteilter Speicher ist der Normalfall. Ohne diese Weiterleitung
// muesste jeder Aufrufer ihn in einen eigenen Typ wickeln — dasselbe Muster
// wie in `rookery_chat::store`.
#[async_trait]
impl<T: FileStore> FileStore for std::sync::Arc<T> {
    async fn put(&self, file: StoredFile) -> Result<(), Error> {
        (**self).put(file).await
    }

    async fn by_key(&self, key: &FileKey) -> Result<Option<StoredFile>, Error> {
        (**self).by_key(key).await
    }

    async fn delete(&self, key: &FileKey) -> Result<bool, Error> {
        (**self).delete(key).await
    }
}

fn poisoned<T>(_: T) -> Error {
    Error::internal("Sperre des Arbeitsspeicher-Speichers vergiftet")
}

/// Dateien im Arbeitsspeicher.
///
/// Fuer Tests und fuer den Start ohne `ROOKERY_DATABASE_URL`. Dass die Bytes
/// dabei im Heap dieses Prozesses liegen, ist genau das, was der
/// Modulkommentar als untauglich beschreibt — darum warnt
/// `rookery-server` beim Start, wenn es so weit kommt.
#[derive(Debug, Default)]
pub struct MemoryFileStore {
    files: RwLock<HashMap<String, StoredFile>>,
}

impl MemoryFileStore {
    /// Ein leerer Speicher.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl FileStore for MemoryFileStore {
    async fn put(&self, mut file: StoredFile) -> Result<(), Error> {
        let mut files = self.files.write().map_err(poisoned)?;
        // Ueberschreiben statt pruefen: bei gleichem Schluessel sind die
        // Bytes gleich, also ist das Ergebnis dasselbe. Ein Konflikt waere
        // hier eine erfundene Zusage, die `PgFileStore` mit
        // `ON CONFLICT DO NOTHING` nicht einloest.
        //
        // Das eine Feld, bei dem Ueberschreiben nicht dasselbe Ergebnis
        // hat, ist `public_delivery`: ein zweites Ablegen als privat
        // wuerde einem Logo die oeffentliche Auslieferung nehmen. Darum
        // zieht der vorhandene Wert nach oben — dieselbe Regel, die
        // `PgFileStore` als `DO UPDATE ... WHERE NOT` schreibt. Steht sie
        // hier nicht, laufen Arbeitsspeicher und Postgres auseinander, und
        // zwar genau an der Stelle, die der Test mit dem
        // Arbeitsspeicher-Speicher prueft.
        if let Some(vorhanden) = files.get(file.key.as_str()) {
            file.public_delivery |= vorhanden.public_delivery;
        }
        files.insert(file.key.as_str().to_owned(), file);
        Ok(())
    }

    async fn by_key(&self, key: &FileKey) -> Result<Option<StoredFile>, Error> {
        Ok(self
            .files
            .read()
            .map_err(poisoned)?
            .get(key.as_str())
            .cloned())
    }

    async fn delete(&self, key: &FileKey) -> Result<bool, Error> {
        let mut files = self.files.write().map_err(poisoned)?;
        Ok(files.remove(key.as_str()).is_some())
    }
}
