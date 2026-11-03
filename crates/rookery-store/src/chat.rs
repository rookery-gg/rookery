//! Gilden, Kanaele, Nachrichten, Rollen und Ueberschreibungen in PostgreSQL.

use async_trait::async_trait;
use rookery_chat::model::{
    Channel, ChannelKind, Guild, GuildMember, Message, Overwrite, OverwriteKind, Page, Role,
};
use rookery_chat::permissions::Permissions;
use rookery_chat::store::{ChannelStore, GuildStore, MessageStore, OverwriteStore, RoleStore};
use rookery_core::Error;
use rookery_files::FileKey;
use rookery_id::Snowflake;
use sqlx::postgres::{PgPool, PgRow};
use sqlx::Row as _;

use crate::id::{from_db, to_db};
use crate::pg::db_error;

/// Name des Teilindexes, der die Wiederholbarkeit des Schreibpfads traegt.
/// Steht in `migrations/0002_guilds.sql`.
const NONCE_INDEX: &str = "messages_nonce_idx";

/// Gilden und Mitgliedschaften in PostgreSQL.
#[derive(Debug, Clone)]
pub struct PgGuildStore {
    pool: PgPool,
}

impl PgGuildStore {
    /// Baut den Speicher um einen Pool.
    #[must_use]
    pub const fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Setzt eine der beiden Bildspalten und liest die Gilde zurueck.
    ///
    /// Der Spaltenname kommt als `&'static str` aus den beiden Aufrufern
    /// darunter und **nie** aus einer Anfrage — anders waere das eine
    /// Einladung zur SQL-Injektion, und ein Platzhalter hilft nicht: ein
    /// Spaltenname ist in SQL keiner. Zwei ausgeschriebene UPDATEs waeren
    /// hier auch richtig; diese Form hat eine Stelle weniger, an der das
    /// Zuruecklesen vergessen wird.
    async fn setze_spalte(
        &self,
        spalte: &'static str,
        id: Snowflake,
        key: Option<&FileKey>,
    ) -> Result<Guild, Error> {
        sqlx::query(&format!("UPDATE guilds SET {spalte} = $1 WHERE id = $2"))
            .bind(key.map(FileKey::as_str))
            .bind(to_db(id))
            .execute(&self.pool)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        // Wie bei `update`: nach dem Schreiben zuruecklesen. Fehlt die Gilde
        // danach, hat jemand dazwischen geloescht — dann ist not_found die
        // richtige Antwort.
        self.by_id(id)
            .await?
            .ok_or_else(|| Error::not_found("Server"))
    }
}

/// Liest eine Gilde aus einer Zeile.
fn guild_from_row(row: &PgRow) -> Result<Guild, Error> {
    let lesefehler = |e: sqlx::Error| Error::internal(format!("guilds-Zeile: {e}"));
    let icon: Option<String> = row.try_get("icon_key").map_err(lesefehler)?;
    let banner: Option<String> = row.try_get("banner_key").map_err(lesefehler)?;
    Ok(Guild {
        id: from_db(row.try_get("id").map_err(lesefehler)?),
        name: row.try_get("name").map_err(lesefehler)?,
        owner_id: from_db(row.try_get("owner_id").map_err(lesefehler)?),
        description: row.try_get("description").map_err(lesefehler)?,
        // Durch FileKey::parse und nicht direkt in den Typ hinein: in der
        // Spalte steht `text`, und was dort steht, hat nur diese Kiste
        // geschrieben — aber das ist eine Annahme und keine Pruefung. Ein
        // unbrauchbarer Wert ist darum Error::Internal: er heisst, dass
        // jemand von Hand in die Tabelle geschrieben hat.
        icon: schluessel(icon.as_deref(), "icon_key")?,
        banner: schluessel(banner.as_deref(), "banner_key")?,
    })
}

/// Liest einen Dateischluessel aus einem Spaltenwert; NULL heisst "keiner".
fn schluessel(roh: Option<&str>, spalte: &str) -> Result<Option<FileKey>, Error> {
    roh.map(|s| {
        FileKey::parse(s)
            .map_err(|_| Error::internal(format!("guilds.{spalte} ist kein Dateischluessel: {s}")))
    })
    .transpose()
}

/// Liest eine Mitgliedschaft aus einer Zeile.
fn member_from_row(row: &PgRow) -> Result<GuildMember, Error> {
    let lesefehler = |e: sqlx::Error| Error::internal(format!("guild_members-Zeile: {e}"));
    let joined: i64 = row.try_get("joined_ms").map_err(lesefehler)?;
    Ok(GuildMember {
        guild_id: from_db(row.try_get("guild_id").map_err(lesefehler)?),
        user_id: from_db(row.try_get("user_id").map_err(lesefehler)?),
        joined_at_ms: joined.try_into().unwrap_or(0),
    })
}

