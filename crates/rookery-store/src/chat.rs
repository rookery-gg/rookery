//! Gilden, Kanaele, Nachrichten und Freundschaften in PostgreSQL.

use async_trait::async_trait;
use rookery_chat::model::{
    Channel, ChannelKind, ChannelSettings, Guild, GuildMember, Message, Page,
};
use rookery_chat::relationship::{Relationship, RelationshipState};
use rookery_chat::store::{ChannelStore, GuildStore, MessageStore, RelationshipStore};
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

    /// Haengt die Teilnehmer an einen gelesenen Kanal.
    ///
    /// Nur fuer Kanaele **ohne** Server: ein Server-Kanal hat keine eigenen
    /// Teilnehmer, und die zweite Abfrage waere eine Datenbankrunde fuer
    /// eine garantiert leere Liste.
    async fn teilnehmer_dazu(&self, channel: Channel) -> Result<Channel, Error> {
        if channel.guild_id.is_some() {
            return Ok(channel);
        }
        let recipients = self.recipients(channel.id).await?;
        Ok(Channel {
            recipients,
            ..channel
        })
    }
}

/// Liest einen Kanal aus einer Zeile.
///
/// `recipients` bleibt **leer**. Die Teilnehmer kommen in einer zweiten
/// Abfrage und nur fuer Kanaele ohne Server, siehe
/// [`PgChannelStore::teilnehmer_dazu`]. Mit einem `JOIN` auf
/// `channel_recipients` in derselben Abfrage brauchte jeder Kanal eine Zeile
/// je Teilnehmer, die hier wieder zusammengefaltet werden muesste — und die
/// Kanalliste eines Servers, der eine Lesepfad, der bei jedem Oeffnen laeuft,
/// braucht die Teilnehmer nie.
///
/// Das ist gleichzeitig die eine Stelle, an der aus einem `NULL` in der
/// Spalte ein `None` im Modell wird: `Option<i64>` statt `i64`. Eine zweite
/// Umrechnungsstelle waere genau der Weg, auf dem eine Server-ID
/// stillschweigend auf 0 laeuft.
fn channel_from_row(row: &PgRow) -> Result<Channel, Error> {
    let lesefehler = |e: sqlx::Error| Error::internal(format!("channels-Zeile: {e}"));
    let kind: i16 = row.try_get("kind").map_err(lesefehler)?;
    let guild_id: Option<i64> = row.try_get("guild_id").map_err(lesefehler)?;
    let parent_id: Option<i64> = row.try_get("parent_id").map_err(lesefehler)?;
    Ok(Channel {
        id: from_db(row.try_get("id").map_err(lesefehler)?),
        guild_id: guild_id.map(from_db),
        kind: ChannelKind::from_db(kind)?,
        name: row.try_get("name").map_err(lesefehler)?,
        topic: row.try_get("topic").map_err(lesefehler)?,
        parent_id: parent_id.map(from_db),
        position: row.try_get("position").map_err(lesefehler)?,
        recipients: Vec::new(),
    })
}

/// Der gemeinsame Anfang aller Kanalabfragen.
const SELECT_CHANNEL: &str =
    "SELECT id, guild_id, kind, name, topic, parent_id, position FROM channels";

