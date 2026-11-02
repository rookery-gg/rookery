//! Gilden anlegen und betreten, Kanaele anlegen und auflisten, Nachrichten
//! schreiben und lesen.
//!
//! Vorlagen fuer die Erstbelegung einer Gilde mit Kategorien und Kanaelen.

use std::sync::Arc;

use rookery_core::Error;
use rookery_files::{FilePurpose, Files};
use rookery_id::{Generator, Snowflake};

use crate::events::{Envelope, Event, EventSink};
use crate::model::{self, Channel, ChannelAttrs, ChannelKind, Guild, GuildMember, Message, Page};
use crate::relationship::{Relationship, RelationshipState};
use crate::store::{ChannelStore, GuildStore, MessageStore, RelationshipStore};

/// Eine Kategorie einer Vorlage samt der Kanaele, die darin entstehen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemplateCategory {
    /// Name der Kategorie, so wie sie angelegt wird.
    pub name: &'static str,
    /// Die Kanaele dieser Kategorie, in der Reihenfolge, in der sie
    /// entstehen. Nie leer: eine Kategorie ohne Kanal ist eine Ueberschrift
    /// ohne Inhalt.
    pub channels: &'static [&'static str],
}

/// Eine Vorlage fuer die Erstbelegung eines Servers mit Kanaelen.
///
/// Alles ist `&'static`: die Auswahl steht im Programm, nicht in der
/// Datenbank. Eine Tabelle wuerde leer bleiben, weil niemand eigene
/// Vorlagen anlegen kann, und [`guild_templates`] kostet damit weder
/// Allokation noch Datenbankweg — ein Client kann die Liste bei jeder
/// Anfrage ausliefern.
///
/// Es gibt kein Feld fuer die Kanalart: jeder Kanal jeder Vorlage ist ein
/// Textkanal. Warum, steht an der Liste der Vorlagen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GuildTemplate {
    /// Der technische Name. Genau dieser Wert gehoert ins Feld `template`
    /// der REST-Anfrage, die einen Server anlegt.
    pub name: &'static str,
    /// Der Titel fuer die Auswahl in der Oberflaeche, auf Deutsch.
    pub title: &'static str,
    /// Kanaele, die in keiner Kategorie stehen. Sie entstehen vor den
    /// Kategorien und stehen damit auch in der Liste vor ihnen.
    pub channels: &'static [&'static str],
    /// Die Kategorien, in der Reihenfolge, in der sie entstehen.
    pub categories: &'static [TemplateCategory],
}

/// Die vordefinierten Vorlagen, in der Reihenfolge, in der ein Client sie
/// anbieten soll.
///
/// **Keine Sprachkanaele.** Jeder Kanal hier ist ein Textkanal, auch in
/// `gaming`, wo man als erstes einen Sprachkanal erwartet.
/// [`Chat::create_channel`] lehnt [`ChannelKind::Voice`] ab, solange es
/// keine Sprachuebertragung gibt; eine Vorlage, die einen anlegt, haette
/// genau das in die Welt gesetzt, was dort verhindert wird — einen Eintrag
/// in der Kanalliste, der beim Anklicken nichts tut. Sobald es Sprache
/// gibt, gehoeren sie hierher: in `gaming` unter `spiele`, in `freunde`
/// unter `alltag`, in `clubs` unter `termine`.
///
/// **Und keine Kanaele fuer Bilder, Dateien oder Ankuendigungen**, aus
/// demselben Grund: Anhaenge gibt es noch nicht, Rollen auch nicht. Ein
/// Kanal `bilder` waere einer, in dem kein Bild liegen kann, und ein Kanal
/// `vorstand` einer, den jedes Mitglied mitliest.
///
/// **`leer` bleibt.** Ohne Vorlage legt [`Chat::create_guild`] einen
/// Textkanal `allgemein` an, damit der Server benutzbar ist — `leer` ist
/// damit der einzige Weg zu einem Server ohne *jeden* Kanal, und wer die
/// Struktur selbst baut, will genau den. Es steht am Ende der Liste, weil
/// es die Auswahl fuer die ist, die keine Auswahl wollen.
///
/// `gemeinschaft` und `projekt` sind dagegen weggefallen: beide waren
/// flache Kanallisten, die `freunde` und `clubs` besser abdecken, und kein
/// Client hat sie je angeboten. Zu migrieren ist nichts — eine Vorlage
/// wirkt nur beim Anlegen und wird nirgends gespeichert.
const TEMPLATES: &[GuildTemplate] = &[
    // `allgemein` steht in jeder Vorlage ausserhalb der Kategorien: es
    // gehoert in keine, und es ist derselbe Kanal, den ein Server ohne
    // Vorlage bekommt.
    GuildTemplate {
        name: "gaming",
        title: "Gaming",
        channels: &["allgemein"],
        categories: &[
            TemplateCategory {
                name: "spiele",
                channels: &["spielsuche", "tipps", "neuigkeiten"],
            },
            TemplateCategory {
                name: "organisation",
                channels: &["termine", "turniere"],
            },
        ],
    },
    // Die Faecher sind Beispiele und zum Umbenennen gedacht: welche eine
    // Klasse hat, kann der Server nicht wissen. Darum vier gaengige und
    // nicht ein Dutzend.
    GuildTemplate {
        name: "schule",
        title: "Schule",
        channels: &["allgemein"],
        categories: &[
            TemplateCategory {
                name: "unterricht",
                channels: &["mathe", "deutsch", "sprachen", "naturwissenschaften"],
            },
            TemplateCategory {
                name: "lernen",
                channels: &["hausaufgaben", "klausuren", "lerngruppen"],
            },
        ],
    },
    GuildTemplate {
        name: "freunde",
        title: "Freunde",
        channels: &["allgemein"],
        categories: &[
            TemplateCategory {
                name: "alltag",
                channels: &["plaudern", "musik", "essen"],
            },
            TemplateCategory {
                name: "planung",
                channels: &["termine", "unternehmungen", "urlaub"],
            },
        ],
    },
    GuildTemplate {
        name: "clubs",
        title: "Clubs",
        channels: &["allgemein"],
        categories: &[
            TemplateCategory {
                name: "mitglieder",
                channels: &["vorstellungen", "ideen"],
            },
            TemplateCategory {
                name: "termine",
                channels: &["treffen", "veranstaltungen"],
            },
            TemplateCategory {
                name: "organisation",
                channels: &["aufgaben", "protokolle"],
            },
        ],
    },
    GuildTemplate {
        name: "leer",
        title: "Leer",
        channels: &[],
        categories: &[],
    },
];