/// Der gemeinsame Teil aller Mitgliedschaftsabfragen.
///
/// `joined_at` kommt als Millisekunden heraus, damit das Modell keine
/// Zeitbibliothek braucht — dieselbe Umrechnung wie bei den Sitzungen.
/// Der gemeinsame Anfang aller Gildenabfragen.
///
/// Ausgeschrieben und kein `SELECT *`: so faellt eine neue Spalte, die
/// `guild_from_row` noch nicht kennt, nicht erst beim Lesen auf — und
/// umgekehrt bricht eine Spalte, die hier fehlt, sofort jede Abfrage.
const SELECT_GUILD: &str =
    "SELECT id, name, owner_id, description, icon_key, banner_key FROM guilds";

const SELECT_MEMBER: &str = "SELECT guild_id, user_id,
            (EXTRACT(EPOCH FROM joined_at) * 1000)::bigint AS joined_ms
     FROM guild_members";

#[async_trait]
impl GuildStore for PgGuildStore {
    async fn insert(&self, guild: Guild) -> Result<(), Error> {
        // Logo und Banner stehen mit im INSERT, obwohl der Dienst eine neue
        // Gilde immer ohne anlegt. Andernfalls waere `insert` die eine
        // Stelle, die ein gesetztes Feld des Modells stillschweigend
        // verliert — und ein Aufrufer, der eine Gilde mit Logo einfuegt
        // (ein Import, ein Test), bekaeme sie ohne zurueck.
        sqlx::query(
            "INSERT INTO guilds (id, name, owner_id, description, icon_key, banner_key)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(to_db(guild.id))
        .bind(&guild.name)
        .bind(to_db(guild.owner_id))
        .bind(&guild.description)
        .bind(guild.icon.as_ref().map(FileKey::as_str))
        .bind(guild.banner.as_ref().map(FileKey::as_str))
        .execute(&self.pool)
        .await
        .map_err(|e| db_error(e, "Server existiert schon"))?;
        Ok(())
    }

    async fn by_id(&self, id: Snowflake) -> Result<Option<Guild>, Error> {
        let row = sqlx::query(&format!("{SELECT_GUILD} WHERE id = $1"))
            .bind(to_db(id))
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        row.as_ref().map(guild_from_row).transpose()
    }

    async fn add_member(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<GuildMember, Error> {
        // ON CONFLICT DO NOTHING statt eines vorherigen SELECT: zwei
        // gleichzeitige Beitritte desselben Nutzers wuerden sich sonst
        // zwischen Pruefen und Schreiben ueberholen, und der zweite bekaeme
        // 23505 statt einer Mitgliedschaft.
        //
        // DO NOTHING gibt dann aber keine Zeile zurueck — darum liest der
        // zweite Schritt sie, und zwar immer: eine eigene
        // Fallunterscheidung dafuer waere ein Pfad, der im Normalbetrieb
        // nie laeuft und darum nie geprueft wird.
        sqlx::query(
            "INSERT INTO guild_members (guild_id, user_id) VALUES ($1, $2)
             ON CONFLICT (guild_id, user_id) DO NOTHING",
        )
        .bind(to_db(guild_id))
        .bind(to_db(user_id))
        .execute(&self.pool)
        .await
        .map_err(|e| db_error(e, "Mitgliedschaft existiert schon"))?;

        self.member(guild_id, user_id).await?.ok_or_else(|| {
            Error::internal("Mitgliedschaft nach dem Schreiben nicht gefunden".to_owned())
        })
    }

    async fn member(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Option<GuildMember>, Error> {
        let row = sqlx::query(&format!(
            "{SELECT_MEMBER} WHERE guild_id = $1 AND user_id = $2"
        ))
        .bind(to_db(guild_id))
        .bind(to_db(user_id))
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        row.as_ref().map(member_from_row).transpose()
    }

    async fn for_user(&self, user_id: Snowflake) -> Result<Vec<Snowflake>, Error> {
        let rows =
            sqlx::query("SELECT guild_id FROM guild_members WHERE user_id = $1 ORDER BY guild_id")
                .bind(to_db(user_id))
                .fetch_all(&self.pool)
                .await
                .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        rows.iter()
            .map(|row| {
                row.try_get("guild_id")
                    .map(from_db)
                    .map_err(|e| Error::internal(format!("guild_members-Zeile: {e}")))
            })
            .collect()
    }

    async fn update(&self, id: Snowflake, name: &str, description: &str) -> Result<Guild, Error> {
        sqlx::query("UPDATE guilds SET name = $1, description = $2 WHERE id = $3")
            .bind(name)
            .bind(description)
            .bind(to_db(id))
            .execute(&self.pool)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        // Nach dem Update zuruecklesen — so haben wir die ganze Gilde.
        // Dass sie danach fehlt, heisst: zwischen UPDATE und SELECT hat
        // jemand geloescht. Dann ist not_found die richtige Antwort und
        // nicht ein Fehler ueber einen leeren Datensatz.
        self.by_id(id)
            .await?
            .ok_or_else(|| Error::not_found("Server"))
    }

    async fn set_icon(&self, id: Snowflake, key: Option<&FileKey>) -> Result<Guild, Error> {
        self.setze_spalte("icon_key", id, key).await
    }

    async fn set_banner(&self, id: Snowflake, key: Option<&FileKey>) -> Result<Guild, Error> {
        self.setze_spalte("banner_key", id, key).await
    }

    async fn delete(&self, id: Snowflake) -> Result<Guild, Error> {
        // Zuerst zuruecklesen: der Aufrufer braucht die Gilde fuer das
        // GuildDelete-Ereignis, und danach ist sie weg.
        let guild = self
            .by_id(id)
            .await?
            .ok_or_else(|| Error::not_found("Server"))?;

        // Ein DELETE genuegt. Kanaele, Mitgliedschaften und Nachrichten
        // haengen in 0002_guilds.sql mit ON DELETE CASCADE an der Gilde --
        // sie hier noch einmal von Hand zu loeschen waere eine zweite
        // Stelle, die beim naechsten Schemaschritt vergessen wird.
        sqlx::query("DELETE FROM guilds WHERE id = $1")
            .bind(to_db(id))
            .execute(&self.pool)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        Ok(guild)
    }

    async fn remove_member(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<(), Error> {
        sqlx::query("DELETE FROM guild_members WHERE guild_id = $1 AND user_id = $2")
            .bind(to_db(guild_id))
            .bind(to_db(user_id))
            .execute(&self.pool)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        Ok(())
    }

    async fn members(&self, guild_id: Snowflake) -> Result<Vec<GuildMember>, Error> {
        let rows = sqlx::query(&format!(
            "{SELECT_MEMBER} WHERE guild_id = $1 ORDER BY user_id"
        ))
        .bind(to_db(guild_id))
        .fetch_all(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        rows.iter().map(member_from_row).collect()
    }
}

/// Kanaele in PostgreSQL.
#[derive(Debug, Clone)]
pub struct PgChannelStore {
    pool: PgPool,
}

impl PgChannelStore {
    /// Baut den Speicher um einen Pool.
    #[must_use]
    pub const fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Liest einen Kanal aus einer Zeile.
fn channel_from_row(row: &PgRow) -> Result<Channel, Error> {
    let lesefehler = |e: sqlx::Error| Error::internal(format!("channels-Zeile: {e}"));
    let kind: i16 = row.try_get("kind").map_err(lesefehler)?;
    let parent_id: Option<i64> = row.try_get("parent_id").map_err(lesefehler)?;
    Ok(Channel {
        id: from_db(row.try_get("id").map_err(lesefehler)?),
        guild_id: from_db(row.try_get("guild_id").map_err(lesefehler)?),
        kind: ChannelKind::from_db(kind)?,
        name: row.try_get("name").map_err(lesefehler)?,
        topic: row.try_get("topic").map_err(lesefehler)?,
        parent_id: parent_id.map(from_db),
        position: row.try_get("position").map_err(lesefehler)?,
    })
}

/// Der gemeinsame Anfang aller Kanalabfragen.
const SELECT_CHANNEL: &str =
    "SELECT id, guild_id, kind, name, topic, parent_id, position FROM channels";

#[async_trait]
impl ChannelStore for PgChannelStore {
    async fn insert(&self, channel: Channel) -> Result<(), Error> {
        let parent = channel.parent_id.map(to_db);
        sqlx::query(
            "INSERT INTO channels (id, guild_id, kind, name, topic, parent_id, position)\
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(to_db(channel.id))
        .bind(to_db(channel.guild_id))
        .bind(channel.kind.as_db())
        .bind(&channel.name)
        .bind(&channel.topic)
        .bind(parent.as_ref())
        .bind(channel.position)
        .execute(&self.pool)
        .await
        .map_err(|e| db_error(e, "Kanal existiert schon"))?;
        Ok(())
    }

    async fn by_id(&self, id: Snowflake) -> Result<Option<Channel>, Error> {
        let row = sqlx::query(&format!("{SELECT_CHANNEL} WHERE id = $1"))
            .bind(to_db(id))
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        row.as_ref().map(channel_from_row).transpose()
    }

    async fn for_guild(&self, guild_id: Snowflake) -> Result<Vec<Channel>, Error> {
        // Dieselbe Ordnung wie der Index channels_guild_position_idx; die ID
        // entscheidet bei Gleichstand, damit die Liste stabil bleibt.
        let rows = sqlx::query(&format!(
            "{SELECT_CHANNEL} WHERE guild_id = $1 ORDER BY position, id"
        ))
        .bind(to_db(guild_id))
        .fetch_all(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        rows.iter().map(channel_from_row).collect()
    }

    async fn update(
        &self,
        id: Snowflake,
        name: &str,
        topic: &str,
        position: i32,
        parent_id: Option<Snowflake>,
    ) -> Result<Channel, Error> {
        let parent = parent_id.map(to_db);
        sqlx::query(
            "UPDATE channels SET name = $1, topic = $2, position = $3, parent_id = $4 WHERE id = $5",
        )
        .bind(name)
        .bind(topic)
        .bind(position)
        .bind(parent.as_ref())
        .bind(to_db(id))
        .execute(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        self.by_id(id)
            .await?
            .ok_or_else(|| Error::not_found("Kanal"))
    }

    async fn delete(&self, id: Snowflake) -> Result<Channel, Error> {
        let channel = self
            .by_id(id)
            .await?
            .ok_or_else(|| Error::not_found("Kanal"))?;

        // Die Nachrichten des Kanals gehen ueber ON DELETE CASCADE mit,
        // siehe 0002_guilds.sql. Zuruecklesen muss der Kanal trotzdem
        // vorher, weil der Aufrufer ihn fuer das Ereignis braucht.
        sqlx::query("DELETE FROM channels WHERE id = $1")
            .bind(to_db(id))
            .execute(&self.pool)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        Ok(channel)
    }
}

/// Nachrichten in PostgreSQL.
#[derive(Debug, Clone)]
pub struct PgMessageStore {
    pool: PgPool,
}

impl PgMessageStore {
    /// Baut den Speicher um einen Pool.
    #[must_use]
    pub const fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Die Nachricht zu einer Client-Kennung, falls es sie gibt.
    async fn by_nonce(
        &self,
        channel_id: Snowflake,
        author_id: Snowflake,
        nonce: &str,
    ) -> Result<Option<Message>, Error> {
        let row = sqlx::query(&format!(
            "{SELECT_MESSAGE} WHERE channel_id = $1 AND author_id = $2 AND nonce = $3"
        ))
        .bind(to_db(channel_id))
        .bind(to_db(author_id))
        .bind(nonce)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        row.as_ref().map(message_from_row).transpose()
    }
}

/// Liest eine Nachricht aus einer Zeile.
fn message_from_row(row: &PgRow) -> Result<Message, Error> {
    let lesefehler = |e: sqlx::Error| Error::internal(format!("messages-Zeile: {e}"));
    let nonce: Option<String> = row.try_get("nonce").map_err(lesefehler)?;
    Ok(Message {
        id: from_db(row.try_get("id").map_err(lesefehler)?),
        channel_id: from_db(row.try_get("channel_id").map_err(lesefehler)?),
        guild_id: from_db(row.try_get("guild_id").map_err(lesefehler)?),
        author_id: from_db(row.try_get("author_id").map_err(lesefehler)?),
        content: row.try_get("content").map_err(lesefehler)?,
        // NULL in der Spalte, leer im Modell: eine Nachricht ohne Kennung
        // braucht keine Deduplizierung, und NULL darf im Teilindex beliebig
        // oft vorkommen.
        nonce: nonce.unwrap_or_default(),
    })
}

/// Der gemeinsame Anfang aller Nachrichtenabfragen.
const SELECT_MESSAGE: &str =
    "SELECT id, channel_id, guild_id, author_id, content, nonce FROM messages";

#[async_trait]
impl MessageStore for PgMessageStore {
    async fn insert(&self, message: Message) -> Result<Message, Error> {
        let nonce = (!message.nonce.is_empty()).then(|| message.nonce.clone());

        // Vorpruefung nur fuer den haeufigen Fall: der Client wiederholt,
        // weil seine Antwort verloren ging. Verbindlich ist der Teilindex,
        // der auch dann greift, wenn zwei Versuche gleichzeitig durchlaufen.
        if let Some(ref n) = nonce {
            if let Some(vorhanden) = self
                .by_nonce(message.channel_id, message.author_id, n)
                .await?
            {
                return Ok(vorhanden);
            }
        }

        let res = sqlx::query(
            "INSERT INTO messages (id, channel_id, guild_id, author_id, content, nonce)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(to_db(message.id))
        .bind(to_db(message.channel_id))
        .bind(to_db(message.guild_id))
        .bind(to_db(message.author_id))
        .bind(&message.content)
        .bind(nonce.as_deref())
        .execute(&self.pool)
        .await;

        match res {
            Ok(_) => Ok(message),
            Err(e) => {
                // Genau eine Verletzung ist hier erwartbar und harmlos: der
                // Teilindex auf die Kennung. Alles andere — eine doppelte
                // Snowflake etwa — ist ein Konflikt, der gemeldet werden
                // muss, und darf nicht als "war schon da" durchgehen.
                let doppelte_kennung = matches!(&e, sqlx::Error::Database(db)
                    if db.constraint() == Some(NONCE_INDEX));
                if doppelte_kennung {
                    if let Some(ref n) = nonce {
                        tracing::debug!(
                            channel_id = %message.channel_id,
                            "Nachricht mit derselben Kennung lief gleichzeitig durch",
                        );
                        if let Some(vorhanden) = self
                            .by_nonce(message.channel_id, message.author_id, n)
                            .await?
                        {
                            return Ok(vorhanden);
                        }
                    }
                }
                Err(db_error(e, "Nachricht existiert schon"))
            }
        }
    }

    async fn by_id(&self, id: Snowflake) -> Result<Option<Message>, Error> {
        let row = sqlx::query(&format!("{SELECT_MESSAGE} WHERE id = $1"))
            .bind(to_db(id))
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        row.as_ref().map(message_from_row).transpose()
    }

    async fn page(&self, channel_id: Snowflake, page: Page) -> Result<Vec<Message>, Error> {
        let limit = i64::from(page.limit);

        // Zwei Abfragen statt einer mit Platzhaltern fuer die Grenzen: die
        // Richtung des ORDER BY unterscheidet sich, und davon haengt ab, ob
        // der Index von vorn oder von hinten gelesen wird. Ein
        // `ORDER BY CASE ...` verliert genau das.
        let rows = if let Some(after) = page.after {
            // Die aeltesten hinter der Grenze — der Nachholpfad nach einem
            // Verbindungsabbruch. Erst aufsteigend lesen, damit das Limit
            // die richtige Seite abschneidet, dann in die uebliche Ordnung
            // drehen.
            let mut rows = sqlx::query(&format!(
                "{SELECT_MESSAGE} WHERE channel_id = $1 AND id > $2 ORDER BY id LIMIT $3"
            ))
            .bind(to_db(channel_id))
            .bind(to_db(after))
            .bind(limit)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;
            rows.reverse();
            rows
        } else {
            // Ohne Grenze die neuesten, mit `before` die neuesten davor. Der
            // Platzhalter nimmt dann die groesste Snowflake, sodass beide
            // Faelle dieselbe Abfrage und denselben Plan benutzen.
            let grenze = page.before.map_or(i64::MAX, to_db);
            sqlx::query(&format!(
                "{SELECT_MESSAGE} WHERE channel_id = $1 AND id < $2 ORDER BY id DESC LIMIT $3"
            ))
            .bind(to_db(channel_id))
            .bind(grenze)
            .bind(limit)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?
        };

        rows.iter().map(message_from_row).collect()
    }

    async fn delete_for_channel(&self, channel_id: Snowflake) -> Result<u64, Error> {
        let row = sqlx::query("SELECT COUNT(*) AS cnt FROM messages WHERE channel_id = $1")
            .bind(to_db(channel_id))
            .fetch_one(&self.pool)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        let count: i64 = row
            .try_get("cnt")
            .map_err(|e| Error::internal(format!("messages-Zeile: {e}")))?;

        sqlx::query("DELETE FROM messages WHERE channel_id = $1")
            .bind(to_db(channel_id))
            .execute(&self.pool)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        Ok(count as u64)
    }
}

/// Rollen und ihre Zuweisungen in PostgreSQL.
#[derive(Debug, Clone)]
pub struct PgRoleStore {
    pool: PgPool,
}

impl PgRoleStore {
    /// Baut den Speicher um einen Pool.
    #[must_use]
    pub const fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Kanal-Ueberschreibungen in PostgreSQL.
#[derive(Debug, Clone)]
pub struct PgOverwriteStore {
    pool: PgPool,
}

impl PgOverwriteStore {
    /// Baut den Speicher um einen Pool.
    #[must_use]
    pub const fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Ein Rechtefeld fuer die `bigint`-Spalte.
///
/// Vorzeichenbehaftet, wie bei den Snowflakes, und aus demselben Grund
/// unbedenklich: das Vorzeichenbit ist Bit 63, und `Permissions` belegt 18
/// davon. Wer das Feld jemals bis dorthin wachsen laesst, braucht eine
/// zweite Spalte — nicht einen anderen Umgang mit dieser.
#[allow(clippy::cast_possible_wrap)]
const fn perms_to_db(perms: Permissions) -> i64 {
    perms.bits() as i64
}

/// Ein Rechtefeld aus der Datenbank; unbekannte Bits fallen weg.
///
/// Das Abschneiden ist hier wichtiger als beim Schreiben: in dieser Zeile
/// kann ein Bit stehen, das eine neuere Fassung gesetzt hat, und ein Recht,
/// das dieser Prozess nicht kennt, darf er nicht weitergeben.
#[allow(clippy::cast_sign_loss)]
const fn perms_from_db(raw: i64) -> Permissions {
    Permissions::from_bits_truncate(raw as u64)
}

/// Eine Farbe fuer die `int`-Spalte.
///
/// # Fehler
///
/// [`Error::Internal`], wenn der Wert nicht in `int` passt. Das kann nur ein
/// Aufrufer bauen, der `model::check_color` uebergangen hat; abgeschnitten
/// wuerde es eine andere Farbe speichern als die verlangte, und das faellt
/// niemandem auf.
fn color_to_db(color: u32) -> Result<i32, Error> {
    i32::try_from(color)
        .map_err(|_| Error::internal(format!("Farbe {color:#x} passt nicht in die int-Spalte")))
}

/// Eine Farbe aus der Datenbank.
///
/// Ein negativer Wert kann nur von ausserhalb dieses Codes kommen und wird zu
/// 0 — "keine Farbe" ist die harmlose Lesart, eine erfundene ist es nicht.
fn color_from_db(raw: i32) -> u32 {
    u32::try_from(raw).unwrap_or(0)
}

/// Liest eine Rolle aus einer Zeile.
fn role_from_row(row: &PgRow) -> Result<Role, Error> {
    let lesefehler = |e: sqlx::Error| Error::internal(format!("roles-Zeile: {e}"));
    let color: i32 = row.try_get("color").map_err(lesefehler)?;
    let permissions: i64 = row.try_get("permissions").map_err(lesefehler)?;
    Ok(Role {
        id: from_db(row.try_get("id").map_err(lesefehler)?),
        guild_id: from_db(row.try_get("guild_id").map_err(lesefehler)?),
        name: row.try_get("name").map_err(lesefehler)?,
        color: color_from_db(color),
        position: row.try_get("position").map_err(lesefehler)?,
        permissions: perms_from_db(permissions),
    })
}

/// Der gemeinsame Anfang aller Rollenabfragen.
const SELECT_ROLE: &str = "SELECT id, guild_id, name, color, position, permissions FROM roles";

#[async_trait]
impl RoleStore for PgRoleStore {
    async fn insert(&self, role: Role) -> Result<(), Error> {
        sqlx::query(
            "INSERT INTO roles (id, guild_id, name, color, position, permissions)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(to_db(role.id))
        .bind(to_db(role.guild_id))
        .bind(&role.name)
        .bind(color_to_db(role.color)?)
        .bind(role.position)
        .bind(perms_to_db(role.permissions))
        .execute(&self.pool)
        .await
        .map_err(|e| db_error(e, "Rolle existiert schon"))?;
        Ok(())
    }

    async fn by_id(&self, guild_id: Snowflake, id: Snowflake) -> Result<Option<Role>, Error> {
        let row = sqlx::query(&format!("{SELECT_ROLE} WHERE guild_id = $1 AND id = $2"))
            .bind(to_db(guild_id))
            .bind(to_db(id))
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        row.as_ref().map(role_from_row).transpose()
    }

    async fn for_guild(&self, guild_id: Snowflake) -> Result<Vec<Role>, Error> {
        // Dieselbe Ordnung wie der Index roles_guild_idx; die ID entscheidet
        // bei gleicher Position, damit die Liste stabil bleibt.
        let rows = sqlx::query(&format!(
            "{SELECT_ROLE} WHERE guild_id = $1 ORDER BY position, id"
        ))
        .bind(to_db(guild_id))
        .fetch_all(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        rows.iter().map(role_from_row).collect()
    }

    async fn update(&self, role: Role) -> Result<(), Error> {
        let res = sqlx::query(
            "UPDATE roles SET name = $3, color = $4, position = $5, permissions = $6
             WHERE guild_id = $1 AND id = $2",
        )
        .bind(to_db(role.guild_id))
        .bind(to_db(role.id))
        .bind(&role.name)
        .bind(color_to_db(role.color)?)
        .bind(role.position)
        .bind(perms_to_db(role.permissions))
        .execute(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        if res.rows_affected() == 0 {
            return Err(Error::not_found("Rolle"));
        }
        Ok(())
    }

    async fn delete(&self, guild_id: Snowflake, id: Snowflake) -> Result<bool, Error> {
        // Die Zuweisungen gehen mit, ohne dass hier etwas dazu stuende: das
        // traegt ON DELETE CASCADE am Fremdschluessel von member_roles. Die
        // Kanal-Ueberschreibungen dieser Rolle gehen **nicht** mit — siehe
        // den Kommentar an channel_overwrites in 0007_rollen.sql.
        let res = sqlx::query("DELETE FROM roles WHERE guild_id = $1 AND id = $2")
            .bind(to_db(guild_id))
            .bind(to_db(id))
            .execute(&self.pool)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        Ok(res.rows_affected() > 0)
    }

    async fn set_positions(
        &self,
        guild_id: Snowflake,
        positions: &[(Snowflake, i32)],
    ) -> Result<(), Error> {
        if positions.is_empty() {
            return Ok(());
        }

        let ids: Vec<i64> = positions.iter().map(|(id, _)| to_db(*id)).collect();
        let werte: Vec<i32> = positions.iter().map(|(_, pos)| *pos).collect();

        // Ein einziges UPDATE ueber zwei entpackte Felder statt einer Schleife
        // in einer Transaktion: eine Anweisung ist atomar, ohne dass dieser
        // Speicher eine Transaktion aufmachen und wieder zumachen muesste —
        // und niemand kann einen Zwischenzustand lesen, in dem zwei Rollen
        // dieselbe Position haben.
        //
        // `guild_id` in der Bedingung ist die Absicherung: eine fremde
        // Rollen-ID in der Liste traefe sonst eine Rolle in einem anderen
        // Server.
        // Die Spalte heisst `pos` und nicht `position`: POSITION ist in
        // PostgreSQL ein Schluesselwort (die Funktion `position(x in y)`),
        // und ob es als Spaltenname einer Alias-Liste durchgeht, haengt an
        // der Grammatik-Kategorie. Hier gibt es keine Datenbank, gegen die
        // sich das pruefen liesse, und ein Name ohne diese Frage kostet
        // nichts.
        sqlx::query(
            "UPDATE roles SET position = v.pos
             FROM unnest($2::bigint[], $3::int[]) AS v(id, pos)
             WHERE roles.id = v.id AND roles.guild_id = $1",
        )
        .bind(to_db(guild_id))
        .bind(&ids)
        .bind(&werte)
        .execute(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        Ok(())
    }

    async fn assign(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        role_id: Snowflake,
    ) -> Result<(), Error> {
        // ON CONFLICT DO NOTHING macht die Zusage idempotent, ohne vorher zu
        // lesen — dasselbe Muster wie beim Beitritt.
        //
        // Fehlt die Mitgliedschaft oder die Rolle, kommt hier 23503 und
        // daraus ein 500. Beides prueft der Dienst vorher, und wenn es
        // zwischen Pruefung und Schreiben verschwindet, ist das ein Wettlauf
        // und keine Eingabe, die der Aufrufer beheben koennte.
        sqlx::query(
            "INSERT INTO member_roles (guild_id, user_id, role_id) VALUES ($1, $2, $3)
             ON CONFLICT (guild_id, user_id, role_id) DO NOTHING",
        )
        .bind(to_db(guild_id))
        .bind(to_db(user_id))
        .bind(to_db(role_id))
        .execute(&self.pool)
        .await
        .map_err(|e| db_error(e, "Rollenzuweisung existiert schon"))?;
        Ok(())
    }

    async fn unassign(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        role_id: Snowflake,
    ) -> Result<bool, Error> {
        let res = sqlx::query(
            "DELETE FROM member_roles WHERE guild_id = $1 AND user_id = $2 AND role_id = $3",
        )
        .bind(to_db(guild_id))
        .bind(to_db(user_id))
        .bind(to_db(role_id))
        .execute(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        Ok(res.rows_affected() > 0)
    }

    async fn of_member(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<Vec<Role>, Error> {
        // `r.id <> r.guild_id` haelt @everyone heraus. Die Standardrolle hat
        // keine Zeile in member_roles; stuende dort doch eine — aus einem
        // Werkzeug, einer spaeteren Nachlaessigkeit —, waere sie in dieser
        // Liste eine zusaetzliche Rolle, und die Auswertung zaehlte sie
        // zweimal.
        let rows = sqlx::query(
            "SELECT r.id, r.guild_id, r.name, r.color, r.position, r.permissions
             FROM member_roles mr
             JOIN roles r ON r.id = mr.role_id
             WHERE mr.guild_id = $1 AND mr.user_id = $2 AND r.id <> r.guild_id
             ORDER BY r.position, r.id",
        )
        .bind(to_db(guild_id))
        .bind(to_db(user_id))
        .fetch_all(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        rows.iter().map(role_from_row).collect()
    }

    async fn assignments(&self, guild_id: Snowflake) -> Result<Vec<(Snowflake, Snowflake)>, Error> {
        let rows = sqlx::query(
            "SELECT user_id, role_id FROM member_roles
             WHERE guild_id = $1 ORDER BY user_id, role_id",
        )
        .bind(to_db(guild_id))
        .fetch_all(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        rows.iter()
            .map(|row| {
                let lesefehler = |e: sqlx::Error| Error::internal(format!("member_roles: {e}"));
                let user_id: i64 = row.try_get("user_id").map_err(lesefehler)?;
                let role_id: i64 = row.try_get("role_id").map_err(lesefehler)?;
                Ok((from_db(user_id), from_db(role_id)))
            })
            .collect()
    }
}

/// Liest eine Ueberschreibung aus einer Zeile.
fn overwrite_from_row(row: &PgRow) -> Result<Overwrite, Error> {
    let lesefehler = |e: sqlx::Error| Error::internal(format!("channel_overwrites-Zeile: {e}"));
    let kind: i16 = row.try_get("kind").map_err(lesefehler)?;
    let allow: i64 = row.try_get("allow").map_err(lesefehler)?;
    let deny: i64 = row.try_get("deny").map_err(lesefehler)?;
    Ok(Overwrite {
        channel_id: from_db(row.try_get("channel_id").map_err(lesefehler)?),
        kind: OverwriteKind::from_db(kind)?,
        target_id: from_db(row.try_get("target_id").map_err(lesefehler)?),
        allow: perms_from_db(allow),
        deny: perms_from_db(deny),
    })
}

#[async_trait]
impl OverwriteStore for PgOverwriteStore {
    async fn put(&self, overwrite: Overwrite) -> Result<(), Error> {
        // Anlegen und Ersetzen in einer Anweisung. Ein vorheriges SELECT
        // haette dasselbe Wettlaufproblem wie beim Beitritt: zwei
        // gleichzeitige Aufrufe, und der zweite bekaeme 23505 statt einer
        // Ueberschreibung.
        sqlx::query(
            "INSERT INTO channel_overwrites (channel_id, kind, target_id, allow, deny)
             VALUES ($1, $2, $3, $4, $5)
             ON CONFLICT (channel_id, kind, target_id)
             DO UPDATE SET allow = EXCLUDED.allow, deny = EXCLUDED.deny",
        )
        .bind(to_db(overwrite.channel_id))
        .bind(overwrite.kind.as_db())
        .bind(to_db(overwrite.target_id))
        .bind(perms_to_db(overwrite.allow))
        .bind(perms_to_db(overwrite.deny))
        .execute(&self.pool)
        .await
        .map_err(|e| db_error(e, "Ueberschreibung existiert schon"))?;
        Ok(())
    }

    async fn delete(
        &self,
        channel_id: Snowflake,
        kind: OverwriteKind,
        target_id: Snowflake,
    ) -> Result<bool, Error> {
        let res = sqlx::query(
            "DELETE FROM channel_overwrites
             WHERE channel_id = $1 AND kind = $2 AND target_id = $3",
        )
        .bind(to_db(channel_id))
        .bind(kind.as_db())
        .bind(to_db(target_id))
        .execute(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        Ok(res.rows_affected() > 0)
    }

    async fn for_channel(&self, channel_id: Snowflake) -> Result<Vec<Overwrite>, Error> {
        // Nach Art und Ziel geordnet. Nicht, weil die Auswertung das
        // braeuchte — die sucht sich ihre Zeilen selbst —, sondern damit
        // zwei Aufrufe dieselbe Liste liefern und ein Vergleich im Test
        // etwas bedeutet.
        let rows = sqlx::query(
            "SELECT channel_id, kind, target_id, allow, deny FROM channel_overwrites
             WHERE channel_id = $1 ORDER BY kind, target_id",
        )
        .bind(to_db(channel_id))
        .fetch_all(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        rows.iter().map(overwrite_from_row).collect()
    }

    async fn delete_for_target(
        &self,
        guild_id: Snowflake,
        kind: OverwriteKind,
        target_id: Snowflake,
    ) -> Result<u64, Error> {
        // Ueber channels verbunden, weil channel_overwrites keine
        // Gildenspalte hat. Eine zu fuehren waere eine zweite Quelle fuer
        // dieselbe Tatsache — welcher Kanal zu welcher Gilde gehoert, steht
        // in channels.
        let res = sqlx::query(
            "DELETE FROM channel_overwrites o
             USING channels c
             WHERE o.channel_id = c.id AND c.guild_id = $1
               AND o.kind = $2 AND o.target_id = $3",
        )
        .bind(to_db(guild_id))
        .bind(kind.as_db())
        .bind(to_db(target_id))
        .execute(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        Ok(res.rows_affected())
    }
}
