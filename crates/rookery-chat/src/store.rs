//! Die Speicherschnittstellen und je eine Umsetzung im Arbeitsspeicher.
//!
//! Dasselbe Muster wie `rookery_auth::store`: die Interfaces stehen vorn,
//! dahinter liegt im Test der Arbeitsspeicher und im Betrieb PostgreSQL, und
//! [`crate::Chat`] merkt den Unterschied nicht.
//!
//! Ein Unterschied ist Absicht. `UserStore` und `SessionStore` werden als
//! Typparameter durchgereicht; diese drei stehen hinter `dyn`. Statisch
//! waeren es sechs Typparameter an jedem Handler der REST-API, und der
//! virtuelle Aufruf ist neben einer Datenbankrunde nicht messbar.

use std::collections::HashMap;
use std::sync::RwLock;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use rookery_core::Error;
use rookery_files::FileKey;
use rookery_id::Snowflake;

use crate::model::{Channel, Guild, GuildMember, Message, Page};

/// Gilden und ihre Mitglieder.
#[async_trait]
pub trait GuildStore: Send + Sync + 'static {
    /// Legt eine Gilde an.
    ///
    /// # Fehler
    ///
    /// [`Error::Conflict`], wenn die ID schon vergeben ist;
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn insert(&self, guild: Guild) -> Result<(), Error>;

    /// Sucht eine Gilde nach ID.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn by_id(&self, id: Snowflake) -> Result<Option<Guild>, Error>;

    /// Aktualisiert Name und Beschreibung einer Gilde.
    ///
    /// Die Gilde muss existieren.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn update(&self, id: Snowflake, name: &str, description: &str) -> Result<Guild, Error>;

    /// Setzt oder entfernt das Serverlogo und gibt die Gilde zurueck.
    ///
    /// `None` entfernt den Verweis. Die Bytes bleiben liegen; der Grund
    /// steht im Modulkommentar von `rookery_files::store`.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn die Gilde nicht existiert;
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn set_icon(&self, id: Snowflake, key: Option<&FileKey>) -> Result<Guild, Error>;

    /// Setzt oder entfernt das Serverbanner und gibt die Gilde zurueck.
    ///
    /// Eine zweite Methode und nicht ein Parameter an [`GuildStore::update`]:
    /// Logo und Banner werden einzeln gesetzt und einzeln entfernt, und eine
    /// Methode mit zwei `Option<Option<FileKey>>` — aussen "anfassen oder
    /// nicht", innen "setzen oder entfernen" — waere an der Aufrufstelle
    /// nicht zu lesen.
    ///
    /// # Fehler
    ///
    /// Wie [`GuildStore::set_icon`].
    async fn set_banner(&self, id: Snowflake, key: Option<&FileKey>) -> Result<Guild, Error>;

    /// Loescht eine Gilde.
    ///
    /// Loescht auch alle Mitglieder. Kanaele und Nachrichten werden
    /// loeschen, bevor die Gilde selbst geloescht wird.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn die Gilde nicht existiert;
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn delete(&self, id: Snowflake) -> Result<Guild, Error>;

    /// Nimmt einen Nutzer auf und gibt die Mitgliedschaft zurueck.
    ///
    /// Idempotent: wer schon Mitglied ist, bekommt die vorhandene
    /// Mitgliedschaft samt ihrem urspruenglichen Beitrittszeitpunkt.
    ///
    /// Den Zeitpunkt setzt der Speicher, nicht der Dienst. Bei Sitzungen
    /// haengt das Ablaufen an einer einsteckbaren Uhr, weil es pruefbar sein
    /// muss, ohne im Test zu warten; an einem Beitrittsdatum laeuft nichts
    /// ab, und `DEFAULT now()` in derselben Transaktion wie die Zeile ist
    /// naeher an der Wahrheit als die Uhr eines anderen Prozesses.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn add_member(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<GuildMember, Error>;

    /// Die Mitgliedschaft eines Nutzers, falls es eine gibt.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn member(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Option<GuildMember>, Error>;

    /// Entfernt die Mitgliedschaft eines Nutzers.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn remove_member(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<(), Error>;

    /// Die Gilden eines Nutzers, aufsteigend nach ID.
    ///
    /// Das ist die Liste fuer `READY` und darum der eine Lesepfad, der bei
    /// jedem Verbindungsaufbau laeuft.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn for_user(&self, user_id: Snowflake) -> Result<Vec<Snowflake>, Error>;
}

