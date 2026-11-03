//! Hochgeladene Dateien in PostgreSQL.
//!
//! Warum die Bytes hier liegen und nicht in einem Objektspeicher, steht im
//! Modulkommentar von `rookery_files::store` — das ist die Entscheidung,
//! diese Datei ist ihre Umsetzung.

use async_trait::async_trait;
use rookery_core::Error;
use rookery_files::model::{FileKey, FileKind, StoredFile};
use rookery_files::store::FileStore;
use sqlx::postgres::{PgPool, PgRow};
use sqlx::Row as _;

/// Dateien in PostgreSQL.
#[derive(Debug, Clone)]
pub struct PgFileStore {
    pool: PgPool,
}

impl PgFileStore {
    /// Baut den Speicher um einen Pool.
    #[must_use]
    pub const fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Die Art aus der Spalte `content_type`.
///
/// Ausgeschrieben und nicht ueber eine Ableitung aus
/// [`FileKind::as_mime`]: eine neue Art soll hier als Uebersetzungsfehler
/// auftauchen. Ein `_ => Png` waere eine stille Falschabbildung — die Datei
/// kaeme dann mit dem falschen `Content-Type` heraus, und das ist genau die
/// Verwechslung, gegen die der Kopf `nosniff` gesetzt wird.
fn kind_from_mime(raw: &str) -> Result<FileKind, Error> {
    match raw {
        "image/png" => Ok(FileKind::Png),
        "image/jpeg" => Ok(FileKind::Jpeg),
        "image/webp" => Ok(FileKind::Webp),
        "image/gif" => Ok(FileKind::Gif),
        other => Err(Error::internal(format!(
            "unbekannter Medientyp {other} in files.content_type"
        ))),
    }
}

/// Liest eine Datei aus einer Zeile.
fn file_from_row(row: &PgRow) -> Result<StoredFile, Error> {
    let lesefehler = |e: sqlx::Error| Error::internal(format!("files-Zeile: {e}"));
    let key: String = row.try_get("key").map_err(lesefehler)?;
    let content_type: String = row.try_get("content_type").map_err(lesefehler)?;
    let bytes: Vec<u8> = row.try_get("bytes").map_err(lesefehler)?;
    let public_delivery: bool = row.try_get("public_delivery").map_err(lesefehler)?;

    Ok(StoredFile {
        // Auch der Weg aus der Datenbank fuehrt durch die Pruefung. Ein
        // unbrauchbarer Schluessel in der Spalte waere ein interner Fehler
        // und nicht eine schlechte Anfrage — darum wird er hier
        // umgehaengt.
        key: FileKey::parse(&key)
            .map_err(|_| Error::internal(format!("unbrauchbarer Schluessel {key} in files.key")))?,
        kind: kind_from_mime(&content_type)?,
        bytes,
        public_delivery,
    })
}

#[async_trait]
impl FileStore for PgFileStore {
    async fn put(&self, file: StoredFile) -> Result<(), Error> {
        // Fast DO NOTHING: bei gleichem Schluessel sind die Bytes gleich —
        // das ist die Zusage des Inhalts-Hashes —, ein Schreiben waere
        // also Arbeit ohne Wirkung, und `created_at` soll der erste Upload
        // bleiben.
        //
        // Das eine Feld, bei dem ein zweiter Upload etwas aendern **muss**,
        // ist `public_delivery`, und nur in einer Richtung: nach
        // oeffentlich. Die `WHERE`-Bedingung ist dabei nicht Zierde — ohne
        // sie wuerde jeder weitere Upload derselben Bytes die Zeile
        // schreiben, auch wenn sich nichts aendert, und das waere bei einem
        // wiederholten Logo-Upload eine neue Zeilenfassung fuer nichts.
        // Dass ein privater Upload eine oeffentliche Zeile **nicht**
        // zurueckdreht, ist die Entscheidung, die in
        // `rookery_files::FileStore::put` begruendet steht.
        //
        // Kein vorheriges SELECT: zwei gleichzeitige Uploads desselben
        // Bildes wuerden sich zwischen Pruefen und Schreiben ueberholen,
        // und der zweite bekaeme 23505 statt eines Erfolgs.
        sqlx::query(
            "INSERT INTO files (key, content_type, bytes, public_delivery)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (key) DO UPDATE SET public_delivery = true
             WHERE NOT files.public_delivery AND excluded.public_delivery",
        )
        .bind(file.key.as_str())
        .bind(file.kind.as_mime())
        .bind(&file.bytes)
        .bind(file.public_delivery)
        .execute(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        Ok(())
    }

    async fn by_key(&self, key: &FileKey) -> Result<Option<StoredFile>, Error> {
        let row = sqlx::query(
            "SELECT key, content_type, bytes, public_delivery FROM files WHERE key = $1",
        )
        .bind(key.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        row.as_ref().map(file_from_row).transpose()
    }

    async fn delete(&self, key: &FileKey) -> Result<bool, Error> {
        let res = sqlx::query("DELETE FROM files WHERE key = $1")
            .bind(key.as_str())
            .execute(&self.pool)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        Ok(res.rows_affected() > 0)
    }
}
