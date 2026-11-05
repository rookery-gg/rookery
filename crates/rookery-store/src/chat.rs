//! Gilden, Kanaele, Nachrichten, Rollen, Ueberschreibungen und
//! Freundschaften in PostgreSQL.

use async_trait::async_trait;
use rookery_chat::model::{
    Attachment, Ban, Channel, ChannelKind, ChannelPosition, ChannelSettings, Guild, GuildMember,
    Invite, Message, Overwrite, OverwriteKind, Page, Role,
};
use rookery_chat::permissions::Permissions;
use rookery_chat::relationship::{Relationship, RelationshipState};
use rookery_chat::store::{
    BanStore, ChannelStore, GuildStore, InviteStore, MessageStore, OverwriteStore,
    RelationshipStore, RoleStore,
};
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
        rules: row.try_get("rules").map_err(lesefehler)?,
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
    // `Option<i64>` und nicht `i64`: `NULL` heisst „kein Timeout", und das
    // ist die **eine** Stelle, an der daraus ein `None` im Modell wird — wie
    // bei `channel_from_row` und `guild_id`, und aus demselben Grund. Eine
    // zweite Umrechnungsstelle waere der Weg, auf dem ein fehlender Timeout
    // zu einem abgelaufenen wird (oder umgekehrt zu einem laufenden, und das
    // waere die teurere Richtung).
    let timeout: Option<i64> = row.try_get("timeout_ms").map_err(lesefehler)?;
    Ok(GuildMember {
        guild_id: from_db(row.try_get("guild_id").map_err(lesefehler)?),
        user_id: from_db(row.try_get("user_id").map_err(lesefehler)?),
        joined_at_ms: joined.try_into().unwrap_or(0),
        // Ein negativer Wert hiesse: ein Zeitpunkt vor 1970. Der ist
        // abgelaufen, und `0` sagt das in `u64` genauso — darum `unwrap_or`
        // und kein Fehler.
        timeout_until_ms: timeout.map(|ms| u64::try_from(ms).unwrap_or(0)),
    })
}

/// Liest eine Sperre aus einer Zeile.
fn ban_from_row(row: &PgRow) -> Result<Ban, Error> {
    let lesefehler = |e: sqlx::Error| Error::internal(format!("guild_bans-Zeile: {e}"));
    let created: i64 = row.try_get("created_ms").map_err(lesefehler)?;
    Ok(Ban {
        guild_id: from_db(row.try_get("guild_id").map_err(lesefehler)?),
        user_id: from_db(row.try_get("user_id").map_err(lesefehler)?),
        banned_by: from_db(row.try_get("banned_by").map_err(lesefehler)?),
        reason: row.try_get("reason").map_err(lesefehler)?,
        created_at_ms: created.try_into().unwrap_or(0),
    })
}

