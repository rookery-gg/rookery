//! Gilden anlegen und betreten, Kanaele anlegen und auflisten, Nachrichten
//! schreiben und lesen — und Rollen, Zuweisungen und Kanal-Ueberschreibungen
//! verwalten.
//!
//! Hier laufen die Rechte zusammen: [`crate::permissions::effective`] rechnet,
//! dieser Dienst laedt, was die Rechnung braucht, und uebersetzt ihr Ergebnis
//! in eine Antwort. Die Uebersetzung steht an genau einer Stelle
//! ([`verlangt`]), weil sie eine Entscheidung enthaelt, die nicht in jedem
//! Pfad erneut getroffen werden darf: ein fehlendes `VIEW_CHANNEL` ist `404`
//! und kein `403`.
//!
//! Vorlagen fuer die Erstbelegung einer Gilde mit Kategorien und Kanaelen.

use std::sync::Arc;

use rookery_core::Error;
use rookery_files::{FilePurpose, Files};
use rookery_id::{Generator, Snowflake};

use crate::events::{Envelope, Event, EventSink};
use crate::model::{
    self, Channel, ChannelAttrs, ChannelKind, Guild, GuildMember, Message, Overwrite,
    OverwriteKind, Page, Role, RolePatch,
};
use crate::permissions::{effective, PermissionContext, Permissions, Rank, Viewpoint};
use crate::store::{ChannelStore, GuildStore, MessageStore, OverwriteStore, RoleStore};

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

/// Die kleinste Position, die eine Rolle ausser `@everyone` haben darf.
///
/// `@everyone` sitzt definitionsgemaess auf 0. Eine andere Rolle auf 0 oder
/// darunter waere eine Rolle, die mit der Standardrolle gleichzieht oder
/// unter ihr sitzt — die Hierarchie in [`Rank`] koennte sie dann nicht mehr
/// von „keine eigene Rolle" unterscheiden, und niemand koennte sie noch
/// anfassen, ohne gleichzeitig `@everyone` anfassen zu duerfen.
const ROLE_POSITION_MIN: i32 = 1;

