//! Gilden anlegen und betreten, Kanaele anlegen und auflisten, Nachrichten
//! schreiben und lesen.

use std::sync::Arc;

use rookery_core::Error;
use rookery_id::{Generator, Snowflake};

use crate::events::{Envelope, Event, EventSink};
use crate::model::{self, Channel, ChannelKind, Guild, GuildMember, Message, Page};
use crate::store::{ChannelStore, GuildStore, MessageStore};

/// Der Dienst hinter den Gilden-, Kanal- und Nachrichtenpfaden.
///
/// Was hier **nicht** steht, weil es eigene Schritte sind: Rollen,
/// Channel-Overwrites und die Rechteberechnung; Einladungen; Bearbeiten,
/// Loeschen, Antworten, Anhaenge, Reaktionen; Direktnachrichten. Solange es
/// keine Rechte gibt, ist Mitgliedschaft die einzige Pruefung — wer in einer
/// Gilde ist, darf dort alles.
pub struct Chat {
    guilds: Arc<dyn GuildStore>,
    channels: Arc<dyn ChannelStore>,
    messages: Arc<dyn MessageStore>,
    ids: Arc<Generator>,
    events: Arc<dyn EventSink>,
}

impl Chat {
    /// Baut den Dienst auf.
    ///
    /// `ids` ist derselbe Generator wie der des Anmeldedienstes, siehe
    /// `rookery_auth::Auth::ids_shared`. Zwei Generatoren mit derselben
    /// Knoten-ID in einem Prozess erzeugen doppelte Snowflakes.
    #[must_use]
    pub const fn new(
        guilds: Arc<dyn GuildStore>,
        channels: Arc<dyn ChannelStore>,
        messages: Arc<dyn MessageStore>,
        ids: Arc<Generator>,
        events: Arc<dyn EventSink>,
    ) -> Self {
        Self {
            guilds,
            channels,
            messages,
            ids,
            events,
        }
    }

    /// Der Gildenspeicher, fuer die Gildenliste in `READY`.
    #[must_use]
    pub fn guild_store(&self) -> Arc<dyn GuildStore> {
        Arc::clone(&self.guilds)
    }

    /// Legt eine Gilde an; der Aufrufer wird Besitzer und Mitglied.
    ///
    /// # Fehler
    ///
    /// [`Error::InvalidArgument`] bei unbrauchbarem Namen,
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn create_guild(&self, owner_id: Snowflake, name: &str) -> Result<Guild, Error> {
        let name = model::normalize_guild_name(name)?;
        let guild = Guild {
            id: self.ids.next_id(),
            name,
            owner_id,
        };
        self.guilds.insert(guild.clone()).await?;

        // Zwei Schreibvorgaenge ohne Transaktion. Scheitert der zweite,
        // steht die Gilde da und ihr Besitzer ist kein Mitglied — er kann
        // dann beitreten wie jeder andere, und darum ist Beitreten
        // idempotent. Eine Transaktion ueber zwei Speicher-Traits waere ein
        // Interface fuer Transaktionen, und das ist ein eigener Schritt.
        self.guilds.add_member(guild.id, owner_id).await?;

        tracing::info!(guild_id = %guild.id, owner_id = %owner_id, "Gilde angelegt");
        self.events
            .publish(Envelope::to_user(
                owner_id,
                Event::GuildCreate(guild.clone()),
            ))
            .await;
        Ok(guild)
    }

    /// Nimmt einen Nutzer in eine Gilde auf.
    ///
    /// Es gibt noch keine Einladungen und keine Sperren: wer die ID kennt,
    /// kommt hinein. Das ist Absicht und nicht Nachlaessigkeit — Invites,
    /// Bans und Verifizierungsstufen stehen in derselben Roadmap-Zeile wie
    /// die Rechte, und ein halbes Einladungssystem waere schlechter als
    /// keines.
    ///
    /// Idempotent: zweimal beitreten ist kein Fehler.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es die Gilde nicht gibt;
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn join_guild(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<GuildMember, Error> {
        let Some(guild) = self.guilds.by_id(guild_id).await? else {
            return Err(Error::not_found("Gilde"));
        };
        let member = self.guilds.add_member(guild_id, user_id).await?;
        tracing::info!(%guild_id, %user_id, "Gilde betreten");
        self.events
            .publish(Envelope::to_user(user_id, Event::GuildCreate(guild)))
            .await;
        Ok(member)
    }

    /// Die Gilden eines Nutzers. Das ist die Liste fuer `READY`.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn guilds_of(&self, user_id: Snowflake) -> Result<Vec<Snowflake>, Error> {
        self.guilds.for_user(user_id).await
    }