/// Kanaele.
#[async_trait]
pub trait ChannelStore: Send + Sync + 'static {
    /// Legt einen Kanal an.
    ///
    /// # Fehler
    ///
    /// [`Error::Conflict`], wenn die ID schon vergeben ist;
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn insert(&self, channel: Channel) -> Result<(), Error>;

    /// Sucht einen Kanal nach ID.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn by_id(&self, id: Snowflake) -> Result<Option<Channel>, Error>;

    /// Aktualisiert einen Kanal.
    ///
    /// Die Gilde muss existieren. Der Kanal muss Mitglied der Gilde sein.
    /// Eine Kategorie darf nicht in einer anderen Kategorie stehen.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn Kanal oder Gilde fehlen;
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn update(
        &self,
        id: Snowflake,
        name: &str,
        topic: &str,
        position: i32,
        parent_id: Option<Snowflake>,
    ) -> Result<Channel, Error>;

    /// Loescht einen Kanal.
    ///
    /// Loescht auch die Nachrichten in diesem Kanal.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn der Kanal nicht existiert;
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn delete(&self, id: Snowflake) -> Result<Channel, Error>;

    /// Die Kanaele einer Gilde, nach `position` und dann nach ID.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn for_guild(&self, guild_id: Snowflake) -> Result<Vec<Channel>, Error>;
}

/// Nachrichten.
#[async_trait]
pub trait MessageStore: Send + Sync + 'static {
    /// Schreibt eine Nachricht und gibt zurueck, was nun gespeichert ist.
    ///
    /// Idempotent ueber `nonce`: dieselbe Kennung desselben Autors im selben
    /// Kanal ergibt keine zweite Nachricht, sondern die vorhandene — mit
    /// deren ID, nicht der neu erzeugten. Das ist der Grund, warum die
    /// Methode nicht `()` zurueckgibt.
    ///
    /// Ein Client, dessen Antwort im Netz verloren geht, wiederholt den
    /// Aufruf. Ohne diese Zusage steht die Nachricht dann zweimal im Kanal,
    /// und das ist der klassische Fehler jedes Chats.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn insert(&self, message: Message) -> Result<Message, Error>;

    /// Sucht eine Nachricht nach ID.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn by_id(&self, id: Snowflake) -> Result<Option<Message>, Error>;

    /// Eine Seite aus einem Kanal, **immer neueste zuerst**.
    ///
    /// Die Richtung der Antwort haengt nicht davon ab, ob `before` oder
    /// `after` gesetzt war: `after` waehlt die aeltesten Nachrichten hinter
    /// einer ID — das ist der Nachholpfad nach einem Verbindungsabbruch —,
    /// liefert sie aber in derselben Ordnung wie jede andere Seite.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn page(&self, channel_id: Snowflake, page: Page) -> Result<Vec<Message>, Error>;

    /// Loescht alle Nachrichten eines Kanals.
    async fn delete_for_channel(&self, channel_id: Snowflake) -> Result<u64, Error>;
}

// Ein geteilter Speicher ist der Normalfall. Ohne diese Weiterleitungen
// muesste jeder Aufrufer ihn in einen eigenen Typ wickeln.
#[async_trait]
impl<T: GuildStore> GuildStore for std::sync::Arc<T> {
    async fn insert(&self, guild: Guild) -> Result<(), Error> {
        (**self).insert(guild).await
    }