/// Die Vorlagen, die [`Chat::create_guild`] im Feld `template` annimmt.
///
/// Damit kann ein Client die Auswahl anzeigen, ohne die Namen zu doppeln —
/// und `create_guild` liest dieselbe Liste, damit es nur eine Quelle gibt.
#[must_use]
pub const fn guild_templates() -> &'static [GuildTemplate] {
    TEMPLATES
}

/// Der Dienst hinter den Gilden-, Kanal- und Nachrichtenpfaden.
///
/// Was hier **nicht** steht, weil es eigene Schritte sind: Rollen,
/// Channel-Overwrites und die Rechteberechnung; Einladungen; Bearbeiten,
/// Loeschen, Antworten, Anhaenge, Reaktionen. Solange es keine Rechte gibt,
/// ist Mitgliedschaft die einzige Pruefung — wer in einer Gilde ist, darf
/// dort alles.
///
/// **Direktnachrichten** sind halb da: das Modell traegt Kanaele ohne Server
/// ([`Channel::guild_id`] ist `Option`), der Zugang ueber die Teilnehmer
/// entscheidet in [`Chat::channel_access`], und die Datenbank kennt
/// `channel_recipients`. Was fehlt, sind die Wege, auf denen ein solcher
/// Kanal entsteht und seine Nachrichten verteilt werden — `POST
/// /api/v1/users/@me/channels`, die Teilnehmerpfade und das Verteilen je
/// Teilnehmer. Bis dahin kann es keinen Kanal ohne Server geben, und die
/// Stellen, die ihn behandeln muessten, sagen das an sich selbst.
///
/// **Freundschaften** sind vollstaendig da — mit einer Ausnahme, und die ist
/// Absicht: dieser Dienst kennt **keine Nutzer, nur IDs**, und das soll so
/// bleiben. Die Suche nach einem exakten Benutzernamen gehoert darum nicht
/// hierher, sondern in den REST-Handler, der sie mit
/// `rookery_auth::Auth::user_by_username` fuehrt und dann mit zwei IDs
/// hereinkommt. Das ist der Grund, warum `POST
/// /api/v1/users/@me/relationships` einen Namen nimmt und
/// [`Chat::request_friendship`] zwei IDs: einen `UserStore` hier
/// hereinzuziehen, nur damit die Signatur huebscher aussieht, waere eine
/// Abhaengigkeit von `rookery-auth` fuer eine einzige Zeile.
pub struct Chat {
    guilds: Arc<dyn GuildStore>,
    channels: Arc<dyn ChannelStore>,
    messages: Arc<dyn MessageStore>,
    relationships: Arc<dyn RelationshipStore>,
    ids: Arc<Generator>,
    events: Arc<dyn EventSink>,
    files: Arc<Files>,
}

impl Chat {
    /// Baut den Dienst auf.
    ///
    /// `ids` ist derselbe Generator wie der des Anmeldedienstes, siehe
    /// `rookery_auth::Auth::ids_shared`. Zwei Generatoren mit derselben
    /// Knoten-ID in einem Prozess erzeugen doppelte Snowflakes.
    ///
    /// `files` ist derselbe Dateidienst, der auch in `AppState` steht. Ein
    /// zweiter um denselben Speicher waere heute gleichwertig und beim
    /// ersten Zwischenspeicher im Dienst nicht mehr.
    #[must_use]
    pub const fn new(
        guilds: Arc<dyn GuildStore>,
        channels: Arc<dyn ChannelStore>,
        messages: Arc<dyn MessageStore>,
        relationships: Arc<dyn RelationshipStore>,
        ids: Arc<Generator>,
        events: Arc<dyn EventSink>,
        files: Arc<Files>,
    ) -> Self {
        Self {
            guilds,
            channels,
            messages,
            relationships,
            ids,
            events,
            files,
        }
    }

    /// Der Gildenspeicher, fuer die Gildenliste in `READY`.
    #[must_use]
    pub fn guild_store(&self) -> Arc<dyn GuildStore> {
        Arc::clone(&self.guilds)
    }

