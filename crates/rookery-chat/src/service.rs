//! Gilden anlegen und betreten, Kanaele anlegen und auflisten, Nachrichten
//! schreiben und lesen.
//!
//! Vorlagen fuer die Erstbelegung einer Gilde mit Kategorien und Kanaelen.

use std::sync::Arc;

use rookery_core::Error;
use rookery_files::{FilePurpose, Files};
use rookery_id::{Generator, Snowflake};

use crate::events::{Envelope, Event, EventSink};
use crate::model::{
    self, Channel, ChannelAttrs, ChannelKind, ChannelSettings, Guild, GuildMember, Message, Page,
};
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
/// **Direktnachrichten** sind da: [`Chat::open_dm`] und
/// [`Chat::create_group_dm`] legen Kanaele ohne Server an, der Zugang ueber
/// die Teilnehmer entscheidet in [`Chat::channel_access`], und
/// [`Chat::send_message`] verteilt je ein Ereignis an jeden Teilnehmer statt
/// eines an eine Gilde. Was es ausdruecklich **nicht** gibt: Sprach- und
/// Videoanrufe in einer Direktnachricht (es gibt im ganzen Projekt keine
/// Uebertragung) und ein Gruppenbild (das haengt an den Datei-Uploads). Kein
/// Feld davon steht irgendwo herum.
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
        // sie hier nicht hergehoert. Er entsteht unter
        // `POST /api/v1/users/@me/channels`, wo die Teilnehmer im Koerper
        // stehen und Freundschaft geprueft wird: [`Chat::open_dm`] und
        // [`Chat::create_group_dm`].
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
        // sich auf demselben REST-Pfad `PATCH /api/v1/channels/{id}`, aber
        // hinter der Verzweigung an `channel.guild_id`, die der Handler
        // dort fuehrt, und dann in [`Chat::rename_group_dm`]. Die Pruefung
        // bleibt trotzdem hier stehen: sie gilt auch fuer einen Aufrufer,
        // der nicht ueber REST kommt.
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
        // Server-Routen verschwinden. Einen Gruppen-DM **loescht** niemand;
        // man verlaesst ihn mit
        // `DELETE /api/v1/channels/{id}/recipients/@me` ([`Chat::leave_dm`]),
        // und wenn der letzte geht, raeumt der Dienst ihn selbst weg.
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

        // Die Erwaehnungen kommen **aus dem Text**, und zwar hier, beim
        // Schreiben, und nirgends sonst. Sie bei jedem Lesen neu zu zerlegen
        // waere der naheliegende Weg und der falsche: der Text ist
        // veraenderlich, sobald es ein Bearbeiten gibt, und dann waere
        // „wer war erwaehnt" von dem abhaengig, was gerade dasteht, statt
        // von dem, was geschickt wurde. Gespeichert ueberlebt die Liste die
        // Nachricht, und „alle Nachrichten, in denen ich erwaehnt wurde"
        // haette spaeter ueberhaupt eine Quelle.
        let mentions = model::mentions_in(&content);

        let message = Message {
            id: self.ids.next_id(),
            channel_id,
            guild_id: channel.guild_id,
            author_id,
            content,
            nonce: nonce.to_owned(),
            mentions,
            // Eine neue Nachricht ist nie angepinnt. Das geht ueber
            // [`Chat::pin_message`] und ist ein zweiter Aufruf — ein
            // `pinned` im Schreibkoerper waere ein Pin ohne das Ereignis,
            // das ihn den anderen sagt.
            pinned: false,
        };
        let gespeichert = self.messages.insert(message).await?;

        // Erst schreiben, dann verteilen. Die andere Reihenfolge wuerde
        // Clients eine Nachricht zeigen, die ein Neuladen nicht mehr findet.
        //
        // Hier stand, bis es Direktnachrichten gab, ein `Error::internal`
        // fuer den Kanal ohne Server: das Verteilen dafuer fehlte, und eine
        // geschriebene Nachricht, die bei niemandem ankommt, waere der
        // schlechtere Ausgang gewesen als ein 500. Jetzt ist der Fall
        // behandelt, und der Zweig ist weg.
        match channel.guild_id {
            // Server-Kanal: ein Umschlag an die Gilde. Welche Sockets ihn
            // sehen, entscheidet das Abonnement des Knotens und der Filter
            // der Sitzung.
            Some(guild_id) => {
                self.events
                    .publish(Envelope::to_guild(
                        guild_id,
                        Event::MessageCreate(gespeichert.clone()),
                    ))
                    .await;
            }
            // Kanal ohne Server: je **ein** Umschlag an jeden Teilnehmer,
            // den Verfasser eingeschlossen — seine anderen Geraete sollen
            // die Nachricht sehen. Kein Gilden-Subject und keine 0 im
            // Routing; das Ereignis selbst bleibt `MessageCreate`, denn es
            // ist dieselbe Sache, nur an einen anderen Empfaengerkreis.
            //
            // Das reicht **ohne eine Zeile im Gateway**, und zwar an drei
            // nachgesehenen Stellen: `subject()` in
            // `rookery-bus/src/subject.rs` bildet `Audience::User(id)` auf
            // `user.<id>` ab, das Gateway ruft in
            // `rookery-gateway/src/connection.rs` bei `IDENTIFY` **und** bei
            // `RESUME` `interest.follow_user(user.id)` (und `follow_user`
            // folgt genau `subject::user(id)`), und `Sitzung::annehmen`
            // laesst `Audience::User(id) => id == self.user_id` durch. Der
            // Weg steht also schon ganz da; was fehlte, war dieser Zweig.
            None => {
                for empfaenger in empfaengerkreis(&channel.recipients, author_id) {
                    self.events
                        .publish(Envelope::to_user(
                            empfaenger,
                            Event::MessageCreate(gespeichert.clone()),
                        ))
                        .await;
                }
            }
        }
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

    // ── Pins und Stummschalten ──────────────────────────────────────────
    //
    // Alles hier gilt fuer **Server-Kanaele genauso wie fuer Kanaele ohne
    // Server**, und das ist keine zusaetzliche Zusage, sondern dieselbe
    // Funktion an einer Stelle: [`Chat::channel_access`] traegt beide Faelle
    // schon, also ist es derselbe Pfad. Verzweigt wird nur dort, wo sich der
    // **Empfaengerkreis** wirklich unterscheidet — beim Verteilen eines
    // Pins, weil ein Kanal ohne Server kein Gilden-Subject hat.
    //
    // **Wer darf pinnen: jeder mit Zugang.** Keine Rechtepruefung, wie
    // ueberall im Bestand — wer in einem Server ist, darf dort alles, und
    // wer an einem Kanal teilnimmt, darf darin alles. Ein halbes
    // Rechtesystem fuer die Pins waere schlechter als keines, und die
    // Rechte gehoeren dem Schritt mit den Rollen.
    //
    // Was es hier ausdruecklich **nicht** gibt, und woran es haengt:
    //
    // - Eine **Systemnachricht** „X hat eine Nachricht angepinnt".
    //   `rookery.v1.MessageKind` hat `MESSAGE_KIND_PIN` (Wert 3), aber
    //   Systemnachrichten haben in diesem Projekt keinen Schreibpfad: sie
    //   brauchen einen Autor, der kein Nutzer ist, und eine Darstellung, die
    //   der Client aus `kind` statt aus `content` baut. Eine halbe waere
    //   eine Zusage ohne Deckung.
    // - Ein **Erwaehnungszaehler**. `rookery.v1.ReadState.mention_count`
    //   steht im Gateway-Protokoll; ein Schreibpfad dafuer haengt am
    //   Ungelesen-Zaehler, und ohne den ist nicht bekannt, bis wohin ein
    //   Nutzer gelesen hat.

    /// Pinnt eine Nachricht in einem Kanal an oder loest sie.
    ///
    /// Zugang ueber [`Chat::channel_access`] — Mitgliedschaft im Server oder
    /// Teilnahme am Kanal, beides 404. Darf jeder mit Zugang; die
    /// Begruendung steht ueber diesem Abschnitt.
    ///
    /// **Geprueft wird, dass die Nachricht wirklich in diesem Kanal liegt.**
    /// Das ist die Stelle, an der hier sonst ein Loch waere, und zwar ein
    /// weites: `MessageStore::set_pinned` nimmt nur eine Nachrichten-ID, und
    /// ohne diese Pruefung koennte wer Zugang zu Kanal A hat eine Nachricht
    /// aus Kanal B anpinnen — ihren Pin also setzen, ihren Inhalt in der
    /// Antwort lesen und ihn allen Teilnehmern von B zustellen lassen. Der
    /// Kanal im Pfad waere dann reine Zierde.
    ///
    /// Die Antwort darauf ist **404 und nicht 400**: dass die Nachricht
    /// woanders liegt, ist die Auskunft „diese Nachricht gibt es, nur nicht
    /// hier", und wer keinen Zugang zu ihrem Kanal hat, soll sie nicht
    /// bekommen. Eine fehlende und eine fremde Nachricht sind darum
    /// ununterscheidbar, mit demselben Text.
    ///
    /// Idempotent: zweimal dasselbe zu setzen ergibt dieselbe Nachricht —
    /// und beim zweiten Mal kein Ereignis, denn es hat sich nichts
    /// geaendert.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Kanal oder die Nachricht nicht gibt,
    /// der Aufrufer keinen Zugang hat oder die Nachricht in einem anderen
    /// Kanal liegt; [`Error::Internal`] bei Speicherfehlern.
    pub async fn pin_message(
        &self,
        channel_id: Snowflake,
        message_id: Snowflake,
        user_id: Snowflake,
        pinned: bool,
    ) -> Result<Message, Error> {
        let channel = self.channel_access(channel_id, user_id).await?;

        let bestand = self
            .messages
            .by_id(message_id)
            .await?
            .ok_or_else(|| Error::not_found("Nachricht"))?;
        // Die Pruefung, um die es geht. Derselbe Fehler wie bei einer
        // fehlenden Nachricht, siehe oben.
        if bestand.channel_id != channel_id {
            return Err(Error::not_found("Nachricht"));
        }
        if bestand.pinned == pinned {
            // Schon so: nichts zu schreiben und nichts zu verteilen. Ein
            // Ereignis ueber eine Aenderung, die keine war, wuerde jedem
            // Client eine Zustandsaenderung melden, die bei ihm nichts
            // aendert — dieselbe Regel wie bei einem zweiten
            // [`Chat::open_dm`].
            return Ok(bestand);
        }

        // Die Pinnwand hat einen Deckel, weil sie ungeblaettert ausgeliefert
        // wird; die Begruendung steht an [`model::PINS_MAX`]. Geprueft nur
        // beim Setzen und nicht beim Loesen -- ein Kanal, der die Grenze
        // schon ueberschritten hat, soll nicht auch noch festsitzen.
        //
        // Gezaehlt wird durch Lesen der Liste und nicht mit einer eigenen
        // Zaehlabfrage: sie ist durch dieselbe Grenze kurz, und eine zweite
        // Abfrageform fuer dieselbe Tatsache waere eine zweite Stelle, die
        // bei einem Schemaschritt vergessen wird. Lesen und Schreiben sind
        // dabei nicht in einer Transaktion -- zwei gleichzeitige Pins koennen
        // die Grenze also um eins ueberschreiten. Das ist hier der
        // vertretbare Ausgang: ein Pin zu viel ist kein Schaden, und ein
        // Sperren der Zeilen fuer eine Hoeflichkeitsgrenze waere teurer als
        // die Sache wert ist.
        if pinned {
            let schon = self.messages.pins(channel_id).await?.len();
            if schon >= model::PINS_MAX {
                return Err(Error::invalid(
                    "message_id",
                    format!(
                        "hoechstens {} angepinnte Nachrichten je Kanal",
                        model::PINS_MAX
                    ),
                ));
            }
        }

        let gespeichert = self.messages.set_pinned(message_id, pinned).await?;
        tracing::info!(%channel_id, %message_id, %user_id, pinned, "Pin gesetzt");

        let event = Event::MessagePinUpdate {
            message_id,
            channel_id,
            pinned,
        };
        // Die eine Verzweigung dieses Abschnitts, und sie steht hier und
        // nicht in `channel_access`: ein Pin passiert **in** einem Kanal,
        // also geht er bei einem Server-Kanal auf dessen Kanal-Subject —
        // genau wie eine Nachricht, und darum derselbe Aufbau wie in
        // [`Chat::send_message`].
        match channel.guild_id {
            Some(guild_id) => {
                self.events
                    .publish(Envelope::to_guild(guild_id, event))
                    .await
            }
            // Kein Gilden-Subject und keine 0 im Routing: je ein Umschlag an
            // jeden Teilnehmer, den Pinnenden eingeschlossen — seine anderen
            // Geraete sollen den Pin sehen.
            None => {
                self.an_jeden(&empfaengerkreis(&channel.recipients, user_id), event)
                    .await;
            }
        }
        Ok(gespeichert)
    }

    /// Die angepinnten Nachrichten eines Kanals, neueste zuerst.
    ///
    /// Zugang ueber [`Chat::channel_access`], also 404 fuer jeden, der weder
    /// Mitglied des Servers noch Teilnehmer des Kanals ist. Dass die Liste
    /// derselben Pruefung unterliegt wie die Nachrichten selbst, ist der
    /// Punkt: sonst waere sie der zweite Weg, den Inhalt eines fremden
    /// Kanals zu lesen.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Kanal nicht gibt oder der Aufrufer
    /// keinen Zugang hat; [`Error::Internal`] bei Speicherfehlern.
    pub async fn pins(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Vec<Message>, Error> {
        self.channel_access(channel_id, user_id).await?;
        self.messages.pins(channel_id).await
    }

    /// Schaltet einen Kanal fuer **einen** Nutzer stumm oder wieder laut.
    ///
    /// **Was das heute bewirkt, und was nicht.** Es ist eine gespeicherte
    /// Einstellung und sonst nichts. Es gibt keine Push-Benachrichtigungen
    /// (`push_tokens` steht im Zielschema, nicht in diesem Code) und keine
    /// Ungelesen-Zaehler, also gibt es serverseitig nichts, was eine
    /// Stummschaltung unterdruecken koennte: diese Zeile fuehrt dazu, dass
    /// **der Client** den Kanal leiser darstellt, und zu nichts anderem.
    /// Gebaut ist sie trotzdem, weil der Client sie anzeigen kann und das
    /// Ereignis seine anderen Geraete nachzieht — aber wer hier liest,
    /// soll nicht glauben, der Server schweige deswegen irgendwo.
    ///
    /// Zugang ueber [`Chat::channel_access`], und das ist nicht Formsache:
    /// wer einen Kanal nicht sehen darf, soll ihn auch nicht stummschalten
    /// koennen. Sonst waere „stummgeschaltet, ja/nein" eine Auskunft
    /// darueber, ob der Kanal ueberhaupt existiert — bei einer
    /// Direktnachricht also darueber, dass zwei Leute miteinander
    /// schreiben.
    ///
    /// Gilt fuer Server-Kanaele wie fuer Kanaele ohne Server, derselbe Code
    /// und derselbe Pfad.
    ///
    /// Idempotent: zweimal dasselbe zu setzen ergibt dieselbe Einstellung,
    /// und beim zweiten Mal kein Ereignis.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Kanal nicht gibt oder der Aufrufer
    /// keinen Zugang hat; [`Error::Internal`] bei Speicherfehlern.
    pub async fn set_channel_muted(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
        muted: bool,
    ) -> Result<ChannelSettings, Error> {
        self.channel_access(channel_id, user_id).await?;

        // Erst lesen, dann schreiben — und das ist kein Wettlauf, der
        // schadet: laufen zwei Aufrufe gleichzeitig durch, schreiben beide
        // **denselben** Wert, und das Ergebnis ist dasselbe wie bei einem.
        // Was der Blick kauft, ist das Ereignis: ein zweiter Klick auf
        // „stummschalten" soll nicht allen Geraeten des Nutzers eine
        // Aenderung melden, die keine war.
        let bestand = self.channels.settings(channel_id, user_id).await?;
        if bestand.muted == muted {
            return Ok(bestand);
        }

        let gespeichert = self.channels.set_muted(channel_id, user_id, muted).await?;
        tracing::info!(%channel_id, %user_id, muted, "Kanal stummgeschaltet");

        // **Nur** an den Nutzer selbst, auch bei einem Server-Kanal. Die
        // Begruendung steht an [`Event::ChannelSettingsUpdate`], und dass
        // ein falsch gebauter Umschlag daran nichts aendern koennte, prueft
        // `rookery-bus/src/subject.rs`.
        self.events
            .publish(Envelope::to_user(
                user_id,
                Event::ChannelSettingsUpdate {
                    user_id,
                    channel_id,
                    muted,
                },
            ))
            .await;
        Ok(gespeichert)
    }

    /// Die Kanaele, die ein Nutzer stummgeschaltet hat.
    ///
    /// **Ohne** Zugangspruefung je Kanal, und das ist Absicht: gefragt ist
    /// die eigene Liste, und jede ID darin hat der Nutzer selbst
    /// hineingeschrieben — durch [`Chat::set_channel_muted`], das den Zugang
    /// geprueft hat. Sie hier erneut zu pruefen waere eine Abfrage je Zeile
    /// fuer eine Auskunft, die er sich selbst gibt.
    ///
    /// Was dabei offen bleibt und offen bleiben soll: verliert der Nutzer
    /// den Zugang zu einem Server, bleibt dessen Kanal in dieser Liste, bis
    /// der Kanal geloescht wird. Die Zeile aufzuraeumen hiesse, beim
    /// Verlassen eines Servers dessen Kanaele durchzugehen — und ihre blosse
    /// ID verraet nichts, was er nicht schon wusste.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn muted_channels_of(&self, user_id: Snowflake) -> Result<Vec<Snowflake>, Error> {
        self.channels.muted_channels(user_id).await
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

    // ── Direktnachrichten ───────────────────────────────────────────────
    //
    // Ein Kanal ohne Server. Was ihn von einem Server-Kanal unterscheidet,
    // steht an drei Stellen und nur dort: `guild_id` ist `None`, die
    // Teilnehmer stehen in `channel_recipients` statt in der
    // Mitgliederliste eines Servers, und verteilt wird je Teilnehmer statt
    // an ein Gilden-Subject.
    //
    // **Voraussetzung ist Freundschaft**, und das gilt fuer jeden Weg hier.
    // Die verworfene Alternative — „befreundet **oder** in einem
    // gemeinsamen Server" — gehoert hierher, weil sie die naheliegende
    // ist: sie braucht die Schnittmenge zweier Mitgliederlisten, und diese
    // Abfrage gibt es nicht. Sie kommt mit ihr, nicht vorher; bis dahin ist
    // Freundschaft die Regel, und fuer diesen Schritt ist sie die passende
    // — er heisst „Freunde & Direktnachrichten".
    //
    // Was es hier ausdruecklich **nicht** gibt, und woran es haengt: eine
    // Besitzerrolle fuer Gruppen (das waere eine Rechtepruefung, und die
    // gehoert dem Schritt mit den Rollen — bis dahin darf jeder
    // Teilnehmer, was ein Teilnehmer darf), Sprach- und Videoanrufe (es
    // gibt im ganzen Projekt keine Uebertragung) und ein Gruppenbild (das
    // haengt an den Datei-Uploads).

    /// Oeffnet den 1:1-Kanal zwischen zwei Nutzern.
    ///
    /// **Idempotent**: gibt es den Kanal zwischen genau diesen zwei schon,
    /// kommt er zurueck — ohne dass ein zweiter entsteht und ohne ein
    /// Ereignis. Das ist nicht Bequemlichkeit, sondern notwendig: zwei
    /// 1:1-Kanaele zwischen denselben zwei Leuten waeren ein Verlauf, der
    /// sich auf zwei Kanaele verteilt, und keine Seite waere die richtige.
    /// Darum sucht [`store::ChannelStore::find_dm`] nach der genauen
    /// Teilnehmermenge **und** der Art.
    ///
    /// # Fehler
    ///
    /// [`Error::InvalidArgument`] bei einem Kanal mit sich selbst;
    /// [`Error::NotFound`], wenn die beiden nicht befreundet sind oder
    /// einer den anderen blockiert hat — in beiden Faellen dieselbe
    /// Antwort wie bei einem unbekannten Nutzer; [`Error::Internal`] bei
    /// Speicherfehlern.
    pub async fn open_dm(&self, from: Snowflake, to: Snowflake) -> Result<Channel, Error> {
        // **Vor** `find_dm`, und nicht danach: `find_dm(a, a)` fiele auf
        // eine Teilnehmermenge mit einem Element herein, das `BTreeSet`
        // fasst `{a, a}` zu `{a}` zusammen. Darauf zu bauen, dass dann
        // nichts gefunden wird, hiesse, die Regel in eine Eigenschaft
        // einer Mengenimplementierung zu legen.
        nicht_man_selbst(from, to)?;
        self.nur_unter_freunden(from, to).await?;

        if let Some(bestand) = self.channels.find_dm(from, to).await? {
            // Kein Ereignis: der Kanal ist fuer beide nicht neu, und ein
            // zweites `DmChannelCreate` wuerde ihn in jeder Liste ein
            // zweites Mal anlegen oder — bei einem Client, der nach ID
            // zusammenfuehrt — gar nichts tun. Beides ist kein Gewinn.
            return Ok(bestand);
        }

        // Ein 1:1-Kanal hat **keinen** Namen. Die Beschriftung baut der
        // Client aus dem anderen Teilnehmer, und das ist die einzige, die
        // richtig sein kann: ein gespeicherter Name waere fuer beide
        // derselbe, und beide sehen den jeweils anderen.
        let channel = self
            .dm_kanal_anlegen(ChannelKind::Dm, String::new(), &[from, to])
            .await?;
        tracing::info!(channel_id = %channel.id, %from, %to, "Direktnachricht geoeffnet");
        Ok(channel)
    }

    /// Legt einen Gruppen-DM an.
    ///
    /// Zwei bis neun andere, also hoechstens
    /// [`model::GROUP_DM_RECIPIENTS_MAX`] Teilnehmer mit dem Anlegenden.
    /// Jeder von ihnen muss ein Freund des Anlegenden sein.
    ///
    /// Mit genau **einem** anderen ist es kein Gruppen-DM, sondern ein
    /// 1:1 — dieser Aufruf lenkt dann auf [`Chat::open_dm`] um, statt
    /// abzulehnen. Abzulehnen waere vertretbar, aber der Schaden liegt auf
    /// der anderen Seite: ein `GroupDm` mit zwei Teilnehmern findet
    /// [`store::ChannelStore::find_dm`] nicht, also wuerde ein spaeteres
    /// [`Chat::open_dm`] einen **zweiten** Kanal zwischen denselben zwei
    /// anlegen und der Verlauf laege auf zwei Kanaelen. Umlenken ist der
    /// einzige Ausgang ohne diesen zweiten Kanal. Ein mitgeschickter Name
    /// faellt dabei weg, weil ein 1:1-Kanal keinen hat.
    ///
    /// Der **Name** darf leer sein und heisst dann dasselbe wie bei einem
    /// 1:1-Kanal: der Client baut die Beschriftung aus den Teilnehmern.
    /// Geprueft wird er darum mit [`model::normalize_group_dm_name`] und
    /// nicht mit [`model::normalize_channel_name`], das mindestens ein
    /// Zeichen verlangt.
    ///
    /// # Fehler
    ///
    /// [`Error::InvalidArgument`] bei zu wenigen oder zu vielen anderen
    /// und bei unbrauchbarem Namen; [`Error::NotFound`], wenn einer der
    /// anderen kein Freund ist oder blockiert hat — dieselbe Antwort wie
    /// bei einem unbekannten Nutzer; [`Error::Internal`] bei
    /// Speicherfehlern.
    pub async fn create_group_dm(
        &self,
        owner: Snowflake,
        others: &[Snowflake],
        name: &str,
    ) -> Result<Channel, Error> {
        // Der Anlegende ist immer Teilnehmer; steht er in `others`, ist das
        // eine Doppelung und kein Fehler. Doppelte IDs genauso: die Tabelle
        // `channel_recipients` hat (channel_id, user_id) als
        // Primaerschluessel, zwei gleiche Zeilen gibt es dort nicht. Also
        // erst zusammenfassen, dann zaehlen -- sonst waere „zwei andere"
        // mit `["b", "b"]` erfuellt und der Kanal hieraus ein 1:1 mit zwei
        // Teilnehmern, den `find_dm` nie findet.
        let mut andere: Vec<Snowflake> = Vec::new();
        for id in others {
            if *id != owner && !andere.contains(id) {
                andere.push(*id);
            }
        }

        // Ein anderer: das ist ein 1:1. Begruendung an der Methode.
        if andere.len() == 1 {
            return self.open_dm(owner, andere[0]).await;
        }
        if andere.len() < model::GROUP_DM_OTHERS_MIN {
            return Err(Error::invalid(
                "recipient_ids",
                format!(
                    "mindestens {} andere Teilnehmer",
                    model::GROUP_DM_OTHERS_MIN
                ),
            ));
        }
        if andere.len() + 1 > model::GROUP_DM_RECIPIENTS_MAX {
            return Err(Error::invalid(
                "recipient_ids",
                format!(
                    "hoechstens {} Teilnehmer, den Anlegenden eingeschlossen",
                    model::GROUP_DM_RECIPIENTS_MAX
                ),
            ));
        }

        let name = model::normalize_group_dm_name(name)?;
        // Jeder einzeln geprueft, und **vor** dem Anlegen: ein Kanal, der
        // entsteht und dann an einem Teilnehmer scheitert, waere ein
        // halber Kanal, den niemand aufraeumt.
        for anderer in &andere {
            self.nur_unter_freunden(owner, *anderer).await?;
        }

        let mut teilnehmer = andere;
        teilnehmer.push(owner);
        let channel = self
            .dm_kanal_anlegen(ChannelKind::GroupDm, name, &teilnehmer)
            .await?;
        tracing::info!(
            channel_id = %channel.id,
            %owner,
            teilnehmer = channel.recipients.len(),
            "Gruppen-Direktnachricht angelegt"
        );
        Ok(channel)
    }

    /// Nimmt einen Teilnehmer in einen Gruppen-DM auf.
    ///
    /// Darf **jeder** Teilnehmer, und nur fuer einen **eigenen** Freund.
    /// Eine Besitzerrolle fuer Gruppen gibt es nicht: das waere eine
    /// Rechtepruefung, und die gehoert dem Schritt mit den Rollen. Dass der
    /// Neue ein Freund des Aufnehmenden sein muss und nicht aller
    /// Teilnehmer, ist dieselbe Regel wie beim Anlegen — wer in einer
    /// Gruppe ist, hat zugestimmt, mit den Freunden der anderen darin zu
    /// sein.
    ///
    /// Zu einem **1:1-Kanal** laesst sich niemand hinzufuegen. Was Discord
    /// tut — aus dem 1:1 einen neuen Gruppenkanal machen — ist hier
    /// ausdruecklich **nicht** gebaut: das waere ein zweiter Kanal mit
    /// einem Verlauf, der im ersten liegt, und keiner von beiden waere der
    /// vollstaendige.
    ///
    /// Idempotent: wer schon Teilnehmer ist, bleibt es, der Kanal kommt
    /// unveraendert zurueck, und es gibt kein Ereignis.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Kanal nicht gibt, der Aufrufer
    /// nicht teilnimmt oder der Neue kein Freund ist;
    /// [`Error::InvalidArgument`] bei einem Server-Kanal, einem
    /// 1:1-Kanal und bei einer voll besetzten Gruppe;
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn add_dm_recipient(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
        new_id: Snowflake,
    ) -> Result<Channel, Error> {
        let channel = self.gruppe_als_teilnehmer(channel_id, user_id).await?;

        // Vor der Freundschaftspruefung, und das faengt zwei Faelle in
        // einem: den schon aufgenommenen Teilnehmer und den Aufrufer
        // selbst. Danach gefragt waere „bist du mit dir befreundet?" mit
        // der Antwort 404 — ein Fehler fuer etwas, das schon so ist, wie
        // der Aufrufer es wollte.
        if channel.recipients.contains(&new_id) {
            return Ok(channel);
        }
        if channel.recipients.len() + 1 > model::GROUP_DM_RECIPIENTS_MAX {
            return Err(Error::invalid(
                "user_id",
                format!("hoechstens {} Teilnehmer", model::GROUP_DM_RECIPIENTS_MAX),
            ));
        }
        self.nur_unter_freunden(user_id, new_id).await?;

        self.channels.add_recipient(channel_id, new_id).await?;
        // Frisch gelesen und nicht selbst zusammengesetzt: die
        // Teilnehmerliste kommt aufsteigend nach ID zurueck, und das
        // Ereignis soll dieselbe Liste tragen, die ein `GET` zeigt.
        let aktualisiert = self
            .channels
            .by_id(channel_id)
            .await?
            .ok_or_else(|| Error::not_found("Kanal"))?;
        tracing::info!(%channel_id, %user_id, %new_id, "Teilnehmer aufgenommen");

        // Dem Neuen ein `Create`, den anderen ein `Update`: fuer ihn ist
        // der Kanal neu, fuer sie hat er sich geaendert.
        self.events
            .publish(Envelope::to_user(
                new_id,
                Event::DmChannelCreate(aktualisiert.clone()),
            ))
            .await;
        self.an_jeden(
            &channel.recipients,
            Event::DmChannelUpdate(aktualisiert.clone()),
        )
        .await;
        Ok(aktualisiert)
    }

    /// Verlaesst einen Gruppen-DM.
    ///
    /// Geht der **letzte** Teilnehmer, wird der Kanal geloescht. Ihn stehen
    /// zu lassen waere eine Zeile ohne Weg zu ihr: an einen Kanal ohne
    /// Teilnehmer kommt niemand mehr heran — `channel_access` prueft die
    /// Teilnahme, und aufnehmen darf nur ein Teilnehmer. Er waere damit
    /// unsichtbar, unloeschbar und wuerde seine Nachrichten fuer immer
    /// halten. Die Nachrichten gehen mit, in PostgreSQL ueber
    /// `ON DELETE CASCADE`.
    ///
    /// Ein **1:1-Kanal** laesst sich nicht verlassen. Zwei Gruende, und der
    /// zweite ist der wichtigere: er haette danach einen Teilnehmer, und
    /// [`store::ChannelStore::find_dm`] findet ihn nicht mehr — ein neuer
    /// Kanal mit demselben Gegenueber waere ein zweiter, und der Verlauf
    /// laege auf beiden. Und was ein Nutzer hier eigentlich will, ist nicht
    /// „verlassen", sondern „aus meiner Liste nehmen"; das ist eine
    /// persoenliche Einstellung wie das Stummschalten und gehoert zu
    /// Teilauftrag (e), nicht hierher.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Kanal nicht gibt oder der Aufrufer
    /// nicht teilnimmt; [`Error::InvalidArgument`] bei einem Server-Kanal
    /// und einem 1:1-Kanal; [`Error::Internal`] bei Speicherfehlern.
    pub async fn leave_dm(&self, channel_id: Snowflake, user_id: Snowflake) -> Result<(), Error> {
        let channel = self.gruppe_als_teilnehmer(channel_id, user_id).await?;

        self.channels.remove_recipient(channel_id, user_id).await?;
        let bleiben: Vec<Snowflake> = channel
            .recipients
            .iter()
            .copied()
            .filter(|id| *id != user_id)
            .collect();

        if bleiben.is_empty() {
            self.channels.delete(channel_id).await?;
            tracing::info!(%channel_id, %user_id, "letzter Teilnehmer gegangen, Kanal geloescht");
            // Kein Ereignis: es ist niemand mehr da, dem man es sagen
            // koennte.
            return Ok(());
        }

        tracing::info!(%channel_id, %user_id, "Gruppen-Direktnachricht verlassen");
        // Nur die Bleibenden, und der Verlassende bekommt **nichts** — die
        // Begruendung und die Luecke, die das offen laesst, stehen an
        // [`Event::DmChannelUpdate`].
        let ohne_ihn = Channel {
            recipients: bleiben.clone(),
            ..channel
        };
        self.an_jeden(&bleiben, Event::DmChannelUpdate(ohne_ihn))
            .await;
        Ok(())
    }

    /// Aendert den Namen eines Gruppen-DM.
    ///
    /// Darf jeder Teilnehmer, aus demselben Grund wie beim Aufnehmen: es
    /// gibt keine Besitzerrolle, und die waere eine Rechtepruefung.
    ///
    /// Ein leerer Name ist erlaubt und nimmt den Namen **weg** — danach
    /// baut der Client die Beschriftung wieder aus den Teilnehmern. Das ist
    /// kein Sonderfall, sondern dieselbe Bedeutung wie bei einem Kanal, der
    /// nie einen Namen hatte.
    ///
    /// Ein **1:1-Kanal** laesst sich nicht umbenennen: er hat keinen Namen,
    /// und einen zu setzen hiesse, dass einer der beiden die Beschriftung
    /// des anderen bestimmt — der Name steht am Kanal und damit bei beiden.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Kanal nicht gibt oder der Aufrufer
    /// nicht teilnimmt; [`Error::InvalidArgument`] bei einem Server-Kanal,
    /// einem 1:1-Kanal und bei unbrauchbarem Namen; [`Error::Internal`] bei
    /// Speicherfehlern.
    pub async fn rename_group_dm(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
        name: &str,
    ) -> Result<Channel, Error> {
        let channel = self.gruppe_als_teilnehmer(channel_id, user_id).await?;
        let name = model::normalize_group_dm_name(name)?;

        // Thema, Position und Kategorie bleiben, wie sie sind: ein Kanal
        // ohne Server hat kein Thema, steht in keiner Kategorie und in
        // keiner sortierten Liste. Sie mitzuschreiben ist nicht schoen,
        // aber `update` nimmt sie — und sie aus dem Bestand zu nehmen ist
        // ehrlicher, als hier Standardwerte zu setzen, die ein spaeteres
        // Feld still zuruecksetzen wuerden.
        let aktualisiert = self
            .channels
            .update(
                channel_id,
                &name,
                &channel.topic,
                channel.position,
                channel.parent_id,
            )
            .await?;

        tracing::info!(%channel_id, %user_id, "Gruppenname geaendert");
        self.an_jeden(
            &aktualisiert.recipients,
            Event::DmChannelUpdate(aktualisiert.clone()),
        )
        .await;
        Ok(aktualisiert)
    }

    /// Die Kanaele ohne Server, an denen ein Nutzer teilnimmt.
    ///
    /// Aeltester zuerst. Nach der letzten Nachricht zu sortieren braucht
    /// einen Lesezustand, den es noch nicht gibt — und eine Reihenfolge, die
    /// nur so aussieht, waere schlechter als die ehrliche nach ID.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn dm_channels_of(&self, user_id: Snowflake) -> Result<Vec<Channel>, Error> {
        self.channels.dm_for_user(user_id).await
    }

    /// Bricht ab, wenn die beiden nicht befreundet sind.
    ///
    /// **404, genau wie ein unbekannter Nutzer**, und aus demselben Grund
    /// wie bei [`Chat::nicht_blockiert`]: ein eigener Fehler „ihr seid
    /// nicht befreundet" ist bei einem Blockierten die Auskunft „dieser
    /// Nutzer existiert", und wer blockiert wurde, soll es nicht an einer
    /// anderen Antwort merken. Beide Faelle muessen darum ununterscheidbar
    /// sein, und das heisst: dieselbe Antwort mit demselben Text.
    ///
    /// Der Block wird mit [`Chat::nicht_blockiert`] geprueft und nicht hier
    /// noch einmal — eine zweite Pruefung fuer dieselbe Regel ist die, die
    /// irgendwann von der ersten abweicht.
    async fn nur_unter_freunden(&self, a: Snowflake, b: Snowflake) -> Result<(), Error> {
        self.nicht_blockiert(a, b).await?;
        let befreundet = self
            .relationships
            .between(a, b)
            .await?
            .is_some_and(|r| r.state == RelationshipState::Friend);
        if !befreundet {
            return Err(Error::not_found("Nutzer"));
        }
        Ok(())
    }

    /// Legt einen Kanal ohne Server an und sagt es allen Teilnehmern.
    ///
    /// Eine Stelle fuer 1:1 und Gruppe, damit die Teilnehmer und das
    /// Ereignis nicht zweimal gebaut werden — und damit niemand das zweite
    /// vergisst: ein Kanal, von dem ein Teilnehmer nichts erfaehrt, ist fuer
    /// ihn nicht da.
    async fn dm_kanal_anlegen(
        &self,
        kind: ChannelKind,
        name: String,
        teilnehmer: &[Snowflake],
    ) -> Result<Channel, Error> {
        let mut recipients = teilnehmer.to_vec();
        // Aufsteigend nach ID, weil beide Speicher die Liste so
        // zurueckgeben: das Ereignis und ein spaeteres `GET` sollen
        // dieselbe Reihenfolge zeigen.
        recipients.sort_unstable();

        let channel = Channel {
            id: self.ids.next_id(),
            guild_id: None,
            kind,
            name,
            // Ein Kanal ohne Server hat kein Thema, steht in keiner
            // Kategorie und in keiner sortierten Liste. Die Felder sind
            // die des einen Kanaltyps, und leer heisst hier: gibt es
            // nicht.
            topic: String::new(),
            parent_id: None,
            position: 0,
            recipients,
        };
        // `insert` schreibt die Teilnehmer **mit**, in einer Transaktion.
        // Darum stehen sie am Kanal und nicht in einer Schleife danach: ein
        // Kanal ohne Server, dessen Teilnehmerzeilen erst im zweiten Aufruf
        // kommen, ist zwischen beiden fuer niemanden zugaenglich.
        self.channels.insert(channel.clone()).await?;
        self.an_jeden(&channel.recipients, Event::DmChannelCreate(channel.clone()))
            .await;
        Ok(channel)
    }

    /// Prueft, dass der Kanal ein Gruppen-DM ist und der Aufrufer dabei.
    ///
    /// Die gemeinsame Vorhut von Aufnehmen, Verlassen und Umbenennen. Alle
    /// drei brauchen dieselben drei Pruefungen in derselben Reihenfolge, und
    /// die Reihenfolge ist der Punkt: **erst** der Zugang (404 fuer jeden,
    /// der nicht teilnimmt — auch fuer den, der nur raet, ob es den Kanal
    /// gibt), **dann** die Art. Umgekehrt verriete die Fehlermeldung „das
    /// ist ein 1:1-Kanal" einem Fremden, was fuer ein Kanal dort liegt.
    async fn gruppe_als_teilnehmer(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Channel, Error> {
        let channel = self.channel_access(channel_id, user_id).await?;
        // Ausgeschrieben und ohne Wildcard-Zweig, damit eine neue Kanalart
        // hier eine Entscheidung erzwingt.
        match channel.kind {
            ChannelKind::GroupDm => Ok(channel),
            // Die Begruendungen stehen an den drei Methoden, die hierher
            // kommen; der Text sagt dem Client, was er stattdessen tun kann.
            ChannelKind::Dm => Err(Error::invalid(
                "channel_id",
                "ein 1:1-Kanal hat keine Teilnehmerliste und keinen Namen; \
                 fuer eine Gruppe wird ein neuer Gruppenkanal angelegt",
            )),
            ChannelKind::Text | ChannelKind::Voice | ChannelKind::Category => Err(Error::invalid(
                "channel_id",
                "ein Kanal in einem Server hat keine eigenen Teilnehmer; \
                 er hat die Mitglieder seines Servers",
            )),
        }
    }

    /// Schickt jedem Teilnehmer **ein eigenes** `Envelope::to_user`.
    ///
    /// Und nicht einen Umschlag mit mehreren Empfaengern: ein Umschlag
    /// traegt genau ein Subject, und `Audience::User` ist das persoenliche
    /// eines Nutzers. Dass daraus `user.<id>` wird und dass das Gateway
    /// genau dem folgt, steht beim Verteilen in [`Chat::send_message`].
    async fn an_jeden(&self, teilnehmer: &[Snowflake], event: Event) {
        for wer in teilnehmer {
            self.events
                .publish(Envelope::to_user(*wer, event.clone()))
                .await;
        }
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

/// Die Teilnehmer, an die ein Ereignis in einem Kanal ohne Server geht — der
/// Handelnde gewiss dabei.
///
/// Zwei Aufrufer: [`Chat::send_message`] mit dem Verfasser und
/// [`Chat::pin_message`] mit dem Pinnenden. Eine Funktion fuer beide, weil es
/// dieselbe Frage ist — „wer sieht, was hier gerade passiert ist, und sieht
/// der Handelnde es auf seinen anderen Geraeten mit" —, und weil eine zweite
/// Fassung davon die waere, die den Handelnden irgendwann vergisst.
///
/// Das loest den einen Fall auf, der beim Verteilen ohne Server bleibt: ein
/// Kanal ohne Server **und** ohne Teilnehmer waere ein Ereignis an
/// niemanden. Dafuer stand hier bis zu diesem Schritt ein
/// `Error::internal`; jetzt ist es anders geloest, und zwar aus zwei
/// Gruenden.
///
/// Erstens kann die Liste nicht leer sein: `channel_access` hat vorher
/// festgestellt, dass der Handelnde Teilnehmer **ist**, und beide lesen
/// dieselben Zeilen (`channel_recipients`). Ein Fehlerzweig dafuer waere
/// einer, der nie laeuft und darum nie geprueft wird.
///
/// Zweitens ist ein Fehler **nach** dem Schreiben der schlechteste Ausgang:
/// die Nachricht stuende im Kanal und der Client haette 500 gesehen. Also
/// nicht abbrechen, sondern die Zusage strukturell halten — wenn die Liste
/// gegen alle Erwartung den Handelnden nicht enthaelt, kommt er dazu. Dann
/// sieht das Ereignis wenigstens er, statt niemand, und ein Kanal mit einem
/// Teilnehmer ist genau das: einer, in dem einer mit sich schreibt.
fn empfaengerkreis(recipients: &[Snowflake], author_id: Snowflake) -> Vec<Snowflake> {
    let mut alle = recipients.to_vec();
    if !alle.contains(&author_id) {
        alle.push(author_id);
    }
    alle
}

/// Eine Beziehung mit sich selbst gibt es nicht — und ein 1:1-Kanal auch
/// nicht.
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