    /// Eine Gilde, sofern der Aufrufer Mitglied ist.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es sie nicht gibt oder der Aufrufer nicht
    /// Mitglied ist.
    pub async fn guild(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<Guild, Error> {
        self.member_of(guild_id, user_id).await
    }

    /// Legt einen Kanal in einer Gilde an.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es die Gilde nicht gibt oder der Aufrufer
    /// nicht Mitglied ist; [`Error::InvalidArgument`] bei unbrauchbarem
    /// Namen oder einer Art, die es noch nicht gibt.
    pub async fn create_channel(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        name: &str,
        kind: ChannelKind,
        position: i32,
    ) -> Result<Channel, Error> {
        self.member_of(guild_id, user_id).await?;
        let name = model::normalize_channel_name(name)?;
        if kind != ChannelKind::Text {
            // Sprachkanaele brauchen LiveKit und das Rechtesystem fuer die
            // Grants; Kategorien brauchen `parent_id`, und das ist Teil der
            // Kanalordnung, nicht dieses Schrittes.
            return Err(Error::invalid(
                "kind",
                format!("{} ist noch nicht gebaut, nur text", kind.as_name()),
            ));
        }

        let channel = Channel {
            id: self.ids.next_id(),
            guild_id,
            kind,
            name,
            position,
        };
        self.channels.insert(channel.clone()).await?;
        tracing::info!(channel_id = %channel.id, %guild_id, "Kanal angelegt");
        self.events
            .publish(Envelope::to_guild(
                guild_id,
                Event::ChannelCreate(channel.clone()),
            ))
            .await;
        Ok(channel)
    }

    /// Die Kanaele einer Gilde.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es die Gilde nicht gibt oder der Aufrufer
    /// nicht Mitglied ist.
    pub async fn channels(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Vec<Channel>, Error> {
        self.member_of(guild_id, user_id).await?;
        self.channels.for_guild(guild_id).await
    }

    /// Schreibt eine Nachricht in einen Kanal.
    ///
    /// Der Schreibpfad laeuft ueber REST und nicht ueber den WebSocket: so
    /// bleibt das Gateway reiner Downstream, und der Client bekommt auf eine
    /// Anfrage genau eine Antwort — mit der vollstaendigen Nachricht, gegen
    /// die er seine optimistische Kopie zusammenfuehrt.
    ///
    /// `nonce` macht den Aufruf wiederholbar: geht die Antwort im Netz
    /// verloren und schickt der Client dieselbe Nachricht erneut, kommt die
    /// vorhandene zurueck und nicht eine zweite.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Kanal nicht gibt oder der Aufrufer
    /// nicht Mitglied der Gilde ist; [`Error::InvalidArgument`] bei
    /// unbrauchbarem Text.
    pub async fn send_message(
        &self,
        channel_id: Snowflake,
        author_id: Snowflake,
        content: &str,
        nonce: &str,
    ) -> Result<Message, Error> {
        let channel = self.channel_access(channel_id, author_id).await?;
        let content = model::normalize_content(content)?;
        model::check_nonce(nonce)?;
        if channel.kind != ChannelKind::Text {
            return Err(Error::invalid(
                "channel_id",
                "in diesen Kanal kann man nicht schreiben",
            ));
        }

        let message = Message {
            id: self.ids.next_id(),
            channel_id,
            guild_id: channel.guild_id,
            author_id,
            content,
            nonce: nonce.to_owned(),
        };
        let gespeichert = self.messages.insert(message).await?;

        // Erst schreiben, dann verteilen. Die andere Reihenfolge wuerde
        // Clients eine Nachricht zeigen, die ein Neuladen nicht mehr findet.
        self.events
            .publish(Envelope::to_guild(
                channel.guild_id,
                Event::MessageCreate(gespeichert.clone()),
            ))
            .await;
        Ok(gespeichert)
    }

    /// Eine Seite aus einem Kanal, neueste zuerst.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Kanal nicht gibt oder der Aufrufer
    /// nicht Mitglied der Gilde ist; [`Error::InvalidArgument`] bei
    /// unbrauchbaren Seitenangaben.
    pub async fn messages(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
        page: Page,
    ) -> Result<Vec<Message>, Error> {
        let page = page.check()?;
        self.channel_access(channel_id, user_id).await?;
        self.messages.page(channel_id, page).await
    }

    /// Prueft die Mitgliedschaft und gibt die Gilde zurueck.
    ///
    /// Ein Nichtmitglied bekommt [`Error::NotFound`] und nicht
    /// [`Error::Forbidden`]: `403` auf eine Gilde, die es gibt, verraet, dass
    /// es sie gibt. Das ist bei privaten Gilden genau die Auskunft, die
    /// niemand geben will.
    async fn member_of(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<Guild, Error> {
        let Some(guild) = self.guilds.by_id(guild_id).await? else {
            return Err(Error::not_found("Gilde"));
        };
        if self.guilds.member(guild_id, user_id).await?.is_none() {
            return Err(Error::not_found("Gilde"));
        }
        Ok(guild)
    }

    /// Prueft den Zugang zu einem Kanal und gibt ihn zurueck.
    async fn channel_access(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Channel, Error> {
        let Some(channel) = self.channels.by_id(channel_id).await? else {
            return Err(Error::not_found("Kanal"));
        };
        // Hier wird spaeter die Rechteberechnung stehen: VIEW_CHANNEL und
        // SEND_MESSAGES aus Rollen und Overwrites, gecacht in Redis. Bis
        // dahin ist Mitgliedschaft in der Gilde die ganze Pruefung.
        if self
            .guilds
            .member(channel.guild_id, user_id)
            .await?
            .is_none()
        {
            return Err(Error::not_found("Kanal"));
        }
        Ok(channel)
    }
}

impl std::fmt::Debug for Chat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Die Speicher hinter `dyn` koennen kein Debug; der Knoten ist das,
        // was man im Protokoll sehen will.
        f.debug_struct("Chat")
            .field("node", &self.ids.node())
            .finish_non_exhaustive()
    }
}