#[async_trait]
impl ChannelStore for PgChannelStore {
    async fn insert(&self, channel: Channel) -> Result<(), Error> {
        let parent = channel.parent_id.map(to_db);
        let guild = channel.guild_id.map(to_db);

        // In einer Transaktion, weil die Teilnehmer mitgehen: ein Kanal ohne
        // Server **und** ohne Teilnehmer ist fuer niemanden zugaenglich —
        // `channel_access` wuerde jedem 404 geben, der Kanal waere eine Zeile
        // ohne Weg zu ihr. Zwei Aufrufe nacheinander koennen genau dazwischen
        // abbrechen.
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        sqlx::query(
            "INSERT INTO channels (id, guild_id, kind, name, topic, parent_id, position)\
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(to_db(channel.id))
        .bind(guild.as_ref())
        .bind(channel.kind.as_db())
        .bind(&channel.name)
        .bind(&channel.topic)
        .bind(parent.as_ref())
        .bind(channel.position)
        .execute(&mut *tx)
        .await
        .map_err(|e| db_error(e, "Kanal existiert schon"))?;

        for teilnehmer in &channel.recipients {
            sqlx::query(
                "INSERT INTO channel_recipients (channel_id, user_id) VALUES ($1, $2)
                 ON CONFLICT (channel_id, user_id) DO NOTHING",
            )
            .bind(to_db(channel.id))
            .bind(to_db(*teilnehmer))
            .execute(&mut *tx)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        }

        tx.commit()
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        Ok(())
    }

    async fn by_id(&self, id: Snowflake) -> Result<Option<Channel>, Error> {
        let row = sqlx::query(&format!("{SELECT_CHANNEL} WHERE id = $1"))
            .bind(to_db(id))
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        let Some(channel) = row.as_ref().map(channel_from_row).transpose()? else {
            return Ok(None);
        };
        self.teilnehmer_dazu(channel).await.map(Some)
    }

    async fn for_guild(&self, guild_id: Snowflake) -> Result<Vec<Channel>, Error> {
        // Dieselbe Ordnung wie der Index channels_guild_position_idx; die ID
        // entscheidet bei Gleichstand, damit die Liste stabil bleibt.
        //
        // `guild_id = $1` schliesst Kanaele ohne Server von selbst aus: in
        // SQL ist `NULL = irgendwas` nicht wahr, sondern unbekannt. Darauf
        // zu bauen waere trotzdem stillschweigend — hier steht, dass es
        // Absicht ist.
        let rows = sqlx::query(&format!(
            "{SELECT_CHANNEL} WHERE guild_id = $1 ORDER BY position, id"
        ))
        .bind(to_db(guild_id))
        .fetch_all(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        // Ohne `teilnehmer_dazu`: jeder Kanal hier hat einen Server und
        // damit keine eigenen Teilnehmer.
        rows.iter().map(channel_from_row).collect()
    }

    async fn recipients(&self, channel_id: Snowflake) -> Result<Vec<Snowflake>, Error> {
        let rows = sqlx::query(
            "SELECT user_id FROM channel_recipients WHERE channel_id = $1 ORDER BY user_id",
        )
        .bind(to_db(channel_id))
        .fetch_all(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        rows.iter()
            .map(|row| {
                row.try_get("user_id")
                    .map(from_db)
                    .map_err(|e| Error::internal(format!("channel_recipients-Zeile: {e}")))
            })
            .collect()
    }

    async fn is_recipient(&self, channel_id: Snowflake, user_id: Snowflake) -> Result<bool, Error> {
        // `EXISTS` und nicht `COUNT(*)`: gefragt ist, ob es die Zeile gibt,
        // und der Primaerschluessel beantwortet das mit einem Blick.
        let row = sqlx::query(
            "SELECT EXISTS (
                 SELECT 1 FROM channel_recipients WHERE channel_id = $1 AND user_id = $2
             ) AS dabei",
        )
        .bind(to_db(channel_id))
        .bind(to_db(user_id))
        .fetch_one(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        row.try_get("dabei")
            .map_err(|e| Error::internal(format!("channel_recipients-Zeile: {e}")))
    }

    async fn add_recipient(&self, channel_id: Snowflake, user_id: Snowflake) -> Result<(), Error> {
        // ON CONFLICT DO NOTHING statt eines vorherigen SELECT, aus demselben
        // Grund wie bei `GuildStore::add_member`: zwei gleichzeitige Aufrufe
        // wuerden sich sonst zwischen Pruefen und Schreiben ueberholen, und
        // der zweite bekaeme 23505 statt einer Teilnahme.
        sqlx::query(
            "INSERT INTO channel_recipients (channel_id, user_id) VALUES ($1, $2)
             ON CONFLICT (channel_id, user_id) DO NOTHING",
        )
        .bind(to_db(channel_id))
        .bind(to_db(user_id))
        .execute(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        Ok(())
    }

    async fn remove_recipient(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<(), Error> {
        sqlx::query("DELETE FROM channel_recipients WHERE channel_id = $1 AND user_id = $2")
            .bind(to_db(channel_id))
            .bind(to_db(user_id))
            .execute(&self.pool)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        Ok(())
    }

    async fn dm_for_user(&self, user_id: Snowflake) -> Result<Vec<Channel>, Error> {
        // `guild_id IS NULL` steht ausdruecklich dabei, obwohl fuer
        // Server-Kanaele keine Teilnehmerzeilen geschrieben werden: die
        // Zusage dieser Methode ist "Kanaele ohne Server", und sie soll
        // nicht daran haengen, dass eine andere Stelle sich benimmt.
        let rows = sqlx::query(&format!(
            "{SELECT_CHANNEL} WHERE guild_id IS NULL AND id IN (
                 SELECT channel_id FROM channel_recipients WHERE user_id = $1
             ) ORDER BY id"
        ))
        .bind(to_db(user_id))
        .fetch_all(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        let mut gefunden = Vec::with_capacity(rows.len());
        for row in &rows {
            gefunden.push(self.teilnehmer_dazu(channel_from_row(row)?).await?);
        }
        Ok(gefunden)
    }

    async fn find_dm(&self, a: Snowflake, b: Snowflake) -> Result<Option<Channel>, Error> {
        // „Genau diese zwei" ist eine Mengengleichheit und nicht zwei
        // `EXISTS`: mit zwei `EXISTS` allein wuerde auch ein Gruppen-Kanal
        // passen, in dem beide nur zufaellig dabei sind. Darum kommt die
        // Zahl der Teilnehmer dazu — zwei Zeilen, in denen `a` und `b`
        // vorkommen, und `a` ungleich `b` wegen des Primaerschluessels:
        // damit ist die Menge genau {a, b}. Die Art steht zusaetzlich dabei,
        // denn ein Gruppen-Kanal mit genau zwei Teilnehmern ist trotzdem
        // kein 1:1-Kanal.
        //
        // Ausgeschrieben als `EXISTS` und `COUNT` je Kanal und **nicht** als
        // ein `GROUP BY channel_id HAVING …` ueber die ganze Tabelle: das
        // waere beim Oeffnen jeder Direktnachricht ein Gruppieren ueber alle
        // Teilnehmerzeilen des Servers. So faengt der Index
        // `channel_recipients_user_idx` die Suche bei den Kanaelen von `a`
        // ab, und das sind bei einem Nutzer wenige.
        let row = sqlx::query(&format!(
            "{SELECT_CHANNEL} WHERE guild_id IS NULL AND kind = $3
                 AND id IN (
                     SELECT channel_id FROM channel_recipients WHERE user_id = $1
                     INTERSECT
                     SELECT channel_id FROM channel_recipients WHERE user_id = $2
                 )
                 AND (
                     SELECT COUNT(*) FROM channel_recipients
                     WHERE channel_id = channels.id
                 ) = 2"
        ))
        .bind(to_db(a))
        .bind(to_db(b))
        .bind(ChannelKind::Dm.as_db())
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        let Some(channel) = row.as_ref().map(channel_from_row).transpose()? else {
            return Ok(None);
        };
        self.teilnehmer_dazu(channel).await.map(Some)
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

    async fn set_muted(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
        muted: bool,
    ) -> Result<ChannelSettings, Error> {
        // ON CONFLICT DO UPDATE und nicht erst ein SELECT: der Dienst ruft
        // das auch dann, wenn eine Zeile schon dasteht, und zwei
        // gleichzeitige Aufrufe wuerden sich sonst zwischen Pruefen und
        // Schreiben ueberholen -- der zweite bekaeme 23505 statt einer
        // Einstellung. Dieselbe Form wie `GuildStore::add_member` und
        // `RelationshipStore::request`.
        //
        // `RETURNING` statt eines Zuruecklesens: die Zeile ist drei Felder
        // breit, und eine zweite Abfrage dafuer waere eine Datenbankrunde
        // fuer etwas, das die erste schon in der Hand hat.
        let row = sqlx::query(
            "INSERT INTO channel_settings (user_id, channel_id, muted) VALUES ($1, $2, $3)
             ON CONFLICT (user_id, channel_id) DO UPDATE SET muted = $3
             RETURNING user_id, channel_id, muted",
        )
        .bind(to_db(user_id))
        .bind(to_db(channel_id))
        .bind(muted)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        settings_from_row(&row)
    }

    async fn muted_channels(&self, user_id: Snowflake) -> Result<Vec<Snowflake>, Error> {
        // Nur die stummen: eine Zeile mit `muted = false` sagt dasselbe wie
        // keine Zeile. Die Ordnung ist die des Primaerschluessels, und der
        // traegt diese Leserichtung -- siehe den Kopf der Tabelle in
        // 0009_pins_und_stumm.sql.
        let rows = sqlx::query(
            "SELECT channel_id FROM channel_settings
             WHERE user_id = $1 AND muted ORDER BY channel_id",
        )
        .bind(to_db(user_id))
        .fetch_all(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        rows.iter()
            .map(|row| {
                row.try_get("channel_id")
                    .map(from_db)
                    .map_err(|e| Error::internal(format!("channel_settings-Zeile: {e}")))
            })
            .collect()
    }

    async fn settings(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<ChannelSettings, Error> {
        let row = sqlx::query(
            "SELECT user_id, channel_id, muted FROM channel_settings
             WHERE user_id = $1 AND channel_id = $2",
        )
        .bind(to_db(user_id))
        .bind(to_db(channel_id))
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        // Keine Zeile heisst "nicht stummgeschaltet" und nicht "unbekannt" --
        // die Begruendung steht an `ChannelSettings::vorgabe`.
        match row.as_ref() {
            Some(row) => settings_from_row(row),
            None => Ok(ChannelSettings::vorgabe(user_id, channel_id)),
        }
    }
}

/// Liest eine Kanaleinstellung aus einer Zeile.
fn settings_from_row(row: &PgRow) -> Result<ChannelSettings, Error> {
    let lesefehler = |e: sqlx::Error| Error::internal(format!("channel_settings-Zeile: {e}"));
    Ok(ChannelSettings {
        user_id: from_db(row.try_get("user_id").map_err(lesefehler)?),
        channel_id: from_db(row.try_get("channel_id").map_err(lesefehler)?),
        muted: row.try_get("muted").map_err(lesefehler)?,
    })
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
///
/// Wie bei [`channel_from_row`] ist das die eine Stelle, an der aus einem
/// `NULL` in `guild_id` ein `None` wird: eine Nachricht in einem Kanal ohne
/// Server hat keinen Server.
fn message_from_row(row: &PgRow) -> Result<Message, Error> {
    let lesefehler = |e: sqlx::Error| Error::internal(format!("messages-Zeile: {e}"));
    let nonce: Option<String> = row.try_get("nonce").map_err(lesefehler)?;
    let guild_id: Option<i64> = row.try_get("guild_id").map_err(lesefehler)?;
    // `Vec<i64>` und nicht `Option<Vec<i64>>`: die Spalte ist NOT NULL mit
    // DEFAULT '{}', weil "niemand erwaehnt" die leere Liste ist und nicht
    // NULL. Die Begruendung steht im Kopf von 0009_pins_und_stumm.sql.
    let mentions: Vec<i64> = row.try_get("mentions").map_err(lesefehler)?;
    Ok(Message {
        id: from_db(row.try_get("id").map_err(lesefehler)?),
        channel_id: from_db(row.try_get("channel_id").map_err(lesefehler)?),
        guild_id: guild_id.map(from_db),
        author_id: from_db(row.try_get("author_id").map_err(lesefehler)?),
        content: row.try_get("content").map_err(lesefehler)?,
        // NULL in der Spalte, leer im Modell: eine Nachricht ohne Kennung
        // braucht keine Deduplizierung, und NULL darf im Teilindex beliebig
        // oft vorkommen.
        nonce: nonce.unwrap_or_default(),
        // Die Reihenfolge des Arrays ist die des Textes; PostgreSQL gibt ein
        // Array so zurueck, wie es geschrieben wurde. Darauf beruht die
        // Zusage von `rookery_chat::mentions_in`, und darum wird hier nicht
        // sortiert.
        mentions: mentions.into_iter().map(from_db).collect(),
        pinned: row.try_get("pinned").map_err(lesefehler)?,
    })
}

/// Der gemeinsame Anfang aller Nachrichtenabfragen.
const SELECT_MESSAGE: &str = "SELECT id, channel_id, guild_id, author_id, content, nonce,
            mentions, pinned
     FROM messages";

/// Die Spalten, die ein `RETURNING` zurueckgeben muss, damit
/// [`message_from_row`] damit arbeiten kann.
///
/// Ausgeschrieben neben [`SELECT_MESSAGE`] und nicht daraus gebaut, genau wie
/// bei [`RETURNING_RELATIONSHIP`]: ein `RETURNING` nimmt keine
/// `FROM`-Klausel.
const RETURNING_MESSAGE: &str = "RETURNING id, channel_id, guild_id, author_id, content, nonce,
            mentions, pinned";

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

        let guild = message.guild_id.map(to_db);
        // Die Erwaehnungen gehen als `bigint[]` mit und werden nicht aus dem
        // Text abgeleitet: der Dienst hat sie beim Schreiben gelesen, und
        // eine zweite Zerlegung hier waere eine zweite Quelle fuer dieselbe
        // Tatsache -- mit der Folge, dass eine Nachricht nach dem
        // Wiederlesen andere Erwaehnungen traegt als das Ereignis, das sie
        // verteilt hat.
        let mentions: Vec<i64> = message.mentions.iter().copied().map(to_db).collect();
        let res = sqlx::query(
            "INSERT INTO messages
                 (id, channel_id, guild_id, author_id, content, nonce, mentions, pinned)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(to_db(message.id))
        .bind(to_db(message.channel_id))
        .bind(guild.as_ref())
        .bind(to_db(message.author_id))
        .bind(&message.content)
        .bind(nonce.as_deref())
        .bind(&mentions)
        .bind(message.pinned)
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

    async fn set_pinned(&self, message_id: Snowflake, pinned: bool) -> Result<Message, Error> {
        // `RETURNING` und kein Zuruecklesen: der Aufrufer braucht die ganze
        // Nachricht, und ein UPDATE gefolgt von einem SELECT koennte
        // dazwischen eine andere Fassung sehen. Gleichzeitig beantwortet die
        // Zahl der Zeilen die Frage, ob es die Nachricht gibt -- darum
        // `fetch_optional` und nicht erst ein `by_id`.
        //
        // Dass die Nachricht im **richtigen** Kanal liegt, steht nicht in
        // dieser Bedingung, obwohl es verlockend waere: diese Methode kennt
        // den Kanal nicht, den der Aufrufer meinte. Geprueft wird es in
        // `Chat::pin_message`, wo der Kanal und sein Zugang schon in der
        // Hand sind -- und waere es hier, waere dort die Pruefung weg und
        // ein zweiter Aufrufer ohne sie dastehen.
        let row = sqlx::query(&format!(
            "UPDATE messages SET pinned = $2 WHERE id = $1 {RETURNING_MESSAGE}"
        ))
        .bind(to_db(message_id))
        .bind(pinned)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        row.as_ref()
            .map(message_from_row)
            .transpose()?
            .ok_or_else(|| Error::not_found("Nachricht"))
    }

    async fn pins(&self, channel_id: Snowflake) -> Result<Vec<Message>, Error> {
        // `WHERE pinned` deckt sich mit der Bedingung des Teilindexes
        // messages_pinned_idx aus 0009_pins_und_stumm.sql -- nur dann nimmt
        // PostgreSQL ihn, und nur dann liest die Abfrage die Handvoll
        // gepinnten Zeilen statt den Kanal.
        //
        // Ohne LIMIT, anders als `page`: die Pins eines Kanals sind eine
        // Handvoll und werden als Ganzes angezeigt. Die Begruendung steht am
        // Trait.
        let rows = sqlx::query(&format!(
            "{SELECT_MESSAGE} WHERE channel_id = $1 AND pinned ORDER BY id DESC"
        ))
        .bind(to_db(channel_id))
        .fetch_all(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        rows.iter().map(message_from_row).collect()
    }
}

/// Freundschaften und Blocks in PostgreSQL.
#[derive(Debug, Clone)]
pub struct PgRelationshipStore {
    pool: PgPool,
}

impl PgRelationshipStore {
    /// Baut den Speicher um einen Pool.
    #[must_use]
    pub const fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Liest eine Beziehung aus einer Zeile.
fn relationship_from_row(row: &PgRow) -> Result<Relationship, Error> {
    let lesefehler = |e: sqlx::Error| Error::internal(format!("relationships-Zeile: {e}"));
    let state: i16 = row.try_get("state").map_err(lesefehler)?;
    let created: i64 = row.try_get("created_ms").map_err(lesefehler)?;
    Ok(Relationship {
        user_id: from_db(row.try_get("user_id").map_err(lesefehler)?),
        other_id: from_db(row.try_get("other_id").map_err(lesefehler)?),
        state: RelationshipState::from_db(state)?,
        created_at_ms: created.try_into().unwrap_or(0),
    })
}

/// Der gemeinsame Teil aller Beziehungsabfragen.
///
/// `created_at` kommt als Millisekunden heraus, damit das Modell keine
/// Zeitbibliothek braucht — dieselbe Umrechnung wie bei [`SELECT_MEMBER`],
/// und aus demselben Grund: eine Beziehung hat keine Snowflake, aus der sich
/// der Zeitpunkt lesen liesse.
const SELECT_RELATIONSHIP: &str = "SELECT user_id, other_id, state,
            (EXTRACT(EPOCH FROM created_at) * 1000)::bigint AS created_ms
     FROM relationships";

/// Die Spalten, die ein `RETURNING` zurueckgeben muss, damit
/// [`relationship_from_row`] damit arbeiten kann.
///
/// Ausgeschrieben neben [`SELECT_RELATIONSHIP`] und nicht daraus gebaut: ein
/// `RETURNING` nimmt keine `FROM`-Klausel, und zwei Hilfsfunktionen, die
/// eine Zeichenkette zusammensetzen, waeren schwerer zu lesen als die
/// Spaltenliste zweimal.
const RETURNING_RELATIONSHIP: &str = "RETURNING user_id, other_id, state,
            (EXTRACT(EPOCH FROM created_at) * 1000)::bigint AS created_ms";

/// Die eine Zeile aus einem `RETURNING`, die dem Aufrufer gehoert.
///
/// Ein Uebergang fasst zwei Zeilen an und gibt darum bis zu zwei zurueck.
/// Welche gemeint ist, entscheidet `user_id` und nicht die Reihenfolge — die
/// gibt PostgreSQL bei `RETURNING` nicht zu.
fn meine_zeile(rows: &[PgRow], user_id: Snowflake) -> Result<Option<Relationship>, Error> {
    for row in rows {
        let r = relationship_from_row(row)?;
        if r.user_id == user_id {
            return Ok(Some(r));
        }
    }
    Ok(None)
}

#[async_trait]
impl RelationshipStore for PgRelationshipStore {
    async fn for_user(&self, user_id: Snowflake) -> Result<Vec<Relationship>, Error> {
        let rows = sqlx::query(&format!(
            "{SELECT_RELATIONSHIP} WHERE user_id = $1 ORDER BY other_id"
        ))
        .bind(to_db(user_id))
        .fetch_all(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        rows.iter().map(relationship_from_row).collect()
    }

    async fn between(&self, a: Snowflake, b: Snowflake) -> Result<Option<Relationship>, Error> {
        let row = sqlx::query(&format!(
            "{SELECT_RELATIONSHIP} WHERE user_id = $1 AND other_id = $2"
        ))
        .bind(to_db(a))
        .bind(to_db(b))
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        row.as_ref().map(relationship_from_row).transpose()
    }

    async fn request(&self, from: Snowflake, to: Snowflake) -> Result<Relationship, Error> {
        // Zwei Zeilen in **einer** Transaktion. Dazwischen abzubrechen
        // hiesse, einer von beiden hat eine ausstehende Anfrage und der
        // andere nichts — ein Zustand, aus dem keine Seite herauskommt: wer
        // annehmen will, hat nichts anzunehmen, und wer zuruecknehmen will,
        // nimmt nur seine eigene Zeile zurueck.
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        // ON CONFLICT DO UPDATE und nicht DO NOTHING: der Dienst ruft das
        // auch dann, wenn eine Zeile schon dasteht, und dann soll der
        // Zustand gesetzt werden. `created_at` bleibt unangetastet — der
        // Zeitpunkt ist der der Beziehung und nicht der des letzten
        // Uebergangs.
        let einfuegen = format!(
            "INSERT INTO relationships (user_id, other_id, state) VALUES ($1, $2, $3)
             ON CONFLICT (user_id, other_id) DO UPDATE SET state = $3
             {RETURNING_RELATIONSHIP}"
        );

        let row = sqlx::query(&einfuegen)
            .bind(to_db(from))
            .bind(to_db(to))
            .bind(RelationshipState::PendingOutgoing.as_db())
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        let meine = relationship_from_row(&row)?;

        sqlx::query(&einfuegen)
            .bind(to_db(to))
            .bind(to_db(from))
            .bind(RelationshipState::PendingIncoming.as_db())
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        tx.commit()
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        Ok(meine)
    }

    async fn accept(&self, user_id: Snowflake, other_id: Snowflake) -> Result<Relationship, Error> {
        // **Ein** Statement fuer beide Zeilen, und darum keine Transaktion:
        // ein einzelnes UPDATE ist fuer sich atomar, und das ist eine Zusage
        // mehr als zwei Statements in einer Transaktion — es gibt keinen
        // Zeitpunkt, an dem ein Leser die eine Zeile geaendert und die
        // andere nicht sieht.
        let rows = sqlx::query(&format!(
            "UPDATE relationships SET state = $3
             WHERE (user_id = $1 AND other_id = $2) OR (user_id = $2 AND other_id = $1)
             {RETURNING_RELATIONSHIP}"
        ))
        .bind(to_db(user_id))
        .bind(to_db(other_id))
        .bind(RelationshipState::Friend.as_db())
        .fetch_all(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        meine_zeile(&rows, user_id)?.ok_or_else(|| Error::not_found("Freundschaftsanfrage"))
    }

    async fn remove(&self, a: Snowflake, b: Snowflake) -> Result<(), Error> {
        // Auch hier ein Statement fuer beide Richtungen. Zwei DELETEs
        // waeren die Gelegenheit, aus einer Beziehung eine halbe zu machen.
        sqlx::query(
            "DELETE FROM relationships
             WHERE (user_id = $1 AND other_id = $2) OR (user_id = $2 AND other_id = $1)",
        )
        .bind(to_db(a))
        .bind(to_db(b))
        .execute(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        Ok(())
    }

    async fn block(&self, user_id: Snowflake, other_id: Snowflake) -> Result<Relationship, Error> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        let row = sqlx::query(&format!(
            "INSERT INTO relationships (user_id, other_id, state) VALUES ($1, $2, $3)
             ON CONFLICT (user_id, other_id) DO UPDATE SET state = $3
             {RETURNING_RELATIONSHIP}"
        ))
        .bind(to_db(user_id))
        .bind(to_db(other_id))
        .bind(RelationshipState::Blocked.as_db())
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        let meine = relationship_from_row(&row)?;

        // Die Gegenzeile geht weg — es gibt keinen Zustand „blockiert von",
        // und es soll keinen geben. `state <> 4` laesst einen Block des
        // anderen aber stehen: der gehoert ihm, und wer zweiter blockiert,
        // soll den ersten nicht stillschweigend entsperren.
        sqlx::query(
            "DELETE FROM relationships
             WHERE user_id = $1 AND other_id = $2 AND state <> $3",
        )
        .bind(to_db(other_id))
        .bind(to_db(user_id))
        .bind(RelationshipState::Blocked.as_db())
        .execute(&mut *tx)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        tx.commit()
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        Ok(meine)
    }

    async fn unblock(&self, user_id: Snowflake, other_id: Snowflake) -> Result<(), Error> {
        // `state = $3` in der Bedingung und nicht erst ein SELECT: so ist
        // die Pruefung „es muss ein Block sein" dieselbe Anweisung wie das
        // Loeschen. Dazwischen koennte sonst ein `accept` laufen, und dann
        // loeschte ein Entblocken eine Freundschaft.
        let res = sqlx::query(
            "DELETE FROM relationships
             WHERE user_id = $1 AND other_id = $2 AND state = $3",
        )
        .bind(to_db(user_id))
        .bind(to_db(other_id))
        .bind(RelationshipState::Blocked.as_db())
        .execute(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        if res.rows_affected() == 0 {
            return Err(Error::not_found("Block"));
        }
        Ok(())
    }

    async fn is_blocked_either_way(&self, a: Snowflake, b: Snowflake) -> Result<bool, Error> {
        // Eine Abfrage fuer beide Richtungen: die eine zu pruefen und die
        // andere zu vergessen soll kein moeglicher Fehler sein. `EXISTS`
        // und nicht `COUNT(*)`, weil gefragt ist, ob es eine Zeile gibt.
        let row = sqlx::query(
            "SELECT EXISTS (
                 SELECT 1 FROM relationships
                 WHERE state = $3
                   AND ((user_id = $1 AND other_id = $2) OR (user_id = $2 AND other_id = $1))
             ) AS blockiert",
        )
        .bind(to_db(a))
        .bind(to_db(b))
        .bind(RelationshipState::Blocked.as_db())
        .fetch_one(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        row.try_get("blockiert")
            .map_err(|e| Error::internal(format!("relationships-Zeile: {e}")))
    }
}