    async fn by_id(&self, id: Snowflake) -> Result<Option<Guild>, Error> {
        (**self).by_id(id).await
    }

    async fn update(&self, id: Snowflake, name: &str, description: &str) -> Result<Guild, Error> {
        (**self).update(id, name, description).await
    }

    async fn set_icon(&self, id: Snowflake, key: Option<&FileKey>) -> Result<Guild, Error> {
        (**self).set_icon(id, key).await
    }

    async fn set_banner(&self, id: Snowflake, key: Option<&FileKey>) -> Result<Guild, Error> {
        (**self).set_banner(id, key).await
    }

    async fn delete(&self, id: Snowflake) -> Result<Guild, Error> {
        (**self).delete(id).await
    }

    async fn add_member(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<GuildMember, Error> {
        (**self).add_member(guild_id, user_id).await
    }

    async fn member(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Option<GuildMember>, Error> {
        (**self).member(guild_id, user_id).await
    }

    async fn remove_member(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<(), Error> {
        (**self).remove_member(guild_id, user_id).await
    }

    async fn for_user(&self, user_id: Snowflake) -> Result<Vec<Snowflake>, Error> {
        (**self).for_user(user_id).await
    }
}

#[async_trait]
impl<T: ChannelStore> ChannelStore for std::sync::Arc<T> {
    async fn insert(&self, channel: Channel) -> Result<(), Error> {
        (**self).insert(channel).await
    }

    async fn by_id(&self, id: Snowflake) -> Result<Option<Channel>, Error> {
        (**self).by_id(id).await
    }

    async fn update(
        &self,
        id: Snowflake,
        name: &str,
        topic: &str,
        position: i32,
        parent_id: Option<Snowflake>,
    ) -> Result<Channel, Error> {
        (**self).update(id, name, topic, position, parent_id).await
    }

    async fn delete(&self, id: Snowflake) -> Result<Channel, Error> {
        (**self).delete(id).await
    }

    async fn for_guild(&self, guild_id: Snowflake) -> Result<Vec<Channel>, Error> {
        (**self).for_guild(guild_id).await
    }
}

#[async_trait]
impl<T: MessageStore> MessageStore for std::sync::Arc<T> {
    async fn insert(&self, message: Message) -> Result<Message, Error> {
        (**self).insert(message).await
    }

    async fn by_id(&self, id: Snowflake) -> Result<Option<Message>, Error> {
        (**self).by_id(id).await
    }

    async fn page(&self, channel_id: Snowflake, page: Page) -> Result<Vec<Message>, Error> {
        (**self).page(channel_id, page).await
    }

    async fn delete_for_channel(&self, channel_id: Snowflake) -> Result<u64, Error> {
        (**self).delete_for_channel(channel_id).await
    }
}

/// Jetzt, in Millisekunden seit der Unix-Epoche.
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn poisoned<T>(_: T) -> Error {
    Error::internal("Sperre des Arbeitsspeicher-Speichers vergiftet")
}

/// Gilden und Mitgliedschaften im Arbeitsspeicher.
#[derive(Debug, Default)]
pub struct MemoryGuildStore {
    guilds: RwLock<HashMap<u64, Guild>>,
    members: RwLock<HashMap<(u64, u64), GuildMember>>,
}

impl MemoryGuildStore {
    /// Ein leerer Speicher.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl GuildStore for MemoryGuildStore {
    async fn insert(&self, guild: Guild) -> Result<(), Error> {
        let mut guilds = self.guilds.write().map_err(poisoned)?;
        if guilds.contains_key(&guild.id.raw()) {
            return Err(Error::Conflict("Server existiert schon".to_owned()));
        }
        guilds.insert(guild.id.raw(), guild);
        Ok(())
    }

    async fn by_id(&self, id: Snowflake) -> Result<Option<Guild>, Error> {
        Ok(self
            .guilds
            .read()
            .map_err(poisoned)?
            .get(&id.raw())
            .cloned())
    }

    async fn update(&self, id: Snowflake, name: &str, description: &str) -> Result<Guild, Error> {
        let mut guilds = self.guilds.write().map_err(poisoned)?;
        let guild = guilds
            .get_mut(&id.raw())
            .ok_or_else(|| Error::not_found("Server"))?;
        guild.name = name.to_owned();
        guild.description = description.to_owned();
        Ok(guild.clone())
    }

    async fn set_icon(&self, id: Snowflake, key: Option<&FileKey>) -> Result<Guild, Error> {
        let mut guilds = self.guilds.write().map_err(poisoned)?;
        let guild = guilds
            .get_mut(&id.raw())
            .ok_or_else(|| Error::not_found("Server"))?;
        guild.icon = key.cloned();
        Ok(guild.clone())
    }

    async fn set_banner(&self, id: Snowflake, key: Option<&FileKey>) -> Result<Guild, Error> {
        let mut guilds = self.guilds.write().map_err(poisoned)?;
        let guild = guilds
            .get_mut(&id.raw())
            .ok_or_else(|| Error::not_found("Server"))?;
        guild.banner = key.cloned();
        Ok(guild.clone())
    }

    async fn delete(&self, id: Snowflake) -> Result<Guild, Error> {
        let mut guilds = self.guilds.write().map_err(poisoned)?;
        let guild = guilds
            .remove(&id.raw())
            .ok_or_else(|| Error::not_found("Server"))?;
        // Mitglieder loeschen
        let mut members = self.members.write().map_err(poisoned)?;
        members.retain(|(gid, _), _| gid != &id.raw());
        Ok(guild)
    }

    async fn add_member(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<GuildMember, Error> {
        let mut members = self.members.write().map_err(poisoned)?;
        let member = members
            .entry((guild_id.raw(), user_id.raw()))
            .or_insert_with(|| GuildMember {
                guild_id,
                user_id,
                joined_at_ms: now_ms(),
            });
        Ok(member.clone())
    }

    async fn member(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Option<GuildMember>, Error> {
        Ok(self
            .members
            .read()
            .map_err(poisoned)?
            .get(&(guild_id.raw(), user_id.raw()))
            .cloned())
    }

    async fn remove_member(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<(), Error> {
        let mut members = self.members.write().map_err(poisoned)?;
        members.remove(&(guild_id.raw(), user_id.raw()));
        Ok(())
    }

    async fn for_user(&self, user_id: Snowflake) -> Result<Vec<Snowflake>, Error> {
        let members = self.members.read().map_err(poisoned)?;
        let mut ids: Vec<Snowflake> = members
            .values()
            .filter(|m| m.user_id == user_id)
            .map(|m| m.guild_id)
            .collect();
        ids.sort_unstable();
        Ok(ids)
    }
}

/// Kanaele im Arbeitsspeicher.
#[derive(Debug, Default)]
pub struct MemoryChannelStore {
    channels: RwLock<HashMap<u64, Channel>>,
}

impl MemoryChannelStore {
    /// Ein leerer Speicher.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl ChannelStore for MemoryChannelStore {
    async fn insert(&self, channel: Channel) -> Result<(), Error> {
        let mut channels = self.channels.write().map_err(poisoned)?;
        if channels.contains_key(&channel.id.raw()) {
            return Err(Error::Conflict("Kanal existiert schon".to_owned()));
        }
        channels.insert(channel.id.raw(), channel);
        Ok(())
    }

    async fn by_id(&self, id: Snowflake) -> Result<Option<Channel>, Error> {
        Ok(self
            .channels
            .read()
            .map_err(poisoned)?
            .get(&id.raw())
            .cloned())
    }

    async fn update(
        &self,
        id: Snowflake,
        name: &str,
        topic: &str,
        position: i32,
        parent_id: Option<Snowflake>,
    ) -> Result<Channel, Error> {
        let mut channels = self.channels.write().map_err(poisoned)?;
        let channel = channels
            .get_mut(&id.raw())
            .ok_or_else(|| Error::not_found("Kanal"))?;
        channel.name = name.to_owned();
        channel.topic = topic.to_owned();
        channel.position = position;
        channel.parent_id = parent_id;
        Ok(channel.clone())
    }

    async fn delete(&self, id: Snowflake) -> Result<Channel, Error> {
        let mut channels = self.channels.write().map_err(poisoned)?;
        channels
            .remove(&id.raw())
            .ok_or_else(|| Error::not_found("Kanal"))
    }

    async fn for_guild(&self, guild_id: Snowflake) -> Result<Vec<Channel>, Error> {
        let channels = self.channels.read().map_err(poisoned)?;
        let mut gefunden: Vec<Channel> = channels
            .values()
            .filter(|c| c.guild_id == guild_id)
            .cloned()
            .collect();
        gefunden.sort_by_key(|c| (c.position, c.id));
        Ok(gefunden)
    }
}

/// Nachrichten im Arbeitsspeicher.
///
/// Im Betrieb liegen sie in PostgreSQL und spaeter in ScyllaDB. Hier liegen
/// sie in einer Abbildung und werden bei jeder Seite sortiert — das ist fuer
/// Tests richtig und fuer alles andere falsch.
#[derive(Debug, Default)]
pub struct MemoryMessageStore {
    messages: RwLock<HashMap<u64, Message>>,
}

impl MemoryMessageStore {
    /// Ein leerer Speicher.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl MessageStore for MemoryMessageStore {
    async fn insert(&self, message: Message) -> Result<Message, Error> {
        let mut messages = self.messages.write().map_err(poisoned)?;
        if !message.nonce.is_empty() {
            if let Some(vorhanden) = messages.values().find(|m| {
                m.channel_id == message.channel_id
                    && m.author_id == message.author_id
                    && m.nonce == message.nonce
            }) {
                return Ok(vorhanden.clone());
            }
        }
        if messages.contains_key(&message.id.raw()) {
            return Err(Error::Conflict("Nachricht existiert schon".to_owned()));
        }
        messages.insert(message.id.raw(), message.clone());
        Ok(message)
    }

    async fn by_id(&self, id: Snowflake) -> Result<Option<Message>, Error> {
        Ok(self
            .messages
            .read()
            .map_err(poisoned)?
            .get(&id.raw())
            .cloned())
    }

    async fn page(&self, channel_id: Snowflake, page: Page) -> Result<Vec<Message>, Error> {
        let messages = self.messages.read().map_err(poisoned)?;
        let mut gefunden: Vec<Message> = messages
            .values()
            .filter(|m| m.channel_id == channel_id)
            // Ausgeschrieben statt mit `map_or(true, ..)`: das eine ist
            // seit Rust 1.82 `is_none_or` und hebt die im Workspace
            // angegebene Mindestversion, das andere ruegt clippy.
            .filter(|m| match page.before {
                Some(b) => m.id < b,
                None => true,
            })
            .filter(|m| match page.after {
                Some(a) => m.id > a,
                None => true,
            })
            .cloned()
            .collect();

        let limit = page.limit as usize;
        if page.after.is_some() {
            // Die aeltesten hinter der Grenze, dann in die uebliche Ordnung
            // gedreht.
            gefunden.sort_by_key(|m| m.id);
            gefunden.truncate(limit);
            gefunden.reverse();
        } else {
            gefunden.sort_by_key(|m| std::cmp::Reverse(m.id));
            gefunden.truncate(limit);
        }
        Ok(gefunden)
    }

    async fn delete_for_channel(&self, channel_id: Snowflake) -> Result<u64, Error> {
        let mut messages = self.messages.write().map_err(poisoned)?;
        let count = messages
            .values()
            .filter(|m| m.channel_id == channel_id)
            .count() as u64;
        messages.retain(|_, m| m.channel_id != channel_id);
        Ok(count)
    }
}