/// Liest eine Einladung aus einer Zeile.
fn invite_from_row(row: &PgRow) -> Result<Invite, Error> {
    let lesefehler = |e: sqlx::Error| Error::internal(format!("invites-Zeile: {e}"));
    let max_uses: i32 = row.try_get("max_uses").map_err(lesefehler)?;
    let uses: i32 = row.try_get("uses").map_err(lesefehler)?;
    let expires: Option<i64> = row.try_get("expires_ms").map_err(lesefehler)?;
    let created: i64 = row.try_get("created_ms").map_err(lesefehler)?;
    Ok(Invite {
        code: row.try_get("code").map_err(lesefehler)?,
        guild_id: from_db(row.try_get("guild_id").map_err(lesefehler)?),
        inviter_id: from_db(row.try_get("inviter_id").map_err(lesefehler)?),
        // `int` ist vorzeichenbehaftet, `u32` im Modell nicht. Ein negativer
        // Wert kann nur von Hand in die Tabelle gekommen sein; `0` ist dann
        // die harmlose Lesart — bei `max_uses` heisst sie „unbegrenzt", was
        // mehr erlaubt, aber `uses` ist dann 0 oder kleiner, und die
        // Einladung bleibt benutzbar. Das Gegenteil (ein negatives `uses`
        // als riesige Zahl) waere eine Einladung, die stillschweigend
        // aufgebraucht ist.
        max_uses: u32::try_from(max_uses).unwrap_or(0),
        uses: u32::try_from(uses).unwrap_or(0),
        expires_at_ms: expires.map(|ms| u64::try_from(ms).unwrap_or(0)),
        created_at_ms: created.try_into().unwrap_or(0),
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
    "SELECT id, name, owner_id, description, icon_key, banner_key, rules FROM guilds";

const SELECT_MEMBER: &str = "SELECT guild_id, user_id,
            (EXTRACT(EPOCH FROM joined_at) * 1000)::bigint AS joined_ms,
            (EXTRACT(EPOCH FROM timeout_until) * 1000)::bigint AS timeout_ms
     FROM guild_members";

/// Der gemeinsame Anfang aller Sperrabfragen.
///
/// `created_at` kommt als Millisekunden heraus, wie bei [`SELECT_MEMBER`] und
/// aus demselben Grund: eine Sperre hat keine Snowflake, aus der sich der
/// Zeitpunkt lesen liesse.
const SELECT_BAN: &str = "SELECT guild_id, user_id, banned_by, reason,
            (EXTRACT(EPOCH FROM created_at) * 1000)::bigint AS created_ms
     FROM guild_bans";

/// Die Spalten jeder Einladungsabfrage — **ohne** `SELECT` und ohne `FROM`.
///
/// Nur die Liste und nicht die ganze Abfrage wie bei [`SELECT_BAN`], weil
/// `consume` dieselben Spalten in einem `RETURNING` braucht und das keine
/// `FROM`-Klausel nimmt. Eine Liste und zwei Verwendungen statt zweier
/// Listen: so kann [`invite_from_row`] nicht an der einen Stelle etwas
/// finden, was an der anderen fehlt.
const INVITE_COLUMNS: &str = "code, guild_id, inviter_id, max_uses, uses,
            (EXTRACT(EPOCH FROM expires_at) * 1000)::bigint AS expires_ms,
            (EXTRACT(EPOCH FROM created_at) * 1000)::bigint AS created_ms";

#[async_trait]
impl GuildStore for PgGuildStore {
    async fn insert(&self, guild: Guild) -> Result<(), Error> {
        // Logo, Banner und Regeln stehen mit im INSERT, obwohl der Dienst
        // eine neue Gilde immer ohne alle drei anlegt. Andernfalls waere
        // `insert` die eine Stelle, die ein gesetztes Feld des Modells
        // stillschweigend verliert — und ein Aufrufer, der eine Gilde mit
        // Logo einfuegt (ein Import, ein Test), bekaeme sie ohne zurueck.
        // Jedes neue Feld an `Guild` gehoert darum hierher; der Speicher
        // im Hauptspeicher legt die ganze Struktur ab und bemerkt eine
        // fehlende Spalte nicht.
        sqlx::query(
            "INSERT INTO guilds (id, name, owner_id, description, icon_key, banner_key, rules)
             VALUES ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(to_db(guild.id))
        .bind(&guild.name)
        .bind(to_db(guild.owner_id))
        .bind(&guild.description)
        .bind(guild.icon.as_ref().map(FileKey::as_str))
        .bind(guild.banner.as_ref().map(FileKey::as_str))
        .bind(&guild.rules)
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

    async fn set_owner(&self, id: Snowflake, owner_id: Snowflake) -> Result<Guild, Error> {
        // Nicht ueber `setze_spalte`: die bindet einen
        // `Option<&str>`-Dateischluessel, und ein Inhaber ist eine
        // Snowflake. Ausgeschrieben zu binden ist hier der kuerzere Weg als
        // ein zweiter generischer Setzer.
        sqlx::query("UPDATE guilds SET owner_id = $1 WHERE id = $2")
            .bind(to_db(owner_id))
            .bind(to_db(id))
            .execute(&self.pool)
            .await
            // `db_error` und nicht `internal`: `guilds.owner_id` hat einen
            // Fremdschluessel auf `users`, und ein Inhaber, den es nicht
            // gibt, ist eine Eingabe und kein Serverfehler. Dass der neue
            // Inhaber ausserdem Mitglied sein muss, prueft der Dienst — die
            // Datenbank kann das nicht wissen.
            .map_err(|e| db_error(e, "diesen Nutzer gibt es nicht"))?;

        self.by_id(id)
            .await?
            .ok_or_else(|| Error::not_found("Server"))
    }

    async fn set_rules(&self, id: Snowflake, rules: &str) -> Result<Guild, Error> {
        sqlx::query("UPDATE guilds SET rules = $1 WHERE id = $2")
            .bind(rules)
            .bind(to_db(id))
            .execute(&self.pool)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        self.by_id(id)
            .await?
            .ok_or_else(|| Error::not_found("Server"))
    }

    async fn set_timeout(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        until_ms: Option<u64>,
    ) -> Result<GuildMember, Error> {
        // Millisekunden hinein, `timestamptz` in der Spalte — und die
        // Umrechnung steht in **SQL** und nicht in Rust: so ist sie das
        // Gegenstueck zu dem `EXTRACT(EPOCH …) * 1000` in [`SELECT_MEMBER`]
        // und steht daneben. In Rust zu rechnen hiesse, eine Zeitbibliothek
        // in dieses Crate zu ziehen, nur damit beide Richtungen anderswo
        // stehen.
        //
        // Das `::bigint` am Platzhalter ist noetig und nicht Zierde:
        // PostgreSQL kann den Typ eines Parameters, der nur in einem
        // `IS NULL` und einer Division steht, nicht selbst bestimmen.
        //
        // `NULL` hebt den Timeout auf. Darum `Option` bis hier herunter und
        // kein zweites Statement: ein zweiter Pfad fuer das Aufheben waere
        // eine zweite Stelle, die diese Zeile anfasst.
        let ms = until_ms
            .map(i64::try_from)
            .transpose()
            .map_err(|_| Error::internal("Timeout-Zeitpunkt passt nicht in bigint"))?;
        let geaendert = sqlx::query(
            "UPDATE guild_members
                SET timeout_until = CASE WHEN $1::bigint IS NULL
                                         THEN NULL
                                         ELSE to_timestamp($1::bigint / 1000.0) END
              WHERE guild_id = $2 AND user_id = $3",
        )
        .bind(ms)
        .bind(to_db(guild_id))
        .bind(to_db(user_id))
        .execute(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?
        .rows_affected();

        // Die betroffenen Zeilen und nicht das Zuruecklesen entscheiden
        // ueber `404`: ein `UPDATE` auf eine fehlende Mitgliedschaft trifft
        // nichts und ist kein Fehler in PostgreSQL. Ohne diese Pruefung
        // gaebe ein Timeout gegen ein Nichtmitglied stillschweigend die
        // Antwort „nichts gefunden" erst beim Zuruecklesen — und das waere
        // dieselbe Antwort wie ein Wettlauf mit einem Kick, der hier
        // ehrlicher `404` heisst.
        if geaendert == 0 {
            return Err(Error::not_found("Mitglied"));
        }

        self.member(guild_id, user_id)
            .await?
            .ok_or_else(|| Error::not_found("Mitglied"))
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

    async fn set_positions(
        &self,
        guild_id: Snowflake,
        positions: &[ChannelPosition],
    ) -> Result<(), Error> {
        if positions.is_empty() {
            return Ok(());
        }

        let ids: Vec<i64> = positions.iter().map(|p| to_db(p.id)).collect();
        let stellen: Vec<i32> = positions.iter().map(|p| p.position).collect();
        // `Vec<Option<i64>>` und nicht zwei Anweisungen fuer „mit" und
        // „ohne Kategorie": `unnest` auf ein `bigint[]` mit NULL darin gibt
        // NULL in der Zeile, und NULL ist in `channels.parent_id` genau
        // „in keiner Kategorie". Die Umrechnung von `None` nach NULL
        // passiert damit hier und nicht in einem Zweig daneben.
        let eltern: Vec<Option<i64>> = positions.iter().map(|p| p.parent_id.map(to_db)).collect();

        // Eine einzige Anweisung ueber drei entpackte Felder statt einer
        // Schleife in einer Transaktion, genau wie `RoleStore::set_positions`
        // und aus demselben Grund: eine Anweisung ist atomar, ohne dass
        // dieser Speicher eine Transaktion aufmachen und wieder zumachen
        // muesste — und niemand kann einen Zwischenzustand lesen, in dem
        // zwei Kanaele dieselbe Stelle beanspruchen.
        //
        // `guild_id` in der Bedingung ist die Absicherung: eine fremde
        // Kanal-ID in der Liste traefe sonst einen Kanal in einem anderen
        // Server. Sie schliesst auch jeden Kanal **ohne** Server aus, denn
        // dessen `guild_id` ist NULL und NULL ist nie gleich.
        //
        // `pos` und `eltern` statt `position` und `parent_id`: POSITION ist
        // in PostgreSQL ein Schluesselwort (die Funktion `position(x in
        // y)`), und ob es als Spaltenname einer Alias-Liste durchgeht,
        // haengt an der Grammatik-Kategorie. Dieselbe Vorsicht wie bei den
        // Rollen.
        sqlx::query(
            "UPDATE channels SET position = v.pos, parent_id = v.eltern
             FROM unnest($2::bigint[], $3::int[], $4::bigint[]) AS v(id, pos, eltern)
             WHERE channels.id = v.id AND channels.guild_id = $1",
        )
        .bind(to_db(guild_id))
        .bind(&ids)
        .bind(&stellen)
        .bind(&eltern)
        .execute(&self.pool)
        .await
        // `internal` und nicht `db_error`: `channels.parent_id` traegt
        // bewusst keinen Fremdschluessel (die Begruendung steht in
        // `0004_guild_description.sql`), also kommt von hier kein Fehler,
        // den ein Aufrufer beheben koennte. Dass die Kategorie existiert
        // und eine ist, prueft `Chat::pruefe_eltern` vorher — hier noch
        // einmal nachzusehen waere die zweite Stelle fuer dieselbe Regel.
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        Ok(())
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
        // 0010_pins_und_stumm.sql.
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
        let gefunden = row.as_ref().map(message_from_row).transpose()?;
        match gefunden {
            Some(m) => Ok(self.mit_anhaengen(vec![m]).await?.pop()),
            None => Ok(None),
        }
    }

    /// Haengt an jede Nachricht ihre Anhaenge.
    ///
    /// **Eine** Abfrage fuer die ganze Seite und nicht eine je Nachricht:
    /// bei fuenfzig Nachrichten waeren das einundfuenfzig Runden zur
    /// Datenbank fuer eine Liste, die der Client in einem Stueck anzeigt.
    /// Ein Verbund (`LEFT JOIN`) ueber `messages` waere die dritte
    /// Moeglichkeit und die schlechtere: er vervielfacht jede Nachricht um
    /// die Zahl ihrer Anhaenge, also auch `content` — und `content` ist das
    /// groesste Feld der Zeile.
    ///
    /// Die Reihenfolge kommt aus `ORDER BY message_id, position` und damit
    /// aus dem Index `message_attachments_message_idx`. Sie ist die Zusage
    /// von `Message::attachments`; ohne das `ORDER BY` waere sie keine.
    ///
    /// Nachrichten **ohne** Anhang kosten dabei nichts: die leere Liste ist
    /// schon da, und die Abfrage findet fuer sie keine Zeile. Bei einer
    /// Seite, in der niemand etwas angehaengt hat, bleibt es trotzdem bei
    /// einer zusaetzlichen Abfrage — sie fruehzeitig zu ueberspringen
    /// braeuchte eine Angabe an `messages`, ob diese Nachricht Anhaenge hat,
    /// und das waere eine zweite Quelle fuer dieselbe Tatsache.
    async fn mit_anhaengen(&self, mut messages: Vec<Message>) -> Result<Vec<Message>, Error> {
        if messages.is_empty() {
            return Ok(messages);
        }
        let ids: Vec<i64> = messages.iter().map(|m| to_db(m.id)).collect();
        let rows = sqlx::query(
            "SELECT message_id, id, file_key, filename, content_type, size
             FROM message_attachments
             WHERE message_id = ANY($1)
             ORDER BY message_id, position",
        )
        .bind(&ids)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;

        for row in &rows {
            let lesefehler =
                |e: sqlx::Error| Error::internal(format!("message_attachments-Zeile: {e}"));
            let message_id: i64 = row.try_get("message_id").map_err(lesefehler)?;
            let schluessel: String = row.try_get("file_key").map_err(lesefehler)?;
            // Auch auf dem Weg **aus** der Datenbank durch die Pruefung.
            // Das ist die Zusage von `FileKey`: es gibt keinen Weg zu einem
            // Schluessel, der nicht durch sie fuehrt — sonst traegt eine
            // alte Zeile eine Form, die kein heutiger Pfad mehr erzeugen
            // koennte, und die Pruefung in `FileKey::parse` waere Zierde.
            let file_key = FileKey::parse(&schluessel)?;
            let size: i64 = row.try_get("size").map_err(lesefehler)?;
            let anhang = Attachment {
                id: from_db(row.try_get("id").map_err(lesefehler)?),
                file_key,
                filename: row.try_get("filename").map_err(lesefehler)?,
                content_type: row.try_get("content_type").map_err(lesefehler)?,
                // `as u64` und keine Pruefung auf negativ: die Spalte wird
                // nur von `insert` unten geschrieben, und dort kommt sie aus
                // einer Laenge. Ein negativer Wert waere ein Eingriff in die
                // Datenbank, und dagegen hilft hier nichts.
                size: size as u64,
            };
            // Lineare Suche und keine HashMap: eine Seite sind hoechstens
            // `PAGE_LIMIT_MAX` Nachrichten mit je hoechstens zehn Anhaengen.
            // Eine Abbildung dafuer aufzubauen kostet mehr als die Suche.
            if let Some(ziel) = messages.iter_mut().find(|m| to_db(m.id) == message_id) {
                ziel.attachments.push(anhang);
            }
        }
        Ok(messages)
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
    // NULL. Die Begruendung steht im Kopf von 0010_pins_und_stumm.sql.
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
        // **Leer**, und das ist kein Vergessen: die Anhaenge stehen in einer
        // eigenen Tabelle, und diese Funktion liest eine Zeile aus
        // `messages`. Sie kommen aus `PgMessageStore::mit_anhaengen`, durch
        // das jeder Lesepfad dieses Speichers geht. Ein `LEFT JOIN` hier
        // waere der naheliegende Weg und der falsche — er vervielfacht
        // `content` um die Zahl der Anhaenge.
        attachments: Vec::new(),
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

        // In einer Transaktion, seit es Anhaenge gibt, und aus demselben
        // Grund wie bei `PgChannelStore::insert` mit seinen Teilnehmern: eine
        // Nachricht, deren Anhaenge auf dem Weg verloren gegangen sind,
        // behauptet in der Oberflaeche einen Text, den niemand geschrieben
        // hat — oder, bei leerem Text, gar nichts. Zwei Aufrufe
        // nacheinander koennen genau dazwischen abbrechen, und ein
        // Nachtragen gaebe es nicht: die Bytes liegen schon in `files`, aber
        // welche Nachricht sie zeigen sollte, weiss dann niemand mehr.
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;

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
        .execute(&mut *tx)
        .await;

        match res {
            Ok(_) => {
                for (position, anhang) in message.attachments.iter().enumerate() {
                    // `position` kommt aus der Reihenfolge der Liste und
                    // nicht aus einem Feld am Anhang: die Reihenfolge ist
                    // die der Liste, und ein eigenes Feld waere eine zweite
                    // Quelle dafuer — mit der Gelegenheit, dass beide
                    // verschiedene Antworten geben.
                    let pos = i16::try_from(position).map_err(|_| {
                        Error::internal("mehr Anhaenge als eine Position tragen kann")
                    })?;
                    sqlx::query(
                        "INSERT INTO message_attachments
                             (id, message_id, file_key, filename, content_type, size, position)
                         VALUES ($1, $2, $3, $4, $5, $6, $7)",
                    )
                    .bind(to_db(anhang.id))
                    .bind(to_db(message.id))
                    .bind(anhang.file_key.as_str())
                    .bind(&anhang.filename)
                    .bind(&anhang.content_type)
                    // `i64` und nicht `u64`: PostgreSQL kennt kein
                    // vorzeichenloses bigint. Die Grenze je Datei steht bei
                    // 25 MiB, also kann die Umrechnung hier nicht
                    // ueberlaufen -- und wenn sie es je koennte, waere ein
                    // 500 die richtige Antwort und nicht eine still
                    // abgeschnittene Zahl.
                    .bind(i64::try_from(anhang.size).map_err(|_| {
                        Error::internal("Anhang ist groesser als bigint tragen kann")
                    })?)
                    .bind(pos)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| db_error(e, "Anhang existiert schon"))?;
                }
                tx.commit()
                    .await
                    .map_err(|e| Error::internal(format!("postgres: {e}")))?;
                Ok(message)
            }
            Err(e) => {
                // Die Transaktion faellt hier mit `tx` weg, also wird
                // zurueckgerollt. Der Blick nach der vorhandenen Nachricht
                // laeuft darum ueber `self.pool` und nicht ueber `tx`: in
                // einer Transaktion, in der ein Fehler steht, antwortet
                // PostgreSQL auf jede weitere Anweisung nur noch mit
                // "current transaction is aborted".
                drop(tx);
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
        let gefunden = row.as_ref().map(message_from_row).transpose()?;
        match gefunden {
            Some(m) => Ok(self.mit_anhaengen(vec![m]).await?.pop()),
            None => Ok(None),
        }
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

        let seite: Vec<Message> = rows
            .iter()
            .map(message_from_row)
            .collect::<Result<_, _>>()?;
        self.mit_anhaengen(seite).await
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

        let geaendert = row
            .as_ref()
            .map(message_from_row)
            .transpose()?
            .ok_or_else(|| Error::not_found("Nachricht"))?;
        // Auch hier die Anhaenge: `RETURNING` gibt die Spalten von
        // `messages` zurueck und keine aus einer anderen Tabelle. Wer eine
        // gepinnte Nachricht anzeigt, zeigt sie mit ihren Anhaengen.
        self.mit_anhaengen(vec![geaendert])
            .await?
            .pop()
            .ok_or_else(|| Error::internal("Nachricht nach dem Pinnen verloren"))
    }

    async fn pins(&self, channel_id: Snowflake) -> Result<Vec<Message>, Error> {
        // `WHERE pinned` deckt sich mit der Bedingung des Teilindexes
        // messages_pinned_idx aus 0010_pins_und_stumm.sql -- nur dann nimmt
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

        let pins: Vec<Message> = rows
            .iter()
            .map(message_from_row)
            .collect::<Result<_, _>>()?;
        self.mit_anhaengen(pins).await
    }

    async fn attachment_in_channel(
        &self,
        channel_id: Snowflake,
        file_key: &FileKey,
    ) -> Result<bool, Error> {
        // `EXISTS` und kein `count(*)`: gefragt ist, ob es **eine** solche
        // Zeile gibt, und PostgreSQL darf damit nach dem ersten Treffer
        // aufhoeren. Bei einem Bild, das in einem lebhaften Kanal hundertmal
        // haengt, ist das der Unterschied zwischen einem Treffer und
        // hundert.
        //
        // Der Verbund geht ueber `messages`, weil der Kanal dort steht und
        // nicht am Anhang. Ihn am Anhang zu wiederholen waere eine zweite
        // Quelle fuer dieselbe Tatsache.
        let row = sqlx::query(
            "SELECT EXISTS (
                 SELECT 1 FROM message_attachments a
                 JOIN messages m ON m.id = a.message_id
                 WHERE m.channel_id = $1 AND a.file_key = $2
             ) AS da",
        )
        .bind(to_db(channel_id))
        .bind(file_key.as_str())
        .fetch_one(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        row.try_get("da")
            .map_err(|e| Error::internal(format!("message_attachments-Zeile: {e}")))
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

/// Sperren in PostgreSQL.
#[derive(Debug, Clone)]
pub struct PgBanStore {
    pool: PgPool,
}

impl PgBanStore {
    /// Baut den Speicher um einen Pool.
    #[must_use]
    pub const fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl BanStore for PgBanStore {
    async fn insert(&self, ban: Ban) -> Result<(), Error> {
        // `ON CONFLICT … DO UPDATE` und nicht `DO NOTHING`: ein zweiter Ban
        // desselben Nutzers ist die Angabe eines neuen Grundes, und
        // `DO NOTHING` liesse den alten stehen, ohne dass es jemand merkt.
        //
        // `created_at` wird dabei **neu** gesetzt, anders als bei den
        // Beziehungen: dort ist der Zeitpunkt der der Beziehung und
        // ueberlebt jeden Uebergang, hier ist er der der Entscheidung. Wer
        // einen Ban mit neuem Grund setzt, hat neu entschieden.
        sqlx::query(
            "INSERT INTO guild_bans (guild_id, user_id, banned_by, reason)
             VALUES ($1, $2, $3, $4)
             ON CONFLICT (guild_id, user_id)
             DO UPDATE SET banned_by = $3, reason = $4, created_at = now()",
        )
        .bind(to_db(ban.guild_id))
        .bind(to_db(ban.user_id))
        .bind(to_db(ban.banned_by))
        .bind(&ban.reason)
        .execute(&self.pool)
        .await
        // Die Fremdschluessel auf `guilds` und `users` koennen zuschlagen:
        // beides ist dann eine Eingabe und kein Serverfehler.
        .map_err(|e| db_error(e, "Server oder Nutzer gibt es nicht"))?;
        Ok(())
    }

    async fn by_id(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<Option<Ban>, Error> {
        let row = sqlx::query(&format!(
            "{SELECT_BAN} WHERE guild_id = $1 AND user_id = $2"
        ))
        .bind(to_db(guild_id))
        .bind(to_db(user_id))
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        row.as_ref().map(ban_from_row).transpose()
    }

    async fn for_guild(&self, guild_id: Snowflake) -> Result<Vec<Ban>, Error> {
        // Neueste zuerst; bei gleichem Zeitpunkt die Nutzer-ID, damit zwei
        // Aufrufe dieselbe Liste liefern. Ohne den zweiten Schluessel ist
        // die Ordnung bei gleichzeitig gesetzten Sperren der Laune des
        // Planers ueberlassen, und ein Vergleich im Test bedeutete nichts.
        let rows = sqlx::query(&format!(
            "{SELECT_BAN} WHERE guild_id = $1 ORDER BY created_at DESC, user_id"
        ))
        .bind(to_db(guild_id))
        .fetch_all(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        rows.iter().map(ban_from_row).collect()
    }

    async fn delete(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<bool, Error> {
        let res = sqlx::query("DELETE FROM guild_bans WHERE guild_id = $1 AND user_id = $2")
            .bind(to_db(guild_id))
            .bind(to_db(user_id))
            .execute(&self.pool)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        Ok(res.rows_affected() > 0)
    }
}

/// Einladungen in PostgreSQL.
#[derive(Debug, Clone)]
pub struct PgInviteStore {
    pool: PgPool,
}

impl PgInviteStore {
    /// Baut den Speicher um einen Pool.
    #[must_use]
    pub const fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl InviteStore for PgInviteStore {
    async fn insert(&self, invite: Invite) -> Result<(), Error> {
        // Dieselbe Umrechnung der Millisekunden in SQL wie bei
        // `set_timeout`, und aus demselben Grund: das Gegenstueck zu dem
        // `EXTRACT(EPOCH …) * 1000` in [`INVITE_COLUMNS`] steht daneben.
        //
        // `uses` und `created_at` stehen **nicht** im INSERT: eine neue
        // Einladung hat null Verwendungen, und wann sie entstand, weiss die
        // Datenbank in derselben Transaktion genauer als die Uhr eines
        // anderen Prozesses — dieselbe Entscheidung wie bei
        // `guild_members.joined_at`. Der Aufrufer bekommt darum die Zeile
        // zurueck, die er anlegen wollte, und nicht die, die dasteht; das
        // ist hier hinnehmbar, weil `created_at_ms` nur in der Liste
        // auftaucht und die liest neu.
        let ablauf = invite
            .expires_at_ms
            .map(i64::try_from)
            .transpose()
            .map_err(|_| Error::internal("Ablaufzeitpunkt passt nicht in bigint"))?;
        sqlx::query(
            "INSERT INTO invites (code, guild_id, inviter_id, max_uses, expires_at)
             VALUES ($1, $2, $3, $4,
                     CASE WHEN $5::bigint IS NULL
                          THEN NULL
                          ELSE to_timestamp($5::bigint / 1000.0) END)",
        )
        .bind(&invite.code)
        .bind(to_db(invite.guild_id))
        .bind(to_db(invite.inviter_id))
        .bind(i32::try_from(invite.max_uses).unwrap_or(i32::MAX))
        .bind(ablauf)
        .execute(&self.pool)
        .await
        .map_err(|e| db_error(e, "Einladung existiert schon"))?;
        Ok(())
    }

    async fn by_code(&self, code: &str) -> Result<Option<Invite>, Error> {
        let row = sqlx::query(&format!(
            "SELECT {INVITE_COLUMNS} FROM invites WHERE code = $1"
        ))
        .bind(code)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        row.as_ref().map(invite_from_row).transpose()
    }

    async fn for_guild(&self, guild_id: Snowflake) -> Result<Vec<Invite>, Error> {
        // Neueste zuerst; bei gleichem Zeitpunkt der Code, aus demselben
        // Grund wie bei den Sperren. Genau die Ordnung, fuer die
        // `invites_guild_idx` da ist.
        let rows = sqlx::query(&format!(
            "SELECT {INVITE_COLUMNS} FROM invites
              WHERE guild_id = $1 ORDER BY created_at DESC, code"
        ))
        .bind(to_db(guild_id))
        .fetch_all(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        rows.iter().map(invite_from_row).collect()
    }

    async fn delete(&self, code: &str) -> Result<bool, Error> {
        let res = sqlx::query("DELETE FROM invites WHERE code = $1")
            .bind(code)
            .execute(&self.pool)
            .await
            .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        Ok(res.rows_affected() > 0)
    }

    async fn consume(&self, code: &str, jetzt_ms: u64) -> Result<Option<Invite>, Error> {
        // **Ein** Statement, und darum keine Transaktion: ein einzelnes
        // `UPDATE` ist fuer sich atomar, und die Bedingungen stehen *in* ihm.
        // Zwei Beitritte im selben Augenblick koennen damit nicht beide
        // bestehen — der zweite findet `uses < max_uses` nicht mehr erfuellt
        // und trifft keine Zeile. Mit Lesen, Pruefen und Erhoehen truege ein
        // Link mit fuenf erlaubten Verwendungen sechs Mitglieder.
        //
        // `now()` steht ausdruecklich **nicht** in der Bedingung, obwohl es
        // naeherliegend waere: die Uhr kommt vom Aufrufer, damit dieselbe
        // Uhr ueber Ablauf entscheidet wie in [`Invite::valid_at`] — sonst
        // koennte eine Vorschau „gilt noch" sagen und derselbe Klick
        // daneben `404` bekommen, weil die Datenbank eine andere Uhr hat.
        let jetzt = i64::try_from(jetzt_ms)
            .map_err(|_| Error::internal("Zeitpunkt passt nicht in bigint"))?;
        let row = sqlx::query(&format!(
            "UPDATE invites SET uses = uses + 1
              WHERE code = $1
                AND (max_uses = 0 OR uses < max_uses)
                AND (expires_at IS NULL OR expires_at > to_timestamp($2::bigint / 1000.0))
             RETURNING {INVITE_COLUMNS}"
        ))
        .bind(code)
        .bind(jetzt)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| Error::internal(format!("postgres: {e}")))?;
        row.as_ref().map(invite_from_row).transpose()
    }
}
