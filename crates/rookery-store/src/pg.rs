//! Nutzer und Sitzungen in PostgreSQL.

use async_trait::async_trait;
use rookery_auth::store::{SessionStore, UserStore};
use rookery_auth::token::SecretHash;
use rookery_auth::{Session, User};
use rookery_core::Error;
use rookery_id::Snowflake;
use sqlx::postgres::PgPool;
use sqlx::Row as _;

use crate::chat::{
    PgBanStore, PgChannelStore, PgGuildStore, PgInviteStore, PgMessageStore, PgOverwriteStore,
    PgRelationshipStore, PgRoleStore,
};
use crate::files::PgFileStore;
use crate::id::{from_db, to_db};

/// SQLSTATE fuer die Verletzung einer Eindeutigkeitsbedingung.
const UNIQUE_VIOLATION: &str = "23505";

/// Die Migrationen dieses Crates, in die Binaerdatei eingebettet.
static MIGRATIONS: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// Bringt das Schema auf den Stand.
///
/// Laeuft beim Start des Dienstes. `sqlx` haelt den Stand in
/// `_sqlx_migrations` und nimmt eine Advisory Lock, sodass mehrere
/// gleichzeitig startende Instanzen sich nicht in die Quere kommen.
///
/// # Fehler
///
/// [`Error::Internal`], wenn eine Migration scheitert oder eine schon
/// angewandte sich nachtraeglich geaendert hat.
pub async fn migrate(pool: &PgPool) -> Result<(), Error> {
    MIGRATIONS
        .run(pool)
        .await
        .map_err(|e| Error::internal(format!("Migration: {e}")))?;
    tracing::info!("Schema ist auf dem Stand");
    Ok(())
}

/// Alle Speicher um denselben Verbindungspool.
#[derive(Debug, Clone)]
pub struct PgStore {
    pool: PgPool,
}

impl PgStore {
    /// Baut die Speicher um einen Pool.
    #[must_use]
    pub const fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Der Nutzerspeicher.
    #[must_use]
    pub fn users(&self) -> PgUserStore {
        PgUserStore {
            pool: self.pool.clone(),
        }
    }

    /// Der Sitzungsspeicher.
    #[must_use]
    pub fn sessions(&self) -> PgSessionStore {
        PgSessionStore {
            pool: self.pool.clone(),
        }
    }

    /// Der Gildenspeicher.
    #[must_use]
    pub fn guilds(&self) -> PgGuildStore {
        PgGuildStore::new(self.pool.clone())
    }

    /// Der Kanalspeicher.
    #[must_use]
    pub fn channels(&self) -> PgChannelStore {
        PgChannelStore::new(self.pool.clone())
    }

    /// Der Nachrichtenspeicher.
    #[must_use]
    pub fn messages(&self) -> PgMessageStore {
        PgMessageStore::new(self.pool.clone())
    }

    /// Der Rollenspeicher.
    #[must_use]
    pub fn roles(&self) -> PgRoleStore {
        PgRoleStore::new(self.pool.clone())
    }

    /// Der Speicher der Kanal-Ueberschreibungen.
    #[must_use]
    pub fn overwrites(&self) -> PgOverwriteStore {
        PgOverwriteStore::new(self.pool.clone())
    }

    /// Der Dateispeicher.
    #[must_use]
    pub fn files(&self) -> PgFileStore {
        PgFileStore::new(self.pool.clone())
    }

    /// Der Beziehungsspeicher: Freundschaften und Blocks.
    #[must_use]
    pub fn relationships(&self) -> PgRelationshipStore {
        PgRelationshipStore::new(self.pool.clone())
    }

    /// Der Sperrspeicher.
    #[must_use]
    pub fn bans(&self) -> PgBanStore {
        PgBanStore::new(self.pool.clone())
    }

    /// Der Einladungsspeicher.
    #[must_use]
    pub fn invites(&self) -> PgInviteStore {
        PgInviteStore::new(self.pool.clone())
    }

