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

use std::collections::{BTreeSet, HashMap};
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
    /// Nur Kanaele **mit** diesem Server. Ein Kanal ohne Server taucht hier
    /// nie auf — er gehoert in keine Kanalliste einer Gilde.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn for_guild(&self, guild_id: Snowflake) -> Result<Vec<Channel>, Error>;

    /// Die Teilnehmer eines Kanals, aufsteigend nach ID.
    ///
    /// Bei einem Server-Kanal leer: er hat keine eigenen Teilnehmer, er hat
    /// die Mitglieder seines Servers.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn recipients(&self, channel_id: Snowflake) -> Result<Vec<Snowflake>, Error>;

    /// Ob ein Nutzer an diesem Kanal teilnimmt.
    ///
    /// Eigene Methode und nicht `recipients(..).contains(..)`: das ist die
    /// Pruefung auf dem Zugangspfad eines Kanals ohne Server, und sie soll
    /// eine Zeile lesen und nicht die ganze Teilnehmerliste.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn is_recipient(&self, channel_id: Snowflake, user_id: Snowflake) -> Result<bool, Error>;

    /// Nimmt einen Teilnehmer auf.
    ///
    /// Idempotent: wer schon teilnimmt, bleibt es, und es ist kein Fehler.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn add_recipient(&self, channel_id: Snowflake, user_id: Snowflake) -> Result<(), Error>;

    /// Entfernt einen Teilnehmer.
    ///
    /// Wer nicht teilnimmt, ist danach genauso nicht dabei — kein Fehler.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn remove_recipient(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<(), Error>;

    /// Alle Kanaele ohne Server, an denen ein Nutzer teilnimmt.
    ///
    /// Aufsteigend nach ID, also aelteste zuerst; eine Sortierung nach der
    /// letzten Nachricht braucht einen Lesezustand, den es noch nicht gibt.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn dm_for_user(&self, user_id: Snowflake) -> Result<Vec<Channel>, Error>;

    /// Der 1:1-Kanal zwischen genau diesen zwei, falls es ihn gibt.
    ///
    /// „Genau diese zwei" heisst: Art [`crate::ChannelKind::Dm`] und die
    /// Teilnehmermenge ist exakt `{a, b}`. Ein Gruppen-Kanal, in dem beide
    /// vorkommen, ist ausdruecklich **nicht** gemeint — sonst wuerde ein
    /// zweites Anlegen eine bestehende Gruppe zurueckgeben.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    async fn find_dm(&self, a: Snowflake, b: Snowflake) -> Result<Option<Channel>, Error>;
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

    async fn recipients(&self, channel_id: Snowflake) -> Result<Vec<Snowflake>, Error> {
        (**self).recipients(channel_id).await
    }

    async fn is_recipient(&self, channel_id: Snowflake, user_id: Snowflake) -> Result<bool, Error> {
        (**self).is_recipient(channel_id, user_id).await
    }

    async fn add_recipient(&self, channel_id: Snowflake, user_id: Snowflake) -> Result<(), Error> {
        (**self).add_recipient(channel_id, user_id).await
    }

    async fn remove_recipient(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<(), Error> {
        (**self).remove_recipient(channel_id, user_id).await
    }

    async fn dm_for_user(&self, user_id: Snowflake) -> Result<Vec<Channel>, Error> {
        (**self).dm_for_user(user_id).await
    }

    async fn find_dm(&self, a: Snowflake, b: Snowflake) -> Result<Option<Channel>, Error> {
        (**self).find_dm(a, b).await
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
///
/// Die Teilnehmer liegen neben den Kanaelen und nicht im `Channel` selbst:
/// genau wie in PostgreSQL, wo `channel_recipients` eine eigene Tabelle ist.
/// Haetten die Zeilen zwei Orte, wuerden `add_recipient` und ein spaeter
/// gelesener Kanal irgendwann auseinanderlaufen.
#[derive(Debug, Default)]
pub struct MemoryChannelStore {
    channels: RwLock<HashMap<u64, Channel>>,
    recipients: RwLock<HashMap<u64, BTreeSet<u64>>>,
}

impl MemoryChannelStore {
    /// Ein leerer Speicher.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Haengt die Teilnehmer an einen gelesenen Kanal.
    ///
    /// Nur fuer Kanaele **ohne** Server: ein Server-Kanal hat keine eigenen
    /// Teilnehmer, und die Kanalliste einer Gilde braucht sie nie.
    fn mit_teilnehmern(&self, mut channel: Channel) -> Result<Channel, Error> {
        if channel.guild_id.is_some() {
            return Ok(channel);
        }
        let alle = self.recipients.read().map_err(poisoned)?;
        channel.recipients = alle
            .get(&channel.id.raw())
            .map(|s| s.iter().copied().map(Snowflake::from_raw).collect())
            .unwrap_or_default();
        Ok(channel)
    }
}

#[async_trait]
impl ChannelStore for MemoryChannelStore {
    async fn insert(&self, channel: Channel) -> Result<(), Error> {
        let mut channels = self.channels.write().map_err(poisoned)?;
        if channels.contains_key(&channel.id.raw()) {
            return Err(Error::Conflict("Kanal existiert schon".to_owned()));
        }
        // Die Teilnehmer, die am Kanal stehen, gehen mit in die eigene
        // Ablage. Sie stillschweigend zu verwerfen waere die schlimmere
        // Variante: ein Kanal ohne Server und ohne Teilnehmer ist fuer
        // niemanden zugaenglich, und niemand wuerde es am Aufruf merken.
        if !channel.recipients.is_empty() {
            let mut alle = self.recipients.write().map_err(poisoned)?;
            let menge = alle.entry(channel.id.raw()).or_default();
            for r in &channel.recipients {
                menge.insert(r.raw());
            }
        }
        channels.insert(
            channel.id.raw(),
            Channel {
                recipients: Vec::new(),
                ..channel
            },
        );
        Ok(())
    }

    async fn by_id(&self, id: Snowflake) -> Result<Option<Channel>, Error> {
        let gefunden = self
            .channels
            .read()
            .map_err(poisoned)?
            .get(&id.raw())
            .cloned();
        gefunden.map(|c| self.mit_teilnehmern(c)).transpose()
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
        let kopie = channel.clone();
        drop(channels);
        self.mit_teilnehmern(kopie)
    }

    async fn delete(&self, id: Snowflake) -> Result<Channel, Error> {
        let mut channels = self.channels.write().map_err(poisoned)?;
        let channel = channels
            .remove(&id.raw())
            .ok_or_else(|| Error::not_found("Kanal"))?;
        // Die Teilnehmerzeilen gehen mit — in PostgreSQL erledigt das
        // ON DELETE CASCADE, hier muss es dastehen.
        let mut alle = self.recipients.write().map_err(poisoned)?;
        let teilnehmer = alle.remove(&id.raw()).unwrap_or_default();
        Ok(Channel {
            recipients: if channel.guild_id.is_some() {
                Vec::new()
            } else {
                teilnehmer.into_iter().map(Snowflake::from_raw).collect()
            },
            ..channel
        })
    }

    async fn for_guild(&self, guild_id: Snowflake) -> Result<Vec<Channel>, Error> {
        let channels = self.channels.read().map_err(poisoned)?;
        // `== Some(guild_id)` und nicht `== guild_id`: ein Kanal ohne Server
        // gehoert in keine Kanalliste einer Gilde.
        let mut gefunden: Vec<Channel> = channels
            .values()
            .filter(|c| c.guild_id == Some(guild_id))
            .cloned()
            .collect();
        gefunden.sort_by_key(|c| (c.position, c.id));
        Ok(gefunden)
    }

    async fn recipients(&self, channel_id: Snowflake) -> Result<Vec<Snowflake>, Error> {
        let alle = self.recipients.read().map_err(poisoned)?;
        Ok(alle
            .get(&channel_id.raw())
            .map(|s| s.iter().copied().map(Snowflake::from_raw).collect())
            .unwrap_or_default())
    }

    async fn is_recipient(&self, channel_id: Snowflake, user_id: Snowflake) -> Result<bool, Error> {
        let alle = self.recipients.read().map_err(poisoned)?;
        Ok(alle
            .get(&channel_id.raw())
            .is_some_and(|s| s.contains(&user_id.raw())))
    }

    async fn add_recipient(&self, channel_id: Snowflake, user_id: Snowflake) -> Result<(), Error> {
        let mut alle = self.recipients.write().map_err(poisoned)?;
        alle.entry(channel_id.raw())
            .or_default()
            .insert(user_id.raw());
        Ok(())
    }

    async fn remove_recipient(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<(), Error> {
        let mut alle = self.recipients.write().map_err(poisoned)?;
        if let Some(menge) = alle.get_mut(&channel_id.raw()) {
            menge.remove(&user_id.raw());
            // Eine leere Menge stehen zu lassen waere ein Kanal, der in
            // `is_recipient` noch einen Eintrag hat, nur einen leeren.
            if menge.is_empty() {
                alle.remove(&channel_id.raw());
            }
        }
        Ok(())
    }

    async fn dm_for_user(&self, user_id: Snowflake) -> Result<Vec<Channel>, Error> {
        let dabei: Vec<u64> = {
            let alle = self.recipients.read().map_err(poisoned)?;
            alle.iter()
                .filter(|(_, menge)| menge.contains(&user_id.raw()))
                .map(|(id, _)| *id)
                .collect()
        };
        let channels = self.channels.read().map_err(poisoned)?;
        let mut gefunden: Vec<Channel> = dabei
            .iter()
            .filter_map(|id| channels.get(id))
            .filter(|c| c.guild_id.is_none())
            .cloned()
            .collect();
        gefunden.sort_by_key(|c| c.id);
        drop(channels);
        gefunden
            .into_iter()
            .map(|c| self.mit_teilnehmern(c))
            .collect()
    }

    async fn find_dm(&self, a: Snowflake, b: Snowflake) -> Result<Option<Channel>, Error> {
        let erwartet: BTreeSet<u64> = [a.raw(), b.raw()].into_iter().collect();
        let passend: Option<u64> = {
            let alle = self.recipients.read().map_err(poisoned)?;
            alle.iter()
                .find(|(_, menge)| **menge == erwartet)
                .map(|(id, _)| *id)
        };
        let Some(id) = passend else {
            return Ok(None);
        };
        let channel = self.channels.read().map_err(poisoned)?.get(&id).cloned();
        // Die Teilnehmermenge allein genuegt nicht: ein Gruppen-Kanal mit
        // genau zwei Leuten ist kein 1:1-Kanal, und ein zweites Anlegen
        // soll ihn nicht zurueckgeben.
        match channel {
            Some(c) if c.kind == crate::model::ChannelKind::Dm && c.guild_id.is_none() => {
                self.mit_teilnehmern(c).map(Some)
            }
            _ => Ok(None),
        }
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