    /// Ein Kanal, sofern der Aufrufer Zugriff hat.
    ///
    /// Zugriff heisst bei einem Server-Kanal Mitgliedschaft in der Gilde und
    /// bei einem Kanal ohne Server Teilnahme an diesem Kanal. Wer keines von
    /// beidem ist, bekommt [`Error::NotFound`].
    ///
    /// Dasselbe wie [`Chat::channel_access`], nur oeffentlich — die REST-API
    /// braucht den Kanal, um seinen Server zu erfahren.
    pub async fn channel_by_id(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Channel, Error> {
        self.channel_access(channel_id, user_id).await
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
            // Ohne Logo und ohne Banner. Beides wird nach dem Anlegen
            // gesetzt — ein Bild reist nicht im JSON-Koerper, der den Server
            // anlegt, sondern als Rumpf seiner eigenen Anfrage.
            icon: None,
            banner: None,
        };
        self.guilds.insert(guild.clone()).await?;

        // Besitzer wird Mitglied.
        self.guilds.add_member(guild.id, owner_id).await?;

        // Vorlage anwenden. Ohne Vorlage: ein Textkanal "allgemein", damit
        // die Gilde benutzbar ist; die Vorlage "leer" ist der
        // ausdrueckliche Wunsch nach keinem einzigen Kanal.
        let gewaehlt = template
            .map(|tn| {
                TEMPLATES
                    .iter()
                    .find(|t| t.name == tn)
                    .ok_or_else(|| Error::invalid("template", format!("unbekannte Vorlage '{tn}'")))
            })
            .transpose()?;

        // `position` zaehlt ueber die ganze Vorlage hinweg hoch, in der
        // Reihenfolge, in der die Liste gelesen wird: erst die Kanaele ohne
        // Kategorie, dann je Kategorie sie selbst und ihre Kanaele. Nicht je
        // Elternteil wieder bei 0 wie bei Discord — die Kanalliste kommt
        // heute flach und nach `position` sortiert beim Client an, und flach
        // gelesen stuenden die Kanaele dann vor ihren Kategorien. Dieser
        // Zaehler bleibt richtig, sobald ein Client nach `parent_id`
        // gruppiert; umgekehrt gilt das nicht.
        let mut position = 0;
        match gewaehlt {
            Some(t) => {
                for name in t.channels {
                    self.vorlagenkanal(guild.id, ChannelKind::Text, name, None, &mut position)
                        .await?;
                }
                for kategorie in t.categories {
                    // Die Kategorie zuerst: ihre Snowflake ist die
                    // `parent_id` der Kanaele darunter.
                    let eltern = self
                        .vorlagenkanal(
                            guild.id,
                            ChannelKind::Category,
                            kategorie.name,
                            None,
                            &mut position,
                        )
                        .await?;
                    for name in kategorie.channels {
                        self.vorlagenkanal(
                            guild.id,
                            ChannelKind::Text,
                            name,
                            Some(eltern),
                            &mut position,
                        )
                        .await?;
                    }
                }
            }
            None => {
                self.vorlagenkanal(
                    guild.id,
                    ChannelKind::Text,
                    "allgemein",
                    None,
                    &mut position,
                )
                .await?;
            }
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

    /// Legt einen Kanal einer Vorlage an und zaehlt `position` weiter.
    ///
    /// Geht bewusst nicht ueber [`Chat::create_channel`]: das prueft die
    /// Mitgliedschaft noch einmal, liest die Elternkategorie zur Pruefung
    /// aus dem Speicher zurueck und verteilt ein `ChannelCreate` an eine
    /// Gilde, die in diesem Moment noch niemand abonniert hat. Die Namen
    /// hier stehen im Programm und nicht in einer Anfrage, und das `READY`
    /// des Besitzers bringt die Kanaele ohnehin mit.
    ///
    /// Gibt die Snowflake zurueck, damit eine Kategorie sie als `parent_id`
    /// an ihre Kanaele weitergeben kann.
    async fn vorlagenkanal(
        &self,
        guild_id: Snowflake,
        kind: ChannelKind,
        name: &str,
        parent_id: Option<Snowflake>,
        position: &mut i32,
    ) -> Result<Snowflake, Error> {
        let channel = Channel {
            id: self.ids.next_id(),
            guild_id: Some(guild_id),
            kind,
            name: name.to_owned(),
            topic: String::new(),
            parent_id,
            position: *position,
            // Ein Server-Kanal hat keine eigenen Teilnehmer; er hat die
            // Mitglieder seines Servers.
            recipients: Vec::new(),
        };
        *position += 1;
        let id = channel.id;
        self.channels.insert(channel).await?;
        Ok(id)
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

    /// Setzt das Serverlogo aus den hochgeladenen Bytes.
    ///
    /// **Nur der Besitzer.** Hier muss spaeter das Recht „Server verwalten"
    /// greifen; bis es Rollen gibt, ist die Besitzerpruefung die *ganze*
    /// Pruefung. Ein eigenes Platzhalter-Recht an dieser Stelle waere ein
    /// halbes Rechtesystem, und das ist schlechter als keines — zumal
    /// [`Chat::update_guild`] daneben genau dasselbe prueft.
    ///
    /// Die Reihenfolge ist der Kern dieser Methode: **zuerst** wird
    /// geprueft, wer fragt, **danach** wird die Datei angenommen. Umgekehrt
    /// koennte ein Fremder die Tabelle `files` mit Bildern fuellen, obwohl
    /// er diesen Server nie aendern darf — und weil heute nichts
    /// aufgeraeumt wird, blieben sie liegen.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Server nicht gibt oder der Aufrufer
    /// nicht Besitzer ist (und nicht [`Error::Forbidden`]);
    /// [`Error::PayloadTooLarge`] bei einem zu grossen Bild;
    /// [`Error::InvalidArgument`], wenn die Bytes kein erlaubtes Bildformat
    /// sind; [`Error::Internal`] bei Speicherfehlern.
    pub async fn set_guild_icon(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        bytes: Vec<u8>,
    ) -> Result<Guild, Error> {
        self.besitzer_von(guild_id, user_id).await?;
        let datei = self.files.store(FilePurpose::Icon, bytes).await?;
        let updated = self.guilds.set_icon(guild_id, Some(&datei.key)).await?;
        self.branding_verteilen(guild_id, &updated, "Serverlogo gesetzt")
            .await;
        Ok(updated)
    }

    /// Entfernt das Serverlogo.
    ///
    /// **Nur der Besitzer** — dieselbe Pruefung und dieselbe Luecke wie bei
    /// [`Chat::set_guild_icon`]: hier muss spaeter „Server verwalten"
    /// greifen, heute ist der Besitzer die ganze Pruefung.
    ///
    /// Entfernt wird nur der **Verweis**, nicht die Bytes. Warum, steht im
    /// Modulkommentar von `rookery_files::store`.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Server nicht gibt oder der Aufrufer
    /// nicht Besitzer ist; [`Error::Internal`] bei Speicherfehlern.
    pub async fn clear_guild_icon(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Guild, Error> {
        self.besitzer_von(guild_id, user_id).await?;
        let updated = self.guilds.set_icon(guild_id, None).await?;
        self.branding_verteilen(guild_id, &updated, "Serverlogo entfernt")
            .await;
        Ok(updated)
    }

    /// Setzt das Serverbanner aus den hochgeladenen Bytes.
    ///
    /// **Nur der Besitzer** — dieselbe Pruefung und dieselbe Luecke wie bei
    /// [`Chat::set_guild_icon`]: hier muss spaeter „Server verwalten"
    /// greifen, heute ist der Besitzer die ganze Pruefung. Und dieselbe
    /// Reihenfolge: erst pruefen, dann annehmen.
    ///
    /// Ein Banner darf groesser sein als ein Logo; die Grenze steht an
    /// [`FilePurpose`].
    ///
    /// # Fehler
    ///
    /// Wie [`Chat::set_guild_icon`].
    pub async fn set_guild_banner(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        bytes: Vec<u8>,
    ) -> Result<Guild, Error> {
        self.besitzer_von(guild_id, user_id).await?;
        let datei = self.files.store(FilePurpose::Banner, bytes).await?;
        let updated = self.guilds.set_banner(guild_id, Some(&datei.key)).await?;
        self.branding_verteilen(guild_id, &updated, "Serverbanner gesetzt")
            .await;
        Ok(updated)
    }

    /// Entfernt das Serverbanner.
    ///
    /// **Nur der Besitzer** — dieselbe Pruefung und dieselbe Luecke wie bei
    /// [`Chat::set_guild_icon`]: hier muss spaeter „Server verwalten"
    /// greifen, heute ist der Besitzer die ganze Pruefung. Entfernt wird
    /// nur der Verweis, nicht die Bytes.
    ///
    /// # Fehler
    ///
    /// Wie [`Chat::clear_guild_icon`].
    pub async fn clear_guild_banner(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Guild, Error> {
        self.besitzer_von(guild_id, user_id).await?;
        let updated = self.guilds.set_banner(guild_id, None).await?;
        self.branding_verteilen(guild_id, &updated, "Serverbanner entfernt")
            .await;
        Ok(updated)
    }

    /// Prueft, dass der Aufrufer Besitzer ist, und gibt die Gilde zurueck.
    ///
    /// Ein Nichtbesitzer bekommt [`Error::NotFound`] und nicht
    /// [`Error::Forbidden`], auch wenn er Mitglied ist: `403` auf einen
    /// Server, den es gibt, verraet, dass es ihn gibt.
    async fn besitzer_von(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<Guild, Error> {
        let Some(guild) = self.guilds.by_id(guild_id).await? else {
            return Err(Error::not_found("Server"));
        };
        if guild.owner_id != user_id {
            return Err(Error::not_found("Server"));
        }
        Ok(guild)
    }

    /// Verteilt die geaenderte Gilde an ihre Mitglieder.
    ///
    /// `GuildUpdate` und kein eigenes Ereignis fuer Logo und Banner: die
    /// Begruendung steht an den neuen Feldern in `gateway.proto` — das
    /// Ereignis traegt die ganze Gilde, und ein zweiter Weg fuer dieselbe
    /// Tatsache muesste von jedem Client behandelt werden.
    async fn branding_verteilen(&self, guild_id: Snowflake, guild: &Guild, was: &'static str) {
        tracing::info!(%guild_id, "{was}");
        self.events
            .publish(Envelope::to_guild(
                guild_id,
                Event::GuildUpdate(guild.clone()),
            ))
            .await;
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
        // Ueber diese Route entsteht ein Kanal **in einem Server**, und ein
        // Kanal ohne Server ist genau das nicht. Darum abgelehnt wie ein
        // Sprachkanal darueber -- nicht weil die Art fehlte, sondern weil
        // sie hier nicht hergehoert. Entstehen soll sie unter
        // `POST /api/v1/users/@me/channels`, wo die Teilnehmer im Koerper
        // stehen und Freundschaft geprueft werden kann; diesen Weg baut der
        // naechste Schritt.
        if matches!(kind, ChannelKind::Dm | ChannelKind::GroupDm) {
            return Err(Error::invalid(
                "kind",
                "Direktnachrichten entstehen nicht in einem Server".to_owned(),
            ));
        }

        let name = model::normalize_channel_name(attrs.name)?;
        let topic = model::normalize_channel_topic(attrs.topic)?;
        self.pruefe_eltern(kind, attrs.parent_id).await?;

        let channel = Channel {
            id: self.ids.next_id(),
            guild_id: Some(guild_id),
            kind,
            name,
            topic,
            parent_id: attrs.parent_id,
            position: attrs.position,
            recipients: Vec::new(),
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
        // Diese Methode ist der Weg ueber die Server-Routen: sie nimmt eine
        // Gilde, prueft Mitgliedschaft darin und verteilt an sie. Eine
        // Direktnachricht gehoert nicht hierher — ihr Gruppenname aendert
        // sich auf demselben REST-Pfad, aber hinter einer eigenen
        // Verzweigung an `channel.guild_id`, und die baut der naechste
        // Schritt.
        if matches!(bestand.kind, ChannelKind::Dm | ChannelKind::GroupDm) {
            return Err(Error::invalid(
                "channel_id",
                "ein Kanal ohne Server wird nicht ueber die Server-Routen geaendert".to_owned(),
            ));
        }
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

        // Erst nachlesen, dann loeschen: aus demselben Grund wie in
        // `update_channel` darf ein Kanal ohne Server nicht ueber die
        // Server-Routen verschwinden. Ein Teilnehmer verlaesst ihn mit
        // `DELETE /api/v1/channels/{id}/recipients/@me`, und diesen Weg baut
        // der naechste Schritt.
        let bestand = self
            .channels
            .by_id(channel_id)
            .await?
            .ok_or_else(|| Error::not_found("Kanal"))?;
        if matches!(bestand.kind, ChannelKind::Dm | ChannelKind::GroupDm) {
            return Err(Error::invalid(
                "channel_id",
                "ein Kanal ohne Server wird nicht ueber die Server-Routen geloescht".to_owned(),
            ));
        }

        // Kanal loeschen (loescht Nachrichten ueber CASCADE).
        self.channels.delete(channel_id).await?;

        tracing::info!(%channel_id, "Kanal geloescht");
        self.events
            .publish(Envelope::to_guild(
                guild_id,
                Event::ChannelDelete(Channel {
                    id: channel_id,
                    guild_id: Some(guild_id),
                    kind: ChannelKind::Text,
                    name: String::new(),
                    topic: String::new(),
                    parent_id: None,
                    position: 0,
                    recipients: Vec::new(),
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
        // Geschrieben wird in Textkanaele und in Kanaele ohne Server; nicht
        // in eine Kategorie, die nur gruppiert, und nicht in einen
        // Sprachkanal, der keinen Nachrichtenverlauf hat. Ausgeschrieben und
        // ohne Wildcard-Zweig, damit eine neue Kanalart hier eine
        // Entscheidung erzwingt und nicht stillschweigend schreibbar oder
        // stillschweigend stumm wird.
        let schreibbar = match channel.kind {
            ChannelKind::Text | ChannelKind::Dm | ChannelKind::GroupDm => true,
            ChannelKind::Voice | ChannelKind::Category => false,
        };
        if !schreibbar {
            return Err(Error::invalid(
                "channel_id",
                "in diesen Kanal kann man nicht schreiben",
            ));
        }

        // Verteilt wird heute nur fuer Server-Kanaele. Fuer einen Kanal ohne
        // Server geht je ein `Envelope::to_user` an jeden Teilnehmer, den
        // Verfasser eingeschlossen — das baut der naechste Schritt, zusammen
        // mit dem Weg, auf dem so ein Kanal ueberhaupt entsteht. Solange es
        // diesen Weg nicht gibt, kann der Fall hier nicht eintreten:
        // `create_channel` lehnt `Dm` und `GroupDm` ab, und eine andere
        // Stelle, die einen Kanal ohne Server anlegt, gibt es nicht.
        //
        // Trotzdem `Error::internal` und nicht ein stilles Nichts: wenn es
        // doch passiert, hat jemand das Anlegen gebaut und das Verteilen
        // vergessen, und dann ist eine geschriebene Nachricht, die bei
        // niemandem ankommt, der schlechtere Ausgang als ein 500. Ein
        // `tracing::error!` allein waere eine Zeile im Protokoll, die
        // niemand liest, waehrend der Client eine erfolgreiche Antwort
        // bekommt — also genau das lautlose Verschwinden, das hier nicht
        // passieren soll.
        //
        // Geprueft **vor** dem Schreiben: nach dem Schreiben abzubrechen
        // hiesse, eine Nachricht steht im Kanal und der Client hat 500
        // gesehen. Das ist genau der Zustand, von dem niemand weiss, welcher
        // er ist.
        let Some(guild_id) = channel.guild_id else {
            return Err(Error::internal(
                "Nachricht in einem Kanal ohne Server: das Verteilen dafuer gibt es noch nicht",
            ));
        };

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
                guild_id,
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

    // ── Freundschaften ──────────────────────────────────────────────────
    //
    // Der Dienst bekommt hier **zwei IDs** und keinen Namen. Die Suche nach
    // dem exakten Benutzernamen fuehrt der REST-Handler, weil dieses Crate
    // keine Nutzer kennt — die Begruendung steht an [`Chat`].

    /// Stellt eine Freundschaftsanfrage.
    ///
    /// Idempotent in jeder Richtung, in der es etwas zu wiederholen gibt:
    /// eine bestehende Freundschaft und eine schon gestellte Anfrage kommen
    /// unveraendert zurueck.
    ///
    /// Liegt eine Anfrage des anderen vor, **nimmt dieser Aufruf sie an**.
    /// Zwei gegenlaeufige Anfragen sind eine Freundschaft, und zwei Klicks
    /// dafuer zu verlangen waere eine Huerde ohne Zweck — wer gerade selbst
    /// fragt, will offensichtlich befreundet sein.
    ///
    /// # Fehler
    ///
    /// [`Error::InvalidArgument`] bei einer Anfrage an sich selbst;
    /// [`Error::NotFound`], wenn einer der beiden den anderen blockiert hat
    /// — und zwar dieselbe Antwort wie bei einem unbekannten Namen, damit
    /// niemand an der Antwort merkt, dass er blockiert wurde;
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn request_friendship(
        &self,
        from: Snowflake,
        to: Snowflake,
    ) -> Result<Relationship, Error> {
        nicht_man_selbst(from, to)?;
        self.nicht_blockiert(from, to).await?;

        match self.relationships.between(from, to).await? {
            // Schon befreundet oder schon gefragt: nichts zu tun, und auch
            // kein Ereignis — der Client hat beides schon.
            Some(
                bestand @ Relationship {
                    state: RelationshipState::Friend | RelationshipState::PendingOutgoing,
                    ..
                },
            ) => Ok(bestand),
            // Der andere hat schon gefragt: das nimmt seine Anfrage an.
            Some(Relationship {
                state: RelationshipState::PendingIncoming,
                ..
            }) => self.freundschaft_besiegeln(from, to).await,
            // `Blocked` faengt `nicht_blockiert` ab; der Zweig steht
            // ausgeschrieben da, damit ein neuer Zustand hier einen
            // Uebersetzungsfehler ergibt und nicht in einem Wildcard
            // verschwindet.
            Some(Relationship {
                state: RelationshipState::Blocked,
                ..
            }) => Err(Error::not_found("Nutzer")),
            None => {
                let meine = self.relationships.request(from, to).await?;
                tracing::info!(user_id = %from, other_id = %to, "Freundschaft angefragt");
                self.beiden_sagen(
                    meine,
                    gegenstueck(&meine, RelationshipState::PendingIncoming),
                )
                .await;
                Ok(meine)
            }
        }
    }

    /// Nimmt eine Freundschaftsanfrage an.
    ///
    /// # Fehler
    ///
    /// [`Error::InvalidArgument`] bei sich selbst; [`Error::NotFound`], wenn
    /// es keine eingehende Anfrage gibt oder einer den anderen blockiert
    /// hat; [`Error::Internal`] bei Speicherfehlern.
    pub async fn accept_friendship(
        &self,
        user_id: Snowflake,
        other_id: Snowflake,
    ) -> Result<Relationship, Error> {
        nicht_man_selbst(user_id, other_id)?;
        self.nicht_blockiert(user_id, other_id).await?;

        let fehlt = || Error::not_found("Freundschaftsanfrage");
        match self.relationships.between(user_id, other_id).await? {
            Some(Relationship {
                state: RelationshipState::PendingIncoming,
                ..
            }) => self.freundschaft_besiegeln(user_id, other_id).await,
            // Schon befreundet: idempotent, damit ein zweiter Klick auf
            // „Annehmen" nicht als Fehler zurueckkommt.
            Some(
                bestand @ Relationship {
                    state: RelationshipState::Friend,
                    ..
                },
            ) => Ok(bestand),
            // Die eigene ausgehende Anfrage kann man nicht annehmen — es
            // gibt nichts anzunehmen, und darum dieselbe Antwort wie bei
            // keiner Anfrage. Ein eigener Fehler dafuer waere die Auskunft
            // „du hast gefragt, nicht er", und die steht schon in der Liste.
            Some(Relationship {
                state: RelationshipState::PendingOutgoing | RelationshipState::Blocked,
                ..
            })
            | None => Err(fehlt()),
        }
    }

    /// Lehnt eine Anfrage ab — und nimmt mit demselben Aufruf eine eigene
    /// zurueck.
    ///
    /// Beides ist derselbe Vorgang: die Beziehung gibt es danach nicht mehr.
    /// Der eigene Name steht hier, weil die Oberflaeche zwei Knoepfe hat;
    /// die Wirkung ist die von [`Chat::remove_friendship`], und mehr als
    /// diese Weiterleitung soll es davon nicht geben.
    ///
    /// # Fehler
    ///
    /// Siehe [`Chat::remove_friendship`].
    pub async fn decline_friendship(
        &self,
        user_id: Snowflake,
        other_id: Snowflake,
    ) -> Result<(), Error> {
        self.remove_friendship(user_id, other_id).await
    }

    /// Beendet eine Freundschaft oder loescht eine ausstehende Anfrage.
    ///
    /// Loescht **beide** Zeilen und sagt es beiden Seiten. Wer in keiner
    /// Beziehung stand, ist danach genauso ohne — kein Fehler, denn eine
    /// Oberflaeche, deren Liste einen Augenblick alt ist, soll nicht einen
    /// Fehler zeigen fuer etwas, das schon so ist, wie der Nutzer es wollte.
    ///
    /// Ein **Block** wird hierueber nicht aufgehoben: dafuer gibt es
    /// [`Chat::unblock_user`] und `DELETE /api/v1/users/@me/blocks/{id}`.
    /// Sonst waere diese Route der zweite, unbeabsichtigte Weg, einen Block
    /// loszuwerden.
    ///
    /// # Fehler
    ///
    /// [`Error::InvalidArgument`] bei sich selbst; [`Error::NotFound`], wenn
    /// die eigene Zeile ein Block ist; [`Error::Internal`] bei
    /// Speicherfehlern.
    pub async fn remove_friendship(
        &self,
        user_id: Snowflake,
        other_id: Snowflake,
    ) -> Result<(), Error> {
        nicht_man_selbst(user_id, other_id)?;

        let bestand = self.relationships.between(user_id, other_id).await?;
        if bestand.is_some_and(|r| r.state == RelationshipState::Blocked) {
            return Err(Error::not_found("Beziehung"));
        }
        if bestand.is_none() {
            // Nichts da, nichts zu verteilen. Ein Ereignis ueber eine
            // Beziehung, die es nicht gab, wuerde dem anderen eine
            // Zustandsaenderung melden, die bei ihm nichts aendert.
            return Ok(());
        }

        self.relationships.remove(user_id, other_id).await?;
        tracing::info!(%user_id, %other_id, "Beziehung geloest");
        self.beiden_loeschen(user_id, other_id).await;
        Ok(())
    }

    /// Blockiert einen Nutzer.
    ///
    /// Der Block ist einseitig gespeichert und wirkt in **beide**
    /// Richtungen: danach kommt von keiner Seite eine Anfrage durch. Eine
    /// bestehende Freundschaft und ausstehende Anfragen in beide Richtungen
    /// sind damit beendet — das steckt im Loeschen der Gegenzeile.
    ///
    /// Der Blockierte bekommt **kein** Ereignis ueber den Block. Er bekommt
    /// ein [`Event::RelationshipDelete`], wenn eine Beziehung bestand, und
    /// mehr nicht: „du wurdest blockiert" waere genau die Auskunft, die ein
    /// Block verhindern soll.
    ///
    /// # Fehler
    ///
    /// [`Error::InvalidArgument`] bei sich selbst; [`Error::Internal`] bei
    /// Speicherfehlern.
    pub async fn block_user(
        &self,
        user_id: Snowflake,
        other_id: Snowflake,
    ) -> Result<Relationship, Error> {
        nicht_man_selbst(user_id, other_id)?;

        // Vorher nachsehen, weil danach niemand mehr sagen kann, ob der
        // andere eine Zeile hatte — und davon haengt ab, ob er ein
        // Loeschereignis bekommt.
        let hatte_etwas = self
            .relationships
            .between(other_id, user_id)
            .await?
            .is_some_and(|r| r.state != RelationshipState::Blocked);

        let meine = self.relationships.block(user_id, other_id).await?;
        tracing::info!(%user_id, %other_id, "Nutzer blockiert");

        self.events
            .publish(Envelope::to_user(user_id, Event::RelationshipUpdate(meine)))
            .await;
        if hatte_etwas {
            self.events
                .publish(Envelope::to_user(
                    other_id,
                    Event::RelationshipDelete {
                        user_id: other_id,
                        other_id: user_id,
                    },
                ))
                .await;
        }
        Ok(meine)
    }

    /// Hebt einen eigenen Block auf.
    ///
    /// Danach ist zwischen den beiden nichts mehr — keine Freundschaft, die
    /// vor dem Block bestand, kommt zurueck. Sie wieder herzustellen hiesse,
    /// den Zustand vor dem Block vorzuhalten, und das waere eine zweite
    /// Wahrheit neben der einen Zeile, die es gibt.
    ///
    /// Der andere bekommt **kein** Ereignis: er hat nie eines ueber den
    /// Block bekommen, also gibt es bei ihm auch nichts zurueckzunehmen.
    ///
    /// # Fehler
    ///
    /// [`Error::InvalidArgument`] bei sich selbst; [`Error::NotFound`], wenn
    /// es diesen Block nicht gibt; [`Error::Internal`] bei Speicherfehlern.
    pub async fn unblock_user(&self, user_id: Snowflake, other_id: Snowflake) -> Result<(), Error> {
        nicht_man_selbst(user_id, other_id)?;
        self.relationships.unblock(user_id, other_id).await?;
        tracing::info!(%user_id, %other_id, "Block aufgehoben");
        self.events
            .publish(Envelope::to_user(
                user_id,
                Event::RelationshipDelete { user_id, other_id },
            ))
            .await;
        Ok(())
    }

    /// Alle Beziehungen eines Nutzers, nach `other_id` sortiert.
    ///
    /// Das ist die Liste fuer alle Reiter zusammen; welcher Reiter eine
    /// Zeile zeigt, entscheidet ihr [`RelationshipState`].
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn relationships_of(&self, user_id: Snowflake) -> Result<Vec<Relationship>, Error> {
        self.relationships.for_user(user_id).await
    }

    /// Bricht ab, wenn einer der beiden den anderen blockiert hat.
    ///
    /// **404, genau wie ein unbekannter Name** — und mit demselben Text, den
    /// `Auth::user_by_username` fuer einen unbekannten Namen gibt. Wer
    /// blockiert wurde, soll es nicht an einer anderen Antwort merken: ein
    /// eigener Fehlercode dafuer waere die Auskunft „dieser Nutzer existiert
    /// und will nichts von dir", und das ist genau die Nachricht, die ein
    /// Block nicht uebermitteln soll.
    async fn nicht_blockiert(&self, a: Snowflake, b: Snowflake) -> Result<(), Error> {
        if self.relationships.is_blocked_either_way(a, b).await? {
            return Err(Error::not_found("Nutzer"));
        }
        Ok(())
    }

    /// Setzt beide Zeilen auf `Friend` und sagt es beiden.
    ///
    /// Eine Stelle fuer zwei Wege dorthin — annehmen und die gegenlaeufige
    /// Anfrage —, damit die Ereignisse nicht zweimal gebaut werden.
    async fn freundschaft_besiegeln(
        &self,
        user_id: Snowflake,
        other_id: Snowflake,
    ) -> Result<Relationship, Error> {
        let meine = self.relationships.accept(user_id, other_id).await?;
        tracing::info!(%user_id, %other_id, "Freundschaft geschlossen");
        self.beiden_sagen(meine, gegenstueck(&meine, RelationshipState::Friend))
            .await;
        Ok(meine)
    }

    /// Schickt jeder Seite **ihre** Zeile.
    ///
    /// Je ein [`Envelope::to_user`], und genau darum gehoert eine Zeile dem
    /// Nutzer, dem sie zugestellt wird: der Empfaenger muss nichts drehen,
    /// um zu wissen, ob er gefragt hat oder gefragt wurde.
    async fn beiden_sagen(&self, meine: Relationship, seine: Relationship) {
        self.events
            .publish(Envelope::to_user(
                meine.user_id,
                Event::RelationshipUpdate(meine),
            ))
            .await;
        self.events
            .publish(Envelope::to_user(
                seine.user_id,
                Event::RelationshipUpdate(seine),
            ))
            .await;
    }

    /// Sagt beiden Seiten, dass ihre Zeile weg ist.
    async fn beiden_loeschen(&self, user_id: Snowflake, other_id: Snowflake) {
        for (wem, anderer) in [(user_id, other_id), (other_id, user_id)] {
            self.events
                .publish(Envelope::to_user(
                    wem,
                    Event::RelationshipDelete {
                        user_id: wem,
                        other_id: anderer,
                    },
                ))
                .await;
        }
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
    ///
    /// Die **eine** Verzweigung zwischen Server-Kanal und Kanal ohne Server.
    /// Jeder andere Lesepfad geht hier durch, damit die Regel an einer Stelle
    /// steht und nicht an fuenf.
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
        // dahin ist Mitgliedschaft bzw. Teilnahme die ganze Pruefung.
        //
        // Beide Zweige antworten mit 404 und nicht mit 403: ein 403 auf einen
        // Kanal, den es gibt, verraet, dass es ihn gibt. Bei einer
        // Direktnachricht ist das noch heikler als bei einer Gilde — wer
        // nicht teilnimmt, soll nicht einmal erfahren, dass zwei Leute
        // miteinander schreiben.
        let drin = match channel.guild_id {
            // Server-Kanal: Mitgliedschaft in diesem Server, wie bisher.
            Some(guild_id) => self.guilds.member(guild_id, user_id).await?.is_some(),
            // Kanal ohne Server: Teilnehmer dieses Kanals.
            None => self.channels.is_recipient(channel.id, user_id).await?,
        };
        if !drin {
            return Err(Error::not_found("Kanal"));
        }
        Ok(channel)
    }
}

/// Eine Beziehung mit sich selbst gibt es nicht.
///
/// [`Error::InvalidArgument`] und nicht 404: dass es den Nutzer gibt, weiss
/// der Aufrufer, er ist es selbst. Hier etwas zu verschweigen waere
/// Verschweigen ohne Geheimnis.
///
/// Das Feld heisst `user_id` und nicht `username`, obwohl der Koerper von
/// `POST /api/v1/users/@me/relationships` einen Namen traegt: dieser Dienst
/// bekommt zwei IDen, und der Name, unter dem die zweite nachgeschlagen
/// wurde, ist hier nicht mehr bekannt. Ihn mitzureichen, nur damit das
/// Fehlerfeld besser aussieht, waere eine Angabe, die der Dienst sonst
/// nirgends braucht.
fn nicht_man_selbst(a: Snowflake, b: Snowflake) -> Result<(), Error> {
    if a == b {
        return Err(Error::invalid(
            "user_id",
            "eine Beziehung mit sich selbst gibt es nicht",
        ));
    }
    Ok(())
}

/// Die Gegenzeile zu einer Beziehung, fuer das Ereignis an die andere Seite.
///
/// Gespiegelt und nicht nachgelesen: beide Zeilen entstehen in **einer**
/// Transaktion, und `now()` steht in PostgreSQL je Transaktion fest — die
/// beiden Zeitpunkte sind also derselbe, und im Arbeitsspeicher setzt
/// dieselbe Sperre sie ebenfalls zusammen. Eine zweite Abfrage dafuer waere
/// eine Datenbankrunde fuer ein Feld, das schon dasteht, und ein
/// `None`-Zweig, der nie laeuft und darum nie geprueft wird.
///
/// `state` kommt von aussen und wird nicht aus `r.state` abgeleitet: welcher
/// Zustand gegenueber steht, weiss der Uebergang und nicht die Zeile — zu
/// `PendingOutgoing` gehoert `PendingIncoming`, zu `Friend` gehoert `Friend`.
const fn gegenstueck(r: &Relationship, state: RelationshipState) -> Relationship {
    Relationship {
        user_id: r.other_id,
        other_id: r.user_id,
        state,
        created_at_ms: r.created_at_ms,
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