/// Der Dienst hinter den Gilden-, Kanal-, Nachrichten- und Rollenpfaden.
///
/// Was hier **nicht** steht, weil es eigene Schritte sind: Einladungen und
/// Sperren; Bearbeiten, Loeschen, Antworten, Anhaenge, Reaktionen;
/// Direktnachrichten. Und es gibt keinen Rechte-Cache: jede Pruefung liest
/// den Speicher, siehe [`crate::permissions::effective`].
pub struct Chat {
    guilds: Arc<dyn GuildStore>,
    channels: Arc<dyn ChannelStore>,
    messages: Arc<dyn MessageStore>,
    roles: Arc<dyn RoleStore>,
    overwrites: Arc<dyn OverwriteStore>,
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
        roles: Arc<dyn RoleStore>,
        overwrites: Arc<dyn OverwriteStore>,
        ids: Arc<Generator>,
        events: Arc<dyn EventSink>,
        files: Arc<Files>,
    ) -> Self {
        Self {
            guilds,
            channels,
            messages,
            roles,
            overwrites,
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
            // Ohne Logo und ohne Banner. Beides wird nach dem Anlegen
            // gesetzt — ein Bild reist nicht im JSON-Koerper, der den Server
            // anlegt, sondern als Rumpf seiner eigenen Anfrage.
            icon: None,
            banner: None,
        };
        self.guilds.insert(guild.clone()).await?;

        // Die Standardrolle **vor** der Mitgliedschaft. Drei
        // Schreibvorgaenge ohne Transaktion, und die Reihenfolge entscheidet,
        // welcher Fehlfall uebrig bleibt: scheitert die Rolle, steht die
        // Gilde ohne `@everyone` da, und dann darf dort niemand ausser dem
        // Inhaber etwas — er umgeht die Auswertung vollstaendig. Scheiterte
        // sie nach dem Beitritt, haette die Gilde Mitglieder ohne
        // Untergrenze, und das waere eine Gilde, in der die Rechnung fuer
        // jeden dasselbe Ergebnis liefert wie fuer einen Fremden. Von beiden
        // ist das Erste das harmlosere.
        //
        // Eine Transaktion ueber drei Speicher-Traits waere ein Interface
        // fuer Transaktionen, und das ist ein eigener Schritt.
        self.roles.insert(Role::everyone(guild.id)).await?;

        // Scheitert dies, ist der Besitzer kein Mitglied — er kann dann
        // beitreten wie jeder andere, und darum ist Beitreten idempotent.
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
        // Kein `RoleCreate` dazu: in dieser Gilde ist niemand, der zuhoeren
        // koennte, und der Besitzer laedt auf `GuildCreate` ohnehin seinen
        // Grundbestand — Rollen eingeschlossen.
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
            guild_id,
            kind,
            name: name.to_owned(),
            topic: String::new(),
            parent_id,
            position: *position,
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
    /// Bans und Verifizierungsstufen stehen in derselben Roadmap-Zeile, und
    /// ein halbes Einladungssystem waere schlechter als keines.
    ///
    /// Wer beitritt, hat `@everyone` und sonst nichts. Das ist richtig so:
    /// eine Rolle bekommt er von jemandem, der `MANAGE_ROLES` hat.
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
    /// Nur Mitgliedschaft und kein Recht: wer drin ist, sieht den Server.
    /// Ein Recht, das die Gilde selbst verbirgt, gibt es nicht — und
    /// `MANAGE_GUILD` ist das Recht, sie zu **aendern**, nicht sie zu sehen.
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
    /// nicht Mitglied ist; [`Error::Forbidden`] ohne `MANAGE_CHANNELS`;
    /// [`Error::InvalidArgument`] bei unbrauchbarem Namen, einer Art, die es
    /// noch nicht gibt, oder einer Kategorie in einer Kategorie.
    pub async fn create_channel(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        kind: ChannelKind,
        attrs: &ChannelAttrs<'_>,
    ) -> Result<Channel, Error> {
        let zugang = self.zugang(guild_id, user_id).await?;
        // Auf Gildenebene (`None`): es gibt den Kanal noch nicht, also auch
        // keine Ueberschreibung, die das Recht drehen koennte.
        verlangt(zugang.rechte(None), Permissions::MANAGE_CHANNELS)?;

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
    /// Braucht `MANAGE_CHANNELS` **in diesem Kanal**: eine Ueberschreibung
    /// darf das Recht hier geben oder nehmen, und wer den Kanal nicht sehen
    /// darf, darf ihn auch nicht umbenennen. Eine Kategorie darf nicht in
    /// einer anderen Kategorie stehen.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn Kanal oder Gilde fehlen, der Aufrufer nicht
    /// Mitglied ist oder ihm `VIEW_CHANNEL` fehlt;
    /// [`Error::Forbidden`] ohne `MANAGE_CHANNELS`; [`Error::Internal`] bei
    /// Speicherfehlern.
    pub async fn update_channel(
        &self,
        channel_id: Snowflake,
        guild_id: Snowflake,
        user_id: Snowflake,
        attrs: &ChannelAttrs<'_>,
    ) -> Result<Channel, Error> {
        let kanal = self.gildenkanal(channel_id, guild_id, user_id).await?;
        verlangt(
            kanal.rechte(),
            Permissions::VIEW_CHANNEL.union(Permissions::MANAGE_CHANNELS),
        )?;

        let name = model::normalize_channel_name(attrs.name)?;
        let topic = model::normalize_channel_topic(attrs.topic)?;

        // Die Art des Kanals steht nicht im Aufruf, sie ist unveraenderlich
        // -- der Kanalzugang hat sie schon gelesen, also kein zweites Mal.
        self.pruefe_eltern(kanal.channel.kind, attrs.parent_id)
            .await?;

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
    /// Braucht `MANAGE_CHANNELS` in diesem Kanal, aus demselben Grund wie
    /// [`Chat::update_channel`].
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn Kanal oder Gilde fehlen, der Aufrufer nicht
    /// Mitglied ist oder ihm `VIEW_CHANNEL` fehlt;
    /// [`Error::Forbidden`] ohne `MANAGE_CHANNELS`; [`Error::Internal`] bei
    /// Speicherfehlern.
    pub async fn delete_channel(
        &self,
        channel_id: Snowflake,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<(), Error> {
        let kanal = self.gildenkanal(channel_id, guild_id, user_id).await?;
        verlangt(
            kanal.rechte(),
            Permissions::VIEW_CHANNEL.union(Permissions::MANAGE_CHANNELS),
        )?;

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

    /// Die Kanaele einer Gilde, **gefiltert** auf die mit `VIEW_CHANNEL`.
    ///
    /// Das ist die Stelle, an der Kanal-Ueberschreibungen ueberhaupt sichtbar
    /// werden: ohne diesen Filter waere die ganze Ebene wirkungslos, weil
    /// jeder Client jeden Kanal auflisten koennte und erst beim Oeffnen ein
    /// `404` bekaeme. Ein verborgener Kanal faellt hier aus der Liste und ist
    /// damit fuer den Aufrufer nicht vorhanden.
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
        let zugang = self.zugang(guild_id, user_id).await?;
        let alle = self.channels.for_guild(guild_id).await?;

        // Eine Ueberschreibungsabfrage je Kanal. Das ist N+1 und wird eine
        // Abfrage, sobald der Speicher sie liefert — so wie `my_guilds` in
        // `rookery-api`. Hinnehmbar, weil N die Zahl der Kanaele einer Gilde
        // ist, also zweistellig, und weil die Alternative waere, die Rechte
        // zu cachen; ein Cache mit falscher Invalidierung ist ein
        // Rechtesystem, das zufaellig funktioniert.
        let mut sichtbar = Vec::with_capacity(alle.len());
        for kanal in alle {
            let regeln = self.overwrites.for_channel(kanal.id).await?;
            if zugang
                .rechte(Some(&regeln))
                .contains(Permissions::VIEW_CHANNEL)
            {
                sichtbar.push(kanal);
            }
        }
        Ok(sichtbar)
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
    /// [`Error::NotFound`], wenn es den Kanal nicht gibt, der Aufrufer nicht
    /// Mitglied der Gilde ist oder ihm `VIEW_CHANNEL` fehlt;
    /// [`Error::Forbidden`] ohne `SEND_MESSAGES`; [`Error::InvalidArgument`]
    /// bei unbrauchbarem Text.
    pub async fn send_message(
        &self,
        channel_id: Snowflake,
        author_id: Snowflake,
        content: &str,
        nonce: &str,
    ) -> Result<Message, Error> {
        let kanal = self.kanalzugang(channel_id, author_id).await?;
        // Beide Rechte in einem Aufruf: ohne `VIEW_CHANNEL` liefert die
        // Auswertung die leere Menge, und [`verlangt`] macht daraus das
        // `404`. Getrennt geprueft waere es dieselbe Entscheidung an zwei
        // Stellen.
        verlangt(
            kanal.rechte(),
            Permissions::VIEW_CHANNEL.union(Permissions::SEND_MESSAGES),
        )?;
        let content = model::normalize_content(content)?;
        model::check_nonce(nonce)?;
        if kanal.channel.kind != ChannelKind::Text {
            return Err(Error::invalid(
                "channel_id",
                "in diesen Kanal kann man nicht schreiben",
            ));
        }

        let message = Message {
            id: self.ids.next_id(),
            channel_id,
            guild_id: kanal.channel.guild_id,
            author_id,
            content,
            nonce: nonce.to_owned(),
        };
        let gespeichert = self.messages.insert(message).await?;

        // Erst schreiben, dann verteilen. Die andere Reihenfolge wuerde
        // Clients eine Nachricht zeigen, die ein Neuladen nicht mehr findet.
        self.events
            .publish(Envelope::to_guild(
                kanal.channel.guild_id,
                Event::MessageCreate(gespeichert.clone()),
            ))
            .await;
        Ok(gespeichert)
    }

    /// Eine Seite aus einem Kanal, neueste zuerst.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Kanal nicht gibt, der Aufrufer nicht
    /// Mitglied der Gilde ist oder ihm `VIEW_CHANNEL` fehlt;
    /// [`Error::InvalidArgument`] bei unbrauchbaren Seitenangaben.
    pub async fn messages(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
        page: Page,
    ) -> Result<Vec<Message>, Error> {
        let page = page.check()?;
        let kanal = self.kanalzugang(channel_id, user_id).await?;
        verlangt(kanal.rechte(), Permissions::VIEW_CHANNEL)?;
        self.messages.page(channel_id, page).await
    }

    // ── Rechte lesen ────────────────────────────────────────────────────────

    /// Die Rechte eines Mitglieds auf Gildenebene.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es die Gilde nicht gibt oder der Aufrufer
    /// nicht Mitglied ist.
    pub async fn permissions(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Permissions, Error> {
        Ok(self.zugang(guild_id, user_id).await?.rechte(None))
    }

    /// Die Rechte eines Mitglieds in genau einem Kanal.
    ///
    /// Die leere Menge heisst: der Kanal ist fuer ihn nicht sichtbar. Diese
    /// Methode uebersetzt das **nicht** in ein `404` — sie ist die Auskunft
    /// und nicht die Pruefung, und ein Client, der seine Oberflaeche
    /// einrichtet, will beides unterscheiden koennen. Wer prueft, nimmt die
    /// Uebersetzung im Dienst, die daraus ein `404` macht.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Kanal nicht gibt oder der Aufrufer
    /// nicht Mitglied der Gilde ist.
    pub async fn channel_permissions(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Permissions, Error> {
        Ok(self.kanalzugang(channel_id, user_id).await?.rechte())
    }

    // ── Rollen ──────────────────────────────────────────────────────────────

    /// Die Rollen einer Gilde, aufsteigend nach Position.
    ///
    /// Nur Mitgliedschaft: wer in einem Server ist, sieht, welche Rollen es
    /// gibt — die Rollen stehen an jedem Mitgliedernamen und in jeder
    /// Ueberschreibung, und sie geheim zu halten hiesse, die Oberflaeche
    /// liesse IDs stehen, wo Namen hingehoeren.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es die Gilde nicht gibt oder der Aufrufer
    /// nicht Mitglied ist.
    pub async fn roles(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<Vec<Role>, Error> {
        self.member_of(guild_id, user_id).await?;
        self.roles.for_guild(guild_id).await
    }

    /// Legt eine Rolle an.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`] ohne Mitgliedschaft; [`Error::Forbidden`] ohne
    /// `MANAGE_ROLES`, fuer Rechte, die der Handelnde selbst nicht hat, oder
    /// fuer eine Position, die er nicht ueberragt; [`Error::InvalidArgument`]
    /// bei unbrauchbarem Namen, unbrauchbarer Farbe oder einer Position auf
    /// oder unter der von `@everyone`.
    pub async fn create_role(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        name: &str,
        color: u32,
        permissions: Permissions,
        position: i32,
    ) -> Result<Role, Error> {
        let zugang = self.zugang(guild_id, user_id).await?;
        let rechte = zugang.rechte(None);
        verlangt(rechte, Permissions::MANAGE_ROLES)?;
        hat_selbst(rechte, permissions, "permissions")?;
        let position = pruefe_position(position)?;
        // Auch beim Anlegen, nicht nur beim Verschieben: eine Rolle ueber
        // sich selbst anlegen zu koennen waere dieselbe Luecke wie eine
        // dorthin zu schieben, nur einen Schritt kuerzer.
        rang_reicht(zugang.rang(), position)?;

        let role = Role {
            id: self.ids.next_id(),
            guild_id,
            name: model::normalize_role_name(name)?,
            color: model::check_color(color)?,
            position,
            permissions,
        };
        self.roles.insert(role.clone()).await?;
        tracing::info!(role_id = %role.id, %guild_id, "Rolle angelegt");
        self.events
            .publish(Envelope::to_guild(
                guild_id,
                Event::RoleCreate(role.clone()),
            ))
            .await;
        Ok(role)
    }

    /// Aendert eine Rolle.
    ///
    /// Bei `@everyone` sind **nur** die Rechte aenderbar. Die Standardrolle
    /// ist die Untergrenze aller Rechte, ihre Position ist
    /// definitionsgemaess 0, und ein umbenanntes `@everyone` wuerde in jeder
    /// Oberflaeche luegen — der Name steht ueberall dort, wo „gilt fuer
    /// alle" gemeint ist.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`] ohne Mitgliedschaft oder wenn es die Rolle nicht
    /// gibt; [`Error::Forbidden`] ohne `MANAGE_ROLES`, fuer Rechte, die der
    /// Handelnde selbst nicht hat, oder wenn er die Rolle (oder ihre neue
    /// Position) nicht ueberragt; [`Error::InvalidArgument`] bei
    /// unbrauchbaren Angaben und bei allem ausser `permissions` an
    /// `@everyone`.
    pub async fn update_role(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        role_id: Snowflake,
        patch: RolePatch,
    ) -> Result<Role, Error> {
        let zugang = self.zugang(guild_id, user_id).await?;
        let rechte = zugang.rechte(None);
        verlangt(rechte, Permissions::MANAGE_ROLES)?;

        let Some(mut role) = self.roles.by_id(guild_id, role_id).await? else {
            return Err(Error::not_found("Rolle"));
        };

        if role.is_everyone() {
            for (feld, gesetzt) in [
                ("name", patch.name.is_some()),
                ("color", patch.color.is_some()),
                ("position", patch.position.is_some()),
            ] {
                if gesetzt {
                    return Err(Error::invalid(
                        feld,
                        format!("an {} laesst sich nur permissions aendern", role.name),
                    ));
                }
            }
        }

        // Die Hierarchie gegen den **jetzigen** Stand: wer eine Rolle nicht
        // ueberragt, darf sie nicht anfassen. Bei `@everyone` (Position 0)
        // besteht das nur, wer eine eigene Rolle hat oder Inhaber ist — ein
        // Mitglied, dem `MANAGE_ROLES` allein ueber `@everyone` zufaellt,
        // kann die Untergrenze nicht verschieben, und das ist richtig: sonst
        // waere jedes Mitglied berechtigt, allen Mitgliedern Rechte zu geben.
        rang_reicht(zugang.rang(), role.position)?;

        if let Some(name) = patch.name {
            role.name = model::normalize_role_name(&name)?;
        }
        if let Some(color) = patch.color {
            role.color = model::check_color(color)?;
        }
        if let Some(position) = patch.position {
            let position = pruefe_position(position)?;
            // Auch die **Ziel**position: sonst schiebt man eine Rolle, die
            // man gerade noch ueberragt, ueber sich und ueberragt sie danach
            // nicht mehr.
            rang_reicht(zugang.rang(), position)?;
            role.position = position;
        }
        if let Some(permissions) = patch.permissions {
            // Geprueft wird die **ganze** neue Menge und nicht nur, was
            // dazukommt. Die Alternative — nur die Differenz zum
            // gespeicherten Stand — liesse einen Handelnden ein Recht
            // stehenlassen, das er selbst nicht hat; und eine Rolle mit
            // `ADMINISTRATOR` unveraendert zu bestaetigen ist dasselbe wie
            // sie so anzulegen. Wegnehmen geht weiter: die leere Menge ist
            // in jeder enthalten.
            hat_selbst(rechte, permissions, "permissions")?;
            role.permissions = permissions;
        }

        self.roles.update(role.clone()).await?;
        tracing::info!(%role_id, %guild_id, "Rolle geaendert");
        self.events
            .publish(Envelope::to_guild(
                guild_id,
                Event::RoleUpdate(role.clone()),
            ))
            .await;
        Ok(role)
    }

    /// Loescht eine Rolle.
    ///
    /// `@everyone` ist nicht loeschbar: jedes Mitglied hat sie, sie ist die
    /// Untergrenze aller Rechte, und eine Gilde ohne sie waere eine, in der
    /// niemand ausser dem Inhaber etwas darf.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`] ohne Mitgliedschaft oder wenn es die Rolle nicht
    /// gibt; [`Error::Forbidden`] ohne `MANAGE_ROLES` oder ohne Rang;
    /// [`Error::InvalidArgument`] fuer `@everyone`.
    pub async fn delete_role(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        role_id: Snowflake,
    ) -> Result<(), Error> {
        let zugang = self.zugang(guild_id, user_id).await?;
        verlangt(zugang.rechte(None), Permissions::MANAGE_ROLES)?;

        let Some(role) = self.roles.by_id(guild_id, role_id).await? else {
            return Err(Error::not_found("Rolle"));
        };
        if role.is_everyone() {
            return Err(Error::invalid(
                "role_id",
                format!("{} laesst sich nicht loeschen", role.name),
            ));
        }
        rang_reicht(zugang.rang(), role.position)?;

        if !self.roles.delete(guild_id, role_id).await? {
            return Err(Error::not_found("Rolle"));
        }
        // Die Zuweisungen gehen mit der Rolle (Fremdschluessel), die
        // Kanal-Ueberschreibungen nicht: `channel_overwrites.target_id` kann
        // keinen Fremdschluessel haben, weil das Ziel je nach Art in zwei
        // Tabellen steht. Also hier.
        //
        // Dazu kein `ChannelOverwritesUpdate` je betroffenem Kanal: welche
        // Kanaele betroffen waren, wuesste man nur mit einer Abfrage je
        // Kanal, und ein Client, der `RoleDelete` sieht, kann eine
        // Ueberschreibung auf eine Rolle, die es nicht mehr gibt, ohnehin
        // nur vergessen. Eine benannte Luecke, kein Versehen.
        self.overwrites
            .delete_for_target(guild_id, OverwriteKind::Role, role_id)
            .await?;

        tracing::info!(%role_id, %guild_id, "Rolle geloescht");
        self.events
            .publish(Envelope::to_guild(
                guild_id,
                Event::RoleDelete { guild_id, role_id },
            ))
            .await;
        Ok(())
    }

    /// Setzt die Positionen mehrerer Rollen in einem Zug.
    ///
    /// In einem Zug und nicht einzeln: eine Folge von Einzelverschiebungen
    /// laeuft durch Zustaende, in denen zwei Rollen dieselbe Position haben,
    /// und wer dazwischen liest, sieht eine Hierarchie, die niemand so
    /// gemeint hat.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`] ohne Mitgliedschaft oder wenn es eine der Rollen
    /// nicht gibt; [`Error::Forbidden`] ohne `MANAGE_ROLES` oder ohne Rang
    /// fuer die alte oder die neue Position; [`Error::InvalidArgument`] fuer
    /// `@everyone` und fuer Positionen auf oder unter der von `@everyone`.
    pub async fn reorder_roles(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        positions: &[(Snowflake, i32)],
    ) -> Result<Vec<Role>, Error> {
        let zugang = self.zugang(guild_id, user_id).await?;
        verlangt(zugang.rechte(None), Permissions::MANAGE_ROLES)?;

        // Erst alles pruefen, dann schreiben: eine halb angewandte
        // Umsortierung ist genau der Zwischenzustand, den der eine
        // Schreibvorgang vermeiden soll.
        let mut geaendert = Vec::with_capacity(positions.len());
        for (id, position) in positions {
            let Some(role) = self.roles.by_id(guild_id, *id).await? else {
                return Err(Error::not_found("Rolle"));
            };
            if role.is_everyone() {
                return Err(Error::invalid(
                    "id",
                    format!("{} sitzt definitionsgemaess auf 0", role.name),
                ));
            }
            let position = pruefe_position(*position)?;
            rang_reicht(zugang.rang(), role.position)?;
            rang_reicht(zugang.rang(), position)?;
            geaendert.push(Role { position, ..role });
        }

        self.roles.set_positions(guild_id, positions).await?;
        tracing::info!(%guild_id, anzahl = positions.len(), "Rollen umsortiert");

        // Ein Ereignis je verschobener Rolle: `events.rs` hat kein
        // Sammelereignis, und fuer einen Client ist eine Umsortierung
        // dasselbe wie n Aenderungen — jedes `RoleUpdate` traegt die ganze
        // Rolle, also heilt das letzte auch ein verpasstes davor.
        for role in geaendert {
            self.events
                .publish(Envelope::to_guild(guild_id, Event::RoleUpdate(role)))
                .await;
        }
        self.roles.for_guild(guild_id).await
    }

    /// „Als Rolle anzeigen": die Rechte dieser Rolle auf Gildenebene und in
    /// jedem Kanal.
    ///
    /// **Ausdruecklich nur lesend.** Die Vorschau rechnet auf dem Server,
    /// damit sie die Wahrheit zeigt und nicht die Meinung des Clients — ein
    /// Client, der die Rechnung nachbaut, baut eine zweite, die anders
    /// rechnet. Und **kein Schreibpfad nimmt eine Rollensicht an**: sie waere
    /// sonst eine Erlaubnis. [`Rank::of`] auf eine Rollensicht liefert
    /// `owner: false`, aber der Typ verhindert den Missbrauch nicht — der
    /// Aufrufer muss es wissen.
    ///
    /// Die Liste enthaelt **alle** Kanaele der Gilde, auch die, in denen die
    /// Rolle die leere Menge hat. Die leere Menge heisst „sieht diesen Kanal
    /// nicht", und das ist die Auskunft, die eine Vorschau geben soll; wer
    /// nur die sichtbaren will, nimmt die mit `view_channel`.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`] ohne Mitgliedschaft oder wenn es die Rolle nicht
    /// gibt; [`Error::Forbidden`] ohne `MANAGE_ROLES`.
    pub async fn view_as_role(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        role_id: Snowflake,
    ) -> Result<(Permissions, Vec<(Snowflake, Permissions)>), Error> {
        let zugang = self.zugang(guild_id, user_id).await?;
        verlangt(zugang.rechte(None), Permissions::MANAGE_ROLES)?;

        let Some(role) = self.roles.by_id(guild_id, role_id).await? else {
            return Err(Error::not_found("Rolle"));
        };

        let auf_gildenebene = effective(&rollensicht(&zugang, &role, None));
        // Wieder eine Abfrage je Kanal, wie in [`Chat::channels`], und mit
        // derselben Begruendung.
        let mut je_kanal = Vec::new();
        for kanal in self.channels.for_guild(guild_id).await? {
            let regeln = self.overwrites.for_channel(kanal.id).await?;
            je_kanal.push((
                kanal.id,
                effective(&rollensicht(&zugang, &role, Some(&regeln))),
            ));
        }
        Ok((auf_gildenebene, je_kanal))
    }

    // ── Zuweisung ───────────────────────────────────────────────────────────

    /// Gibt einem Mitglied eine Rolle und liefert dessen Rollen danach.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`] ohne Mitgliedschaft des Handelnden, wenn es die
    /// Rolle nicht gibt oder das Ziel kein Mitglied ist;
    /// [`Error::Forbidden`] ohne `MANAGE_ROLES`, ohne Rang gegen die Rolle
    /// oder ohne Rang gegen das Zielmitglied; [`Error::InvalidArgument`] fuer
    /// `@everyone`.
    pub async fn assign_role(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        member_id: Snowflake,
        role_id: Snowflake,
    ) -> Result<Vec<Snowflake>, Error> {
        let (zugang, role) = self
            .zuweisung_pruefen(guild_id, user_id, member_id, role_id)
            .await?;
        self.roles.assign(guild_id, member_id, role.id).await?;
        tracing::info!(%guild_id, %member_id, %role_id, "Rolle zugewiesen");
        self.rollen_verteilen(&zugang, member_id).await
    }

    /// Nimmt einem Mitglied eine Rolle und liefert dessen Rollen danach.
    ///
    /// Dass die Rolle gar nicht dran war, ist kein Fehler: die Antwort ist
    /// der Zustand danach, und der ist derselbe.
    ///
    /// # Fehler
    ///
    /// Wie [`Chat::assign_role`].
    pub async fn unassign_role(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        member_id: Snowflake,
        role_id: Snowflake,
    ) -> Result<Vec<Snowflake>, Error> {
        let (zugang, role) = self
            .zuweisung_pruefen(guild_id, user_id, member_id, role_id)
            .await?;
        self.roles.unassign(guild_id, member_id, role.id).await?;
        tracing::info!(%guild_id, %member_id, %role_id, "Rolle entzogen");
        self.rollen_verteilen(&zugang, member_id).await
    }

    /// Die Rollen **eines** Mitglieds, ohne `@everyone`.
    ///
    /// Die kleine Schwester von [`Chat::members`], fuer die Antwortform einer
    /// einzelnen Mitgliedschaft: ohne sie muesste der Beitrittspfad die
    /// ganze Mitgliederliste laden, nur um eine Zeile davon auszugeben — und
    /// eine Liste, die beim idempotenten zweiten Beitritt leer bliebe, waere
    /// eine Antwort, die luegt.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es die Gilde nicht gibt oder der Aufrufer
    /// nicht Mitglied ist.
    pub async fn member_roles(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Vec<Snowflake>, Error> {
        self.member_of(guild_id, user_id).await?;
        Ok(self
            .roles
            .of_member(guild_id, user_id)
            .await?
            .into_iter()
            .map(|r| r.id)
            .collect())
    }

    /// Die Mitglieder einer Gilde, je mit ihren Rollen ohne `@everyone`.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es die Gilde nicht gibt oder der Aufrufer
    /// nicht Mitglied ist.
    pub async fn members(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Vec<(GuildMember, Vec<Snowflake>)>, Error> {
        self.member_of(guild_id, user_id).await?;
        let mitglieder = self.guilds.members(guild_id).await?;
        // Eine Abfrage fuer alle Zuweisungen und nicht eine je Mitglied: das
        // ist der Grund, warum `RoleStore::assignments` existiert.
        let zuweisungen = self.roles.assignments(guild_id).await?;
        Ok(mitglieder
            .into_iter()
            .map(|m| {
                let rollen = zuweisungen
                    .iter()
                    .filter(|(u, r)| *u == m.user_id && *r != guild_id)
                    .map(|(_, r)| *r)
                    .collect();
                (m, rollen)
            })
            .collect())
    }

    // ── Kanal-Ueberschreibungen ─────────────────────────────────────────────

    /// Die Ueberschreibungen eines Kanals.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Kanal nicht gibt, der Aufrufer nicht
    /// Mitglied ist oder ihm `VIEW_CHANNEL` fehlt.
    pub async fn channel_overwrites(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Vec<Overwrite>, Error> {
        let kanal = self.kanalzugang(channel_id, user_id).await?;
        verlangt(kanal.rechte(), Permissions::VIEW_CHANNEL)?;
        Ok(kanal.regeln)
    }

    /// Setzt eine Ueberschreibung — angelegt oder ersetzt.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Kanal, die Rolle oder das Mitglied
    /// nicht gibt, der Aufrufer nicht Mitglied ist oder ihm `VIEW_CHANNEL`
    /// fehlt; [`Error::Forbidden`] ohne `MANAGE_ROLES`, fuer Rechte, die der
    /// Handelnde selbst nicht hat, oder ohne Rang gegen die Zielrolle;
    /// [`Error::InvalidArgument`], wenn `allow` und `deny` sich
    /// ueberschneiden.
    pub async fn set_overwrite(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
        kind: OverwriteKind,
        target_id: Snowflake,
        allow: Permissions,
        deny: Permissions,
    ) -> Result<Overwrite, Error> {
        let kanal = self.kanalzugang(channel_id, user_id).await?;
        let rechte = kanal.rechte();
        verlangt(
            rechte,
            Permissions::VIEW_CHANNEL.union(Permissions::MANAGE_ROLES),
        )?;

        // Dieselbe Pruefung wie bei den Rollen, und aus demselben Grund: wer
        // `allow` setzen duerfte, was er selbst nicht hat, braeuchte nur
        // einen Kanal, um sich `ADMINISTRATOR` zu geben. Auch `deny`: ein
        // Verbot auf ein Recht, das man nicht hat, ist dieselbe Verfuegung
        // ueber etwas, das einem nicht zusteht — und waere das Werkzeug, mit
        // dem ein Moderator einem Hoeherstehenden den Kanal nimmt.
        hat_selbst(rechte, allow, "allow")?;
        hat_selbst(rechte, deny, "deny")?;

        // Ueberschneidung abgelehnt und nicht aufgeloest. Die Auswertung
        // loest sie (allow gewinnt) und hat das getestet — aber ein Client,
        // der ein Bit in beide Mengen schreibt, meint etwas, das er nicht
        // haben kann. Es stehen zu lassen waere eine Zusage, deren Ergebnis
        // niemand erwartet, und spaeter waere jede Aenderung an der
        // Reihenfolge der Rechnung eine stille Aenderung an gespeicherten
        // Daten.
        let beides = allow.intersection(deny);
        if !beides.is_empty() {
            return Err(Error::invalid(
                "allow",
                format!(
                    "allow und deny duerfen sich nicht ueberschneiden: {}",
                    beides.names().join(", ")
                ),
            ));
        }

        self.ziel_pruefen(&kanal, kind, target_id).await?;

        let overwrite = Overwrite {
            channel_id,
            kind,
            target_id,
            allow,
            deny,
        };
        self.overwrites.put(overwrite.clone()).await?;
        tracing::info!(%channel_id, art = kind.as_name(), %target_id, "Ueberschreibung gesetzt");
        self.ueberschreibungen_verteilen(&kanal.channel).await?;
        Ok(overwrite)
    }

    /// Loescht eine Ueberschreibung.
    ///
    /// # Fehler
    ///
    /// Wie [`Chat::set_overwrite`], dazu [`Error::NotFound`], wenn es die
    /// Ueberschreibung nicht gibt.
    pub async fn delete_overwrite(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
        kind: OverwriteKind,
        target_id: Snowflake,
    ) -> Result<(), Error> {
        let kanal = self.kanalzugang(channel_id, user_id).await?;
        verlangt(
            kanal.rechte(),
            Permissions::VIEW_CHANNEL.union(Permissions::MANAGE_ROLES),
        )?;
        self.ziel_pruefen(&kanal, kind, target_id).await?;

        // Die Liste liegt schon vor: der Kanalzugang hat sie fuer die
        // Rechnung geladen. Darum keine zweite Abfrage, nur um zu wissen, ob
        // es etwas zu loeschen gab.
        if !kanal
            .regeln
            .iter()
            .any(|r| r.kind == kind && r.target_id == target_id)
        {
            return Err(Error::not_found("Ueberschreibung"));
        }
        self.overwrites.delete(channel_id, kind, target_id).await?;
        tracing::info!(%channel_id, art = kind.as_name(), %target_id, "Ueberschreibung geloescht");
        self.ueberschreibungen_verteilen(&kanal.channel).await
    }

    // ── Das Innere ──────────────────────────────────────────────────────────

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

    /// Laedt alles, was eine Rechtepruefung in dieser Gilde braucht.
    ///
    /// **Die Mitgliedschaftspruefung steht hier und damit vor jedem Aufruf
    /// von [`effective`].** Das ist eine Falle, und sie ist dort
    /// dokumentiert: die Rechnung kann „nicht Mitglied" nicht ausdruecken —
    /// fuer einen Fremden liefert sie die Rechte von `@everyone` zurueck, und
    /// das sieht wie eine Erlaubnis aus. Wer nicht Mitglied ist, bekommt
    /// `404`, bevor gerechnet wird.
    async fn zugang(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<Zugang, Error> {
        let guild = self.member_of(guild_id, user_id).await?;
        let everyone = match self.roles.by_id(guild_id, guild_id).await? {
            Some(rolle) => rolle,
            // Eine Gilde ohne Standardrolle gibt es nur, wenn der zweite
            // Schreibvorgang von `create_guild` gescheitert ist. Dann gilt
            // die leere Menge und nicht die Vorgabe: dort darf niemand ausser
            // dem Inhaber etwas, und das ist der Fehlfall, auf den
            // `create_guild` ausgelegt ist. Mit `Role::everyone` hier
            // stuende die Vorgabe wieder da, und der Fehler waere unsichtbar.
            None => Role {
                permissions: Permissions::NONE,
                ..Role::everyone(guild_id)
            },
        };
        let rollen = self.roles.of_member(guild_id, user_id).await?;
        Ok(Zugang {
            guild,
            everyone,
            rollen,
            user_id,
        })
    }

    /// Laedt Kanal, Gildenzugang und die Ueberschreibungen des Kanals.
    ///
    /// Jeder Fehlschlag ist [`Error::NotFound`] auf den **Kanal** und nicht
    /// auf die Gilde: wer einen Kanal anfragt, soll aus der Antwort nicht
    /// ablesen koennen, ob es die Gilde dahinter gibt.
    async fn kanalzugang(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Kanalzugang, Error> {
        let Some(channel) = self.channels.by_id(channel_id).await? else {
            return Err(Error::not_found("Kanal"));
        };
        let zugang = self
            .zugang(channel.guild_id, user_id)
            .await
            .map_err(|e| match e {
                Error::NotFound(_) => Error::not_found("Kanal"),
                andere => andere,
            })?;
        let regeln = self.overwrites.for_channel(channel_id).await?;
        Ok(Kanalzugang {
            channel,
            zugang,
            regeln,
        })
    }

    /// Wie [`Chat::kanalzugang`], aber fuer Pfade, die die Gilde mitnennen.
    ///
    /// Passen Kanal und Gilde nicht zusammen, ist die Antwort `404` und nicht
    /// „geht trotzdem": sonst ginge eine Aenderung an einem Kanal als
    /// Ereignis an eine Gilde, in der er nicht liegt -- und die
    /// Rechtepruefung liefe gegen die Rollen der falschen Gilde.
    async fn gildenkanal(
        &self,
        channel_id: Snowflake,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Kanalzugang, Error> {
        let kanal = self.kanalzugang(channel_id, user_id).await?;
        if kanal.channel.guild_id != guild_id {
            return Err(Error::not_found("Kanal"));
        }
        Ok(kanal)
    }

    /// Die gemeinsamen Pruefungen von [`Chat::assign_role`] und
    /// [`Chat::unassign_role`].
    async fn zuweisung_pruefen(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        member_id: Snowflake,
        role_id: Snowflake,
    ) -> Result<(Zugang, Role), Error> {
        let zugang = self.zugang(guild_id, user_id).await?;
        verlangt(zugang.rechte(None), Permissions::MANAGE_ROLES)?;

        // Rolle und Mitgliedschaft **vorher** pruefen. `RoleStore::assign`
        // meldet beides als Verstoss gegen einen Fremdschluessel, und das
        // waere ein `500` fuer eine Eingabe, die ein Nutzer beheben kann.
        let Some(role) = self.roles.by_id(guild_id, role_id).await? else {
            return Err(Error::not_found("Rolle"));
        };
        if role.is_everyone() {
            return Err(Error::invalid(
                "role_id",
                format!("{} hat jedes Mitglied, immer", role.name),
            ));
        }
        if self.guilds.member(guild_id, member_id).await?.is_none() {
            return Err(Error::not_found("Mitglied"));
        }

        rang_reicht(zugang.rang(), role.position)?;

        // Und gegen den Rang des Ziels: wer jemanden nicht ueberragt, nimmt
        // ihm auch keine Rolle weg. Sonst koennten sich zwei Moderatoren auf
        // derselben Hoehe gegenseitig entmachten.
        let ziel = self.rang_von(&zugang, member_id).await?;
        if !zugang.rang().outranks(ziel) {
            return Err(Error::Forbidden(
                "dieses Mitglied steht nicht unter dir".to_owned(),
            ));
        }
        Ok((zugang, role))
    }

    /// Der Rang eines anderen Mitglieds derselben Gilde.
    async fn rang_von(&self, zugang: &Zugang, member_id: Snowflake) -> Result<Rank, Error> {
        let rollen = self.roles.of_member(zugang.guild.id, member_id).await?;
        Ok(Rank::of(&PermissionContext {
            owner_id: zugang.guild.owner_id,
            everyone: &zugang.everyone,
            viewpoint: Viewpoint::Member {
                user_id: member_id,
                roles: &rollen,
            },
            channel: None,
        }))
    }

    /// Liest die Rollen eines Mitglieds neu und verteilt sie.
    ///
    /// Erst schreiben, dann verteilen — und neu lesen und nicht fortrechnen:
    /// das Ereignis traegt die ganze Liste, und die ganze Liste ist die aus
    /// dem Speicher.
    async fn rollen_verteilen(
        &self,
        zugang: &Zugang,
        member_id: Snowflake,
    ) -> Result<Vec<Snowflake>, Error> {
        let guild_id = zugang.guild.id;
        let role_ids: Vec<Snowflake> = self
            .roles
            .of_member(guild_id, member_id)
            .await?
            .into_iter()
            .map(|r| r.id)
            .collect();
        self.events
            .publish(Envelope::to_guild(
                guild_id,
                Event::MemberRolesUpdate {
                    guild_id,
                    user_id: member_id,
                    role_ids: role_ids.clone(),
                },
            ))
            .await;
        Ok(role_ids)
    }

    /// Liest die Ueberschreibungen eines Kanals neu und verteilt sie.
    async fn ueberschreibungen_verteilen(&self, channel: &Channel) -> Result<(), Error> {
        let overwrites = self.overwrites.for_channel(channel.id).await?;
        self.events
            .publish(Envelope::to_guild(
                channel.guild_id,
                Event::ChannelOverwritesUpdate {
                    guild_id: channel.guild_id,
                    channel_id: channel.id,
                    overwrites,
                },
            ))
            .await;
        Ok(())
    }

    /// Prueft, dass es das Ziel einer Ueberschreibung gibt, und bei einer
    /// Rolle den Rang gegen sie.
    ///
    /// Ein Ziel, das es nicht gibt, waere eine Zeile, die nie etwas tut —
    /// `channel_overwrites.target_id` hat keinen Fremdschluessel, weil das
    /// Ziel je nach Art in zwei Tabellen steht, also prueft es der Dienst.
    async fn ziel_pruefen(
        &self,
        kanal: &Kanalzugang,
        kind: OverwriteKind,
        target_id: Snowflake,
    ) -> Result<(), Error> {
        let guild_id = kanal.channel.guild_id;
        match kind {
            OverwriteKind::Role => {
                let Some(role) = self.roles.by_id(guild_id, target_id).await? else {
                    return Err(Error::not_found("Rolle"));
                };
                // Auch gegen `@everyone` (Position 0): wer die Untergrenze
                // nicht ueberragt, verschiebt sie auch kanalweise nicht.
                rang_reicht(kanal.zugang.rang(), role.position)
            }
            OverwriteKind::Member => {
                if self.guilds.member(guild_id, target_id).await?.is_none() {
                    return Err(Error::not_found("Mitglied"));
                }
                // Hier **kein** Rangvergleich gegen das Zielmitglied. Der
                // Entwurf nennt ihn nur fuer `kind=role`, und die Wirkung
                // waere gering: der Inhaber umgeht jede Ueberschreibung,
                // `ADMINISTRATOR` ebenso. Dass er gegen ein hoeher
                // stehendes Mitglied ohne beides fehlt, ist eine benannte
                // Luecke — sie gehoert in denselben Schritt wie Kicken und
                // Bannen, die die Hierarchie zwischen Mitgliedern ueberhaupt
                // erst braucht.
                Ok(())
            }
        }
    }
}

/// Alles, was eine Rechtepruefung in einer Gilde braucht, in einem Zug
/// geladen.
///
/// Eingesammelt und nicht nachgeladen, weil [`effective`] rein ist: kein
/// Speicherzugriff, kein `async`, kein Fehler. Diese Struktur ist die Naht
/// zwischen dem Speicher und der Rechnung.
struct Zugang {
    guild: Guild,
    everyone: Role,
    /// Die Rollen des Handelnden, ohne `@everyone`.
    rollen: Vec<Role>,
    user_id: Snowflake,
}

impl Zugang {
    /// Die Sicht des Handelnden, auf Gildenebene (`None`) oder in einem
    /// Kanal.
    fn sicht<'a>(&'a self, kanal: Option<&'a [Overwrite]>) -> PermissionContext<'a> {
        PermissionContext {
            owner_id: self.guild.owner_id,
            everyone: &self.everyone,
            viewpoint: Viewpoint::Member {
                user_id: self.user_id,
                roles: &self.rollen,
            },
            channel: kanal,
        }
    }

    /// Die wirksamen Rechte des Handelnden.
    fn rechte(&self, kanal: Option<&[Overwrite]>) -> Permissions {
        effective(&self.sicht(kanal))
    }

    /// Sein Rang. Immer auf Gildenebene: eine Hierarchie ist nichts, was ein
    /// Kanal drehen kann.
    fn rang(&self) -> Rank {
        Rank::of(&self.sicht(None))
    }
}

/// Dasselbe fuer einen Kanal: der Kanal, der Gildenzugang und die
/// Ueberschreibungen dieses Kanals.
struct Kanalzugang {
    channel: Channel,
    zugang: Zugang,
    regeln: Vec<Overwrite>,
}

impl Kanalzugang {
    /// Die wirksamen Rechte des Handelnden **in diesem Kanal**.
    fn rechte(&self) -> Permissions {
        self.zugang.rechte(Some(&self.regeln))
    }
}

/// Die Sicht „Als Rolle anzeigen".
///
/// Eine eigene Funktion und nicht eine Methode von [`Zugang`]: der Zugang
/// traegt den Sichtpunkt des **Handelnden**, und eine Methode, die daraus
/// eine Rollensicht macht, saehe aus wie eine Sicht, mit der man auch
/// schreiben darf. Man darf nicht — siehe [`Chat::view_as_role`].
fn rollensicht<'a>(
    zugang: &'a Zugang,
    role: &'a Role,
    kanal: Option<&'a [Overwrite]>,
) -> PermissionContext<'a> {
    PermissionContext {
        owner_id: zugang.guild.owner_id,
        everyone: &zugang.everyone,
        viewpoint: Viewpoint::Role(role),
        channel: kanal,
    }
}

/// Die eine Stelle, an der aus einem fehlenden Recht eine Antwort wird.
///
/// Zwei Faelle, und die Unterscheidung ist der Grund fuer diese Funktion:
///
/// - **Fehlendes `VIEW_CHANNEL` ist [`Error::NotFound`]**, nicht
///   [`Error::Forbidden`]. Dasselbe Argument wie bei der Mitgliedschaft: ein
///   `403` auf einen Kanal, den man nicht sehen darf, verraet, dass es ihn
///   gibt — und damit, dass irgendwo ein Kanal existiert, den jemand
///   absichtlich verborgen hat.
/// - **Jedes andere fehlende Recht ist [`Error::Forbidden`]**, und die
///   Meldung nennt, welches. Dass der Kanal existiert, weiss der Aufrufer in
///   diesem Fall schon; ihm zu verschweigen, welches Recht fehlt, hilft
///   niemandem.
///
/// Sie steht hier und nicht in jedem Pfad, weil sie eine Entscheidung ist und
/// nicht eine Pruefung: eine zweite Stelle waere eine, die irgendwann anders
/// entscheidet.
fn verlangt(wirksam: Permissions, gebraucht: Permissions) -> Result<(), Error> {
    if wirksam.contains(gebraucht) {
        return Ok(());
    }
    // Die Reihenfolge entscheidet: wer `VIEW_CHANNEL` **und**
    // `SEND_MESSAGES` braucht und keines von beiden hat, bekommt `404` und
    // nicht `403`. Umgekehrt waere die Sichtbarkeit verraten.
    if gebraucht.contains(Permissions::VIEW_CHANNEL) && !wirksam.contains(Permissions::VIEW_CHANNEL)
    {
        return Err(Error::not_found("Kanal"));
    }
    Err(Error::Forbidden(format!(
        "es fehlt: {}",
        gebraucht.difference(wirksam).names().join(", ")
    )))
}

/// Prueft, dass der Handelnde keine Bits setzt, die er selbst nicht hat.
///
/// Die wichtigste Pruefung des Rechtesystems. Ohne sie ist `MANAGE_ROLES` die
/// Erlaubnis, sich `ADMINISTRATOR` zu geben, und damit jedes andere Recht —
/// einmal eine Rolle anlegen, sich zuweisen, fertig. `MANAGE_ROLES` heisst
/// „darf Rechte verteilen", nicht „darf Rechte erfinden".
fn hat_selbst(wirksam: Permissions, gewuenscht: Permissions, feld: &str) -> Result<(), Error> {
    if wirksam.contains(gewuenscht) {
        return Ok(());
    }
    Err(Error::Forbidden(format!(
        "{feld}: du hast selbst nicht: {}",
        gewuenscht.difference(wirksam).names().join(", ")
    )))
}

/// Prueft den Rang gegen eine Position.
///
/// Immer ueber [`Rank`] und nie von Hand. Die Hierarchie ist laut
/// `02-datenmodell.md` §2.4 „ein haeufiger Ort fuer Sicherheitsluecken, also
/// eine einzige zentrale Funktion dafuer" — diese hier ist die Uebersetzung
/// ihres Ergebnisses in einen Fehler und rechnet selbst nichts.
fn rang_reicht(rang: Rank, position: i32) -> Result<(), Error> {
    if rang.outranks_position(position) {
        return Ok(());
    }
    Err(Error::Forbidden(format!(
        "Position {position} liegt nicht unter deiner hoechsten Rolle"
    )))
}

/// Prueft, dass eine Position ueber `@everyone` liegt.
///
/// # Fehler
///
/// [`Error::InvalidArgument`] mit dem Feld `position`.
fn pruefe_position(position: i32) -> Result<i32, Error> {
    if position < ROLE_POSITION_MIN {
        return Err(Error::invalid(
            "position",
            format!(
                "mindestens {ROLE_POSITION_MIN}, denn {} sitzt auf 0",
                model::EVERYONE_NAME
            ),
        ));
    }
    Ok(position)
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