    /// Der Pool, zum Beispiel fuer [`migrate`].
    #[must_use]
    pub const fn pool(&self) -> &PgPool {
        &self.pool
    }
}

/// Nutzer in PostgreSQL.
#[derive(Debug, Clone)]
pub struct PgUserStore {
    pool: PgPool,
}

impl PgUserStore {
    /// Baut den Speicher um einen Pool.
    #[must_use]
    pub const fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Macht aus einem Datenbankfehler einen Rookery-Fehler.
///
/// Eine verletzte Eindeutigkeitsbedingung ist kein Serverfehler, sondern ein
/// Konflikt — und sie ist die **verbindliche** Pruefung. Die Vorpruefung im
/// Anmeldedienst gibt nur die bessere Meldung; zwischen ihr und dem Insert
/// liegt ein Zeitfenster, in dem eine zweite Registrierung durchlaufen kann.
pub(crate) fn db_error(e: sqlx::Error, konflikt: &str) -> Error {
    if let sqlx::Error::Database(ref db) = e {
        if db.code().as_deref() == Some(UNIQUE_VIOLATION) {
            return Error::Conflict(konflikt.to_owned());
        }
    }
    Error::internal(format!("postgres: {e}"))
}

/// Millisekunden fuer die Datenbank.
///
/// Gesaettigt statt umlaufend: ein unmoeglich grosser Zeitstempel soll als
/// "sehr weit in der Zukunft" ankommen und nicht als Vergangenheit.
fn ms_to_db(ms: u64) -> i64 {
    i64::try_from(ms).unwrap_or(i64::MAX)
}

/// Liest einen Nutzer aus einer Zeile.
fn user_from_row(row: &sqlx::postgres::PgRow) -> Result<User, Error> {
    let lesefehler = |e: sqlx::Error| Error::internal(format!("users-Zeile: {e}"));
    let id: i64 = row.try_get("id").map_err(lesefehler)?;
    let username: String = row.try_get("username").map_err(lesefehler)?;
    let display_name: Option<String> = row.try_get("display_name").map_err(lesefehler)?;
    let email: Option<String> = row.try_get("email").map_err(lesefehler)?;
    let password_hash: Option<String> = row.try_get("password_hash").map_err(lesefehler)?;

    Ok(User {
        id: from_db(id),
        // display_name ist in der Datenbank optional, im Modell nicht: leer
        // heisst dort "zeige den Nutzernamen".
        display_name: display_name.unwrap_or_else(|| username.clone()),
        username,
        email: email.unwrap_or_default(),
        // Ein Konto ohne Passwort ist vorgesehen (Passkey, SSO). Eine leere
        // Zeichenkette ist kein gueltiger PHC-String, die Pruefung schlaegt
        // also fehl — genau richtig fuer ein Konto, das kein Passwort hat.
        password_hash: password_hash.unwrap_or_default(),
    })
}

#[async_trait]
impl UserStore for PgUserStore {
    async fn insert(&self, user: User) -> Result<(), Error> {
        sqlx::query(
            "INSERT INTO users (id, username, display_name, email, password_hash)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(to_db(user.id))
        .bind(&user.username)
        .bind(&user.display_name)
        .bind(&user.email)
        .bind(&user.password_hash)
        .execute(&self.pool)
        .await
        .map_err(|e| db_error(e, "Nutzername oder E-Mail-Adresse ist vergeben"))?;
        Ok(())
    }

    async fn by_id(&self, id: Snowflake) -> Result<Option<User>, Error> {
        self.eine(sqlx::query(&format!("{SELECT_USER} id = $1")).bind(to_db(id)))
            .await
    }

    async fn by_username(&self, username: &str) -> Result<Option<User>, Error> {
        self.eine(sqlx::query(&format!("{SELECT_USER} username = $1::citext")).bind(username))
            .await
    }

    async fn by_email(&self, email: &str) -> Result<Option<User>, Error> {
        self.eine(sqlx::query(&format!("{SELECT_USER} email = $1::citext")).bind(email))
            .await
    }

    async fn update_display_name(&self, id: Snowflake, display_name: &str) -> Result<(), Error> {
        sqlx::query("UPDATE users SET display_name = $2 WHERE id = $1")
            .bind(to_db(id))
            .bind(display_name)
            .execute(&self.pool)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        Ok(())
    }
}

/// Der gemeinsame Anfang aller Nutzerabfragen.
///
/// Geloeschte Konten gelten als nicht vorhanden: `deleted_at` ist gesetzt,
/// wenn ein Nutzer anonymisiert wurde, und damit soll sich niemand mehr
/// anmelden koennen. Dass die Bedingung im gemeinsamen Teil steht, ist
/// Absicht — sie an drei Stellen zu wiederholen heisst, sie irgendwann an
/// einer zu vergessen.
// Das ::citext an den Vergleichen ist keine Zierde. citext darf implizit
// zu text werden, text aber nicht zu citext; sqlx bindet &str als text.
// Also loest Postgres "citext = $1" als text = text auf — buchstabengetreu,
// obwohl die Spalte citext ist. Der Unique-Index merkt davon nichts, der
// vergleicht citext mit citext: eintragen schlaegt dann richtig fehl,
// nur finden nicht mehr. Diese Schieflage hat ein Test gegen echtes
// Postgres gefunden, kein Gedanke am Schreibtisch.
const SELECT_USER: &str = "SELECT id, username, display_name, email, password_hash
     FROM users WHERE deleted_at IS NULL AND";

impl PgUserStore {
    /// Fuehrt eine Nutzerabfrage aus, die hoechstens eine Zeile liefert.
    async fn eine(
        &self,
        q: sqlx::query::Query<'_, sqlx::Postgres, sqlx::postgres::PgArguments>,
    ) -> Result<Option<User>, Error> {
        let row = q
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        row.as_ref().map(user_from_row).transpose()
    }
}

/// Sitzungen in PostgreSQL.
#[derive(Debug, Clone)]
pub struct PgSessionStore {
    pool: PgPool,
}

impl PgSessionStore {
    /// Baut den Speicher um einen Pool.
    #[must_use]
    pub const fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl SessionStore for PgSessionStore {
    async fn insert(&self, session: Session) -> Result<(), Error> {
        sqlx::query(
            "INSERT INTO sessions
                 (id, user_id, secret_hash, user_agent, last_used_at, expires_at)
             VALUES ($1, $2, $3, $4,
                     to_timestamp($5::bigint::double precision / 1000),
                     to_timestamp($6::bigint::double precision / 1000))",
        )
        .bind(to_db(session.id))
        .bind(to_db(session.user_id))
        .bind(session.secret_hash.to_bytes().to_vec())
        .bind(&session.client)
        .bind(ms_to_db(session.last_seen_ms))
        .bind(ms_to_db(session.expires_at_ms))
        .execute(&self.pool)
        .await
        .map_err(|e| db_error(e, "Sitzung existiert schon"))?;
        Ok(())
    }

    async fn by_id(&self, id: Snowflake) -> Result<Option<Session>, Error> {
        // Widerrufene Sitzungen gelten als nicht vorhanden. Der Ablauf wird
        // hier nicht geprueft: das macht der Anmeldedienst mit seiner Uhr,
        // und zwei Stellen mit je eigener Zeitquelle waeren eine zu viel.
        let row = sqlx::query(
            "SELECT id, user_id, secret_hash, user_agent,
                    (EXTRACT(EPOCH FROM last_used_at) * 1000)::bigint AS last_used_ms,
                    (EXTRACT(EPOCH FROM expires_at) * 1000)::bigint AS expires_ms
             FROM sessions
             WHERE id = $1 AND revoked_at IS NULL",
        )
        .bind(to_db(id))
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        let Some(row) = row else { return Ok(None) };
        let lesefehler = |e: sqlx::Error| Error::internal(format!("sessions-Zeile: {e}"));

        let roh: Vec<u8> = row.try_get("secret_hash").map_err(lesefehler)?;
        let hash = SecretHash::from_bytes(&roh)?;
        let last_used: i64 = row.try_get("last_used_ms").map_err(lesefehler)?;
        let expires: i64 = row.try_get("expires_ms").map_err(lesefehler)?;
        let user_id: i64 = row.try_get("user_id").map_err(lesefehler)?;
        let client: Option<String> = row.try_get("user_agent").map_err(lesefehler)?;

        Ok(Some(Session {
            id,
            user_id: from_db(user_id),
            secret_hash: hash,
            last_seen_ms: last_used.try_into().unwrap_or(0),
            expires_at_ms: expires.try_into().unwrap_or(0),
            client: client.unwrap_or_default(),
        }))
    }

    async fn touch(
        &self,
        id: Snowflake,
        last_seen_ms: u64,
        expires_at_ms: u64,
    ) -> Result<(), Error> {
        sqlx::query(
            "UPDATE sessions
             SET last_used_at = to_timestamp($2::bigint::double precision / 1000),
                 expires_at   = to_timestamp($3::bigint::double precision / 1000)
             WHERE id = $1 AND revoked_at IS NULL",
        )
        .bind(to_db(id))
        .bind(ms_to_db(last_seen_ms))
        .bind(ms_to_db(expires_at_ms))
        .execute(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        Ok(())
    }

    async fn delete(&self, id: Snowflake) -> Result<(), Error> {
        // Widerrufen statt loeschen: die Geraeteliste soll zeigen koennen,
        // wann sich ein Geraet abgemeldet hat.
        sqlx::query("UPDATE sessions SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL")
            .bind(to_db(id))
            .execute(&self.pool)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        Ok(())
    }

    async fn delete_for_user(&self, user_id: Snowflake) -> Result<u64, Error> {
        let res = sqlx::query(
            "UPDATE sessions SET revoked_at = now()
             WHERE user_id = $1 AND revoked_at IS NULL",
        )
        .bind(to_db(user_id))
        .execute(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        Ok(res.rows_affected())
    }

    async fn list_active(&self, user_id: Snowflake) -> Result<Vec<Session>, Error> {
        let rows = sqlx::query(
            "SELECT id,
                    (EXTRACT(EPOCH FROM created_at) * 1000)::bigint AS created_ms,
                    secret_hash,
                    user_agent,
                    (EXTRACT(EPOCH FROM last_used_at) * 1000)::bigint AS last_used_ms,
                    (EXTRACT(EPOCH FROM expires_at) * 1000)::bigint AS expires_ms
             FROM sessions
             WHERE user_id = $1 AND revoked_at IS NULL
             ORDER BY created_at ASC",
        )
        .bind(to_db(user_id))
        .fetch_all(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        let mut sessions = Vec::with_capacity(rows.len());
        for row in rows {
            let id: i64 = row
                .try_get("id")
                .map_err(|e| Error::internal(format!("sessions-Zeile (list): {e}")))?;
            let roh: Vec<u8> = row
                .try_get("secret_hash")
                .map_err(|e| Error::internal(format!("sessions-Zeile (list): {e}")))?;
            let user_agent: Option<String> = row
                .try_get("user_agent")
                .map_err(|e| Error::internal(format!("sessions-Zeile (list): {e}")))?;
            let last_used: i64 = row
                .try_get("last_used_ms")
                .map_err(|e| Error::internal(format!("sessions-Zeile (list): {e}")))?;
            let expires: i64 = row
                .try_get("expires_ms")
                .map_err(|e| Error::internal(format!("sessions-Zeile (list): {e}")))?;

            let hash = SecretHash::from_bytes(&roh)?;
            sessions.push(Session {
                id: from_db(id),
                user_id,
                secret_hash: hash,
                last_seen_ms: last_used.try_into().unwrap_or(0),
                expires_at_ms: expires.try_into().unwrap_or(0),
                client: user_agent.unwrap_or_default(),
            });
        }
        Ok(sessions)
    }
}
