//! Gilden anlegen und betreten, Kanaele anlegen und auflisten, Nachrichten
//! schreiben und lesen.
//!
//! Vorlagen fuer die Erstbelegung einer Gilde mit Kanaelen.

use std::sync::Arc;

use rookery_core::Error;
use rookery_id::{Generator, Snowflake};

use crate::events::{Envelope, Event, EventSink};
use crate::model::{self, Channel, ChannelAttrs, ChannelKind, Guild, GuildMember, Message, Page};
use crate::store::{ChannelStore, GuildStore, MessageStore};

/// Eine Vorlage definiert Kanaele, die bei der Gilde-Erstellung angelegt
/// werden sollen. Die Felder enthalten nur den Namen — der Speicher setzt
/// die anderen Werte (Art, Position).
struct TemplateChannel {
    name: &'static str,
    kind: ChannelKind,
}

/// Eine Vorlage mit Namen und den Kanaelen, die sie anlegt.
struct Template {
    name: &'static str,
    channels: &'static [TemplateChannel],
}

/// Die vordefinierten Vorlagen.
///
/// Eine Tabelle wuerde leer bleiben: niemand kann eigene Vorlagen anlegen,
/// und der Server kennt die Auswahl fest.
const TEMPLATES: &[Template] = &[
    // Keine Vorlage: nur die Beschreibung wird uebernommen.
    Template {
        name: "leer",
        channels: &[],
    },
    // Gemeinschaft: ein Kanal und ein Bereich fuer Off-Topic.
    Template {
        name: "gemeinschaft",
        channels: &[
            TemplateChannel {
                name: "allgemein",
                kind: ChannelKind::Text,
            },
            TemplateChannel {
                name: "offtopic",
                kind: ChannelKind::Text,
            },
        ],
    },
    // Projekt: ein Bereich fuer das Projekt, mit Kanalen fuer Planung,
    // Arbeit und Ablage.
    Template {
        name: "projekt",
        channels: &[
            TemplateChannel {
                name: "planung",
                kind: ChannelKind::Text,
            },
            TemplateChannel {
                name: "arbeit",
                kind: ChannelKind::Text,
            },
            TemplateChannel {
                name: "ablage",
                kind: ChannelKind::Text,
            },
        ],
    },
];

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

    /// Ein Kanal, sofern der Aufrufer Zugriff hat.
    ///
    /// Zugriff heisst Mitgliedschaft in der Gilde. Ein Nichtmitglied
    /// bekommt [`Error::NotFound`].
    pub async fn channel_by_id(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Channel, Error> {
        let channel = self
            .channels
            .by_id(channel_id)
            .await?
            .ok_or_else(|| Error::not_found("Kanal"))?;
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

    /// Legt eine Gilde an; der Aufrufer wird Besitzer und Mitglied.
    ///
    /// Falls eine Vorlage angegeben wird, legt sie die ersten Kanaele an.
    /// Ohne Vorlage entsteht eine Gilde mit einem Textkanal `allgemein` —
    /// eine Gilde ohne Kanal ist nicht benutzbar.
    ///
    /// # Fehler
    ///
    /// [`Error::InvalidArgument`] bei unbrauchbarem Namen oder Vorlagenname,
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn create_guild(
        &self,
        owner_id: Snowflake,
        name: &str,
        description: &str,
        template: Option<&str>,
    ) -> Result<Guild, Error> {
        let name = model::normalize_guild_name(name)?;
        let description = model::normalize_guild_description(description)?;

        let guild = Guild {
            id: self.ids.next_id(),
            name,
            owner_id,
            description,
        };
        self.guilds.insert(guild.clone()).await?;

        // Besitzer wird Mitglied.
        self.guilds.add_member(guild.id, owner_id).await?;

        // Vorlage anwenden: Kanaele anlegen.
        // Ohne Vorlage: ein Textkanal "allgemein", damit die Gilde benutzbar ist.
        let channels = match template {
            Some(tn) => {
                let tmpl = TEMPLATES.iter().find(|t| t.name == tn).ok_or_else(|| {
                    Error::invalid("template", format!("unbekannte Vorlage '{tn}'"))
                })?;
                tmpl.channels
            }
            None => &[TemplateChannel {
                name: "allgemein",
                kind: ChannelKind::Text,
            }],
        };

        for (idx, tc) in channels.iter().enumerate() {
            let channel = Channel {
                id: self.ids.next_id(),
                guild_id: guild.id,
                kind: tc.kind,
                name: tc.name.to_owned(),
                topic: String::new(),
                parent_id: None,
                position: idx as i32,
            };
            self.channels.insert(channel).await?;
        }

        tracing::info!(
            guild_id = %guild.id,
            owner_id = %owner_id,
            vorlage = ?template,
            "Gilde angelegt"
        );
        self.events
            .publish(Envelope::to_user(
                owner_id,
                Event::GuildCreate(guild.clone()),
            ))
            .await;
        Ok(guild)
    }

    /// Aktualisiert Name und Beschreibung einer Gilde.
    ///
    /// Nur der Besitzer darf aendern.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn der Nutzer nicht Besitzer ist (und nicht
    /// [`Error::Forbidden`]): `403` auf eine Gilde, die es gibt, verraehte,
    /// dass es sie gibt.
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn update_guild(
        &self,
        guild_id: Snowflake,
        owner_id: Snowflake,
        name: &str,
        description: &str,
    ) -> Result<Guild, Error> {
        // Pruefen, dass der Nutzer Besitzer ist.
        let Some(guild) = self.guilds.by_id(guild_id).await? else {
            return Err(Error::not_found("Server"));
        };
        if guild.owner_id != owner_id {
            return Err(Error::not_found("Server"));
        }

        let name = model::normalize_guild_name(name)?;
        let description = model::normalize_guild_description(description)?;
        let updated = self.guilds.update(guild_id, &name, &description).await?;

        tracing::info!(%guild_id, "Gilde aktualisiert");
        self.events
            .publish(Envelope::to_guild(
                guild_id,
                Event::GuildUpdate(updated.clone()),
            ))
            .await;
        Ok(updated)
    }

    /// Loescht eine Gilde samt aller Kanaele, Nachrichten und Mitglieder.
    ///
    /// Nur der Besitzer darf loeschen.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn der Nutzer nicht Besitzer ist;
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn delete_guild(
        &self,
        guild_id: Snowflake,
        owner_id: Snowflake,
    ) -> Result<(), Error> {
        // Pruefen, dass der Nutzer Besitzer ist.
        let Some(guild) = self.guilds.by_id(guild_id).await? else {
            return Err(Error::not_found("Server"));
        };
        if guild.owner_id != owner_id {
            return Err(Error::not_found("Server"));
        }

        // Kanaele loeschen (loescht auch Nachrichten ueber CASCADE).
        let channels = self.channels.for_guild(guild_id).await?;
        for ch in channels {
            self.channels.delete(ch.id).await.ok();
        }

        let deleted = self.guilds.delete(guild_id).await?;

        tracing::info!(%guild_id, "Gilde geloescht");
        self.events
            .publish(Envelope::to_guild(guild_id, Event::GuildDelete(deleted)))
            .await;
        Ok(())
    }

    /// Nutzer verlaesst die Gilde.
    ///
    /// Der Besitzer kann nicht verlassen, solange er Besitzer ist.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn der Nutzer kein Mitglied ist;
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn leave_guild(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<(), Error> {
        let Some(guild) = self.guilds.by_id(guild_id).await? else {
            return Err(Error::not_found("Server"));
        };
        if guild.owner_id == user_id {
            return Err(Error::not_found("Server"));
        }
        self.guilds.remove_member(guild_id, user_id).await?;
        tracing::info!(%guild_id, %user_id, "Gilde verlassen");
        Ok(())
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
            return Err(Error::not_found("Server"));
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

    /// Prueft die Elternkategorie, die ein Kanal bekommen soll.
    ///
    /// Zwei Regeln in einer: die Eltern muessen eine Kategorie sein, und
    /// eine Kategorie hat selbst keine. Geprueft wurde vorher nur der
    /// zweite Fall -- damit haette ein Textkanal einen anderen Textkanal
    /// als Eltern bekommen koennen, und die Kanalliste haette eine
    /// Verschachtelung gezeigt, die es im Modell nicht gibt.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn die Kategorie fehlt; [`Error::Invalid`],
    /// wenn sie keine ist oder der Kanal selbst eine Kategorie ist.
    async fn pruefe_eltern(
        &self,
        kind: ChannelKind,
        parent_id: Option<Snowflake>,
    ) -> Result<(), Error> {
        let Some(pid) = parent_id else {
            return Ok(());
        };
        if kind == ChannelKind::Category {
            return Err(Error::invalid(
                "parent_id",
                "eine Kategorie steht nicht in einer Kategorie".to_owned(),
            ));
        }
        let eltern = self
            .channels
            .by_id(pid)
            .await?
            .ok_or_else(|| Error::not_found("Kategorie"))?;
        if eltern.kind != ChannelKind::Category {
            return Err(Error::invalid(
                "parent_id",
                "parent_id muss auf eine Kategorie zeigen".to_owned(),
            ));
        }
        Ok(())
    }

    /// Legt einen Kanal in einer Gilde an.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es die Gilde nicht gibt oder der Aufrufer
    /// nicht Mitglied ist; [`Error::InvalidArgument`] bei unbrauchbarem
    /// Namen, einer Art, die es noch nicht gibt, oder einer Kategorie in
    /// einer Kategorie.
    pub async fn create_channel(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        kind: ChannelKind,
        attrs: &ChannelAttrs<'_>,
    ) -> Result<Channel, Error> {
        self.member_of(guild_id, user_id).await?;

        // Die Art gibt es im Modell und auf dem Draht, die
        // Sprachuebertragung nicht. Ein anlegbarer Sprachkanal waere ein
        // Eintrag in der Kanalliste, der beim Anklicken nichts tut -- eine
        // Zusage ohne Deckung. Die Pruefung steht hier und nicht beim
        // Einlesen des Namens, weil es eine Fachregel ist und keine Frage
        // der Schreibweise: sie gilt auch fuer einen Aufrufer, der nicht
        // ueber REST kommt. Faellt weg, sobald es Sprache gibt.
        if kind == ChannelKind::Voice {
            return Err(Error::invalid(
                "kind",
                "Sprachkanaele gibt es noch nicht".to_owned(),
            ));
        }

        let name = model::normalize_channel_name(attrs.name)?;
        let topic = model::normalize_channel_topic(attrs.topic)?;
        self.pruefe_eltern(kind, attrs.parent_id).await?;

        let channel = Channel {
            id: self.ids.next_id(),
            guild_id,
            kind,
            name,
            topic,
            parent_id: attrs.parent_id,
            position: attrs.position,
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

    /// Aktualisiert einen Kanal.
    ///
    /// Nur ein Mitglied der Gilde darf aendern. Eine Kategorie darf nicht in
    /// einer anderen Kategorie stehen.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn Kanal oder Gilde fehlen;
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn update_channel(
        &self,
        channel_id: Snowflake,
        guild_id: Snowflake,
        user_id: Snowflake,
        attrs: &ChannelAttrs<'_>,
    ) -> Result<Channel, Error> {
        self.member_of(guild_id, user_id).await?;

        let name = model::normalize_channel_name(attrs.name)?;
        let topic = model::normalize_channel_topic(attrs.topic)?;

        // Die Art des Kanals steht nicht im Aufruf, sie ist unveraenderlich
        // -- also hier nachlesen, um die Elternpruefung fuehren zu koennen.
        let bestand = self
            .channels
            .by_id(channel_id)
            .await?
            .ok_or_else(|| Error::not_found("Kanal"))?;
        self.pruefe_eltern(bestand.kind, attrs.parent_id).await?;

        let updated = self
            .channels
            .update(channel_id, &name, &topic, attrs.position, attrs.parent_id)
            .await?;

        tracing::info!(%channel_id, "Kanal aktualisiert");
        self.events
            .publish(Envelope::to_guild(
                guild_id,
                Event::ChannelUpdate(updated.clone()),
            ))
            .await;
        Ok(updated)
    }

    /// Loescht einen Kanal.
    ///
    /// Nur ein Mitglied der Gilde darf loeschen.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn Kanal oder Gilde fehlen;
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn delete_channel(
        &self,
        channel_id: Snowflake,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<(), Error> {
        self.member_of(guild_id, user_id).await?;

        // Kanal loeschen (loescht Nachrichten ueber CASCADE).
        self.channels.delete(channel_id).await?;

        tracing::info!(%channel_id, "Kanal geloescht");
        self.events
            .publish(Envelope::to_guild(
                guild_id,
                Event::ChannelDelete(Channel {
                    id: channel_id,
                    guild_id,
                    kind: ChannelKind::Text,
                    name: String::new(),
                    topic: String::new(),
                    parent_id: None,
                    position: 0,
                }),
            ))
            .await;
        Ok(())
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
            return Err(Error::not_found("Server"));
        };
        if self.guilds.member(guild_id, user_id).await?.is_none() {
            return Err(Error::not_found("Server"));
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
