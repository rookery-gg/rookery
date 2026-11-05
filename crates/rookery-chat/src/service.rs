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

use std::collections::HashSet;
use std::sync::Arc;

use rookery_core::Error;
use rookery_files::{FileKey, FilePurpose, Files};
use rookery_id::{Generator, Snowflake};

use crate::events::{Envelope, Event, EventSink};
use crate::model::{
    self, Attachment, Ban, Channel, ChannelAttrs, ChannelKind, ChannelPosition, ChannelSettings,
    Guild, GuildMember, Invite, Message, NewAttachment, Overwrite, OverwriteKind, Page, Role,
    RolePatch,
};
use crate::permissions::{effective, PermissionContext, Permissions, Rank, Viewpoint};
use crate::relationship::{Relationship, RelationshipState};
use crate::store::{
    BanStore, ChannelStore, GuildStore, InviteStore, MessageStore, OverwriteStore,
    RelationshipStore, RoleStore,
};
use crate::visibility::{Visibility, Zugang};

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

/// Die acht Speicher des Chat-Dienstes, in einem Buendel.
///
/// Zusammen und nicht als acht Parameter, und das ist keine Kosmetik gegen
/// die Laenge der Signatur: sie sind **ein** Speicher. Alle acht kommen aus
/// derselben Datenbank oder demselben Arbeitsspeicher, und eine Mischung
/// waere ein Zustand ohne gemeinsame Transaktion -- eine Gilde im einen
/// Speicher, ihre Rollen im anderen. Benannte Felder machen daraus
/// ausserdem einen Aufruf, in dem sich zwei `Arc<dyn …>` nicht mehr
/// vertauschen lassen.
pub struct Stores {
    /// Gilden und Mitgliedschaften.
    pub guilds: Arc<dyn GuildStore>,
    /// Kanaele.
    pub channels: Arc<dyn ChannelStore>,
    /// Nachrichten.
    pub messages: Arc<dyn MessageStore>,
    /// Rollen und Rollenzuweisungen.
    pub roles: Arc<dyn RoleStore>,
    /// Kanal-Ueberschreibungen.
    pub overwrites: Arc<dyn OverwriteStore>,
    /// Freundschaften und Blocks.
    pub relationships: Arc<dyn RelationshipStore>,
    /// Sperren je Server.
    pub bans: Arc<dyn BanStore>,
    /// Einladungslinks.
    pub invites: Arc<dyn InviteStore>,
}

/// Was ein Eingeladener vor dem Beitritt sehen darf.
///
/// Ein eigener Typ und nicht [`Guild`], und das ist der Zuschnitt selbst:
/// hier stehen genau die fuenf Angaben, auf die jemand ein Recht hat, der
/// noch nicht Mitglied ist — Server-ID, Name, Beschreibung, Logo, Regeln —
/// und die Einladung, mit der er gekommen ist.
///
/// **Nicht** dabei: das Banner und der Inhaber (beides gehoert dem, der drin
/// ist), die Mitgliederzahl und die Kanalliste. Ein `Guild` mit dem Hinweis,
/// der Aufrufer moege zwei Felder weglassen, waere dieselbe Zusage ohne
/// Deckung — wer die ganze Gilde herausgibt, hat sie herausgegeben.
///
/// Die Felder sind flach und nicht ein verschachteltes `guild`: der Typ hat
/// genau einen Aufrufer ([`Chat::invite_preview`]) und genau einen Zweck,
/// und eine zweite Ebene waere eine Struktur, die aussieht wie die Gilde und
/// es nicht ist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvitePreview {
    /// Der Server, in den die Einladung fuehrt.
    pub guild_id: Snowflake,
    /// Sein Name.
    pub name: String,
    /// Seine Beschreibung; Leerstring heisst keine.
    pub description: String,
    /// Sein Logo, falls eines gesetzt ist.
    pub icon: Option<FileKey>,
    /// Seine Regeln; Leerstring heisst keine. Sind sie gesetzt, verlangt
    /// [`Chat::redeem_invite`] ihre Annahme — darum stehen sie **hier** und
    /// nicht erst hinter dem Beitritt: eine Zustimmung zu einem Text, den
    /// man nicht lesen kann, ist keine.
    pub rules: String,
    /// Die Einladung selbst, mit Verwendungen und Ablauf.
    pub invite: Invite,
}

/// Der Dienst hinter den Gilden-, Kanal-, Nachrichten- und Rollenpfaden.
///
/// Was hier **nicht** steht, weil es eigene Schritte sind: Bearbeiten,
/// Loeschen, Antworten, Anhaenge, Reaktionen. Und es gibt keinen
/// Rechte-Cache: jede Pruefung liest den Speicher, siehe
/// [`crate::permissions::effective`].
///
/// **Die Verwaltung** ist da: Eigentum uebergeben, Regeln setzen, Timeout,
/// Kick, Sperren samt Liste und Einladungslinks. Welches Recht was bewacht,
/// steht an jeder Methode; wer wen anfassen darf, entscheidet ausschliesslich
/// [`Rank::outranks`] ueber `Chat::ueber_mitglied`. Hinein kommt man nur
/// ueber [`Chat::redeem_invite`] — [`Chat::join_guild`] ist die eine Tuer
/// darunter, und sie prueft Sperre und Regelannahme selbst.
///
/// Was der Verwaltung ausdruecklich fehlt, damit niemand es sucht:
///
/// * **Kein Audit-Log.** Wer wen gekickt oder stummgestellt hat, steht nur
///   im `tracing`-Log. Die Ban-Liste ist der einzige Ort, an dem eine
///   Massnahme ihren Urheber behaelt ([`Ban::banned_by`]); fuer alles andere
///   braeuchte es eine Tabelle mit einer Drahtform und einer Ansicht, und
///   eine halbe davon waere schlechter als keine.
/// * **Kein Stummschalten und kein Taubstellen** im Sinne von Discord: es
///   gibt keine Sprachkanaele, also nichts, was man abschalten koennte. Der
///   Timeout hier entzieht Schreibrechte, siehe
///   [`Permissions::TIMEOUT_ENTZIEHT`].
/// * **Kein IP-Ban.** Es wird im ganzen Projekt nirgends eine IP
///   gespeichert, und sie traefe bei Mobilfunk und geteilten Anschluessen
///   Fremde. Die Begruendung steht an [`Ban`].
/// * **Kein Online-Status.** Es gibt kein Praesenzregister; eine
///   Mitgliederliste sortiert nach Rollen und nicht nach Anwesenheit.
/// * **Keine erneute Annahme geaenderter Regeln.** Dafuer braeuchte es eine
///   Fassung je Regelwerk und eine Mitgliedschaft im Zustand „wartet".
///
/// **Direktnachrichten** sind da: [`Chat::open_dm`] und
/// [`Chat::create_group_dm`] legen Kanaele ohne Server an, der Zugang ueber
/// die Teilnehmer entscheidet in [`Chat::kanalzugang`], und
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
    roles: Arc<dyn RoleStore>,
    overwrites: Arc<dyn OverwriteStore>,
    relationships: Arc<dyn RelationshipStore>,
    bans: Arc<dyn BanStore>,
    /// Einladungslinks.
    invites: Arc<dyn InviteStore>,
    ids: Arc<Generator>,
    events: Arc<dyn EventSink>,
    files: Arc<Files>,
    /// Die lesende Haelfte: Mitgliedschaft, Zugang und Sichtbarkeit.
    ///
    /// Der Dienst haelt sie und rechnet nicht selbst. Das ist der Grund, aus
    /// dem es [`Visibility`] ueberhaupt gibt: das Gateway muss dieselbe Frage
    /// beantworten — welche Kanaele darf dieser Nutzer sehen? —, und eine
    /// zweite Rechnung dafuer waere eine, die irgendwann anders rechnet. Dass
    /// sie hinter einem `Arc` steckt, ist genau deshalb kein Zufall: dasselbe
    /// Stueck liegt im `GatewayState`.
    sicht: Arc<Visibility>,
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
    pub fn new(
        speicher: Stores,
        ids: Arc<Generator>,
        events: Arc<dyn EventSink>,
        files: Arc<Files>,
    ) -> Self {
        let Stores {
            guilds,
            channels,
            messages,
            roles,
            overwrites,
            relationships,
            bans,
            invites,
        } = speicher;
        // Nicht mehr `const`: die lesende Haelfte wird hier gebaut und nicht
        // hereingegeben. Sie aus denselben Speichern aufzubauen ist der
        // ganze Punkt — zwei `Visibility` mit verschiedenen Speichern waeren
        // zwei Wahrheiten, und ein Aufrufer koennte sie verwechseln.
        let sicht = Arc::new(Visibility::new(
            Arc::clone(&guilds),
            Arc::clone(&channels),
            Arc::clone(&roles),
            Arc::clone(&overwrites),
        ));
        Self {
            guilds,
            channels,
            messages,
            roles,
            overwrites,
            relationships,
            bans,
            invites,
            ids,
            events,
            files,
            sicht,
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
    /// `VIEW_CHANNEL` darin, bei einem Kanal ohne Server Teilnahme an diesem
    /// Kanal. Wer keines von beidem hat, bekommt [`Error::NotFound`].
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

    /// Die lesende Haelfte, fuer das Gateway.
    ///
    /// Dasselbe Stueck, das dieser Dienst benutzt, und nicht eine zweite
    /// Fassung: nur so filtert der Downstream nach derselben Rechnung, nach
    /// der die REST-API verbirgt. Dass hier **nicht** der ganze Dienst
    /// herausgeht, ist die eigentliche Zusage — siehe [`Visibility`].
    #[must_use]
    pub fn visibility(&self) -> Arc<Visibility> {
        Arc::clone(&self.sicht)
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
            // Ohne Regeln. Ein neuer Server verlangt beim Beitritt also
            // keine Annahme — wer Regeln will, setzt sie danach, und wer
            // keine setzt, hat einen Server, in den man ohne Haken
            // hineinkommt. Eine Vorgabe hier („Seid nett zueinander") waere
            // ein Text, den niemand geschrieben hat und den jeder
            // bestaetigen muesste.
            rules: String::new(),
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
    /// Braucht `MANAGE_GUILD`. Der Besitzer hat es immer, siehe
    /// [`Chat::verwalter_von`].
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es die Gilde nicht gibt oder der Aufrufer
    /// nicht Mitglied ist; [`Error::Forbidden`] ohne `MANAGE_GUILD`;
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn update_guild(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        name: &str,
        description: &str,
    ) -> Result<Guild, Error> {
        self.verwalter_von(guild_id, user_id).await?;

        let name = model::normalize_guild_name(name)?;
        let description = model::normalize_guild_description(description)?;
        let updated = self.guilds.update(guild_id, &name, &description).await?;

        tracing::info!(%guild_id, %user_id, "Gilde aktualisiert");
        self.gilde_verteilen(&updated).await;
        Ok(updated)
    }

    /// Setzt das Serverlogo aus den hochgeladenen Bytes.
    ///
    /// Braucht `MANAGE_GUILD`, wie [`Chat::update_guild`] daneben. Bis zu
    /// diesem Schritt stand hier eine Eigentuemerpruefung und der Hinweis,
    /// dass spaeter „Server verwalten" greifen muss — jetzt greift es.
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
    /// nicht Mitglied ist; [`Error::Forbidden`] ohne `MANAGE_GUILD`;
    /// [`Error::PayloadTooLarge`] bei einem zu grossen Bild;
    /// [`Error::InvalidArgument`], wenn die Bytes kein erlaubtes Bildformat
    /// sind; [`Error::Internal`] bei Speicherfehlern.
    pub async fn set_guild_icon(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        bytes: Vec<u8>,
    ) -> Result<Guild, Error> {
        self.verwalter_von(guild_id, user_id).await?;
        let datei = self.files.store(FilePurpose::Icon, bytes).await?;
        let updated = self.guilds.set_icon(guild_id, Some(&datei.key)).await?;
        tracing::info!(%guild_id, %user_id, "Serverlogo gesetzt");
        self.gilde_verteilen(&updated).await;
        Ok(updated)
    }

    /// Entfernt das Serverlogo.
    ///
    /// Braucht `MANAGE_GUILD`, wie [`Chat::set_guild_icon`].
    ///
    /// Entfernt wird nur der **Verweis**, nicht die Bytes. Warum, steht im
    /// Modulkommentar von `rookery_files::store`.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Server nicht gibt oder der Aufrufer
    /// nicht Mitglied ist; [`Error::Forbidden`] ohne `MANAGE_GUILD`;
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn clear_guild_icon(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Guild, Error> {
        self.verwalter_von(guild_id, user_id).await?;
        let updated = self.guilds.set_icon(guild_id, None).await?;
        tracing::info!(%guild_id, %user_id, "Serverlogo entfernt");
        self.gilde_verteilen(&updated).await;
        Ok(updated)
    }

    /// Setzt das Serverbanner aus den hochgeladenen Bytes.
    ///
    /// Braucht `MANAGE_GUILD`, wie [`Chat::set_guild_icon`], und hat
    /// dieselbe Reihenfolge: erst pruefen, dann annehmen.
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
        self.verwalter_von(guild_id, user_id).await?;
        let datei = self.files.store(FilePurpose::Banner, bytes).await?;
        let updated = self.guilds.set_banner(guild_id, Some(&datei.key)).await?;
        tracing::info!(%guild_id, %user_id, "Serverbanner gesetzt");
        self.gilde_verteilen(&updated).await;
        Ok(updated)
    }

    /// Entfernt das Serverbanner.
    ///
    /// Braucht `MANAGE_GUILD`, wie [`Chat::set_guild_icon`]. Entfernt wird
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
        self.verwalter_von(guild_id, user_id).await?;
        let updated = self.guilds.set_banner(guild_id, None).await?;
        tracing::info!(%guild_id, %user_id, "Serverbanner entfernt");
        self.gilde_verteilen(&updated).await;
        Ok(updated)
    }

    /// Prueft `MANAGE_GUILD` und gibt die Gilde zurueck.
    ///
    /// Bis zu diesem Schritt stand hier eine Eigentuemerpruefung, und am
    /// Kommentar daneben stand, dass hier spaeter „Server verwalten" greifen
    /// muss. Jetzt greift es: der Eigentuemer kommt weiter durch, weil
    /// [`effective`] ihm alles gibt, und ausserdem jeder mit einer Rolle,
    /// die das Recht traegt. Ein Recht, das es gibt und das nichts bewacht,
    /// waere ein Schalter in der Oberflaeche, der nichts tut.
    ///
    /// Ein Nichtmitglied bekommt `404` (es soll nicht erfahren, dass es den
    /// Server gibt), ein Mitglied ohne das Recht `403` -- es kennt den
    /// Server ohnehin, und `404` waere dort eine Luege, die beim Suchen des
    /// Fehlers kostet. Diese Entscheidung steht an genau einer Stelle, in
    /// [`verlangt`].
    async fn verwalter_von(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<Guild, Error> {
        let zugang = self.zugang(guild_id, user_id).await?;
        verlangt(zugang.rechte(None), Permissions::MANAGE_GUILD)?;
        Ok(zugang.guild)
    }

    /// Verteilt die geaenderte Gilde an ihre Mitglieder.
    ///
    /// `GuildUpdate` und kein eigenes Ereignis fuer Logo, Banner, Regeln
    /// oder den Inhaber: die Begruendung steht an den Feldern in
    /// `gateway.proto` — das Ereignis traegt die **ganze** Gilde, und ein
    /// zweiter Weg fuer dieselbe Tatsache muesste von jedem Client gegen
    /// denselben Zustand zusammengefuehrt werden.
    ///
    /// Hiess bis zu diesem Schritt `branding_verteilen` und protokollierte
    /// selbst. Beides passte nicht mehr: Regeln und Inhaber sind kein
    /// Branding, und was im Log steht, gehoert zur Handlung — bei der
    /// Uebergabe muss der neue Inhaber darin stehen, und den kennt nur der
    /// Aufrufer. Der Empfaengerkreis kommt dafuer aus `guild.id` und nicht
    /// aus einem zweiten Parameter: zwei IDen fuer eine Gilde waeren die
    /// Gelegenheit, ein Ereignis in die falsche zu schicken.
    async fn gilde_verteilen(&self, guild: &Guild) {
        self.events
            .publish(Envelope::to_guild(
                guild.id,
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
    /// Der Besitzer kann nicht verlassen, solange er Besitzer ist. Seit es
    /// eine Eigentumsuebergabe gibt, ist das kein Sackgassen-Zustand mehr:
    /// er uebergibt und geht dann.
    ///
    /// Verteilt [`Event::MemberRemove`] an die Gilde **und** an den
    /// Verlassenden. Bis zu diesem Schritt verteilte diese Methode
    /// **nichts** — eine Luecke, die erst mit der Mitgliederliste sichtbar
    /// geworden waere: wer geht, bliebe in jeder offenen Liste stehen. Warum
    /// zwei Umschlaege, steht am Ereignis.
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
        self.mitglied_weg_verteilen(guild_id, user_id).await;
        Ok(())
    }

    /// Verteilt, dass ein Mitglied weg ist — an die Gilde und an den
    /// Betroffenen.
    ///
    /// Eine Stelle fuer alle drei Wege hinaus (verlassen, gekickt, gebannt),
    /// weil der **zweite** Umschlag der ist, den man vergisst: ohne ihn
    /// erfaehrt der Betroffene es nur ueber das Gilden-Subject, das er gleich
    /// nicht mehr hoert, und sein Client zeigt weiter einen Server, in dem er
    /// nichts mehr tun darf. Drei Aufrufstellen mit je zwei `publish` waeren
    /// sechs Gelegenheiten, eine davon zu verlieren.
    async fn mitglied_weg_verteilen(&self, guild_id: Snowflake, user_id: Snowflake) {
        let ereignis = Event::MemberRemove { guild_id, user_id };
        self.events
            .publish(Envelope::to_guild(guild_id, ereignis.clone()))
            .await;
        self.events
            .publish(Envelope::to_user(user_id, ereignis))
            .await;
    }

    /// Nimmt einen Nutzer in eine Gilde auf — **die eine Tuer hinein**.
    ///
    /// **Die REST-Schicht ruft diese Methode nicht direkt.** Hinein kommt
    /// man nur mit einem Einladungscode, und das ist der Grund, aus dem
    /// `POST /api/v1/guilds/{id}/members/@me` verschwunden ist: eine
    /// Einladung mit „hoechstens fuenf Verwendungen" waere wertlos, solange
    /// jeder mit der Server-ID an ihr vorbeikommt. Ein Weg hinein ist eine
    /// Grenze; zwei sind keine.
    ///
    /// Darum stehen die beiden Pruefungen **hier** und nicht beim Einlösen
    /// der Einladung — ein zweiter Weg hinein kann sie dann nicht
    /// uebergehen:
    ///
    /// 1. **Ist der Nutzer gebannt?** Dann `404` auf den **Server** und
    ///    nicht `403`: fuer einen Gebannten existiert dieser Server nicht,
    ///    und ein `403` verriete ihm, dass er noch da ist. Dieselbe
    ///    Entscheidung wie bei der Mitgliedschaft, und aus demselben Grund.
    /// 2. **Hat der Server Regeln und sind sie nicht angenommen?** Dann
    ///    [`Error::InvalidArgument`] mit dem Feld `rules_accepted` — ein
    ///    `403` waere hier falsch, weil es nichts gibt, was der Nutzer nicht
    ///    darf: er hat nur etwas nicht getan, und ein Client soll die Regeln
    ///    zeigen und erneut fragen koennen.
    ///
    /// Wer beitritt, hat `@everyone` und sonst nichts. Das ist richtig so:
    /// eine Rolle bekommt er von jemandem, der `MANAGE_ROLES` hat.
    ///
    /// Idempotent: zweimal beitreten ist kein Fehler. Die Regelannahme wird
    /// dabei **wieder verlangt**, auch von einem, der schon Mitglied ist —
    /// das ist kein Komfortverlust, denn der normale Pfad dorthin
    /// (`redeem_invite`) prueft die Mitgliedschaft vorher und kommt gar nicht
    /// hier an.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es die Gilde nicht gibt oder der Nutzer
    /// dort gesperrt ist; [`Error::InvalidArgument`], wenn der Server Regeln
    /// hat und sie nicht angenommen sind; [`Error::Internal`] bei
    /// Speicherfehlern.
    pub async fn join_guild(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        rules_accepted: bool,
    ) -> Result<GuildMember, Error> {
        let Some(guild) = self.guilds.by_id(guild_id).await? else {
            return Err(Error::not_found("Server"));
        };
        // Vor den Regeln: einem Gebannten die Regeln zu zeigen hiesse, ihm
        // zu sagen, dass es den Server gibt.
        if self.bans.by_id(guild_id, user_id).await?.is_some() {
            tracing::info!(%guild_id, %user_id, "Beitritt eines Gesperrten abgewiesen");
            return Err(Error::not_found("Server"));
        }
        if !guild.rules.is_empty() && !rules_accepted {
            return Err(Error::invalid(
                "rules_accepted",
                "die Serverregeln muessen angenommen werden",
            ));
        }
        let member = self.guilds.add_member(guild_id, user_id).await?;
        tracing::info!(%guild_id, %user_id, "Gilde betreten");
        // Zwei Ereignisse, und sie sagen Verschiedenes: der Beitretende
        // hoert das Gilden-Subject noch nicht und braucht darum ein
        // `GuildCreate` auf seinem eigenen; die Gilde braucht die neue Zeile
        // ihrer Mitgliederliste.
        self.events
            .publish(Envelope::to_user(user_id, Event::GuildCreate(guild)))
            .await;
        self.events
            .publish(Envelope::to_guild(
                guild_id,
                Event::MemberAdd(member.clone()),
            ))
            .await;
        Ok(member)
    }

    /// Uebergibt den Server an ein anderes Mitglied.
    ///
    /// **Nur der Inhaber selbst.** Kein Recht reicht dafuer, auch
    /// `MANAGE_GUILD` nicht und auch `ADMINISTRATOR` nicht — und das ist
    /// die eine Handlung, fuer die es kein Bit gibt und keines geben kann:
    /// wer den Server verschenken darf, kann jeden Verwalter aussperren,
    /// und ein Recht dafuer waere eines, das alle anderen aufhebt.
    ///
    /// Der alte Inhaber bleibt **Mitglied** und verliert nur die Umgehung
    /// aus Schritt 1 von [`effective`]. Ihn gleich mit hinauszuwerfen waere
    /// zwei Handlungen in einer, und die zweite will er vielleicht nicht —
    /// wer abgibt, bleibt oft da. Will er gehen, gibt es
    /// [`Chat::leave_guild`], und das geht seit dieser Methode auch: bis
    /// hierhin war der Inhaber in seinem eigenen Server gefangen.
    ///
    /// Der neue Inhaber **muss Mitglied sein**. Ein Server, dessen Inhaber
    /// nicht drin ist, waere einer, den niemand mehr verwalten kann: die
    /// Umgehung in [`effective`] greift fuer ihn, aber jeder Lesepfad davor
    /// verlangt Mitgliedschaft, und er kaeme an seine eigenen Kanaele nicht
    /// heran.
    ///
    /// Es gibt **keine Rueckfrage und keine Frist**. Dass die Uebergabe
    /// nicht zurueckzunehmen ist, sagt die Oberflaeche vorher; eine
    /// Bestaetigung im Dienst waere ein Zustand „Uebergabe laeuft", den
    /// niemand abfragt.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Server nicht gibt, der Aufrufer
    /// nicht Mitglied ist oder das Ziel es nicht ist;
    /// [`Error::Forbidden`], wenn der Aufrufer nicht der Inhaber ist;
    /// [`Error::InvalidArgument`], wenn er sich selbst nennt;
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn transfer_ownership(
        &self,
        guild_id: Snowflake,
        owner_id: Snowflake,
        new_owner_id: Snowflake,
    ) -> Result<Guild, Error> {
        let zugang = self.zugang(guild_id, owner_id).await?;
        // Ueber [`Rank`] und nicht ueber einen Vergleich von Hand: wer der
        // Inhaber ist, sagt im ganzen Projekt eine Stelle. [`verlangt`]
        // kann es nicht sagen — das uebersetzt fehlende **Bits**, und
        // Inhaberschaft ist keines; eines daraus zu machen waere eine
        // Bitnummer auf dem Draht fuer etwas, das schon in
        // `guilds.owner_id` steht.
        //
        // `403` und nicht `404`: der Aufrufer ist Mitglied und weiss, dass
        // es den Server gibt — dieselbe Lesart wie in [`verlangt`]. Dass
        // [`Chat::delete_guild`] daneben `404` gibt, ist aelter und
        // strenger als noetig; mitgezogen wird es hier nicht, weil ein
        // geaenderter Statuscode an einer vorhandenen Route eine Aenderung
        // an der oeffentlichen API ist und keine an diesem Schritt.
        if !zugang.rang().owner {
            return Err(Error::Forbidden(
                "nur der Inhaber kann den Server uebergeben".to_owned(),
            ));
        }
        // Sich selbst zu nennen ist kein harmloser Leerlauf, sondern ein
        // Zahlendreher in einem Dialog, der nach einem Namen fragt. Still
        // dieselbe Zeile zu schreiben hiesse, ein `GuildUpdate` zu
        // verteilen, das nichts aendert.
        if new_owner_id == owner_id {
            return Err(Error::invalid(
                "user_id",
                "du bist schon der Inhaber dieses Servers",
            ));
        }
        if self.guilds.member(guild_id, new_owner_id).await?.is_none() {
            return Err(Error::not_found("Mitglied"));
        }

        let updated = self.guilds.set_owner(guild_id, new_owner_id).await?;
        tracing::info!(%guild_id, %owner_id, %new_owner_id, "Server uebergeben");
        self.gilde_verteilen(&updated).await;
        Ok(updated)
    }

    /// Setzt die Serverregeln; der Leerstring schafft sie ab.
    ///
    /// Braucht `MANAGE_GUILD`, wie [`Chat::update_guild`] daneben: Regeln
    /// sind eine Eigenschaft des Servers wie Name und Beschreibung, und wer
    /// den Namen aendern darf, aendert auch sie. Ein eigenes Recht waere
    /// ein 19. Bit fuer eine Handlung, die sich mit einer vorhandenen
    /// deckt.
    ///
    /// Gesetzte Regeln wirken auf den **Beitritt** und auf nichts sonst:
    /// [`Chat::join_guild`] verlangt dann ihre Annahme. Von den
    /// Mitgliedern, die schon drin sind, verlangt sie **niemand** erneut —
    /// dafuer braeuchte es eine Fassung je Regelwerk und eine
    /// Mitgliedschaft im Zustand „wartet". Benannte Luecke, kein Versehen.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Server nicht gibt oder der Aufrufer
    /// nicht Mitglied ist; [`Error::Forbidden`] ohne `MANAGE_GUILD`;
    /// [`Error::InvalidArgument`] bei unbrauchbarem Text;
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn set_guild_rules(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        rules: &str,
    ) -> Result<Guild, Error> {
        self.verwalter_von(guild_id, user_id).await?;
        let rules = model::normalize_guild_rules(rules)?;
        let updated = self.guilds.set_rules(guild_id, &rules).await?;
        tracing::info!(%guild_id, %user_id, leer = rules.is_empty(), "Serverregeln gesetzt");
        self.gilde_verteilen(&updated).await;
        Ok(updated)
    }

    /// Stellt ein Mitglied bis zu einem Zeitpunkt stumm.
    ///
    /// **Braucht `KICK_MEMBERS`**, und das ist eine Entscheidung mit
    /// Begruendung: ein Timeout ist weniger als ein Kick, und wer jemanden
    /// entfernen darf, darf ihn auch zeitweise stummstellen. Ein **neues**
    /// Bit `MODERATE_MEMBERS` waere das 19. Recht, und eine Bitnummer ist
    /// Drahtkodierung — sie fuer eine Handlung festzulegen, die sich mit
    /// einer vorhandenen deckt, ist der teurere Weg, und zurueck kommt man
    /// davon nicht. Wer spaeter feiner schneiden will, nimmt dann ein neues
    /// Bit und muss keine Zahl verschieben.
    ///
    /// Was der Timeout entzieht, steht an
    /// [`Permissions::TIMEOUT_ENTZIEHT`]; durchgesetzt wird er in
    /// [`effective`] und damit auf **jedem** Schreibpfad. Dieser Dienst
    /// setzt nur den Zeitstempel — wer ihn fuer die Pruefung haelt, hat die
    /// Richtung verwechselt.
    ///
    /// Den Inhaber und einen `ADMINISTRATOR` erreicht er nicht: beide sind
    /// in [`effective`] vor dem Entzug heraus. Gegen den Inhaber kommt er
    /// ausserdem gar nicht zustande, denn [`Rank::outranks`] laesst
    /// niemanden an ihn heran; gegen einen Administrator **unter** dem
    /// Handelnden laesst er sich setzen und wirkt nicht. Das ist dieselbe
    /// Lesart wie bei Discord und keine Luecke — ein Timeout ist eine
    /// Moderationsmassnahme, und wer den Server verwaltet, moderiert sich
    /// nicht selbst.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Server nicht gibt, der Aufrufer
    /// nicht Mitglied ist oder das Ziel es nicht ist;
    /// [`Error::Forbidden`] ohne `KICK_MEMBERS` oder ohne Rang gegen das
    /// Ziel; [`Error::InvalidArgument`], wenn der Zeitpunkt in der
    /// Vergangenheit liegt oder zu weit in der Zukunft, oder wenn sich der
    /// Aufrufer selbst nennt; [`Error::Internal`] bei Speicherfehlern.
    pub async fn timeout_member(
        &self,
        guild_id: Snowflake,
        actor: Snowflake,
        member_id: Snowflake,
        until_ms: u64,
    ) -> Result<GuildMember, Error> {
        self.massnahme_gegen(guild_id, actor, member_id, Permissions::KICK_MEMBERS)
            .await?;
        // Die Eingabe wird **nach** den Rechten geprueft: wer den Server
        // nicht sehen darf, soll aus einer Fehlermeldung nicht ablesen, wie
        // lang ein Timeout dort hoechstens sein darf.
        let bis = model::check_timeout(until_ms, crate::store::now_ms())?;

        let member = self
            .guilds
            .set_timeout(guild_id, member_id, Some(bis))
            .await?;
        tracing::info!(%guild_id, %actor, %member_id, bis, "Mitglied stummgestellt");
        self.mitgliedschaft_verteilen(&member).await;
        Ok(member)
    }

    /// Hebt den Timeout eines Mitglieds auf.
    ///
    /// Braucht `KICK_MEMBERS` und den Rang gegen das Ziel, genau wie
    /// [`Chat::timeout_member`]: das Aufheben ist dieselbe Massnahme von
    /// der anderen Seite. Ohne den Rangvergleich koennte ein Moderator die
    /// Entscheidung eines Hoeherstehenden zurueckdrehen, und die Hierarchie
    /// waere eine Empfehlung.
    ///
    /// Ein eigener Weg und **nicht** ein Zeitpunkt in der Vergangenheit:
    /// [`model::check_timeout`] weist den ab, damit eine falsch gerechnete
    /// Dauer nicht versehentlich entsperrt.
    ///
    /// Idempotent: wo kein Timeout laeuft, ist das Aufheben kein Fehler.
    /// Das Ereignis geht auch dann hinaus — ein Client, dem zwei Verwalter
    /// gleichzeitig zusehen, soll nicht raten muessen, welcher Stand gilt.
    ///
    /// # Fehler
    ///
    /// Wie [`Chat::timeout_member`], ohne die Grenzen des Zeitpunkts.
    pub async fn clear_timeout(
        &self,
        guild_id: Snowflake,
        actor: Snowflake,
        member_id: Snowflake,
    ) -> Result<GuildMember, Error> {
        self.massnahme_gegen(guild_id, actor, member_id, Permissions::KICK_MEMBERS)
            .await?;
        let member = self.guilds.set_timeout(guild_id, member_id, None).await?;
        tracing::info!(%guild_id, %actor, %member_id, "Timeout aufgehoben");
        self.mitgliedschaft_verteilen(&member).await;
        Ok(member)
    }

    /// Entfernt ein Mitglied aus dem Server.
    ///
    /// Braucht `KICK_MEMBERS` und den Rang gegen das Ziel. Der Inhaber ist
    /// damit gegen jeden geschuetzt, auch gegen einen `ADMINISTRATOR` — das
    /// faellt mit [`Rank::outranks`] heraus und braucht keine zweite
    /// Pruefung daneben.
    ///
    /// Ein Kick ist **keine** Sperre: der Gekickte kommt mit einer
    /// gueltigen Einladung wieder herein. Wer das nicht will, sperrt
    /// ([`Chat::ban_member`]). Dass beides getrennt ist, ist der Grund, aus
    /// dem es den Kick ueberhaupt gibt — „geh jetzt" ist eine andere
    /// Aussage als „komm nicht wieder".
    ///
    /// **Kein Audit-Log.** Wer wen entfernt hat, steht nur im
    /// `tracing`-Log; die Ban-Liste ist der einzige Ort, an dem eine
    /// Massnahme dieses Systems ihren Urheber behaelt. Benannte Luecke,
    /// siehe [`Chat`].
    ///
    /// # Fehler
    ///
    /// Wie [`Chat::clear_timeout`].
    pub async fn kick_member(
        &self,
        guild_id: Snowflake,
        actor: Snowflake,
        member_id: Snowflake,
    ) -> Result<(), Error> {
        self.massnahme_gegen(guild_id, actor, member_id, Permissions::KICK_MEMBERS)
            .await?;
        self.guilds.remove_member(guild_id, member_id).await?;
        tracing::info!(%guild_id, %actor, %member_id, "Mitglied entfernt");
        self.mitglied_weg_verteilen(guild_id, member_id).await;
        Ok(())
    }

    /// Sperrt einen Nutzer und entfernt ihn, falls er Mitglied ist.
    ///
    /// Braucht `BAN_MEMBERS` — ein eigenes Recht neben `KICK_MEMBERS`, weil
    /// es eine andere Zusage ist: ein Kick ist umkehrbar, eine Sperre nur
    /// durch jemanden mit demselben Recht.
    ///
    /// **Gegen einen Nichtmitglied ist das erlaubt** (eine Vorsperre), und
    /// das ist kein Schlupfloch, sondern der Fall, auf den eine Ban-Liste
    /// an der Nutzer-ID ausgelegt ist: wer weiss, dass jemand kommen wird,
    /// soll ihn eintragen koennen, statt auf seinen Beitritt zu warten.
    /// Dann gibt es keinen Rang zu vergleichen — es gibt keine
    /// Mitgliedschaft, aus der einer entstehen koennte — und kein
    /// [`Event::MemberRemove`] zu verteilen, denn in keiner Mitgliederliste
    /// steht eine Zeile, die verschwindet. Dass die Hierarchie fuer einen
    /// Nichtmitglied nicht greift, kostet nichts: er hat in diesem Server
    /// keine Rollen und damit nichts, was ihn schuetzen wuerde.
    ///
    /// Reihenfolge: **zuerst die Sperre, dann das Entfernen.** Scheitert
    /// das Entfernen, steht die Sperre und das Mitglied ist noch drin — es
    /// laesst sich nachtraeglich entfernen, und herein kommt es nicht mehr.
    /// Umgekehrt waere der Nutzer draussen und nicht gesperrt, also genau
    /// einen Beitritt davon entfernt, wieder da zu sein.
    ///
    /// Ein zweiter Ban desselben Nutzers ist die Angabe eines **neuen
    /// Grundes** und kein Fehler; das entscheidet
    /// [`crate::store::BanStore::insert`].
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Server nicht gibt oder der Aufrufer
    /// nicht Mitglied ist; [`Error::Forbidden`] ohne `BAN_MEMBERS` oder
    /// ohne Rang gegen ein Zielmitglied; [`Error::InvalidArgument`], wenn
    /// sich der Aufrufer selbst nennt oder der Grund unbrauchbar ist;
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn ban_member(
        &self,
        guild_id: Snowflake,
        actor: Snowflake,
        user_id: Snowflake,
        reason: &str,
    ) -> Result<Ban, Error> {
        let zugang = self.zugang(guild_id, actor).await?;
        verlangt(zugang.rechte(None), Permissions::BAN_MEMBERS)?;
        nicht_gegen_sich_selbst(actor, user_id)?;
        let reason = model::normalize_ban_reason(reason)?;

        let ist_mitglied = self.guilds.member(guild_id, user_id).await?.is_some();
        if ist_mitglied {
            self.ueber_mitglied(&zugang, user_id).await?;
        }

        let ban = Ban {
            guild_id,
            user_id,
            banned_by: actor,
            reason,
            // Die Uhr dieses Prozesses, waehrend die Zeile in PostgreSQL
            // `now()` derselben Transaktion traegt: dieselbe Millisekunde
            // in der Praxis und derselbe hinnehmbare Unterschied wie bei
            // einer neuen Einladung — `created_at_ms` zaehlt in der Liste,
            // und die liest neu.
            created_at_ms: crate::store::now_ms(),
        };
        self.bans.insert(ban.clone()).await?;

        if ist_mitglied {
            self.guilds.remove_member(guild_id, user_id).await?;
            self.mitglied_weg_verteilen(guild_id, user_id).await;
        }
        // Der Grund steht **nicht** im Log: er ist frei formatierter Text
        // eines Verwalters ueber einen Nutzer, und ein Log ist der falsche
        // Ort dafuer. Lesen kann ihn, wer die Ban-Liste lesen darf.
        tracing::info!(%guild_id, %actor, %user_id, vorsperre = !ist_mitglied, "Nutzer gesperrt");
        Ok(ban)
    }

    /// Hebt eine Sperre auf.
    ///
    /// Braucht `BAN_MEMBERS`, wie das Sperren selbst — und **keinen Rang**:
    /// der Entsperrte ist kein Mitglied, hat also keine Rollen und keine
    /// Position, gegen die sich etwas vergleichen liesse.
    ///
    /// **Idempotent**: eine Sperre aufzuheben, die es nicht gibt, ist kein
    /// Fehler. Ein `404` darauf waere ein Orakel darueber, wer einmal
    /// gesperrt war, und fuer den Aufrufer ein Unterschied ohne Folge — er
    /// wollte, dass dieser Nutzer nicht gesperrt ist, und danach ist er es
    /// nicht.
    ///
    /// **Kein Ereignis.** Die Ban-Liste holt per REST, wer sie oeffnet; ein
    /// Ereignis an die ganze Gilde waere eine Preisgabe ohne Zweck, und
    /// eines nur an die Verwalter braeuchte einen Empfaengerkreis „alle mit
    /// Recht X", den der Bus nicht hat. Dass ein Entsperrter wieder
    /// beitreten kann, erfaehrt die Gilde, wenn er es tut.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Server nicht gibt oder der Aufrufer
    /// nicht Mitglied ist; [`Error::Forbidden`] ohne `BAN_MEMBERS`;
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn unban_member(
        &self,
        guild_id: Snowflake,
        actor: Snowflake,
        user_id: Snowflake,
    ) -> Result<(), Error> {
        let zugang = self.zugang(guild_id, actor).await?;
        verlangt(zugang.rechte(None), Permissions::BAN_MEMBERS)?;
        let gab_es = self.bans.delete(guild_id, user_id).await?;
        tracing::info!(%guild_id, %actor, %user_id, gab_es, "Sperre aufgehoben");
        Ok(())
    }

    /// Die Sperren eines Servers, neueste zuerst.
    ///
    /// Braucht `BAN_MEMBERS`: die Liste nennt Nutzer und den Grund, aus dem
    /// jemand sie ausgeschlossen hat, und das ist nichts, was jedes
    /// Mitglied lesen soll. Wer sie setzen darf, darf sie sehen — ein
    /// getrenntes Leserecht waere ein Bit fuer eine Liste.
    ///
    /// Ohne Seitenweise, wie [`Chat::members`] und mit demselben Vorbehalt;
    /// siehe [`crate::store::BanStore::for_guild`].
    ///
    /// # Fehler
    ///
    /// Wie [`Chat::unban_member`].
    pub async fn bans(&self, guild_id: Snowflake, actor: Snowflake) -> Result<Vec<Ban>, Error> {
        let zugang = self.zugang(guild_id, actor).await?;
        verlangt(zugang.rechte(None), Permissions::BAN_MEMBERS)?;
        self.bans.for_guild(guild_id).await
    }

    /// Legt einen Einladungslink an.
    ///
    /// Braucht `MANAGE_GUILD`: wer einen Link ausgeben darf, entscheidet,
    /// wer hereinkommt, und das ist dieselbe Gewalt, mit der man den Server
    /// umbenennt. Ein eigenes `CREATE_INVITE` waere ein 19. Bit — dieselbe
    /// Begruendung wie beim Timeout, siehe [`Chat::timeout_member`].
    ///
    /// `max_uses == 0` heisst unbegrenzt, `max_age_s == 0` heisst „laeuft
    /// nie ab"; die Grenzen prueft [`model::check_invite_limits`].
    ///
    /// Der Code kommt aus [`model::invite_code`], also aus dem CSPRNG des
    /// Betriebssystems, und **nicht** aus einer Snowflake — warum, steht
    /// dort. Ist er trotz 40 Bit vergeben, gibt
    /// [`crate::store::InviteStore::insert`] einen Konflikt heraus, und
    /// dieser Dienst versucht es **nicht** erneut: ein Wiederholen
    /// verdeckte genau den Fall, in dem die Zufallsquelle nicht mehr
    /// zufaellig ist.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Server nicht gibt oder der Aufrufer
    /// nicht Mitglied ist; [`Error::Forbidden`] ohne `MANAGE_GUILD`;
    /// [`Error::InvalidArgument`] bei unbrauchbaren Grenzen;
    /// [`Error::Conflict`], wenn der Code schon vergeben ist;
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn create_invite(
        &self,
        guild_id: Snowflake,
        actor: Snowflake,
        max_uses: u32,
        max_age_s: u64,
    ) -> Result<Invite, Error> {
        self.verwalter_von(guild_id, actor).await?;
        model::check_invite_limits(max_uses, max_age_s)?;

        let jetzt = crate::store::now_ms();
        // `saturating_*` und kein `+`: `max_age_s` ist durch
        // [`model::INVITE_MAX_AGE_MAX_S`] begrenzt, also kann hier heute
        // nichts ueberlaufen — aber eine Rechnung, die es koennte, sobald
        // jemand die Grenze anhebt, ergaebe einen Ablauf in der
        // Vergangenheit und damit eine Einladung, die nie gilt.
        let expires_at_ms =
            (max_age_s != 0).then(|| jetzt.saturating_add(max_age_s.saturating_mul(1000)));

        let invite = Invite {
            code: model::invite_code()?,
            guild_id,
            inviter_id: actor,
            max_uses,
            uses: 0,
            expires_at_ms,
            created_at_ms: jetzt,
        };
        self.invites.insert(invite.clone()).await?;
        // Der Code steht **nicht** im Log. Er ist der Zugang selbst, und ein
        // Log, das ihn traegt, gibt ihn jedem, der das Log lesen darf — und
        // das sind andere als die mit `MANAGE_GUILD`.
        tracing::info!(%guild_id, %actor, max_uses, max_age_s, "Einladung erzeugt");
        Ok(invite)
    }

    /// Die Einladungen eines Servers, neueste zuerst.
    ///
    /// Braucht `MANAGE_GUILD`, wie das Erzeugen: die Liste traegt die
    /// Codes, und wer einen Code liest, kommt an jeder Grenze vorbei, die
    /// der Server sonst hat.
    ///
    /// Auch die aufgebrauchten und abgelaufenen — eine aufgebrauchte
    /// Einladung wird nicht geloescht, damit ein Verwalter sieht, dass sein
    /// Link benutzt wurde, statt dass er verschwindet. Ob eine noch gilt,
    /// sagt [`Invite::valid_at`]; dieser Dienst filtert nichts heraus.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Server nicht gibt oder der Aufrufer
    /// nicht Mitglied ist; [`Error::Forbidden`] ohne `MANAGE_GUILD`;
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn invites(
        &self,
        guild_id: Snowflake,
        actor: Snowflake,
    ) -> Result<Vec<Invite>, Error> {
        self.verwalter_von(guild_id, actor).await?;
        self.invites.for_guild(guild_id).await
    }

    /// Widerruft eine Einladung.
    ///
    /// Braucht `MANAGE_GUILD` **in dem Server, in den der Code fuehrt** —
    /// und der steht an der Einladung und nicht im Pfad der Anfrage. Darum
    /// loest diese Methode zuerst den Code auf und prueft danach die
    /// Rechte; die umgekehrte Reihenfolge gibt es hier nicht zu haben.
    ///
    /// Wer in diesem Server nicht Mitglied ist, bekommt `404` **auf die
    /// Einladung** und nicht auf den Server: aus der Antwort soll er nicht
    /// ablesen koennen, dass es diesen Code gibt. Ein Mitglied ohne das
    /// Recht bekommt `403` — es kennt den Server ohnehin.
    ///
    /// Hier **wird geloescht**, anders als beim Aufbrauchen: ein Widerruf
    /// ist die Aussage „diesen Link soll es nicht mehr geben", und eine
    /// widerrufene Einladung in der Liste stehen zu lassen waere ein
    /// Eintrag, an dem niemand sieht, ob er noch wirkt.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Code nicht gibt oder der Aufrufer
    /// im Server dahinter nicht Mitglied ist; [`Error::Forbidden`] ohne
    /// `MANAGE_GUILD`; [`Error::InvalidArgument`] bei einem Code, der kein
    /// Code sein kann; [`Error::Internal`] bei Speicherfehlern.
    pub async fn revoke_invite(&self, code: &str, actor: Snowflake) -> Result<(), Error> {
        let invite = self.einladung(code).await?;
        self.verwalter_von(invite.guild_id, actor)
            .await
            .map_err(verborgene_einladung)?;
        // Der Rueckgabewert wird weggeworfen: zwischen dem Lesen und dem
        // Loeschen kann ein zweiter Verwalter denselben Link widerrufen
        // haben, und dann ist das Ziel dieses Aufrufs schon erreicht. Ein
        // `404` dafuer waere ein Fehler fuer einen Erfolg.
        self.invites.delete(&invite.code).await?;
        tracing::info!(guild_id = %invite.guild_id, %actor, "Einladung widerrufen");
        Ok(())
    }

    /// Was ein Eingeladener vor dem Beitritt sehen darf.
    ///
    /// Angemeldet sein ist die ganze Pruefung — aber **nicht** fuer einen
    /// Gesperrten: der bekommt `404` auf die Einladung, so wie er in
    /// [`Chat::join_guild`] `404` auf den Server bekommt. Fuer ihn gibt es
    /// diesen Server nicht, und das muss auf **beiden** Wegen so sein; eine
    /// Vorschau, die ihm Name und Regeln zeigt, haette die Entscheidung
    /// dort umsonst gemacht.
    ///
    /// Eine abgelaufene oder aufgebrauchte Einladung ist ebenfalls `404` —
    /// so gut wie keine. Die beiden Faelle zu unterscheiden waere ein Orakel
    /// darueber, welche Codes es einmal gab.
    ///
    /// **Ein eigener Typ und nicht die ganze [`Guild`]**, und das ist eine
    /// Abweichung vom Entwurf mit Absicht: wer noch nicht drin ist, hat auf
    /// Banner und Inhaber kein Recht, und diese Grenze gehoert dorthin, wo
    /// die Entscheidung faellt, und nicht in eine Antwortstruktur der
    /// Schicht darueber. Ein Dienst, der die ganze Gilde herausgibt und
    /// sich darauf verlaesst, dass der Aufrufer Felder weglaesst, gibt sie
    /// heraus.
    ///
    /// Nicht dabei und nicht vorgesehen: die Mitgliederzahl und die
    /// Kanalliste. Beides liest, wer drin ist.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Code nicht gibt, er nicht mehr
    /// gilt, der Aufrufer gesperrt ist oder es den Server dahinter nicht
    /// mehr gibt; [`Error::InvalidArgument`] bei einem Code, der kein Code
    /// sein kann; [`Error::Internal`] bei Speicherfehlern.
    pub async fn invite_preview(
        &self,
        code: &str,
        user_id: Snowflake,
    ) -> Result<InvitePreview, Error> {
        let invite = self.einladung(code).await?;
        if !invite.valid_at(crate::store::now_ms()) {
            return Err(Error::not_found("Einladung"));
        }
        if self.bans.by_id(invite.guild_id, user_id).await?.is_some() {
            tracing::info!(
                guild_id = %invite.guild_id, %user_id,
                "Vorschau fuer einen Gesperrten abgewiesen"
            );
            return Err(Error::not_found("Einladung"));
        }
        let Some(guild) = self.guilds.by_id(invite.guild_id).await? else {
            // Die Fremdschluessel nehmen Einladungen mit ihrem Server mit
            // (`ON DELETE CASCADE`); das hier ist also der Wettlauf
            // zwischen dieser Abfrage und einem [`Chat::delete_guild`].
            // `404` auf die Einladung und nicht `500`: der Code fuehrt
            // nirgendwohin, und genau das ist die Antwort.
            return Err(Error::not_found("Einladung"));
        };
        Ok(InvitePreview {
            guild_id: guild.id,
            name: guild.name,
            description: guild.description,
            icon: guild.icon,
            rules: guild.rules,
            invite,
        })
    }

    /// Loest eine Einladung ein: Beitritt und eine verbrauchte Verwendung.
    ///
    /// Die Reihenfolge ist der Kern dieser Methode:
    ///
    /// 1. **Einladung aufloesen** — den Code pruefen, die Zeile lesen, den
    ///    Server dahinter holen.
    /// 2. **Schon Mitglied?** Dann ist der Aufruf fertig, **ohne** eine
    ///    Verwendung zu verbrauchen: ein zweiter Klick auf denselben Link
    ///    darf den Zaehler nicht aufbrauchen, und ein Mitglied, das
    ///    „beitritt", hat nichts getan. Das steht **vor** der
    ///    Gueltigkeitspruefung, und das ist der Unterschied zwischen
    ///    „idempotent" und „einmal": ein aufgebrauchter Link soll dem, der
    ///    mit ihm schon hereinkam, nicht nachtraeglich `404` sagen.
    /// 3. **Gilt die Einladung noch?** Erst hier, und nur fuer den, der
    ///    wirklich beitritt. Ohne diese Vorpruefung traete jemand mit einem
    ///    abgelaufenen Link bei und erfuehre erst danach, dass der Link
    ///    nicht mehr gilt.
    /// 4. **[`Chat::join_guild`]**, und das prueft Sperre und Regelannahme.
    ///    Beide stehen dort und nicht hier, damit kein zweiter Weg hinein
    ///    sie uebergehen kann.
    /// 5. **Dann** [`crate::store::InviteStore::consume`] — pruefend und
    ///    erhoehend in einem Schritt, weil zwei Beitritte im selben
    ///    Augenblick sonst beide bestehen und beide erhoehen.
    ///
    /// Verworfen: erst `consume`, dann `join_guild`. Dann verliert eine
    /// abgelehnte Regelannahme eine Verwendung, und der Link brennt durch,
    /// ohne dass jemand beigetreten ist — bei „hoechstens eine Verwendung"
    /// einmal den Haken vergessen und der Link ist weg.
    ///
    /// Scheitert `consume`, **ist der Beitritt schon geschehen**, und das
    /// ist der ehrlichere Ausgang: ein Mitglied, das drin ist, waehrend
    /// sein Link als unbenutzt gilt. Der Zaehler ist eine Begrenzung und
    /// keine Abrechnung, und ein Beitritt, der zurueckgenommen wird,
    /// nachdem das `MemberAdd` hinausging, stuende in jeder offenen
    /// Mitgliederliste.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Code nicht gibt, er nicht mehr
    /// gilt, es den Server nicht gibt oder der Aufrufer dort gesperrt ist;
    /// [`Error::InvalidArgument`] bei einem unbrauchbaren Code oder wenn
    /// der Server Regeln hat und sie nicht angenommen sind;
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn redeem_invite(
        &self,
        code: &str,
        user_id: Snowflake,
        rules_accepted: bool,
    ) -> Result<(Guild, GuildMember), Error> {
        let invite = self.einladung(code).await?;
        let jetzt = crate::store::now_ms();
        let Some(guild) = self.guilds.by_id(invite.guild_id).await? else {
            return Err(Error::not_found("Einladung"));
        };

        // Schon drin: fertig, und ausdruecklich **vor** `valid_at` und
        // `join_guild`. Nicht aus Sparsamkeit, sondern aus zwei Gruenden:
        // `join_guild` verlangt die Regelannahme auch von einem Mitglied,
        // und der Link, mit dem jemand hereinkam, ist danach oft
        // aufgebraucht — beides machte aus einem zweiten Klick einen
        // Fehler, obwohl das Ziel erreicht ist.
        if let Some(member) = self.guilds.member(guild.id, user_id).await? {
            return Ok((guild, member));
        }

        // Erst hier, und nur fuer den, der wirklich beitritt. `consume`
        // unten prueft dasselbe noch einmal und ist die verbindliche
        // Pruefung; diese spart dem Beitretenden, drin zu sein, bevor er
        // erfaehrt, dass sein Link nicht mehr gilt.
        if !invite.valid_at(jetzt) {
            return Err(Error::not_found("Einladung"));
        }

        let member = self.join_guild(guild.id, user_id, rules_accepted).await?;
        // Kein `?` auf das Zaehlen: der Beitritt ist geschehen, und ein
        // Fehler hier gaebe einem Beigetretenen eine Fehlermeldung fuer
        // etwas, das er nicht wiederholen kann. Beide Ausgaenge stehen
        // darum im Log und nicht in der Antwort.
        match self.invites.consume(&invite.code, jetzt).await {
            Ok(Some(_)) => {}
            Ok(None) => tracing::warn!(
                guild_id = %guild.id, %user_id,
                "Beitritt stand, die Einladung war im selben Augenblick aufgebraucht"
            ),
            Err(e) => {
                tracing::error!(guild_id = %guild.id, %user_id, "Einladung nicht gezaehlt: {e}");
            }
        }
        Ok((guild, member))
    }

    /// Die Einladung zu einem Code — geprueft, bevor sie in eine Abfrage
    /// geht.
    ///
    /// Eine Stelle fuer die drei Pfade, die einen Code hereinbekommen
    /// (widerrufen, Vorschau, einloesen), weil
    /// [`model::check_invite_code`] **vor** der Datenbank stehen muss:
    /// `code` kommt aus einem URL-Segment, und ein langes Segment soll
    /// nicht zum Primaerschluesselvergleich werden. Drei Aufrufstellen
    /// waeren drei Gelegenheiten, die Pruefung zu vergessen.
    async fn einladung(&self, code: &str) -> Result<Invite, Error> {
        model::check_invite_code(code)?;
        self.invites
            .by_code(code)
            .await?
            .ok_or_else(|| Error::not_found("Einladung"))
    }

    /// Die gemeinsamen Pruefungen jeder Massnahme gegen ein anderes
    /// Mitglied.
    ///
    /// Eine Stelle fuer Timeout, Aufheben und Kick, denn die vier Schritte
    /// und **ihre Reihenfolge** machen die Massnahme aus: das Recht
    /// (`403`), der Selbstbezug (`400`), das Ziel (`404`), die Hierarchie
    /// (`403`). Drei Aufrufstellen mit je vier Schritten waeren drei
    /// Gelegenheiten, den dritten zu vergessen — und ein vergessener
    /// vierter ist eine Rechteerhoehung.
    ///
    /// Die Mitgliedschaft wird **vorher** geprueft und nicht dem Speicher
    /// ueberlassen: [`crate::store::GuildStore::remove_member`] meldet ein
    /// fehlendes Mitglied nicht, und `set_timeout` meldete es erst nach dem
    /// Rangvergleich — der gegen ein Nichtmitglied immer gelingt, weil es
    /// keine Rollen hat.
    ///
    /// Der Ban geht **nicht** hier durch: er darf gegen einen
    /// Nichtmitglied gehen, und dann gibt es keine Mitgliedschaft zu finden
    /// und keinen Rang zu vergleichen. Warum das erlaubt ist, steht an
    /// [`Chat::ban_member`].
    async fn massnahme_gegen(
        &self,
        guild_id: Snowflake,
        actor: Snowflake,
        member_id: Snowflake,
        recht: Permissions,
    ) -> Result<(), Error> {
        let zugang = self.zugang(guild_id, actor).await?;
        verlangt(zugang.rechte(None), recht)?;
        nicht_gegen_sich_selbst(actor, member_id)?;
        if self.guilds.member(guild_id, member_id).await?.is_none() {
            return Err(Error::not_found("Mitglied"));
        }
        self.ueber_mitglied(&zugang, member_id).await
    }

    /// Prueft die Hierarchie gegen ein anderes Mitglied.
    ///
    /// Immer ueber [`Rank::outranks`] und [`Chat::rang_von`], nie von Hand.
    /// Damit ist der Inhaber gegen jeden geschuetzt — auch gegen einen
    /// `ADMINISTRATOR` —, und zwei Gleichrangige kommen nicht aneinander:
    /// sonst koennten sich zwei Moderatoren auf derselben Hoehe gegenseitig
    /// hinauswerfen.
    ///
    /// Zweite Aufrufstelle neben [`Chat::zuweisung_pruefen`], und es ist
    /// derselbe Satz wie dort: wer jemanden nicht ueberragt, nimmt ihm
    /// keine Rolle weg und fasst ihn auch sonst nicht an.
    async fn ueber_mitglied(&self, zugang: &Zugang, member_id: Snowflake) -> Result<(), Error> {
        let ziel = self.rang_von(zugang, member_id).await?;
        if zugang.rang().outranks(ziel) {
            return Ok(());
        }
        Err(Error::Forbidden(
            "dieses Mitglied steht nicht unter dir".to_owned(),
        ))
    }

    /// Verteilt eine geaenderte Mitgliedschaft an die Gilde.
    ///
    /// Die Gilde kommt aus `member.guild_id` und nicht aus einem zweiten
    /// Parameter, aus demselben Grund wie bei [`Chat::gilde_verteilen`]:
    /// zwei IDen fuer eine Gilde waeren die Gelegenheit, ein Ereignis in
    /// die falsche zu schicken.
    ///
    /// Geht **nicht** zusaetzlich an den Betroffenen, anders als
    /// [`Event::MemberRemove`]: er hoert das Gilden-Subject noch, denn er
    /// ist weiter Mitglied. Dass sich seine Rechte geaendert haben, liest
    /// sein Client aus demselben Ereignis.
    async fn mitgliedschaft_verteilen(&self, member: &GuildMember) {
        self.events
            .publish(Envelope::to_guild(
                member.guild_id,
                Event::MemberUpdate(member.clone()),
            ))
            .await;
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
        //
        // Ein Kanal ohne Server kommt hier nicht an: [`Chat::gildenkanal`]
        // vergleicht `channel.guild_id` mit der genannten Gilde, und `None`
        // ist nie `Some(guild_id)`. Die Antwort ist also `404` auf den Kanal
        // und nicht `400` — und das ist die bessere der beiden: wer nicht in
        // der Gilde ist, soll nicht erfahren, ob es den Kanal gibt. Der
        // Gruppenname einer Direktnachricht aendert sich auf demselben
        // REST-Pfad `PATCH /api/v1/channels/{id}`, aber hinter der
        // Verzweigung, die der Handler dort fuehrt, und dann in
        // [`Chat::rename_group_dm`].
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

    /// Setzt Stelle und Kategorie mehrerer Kanaele in einem Zug.
    ///
    /// In einem Zug und nicht einzeln, aus demselben Grund wie bei
    /// [`Chat::reorder_roles`]: eine Folge von Einzelverschiebungen laeuft
    /// durch Zustaende, in denen zwei Kanaele dieselbe Stelle beanspruchen,
    /// und wer dazwischen liest, sieht eine Liste, die niemand so gemeint
    /// hat.
    ///
    /// **Die Kategorie geht mit.** Einen Kanal in eine Kategorie zu ziehen
    /// ist fuer den Nutzer dieselbe Handlung wie ihn zu verschieben, und sie
    /// aendert die Stellen seiner neuen Nachbarn mit; ueber
    /// [`Chat::update_channel`] geschrieben waere das zwei Anfragen und
    /// zwischen ihnen genau der Zustand, den dieser Weg vermeidet. Dass
    /// `PATCH /channels/{id}` `position` und `parent_id` weiter annimmt, ist
    /// kein zweiter Weg zur Ordnung, sondern der Weg fuer **einen** Kanal —
    /// und die Pruefungen darin sind dieselben, weil beide durch
    /// [`Chat::pruefe_eltern`] gehen.
    ///
    /// **Das Recht wird je Kanal verlangt und nicht einmal auf
    /// Serverebene.** Eine Kanal-Ueberschreibung darf `MANAGE_CHANNELS`
    /// hier geben oder nehmen; nur auf Serverebene geprueft waere diese
    /// Sammelroute der Weg um eine Ueberschreibung herum, die das Recht in
    /// einem Kanal ausdruecklich entzieht. Gerechnet wird dabei nichts
    /// Neues: jeder Eintrag geht durch [`Chat::gildenkanal`], also durch
    /// dieselbe Tuer wie jeder andere Kanalpfad.
    ///
    /// **Was es kostet:** eine Mitgliedschafts-, Rollen- und
    /// Ueberschreibungsabfrage **je Eintrag**, weil [`Chat::gildenkanal`]
    /// die eine Tuer ist und sie den ganzen Zugang laedt. Dieselbe Rechnung
    /// wie das N+1 in [`Chat::channels`] und mit derselben Abkuerzung:
    /// eine Abfrage, sobald der Speicher sie liefert. Den Zugang hier von
    /// Hand zusammenzusetzen waere schneller und die zweite Stelle, an der
    /// Kanalzugang entsteht — genau die, gegen die
    /// [`Chat::kanalzugang`] gebaut ist.
    ///
    /// **Was diese Route nicht zusagt:** dass danach keine zwei Kanaele des
    /// Servers dieselbe Stelle haben. Geprueft wird nur der Koerper gegen
    /// sich selbst — zwei Eintraege fuer denselben Kanal und zwei
    /// Eintraege auf derselben Stelle derselben Kategorie. Mehr liesse sich
    /// heute nicht halten: ein neu angelegter Kanal kommt auf die Stelle,
    /// die der Aufrufer nennt, und die Oberflaeche nennt 0, also stehen in
    /// einem gewachsenen Server ohnehin mehrere auf 0. Die Liste bricht
    /// davon nicht: `ChannelStore::for_guild` sortiert nach Stelle **und
    /// dann** nach ID, also ist die Ordnung auch bei Gleichstand
    /// eindeutig. Eine Zusage „alle Stellen sind eindeutig" braeuchte ein
    /// Durchnummerieren beim Anlegen, und das ist ein eigener Gedanke.
    ///
    /// Ein Kanal **ohne** Server wird abgewiesen, ohne dass hier etwas dazu
    /// stuende: [`Chat::gildenkanal`] vergleicht `channel.guild_id` mit dem
    /// genannten Server, und `None` ist nie `Some(guild_id)`. Die Antwort
    /// ist `404` auf den Kanal — ein Kanal ohne Server hat keine Stelle in
    /// der Liste eines Servers, und wer danach fragt, soll nicht erfahren,
    /// ob es ihn gibt.
    ///
    /// Zurueck kommt die Kanalliste, auf die der Aufrufer sehen darf — die
    /// Antwort von [`Chat::channels`] und nicht die ungefilterte Liste:
    /// eine Umsortierung ist kein Grund, einen verborgenen Kanal zu
    /// zeigen.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`] ohne Mitgliedschaft, wenn es einen der Kanaele
    /// nicht gibt, er zu einem anderen Server gehoert oder dem Aufrufer
    /// `VIEW_CHANNEL` darin fehlt; [`Error::Forbidden`] ohne
    /// `MANAGE_CHANNELS` in einem der Kanaele; [`Error::InvalidArgument`]
    /// bei einem Kanal zweimal im Koerper, zwei Eintraegen auf derselben
    /// Stelle derselben Kategorie, einer Kategorie in einer Kategorie und
    /// einer `parent_id`, die nicht auf eine Kategorie zeigt.
    pub async fn reorder_channels(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
        positions: &[ChannelPosition],
    ) -> Result<Vec<Channel>, Error> {
        // Der Zugang zuerst, und nicht nur fuer die Antwort am Ende: ohne
        // ihn antwortete ein leerer Koerper auch einem Fremden, und zwar
        // mit der leeren Kanalliste statt mit `404`.
        let zugang = self.zugang(guild_id, user_id).await?;

        // Erst alles pruefen, dann schreiben: eine halb angewandte
        // Umsortierung ist genau der Zwischenzustand, den der eine
        // Schreibvorgang vermeiden soll.
        let mut gesehen: HashSet<Snowflake> = HashSet::with_capacity(positions.len());
        let mut belegt: HashSet<(Option<Snowflake>, i32)> = HashSet::with_capacity(positions.len());
        let mut geaendert = Vec::with_capacity(positions.len());
        for eintrag in positions {
            if !gesehen.insert(eintrag.id) {
                return Err(Error::invalid(
                    "id",
                    "derselbe Kanal steht zweimal in der Liste".to_owned(),
                ));
            }
            // Zwei Eintraege auf derselben Stelle derselben Kategorie sind
            // ein Widerspruch im Koerper: der Aufrufer sagt zweimal, was
            // ganz vorn steht. Je Kategorie und nicht ueber alle, weil die
            // Stelle innerhalb ihrer Kategorie gilt — Stelle 1 in zwei
            // verschiedenen Kategorien ist kein Gleichstand.
            if !belegt.insert((eintrag.parent_id, eintrag.position)) {
                return Err(Error::invalid(
                    "position",
                    format!(
                        "Stelle {} ist in dieser Kategorie zweimal vergeben",
                        eintrag.position
                    ),
                ));
            }

            let kanal = self.gildenkanal(eintrag.id, guild_id, user_id).await?;
            verlangt(
                kanal.rechte(),
                Permissions::VIEW_CHANNEL.union(Permissions::MANAGE_CHANNELS),
            )?;
            // Dieselbe Pruefung wie beim Anlegen und beim Aendern: eine
            // Kategorie steht nicht in einer Kategorie, und `parent_id`
            // zeigt auf eine. Dass das Recht im **Zielordner** nicht
            // geprueft wird, ist die vorhandene Lage und keine Luecke
            // dieses Wegs: `PATCH /channels/{id}` prueft es auch nicht,
            // und sie an einer von zwei Stellen einzufuehren waere eine
            // Regel, die je nach Route anders gilt.
            self.pruefe_eltern(kanal.channel.kind, eintrag.parent_id)
                .await?;
            geaendert.push(Channel {
                position: eintrag.position,
                parent_id: eintrag.parent_id,
                ..kanal.channel
            });
        }

        self.channels.set_positions(guild_id, positions).await?;
        tracing::info!(%guild_id, anzahl = positions.len(), "Kanaele umsortiert");

        // Ein `ChannelUpdate` je verschobenem Kanal und **kein** neues
        // Sammelereignis: `channel_update` (Feld 12 in `gateway.proto`)
        // traegt `position` und `parent_id` schon, also braucht eine
        // Umsortierung keine neue Feldnummer. Fuer einen Client ist sie n
        // Aenderungen, und jedes Ereignis traegt den ganzen Kanal — das
        // letzte heilt also auch ein verpasstes davor. Ein eigenes
        // Ereignis mit der ganzen Liste waere eine zweite Form derselben
        // Auskunft, und die Reihenfolge, in der ein Client beides
        // anwendet, waere eine Frage, die niemand beantworten muss.
        //
        // Welcher Empfaenger welchen Kanal sehen darf, entscheidet dabei
        // weiter das Gateway je Verbindung (`Sicht::KanalFrisch`); hier
        // wird nichts gefiltert, und darum steht hier auch keine zweite
        // Sichtbarkeitsrechnung.
        for channel in geaendert {
            self.events
                .publish(Envelope::to_guild(guild_id, Event::ChannelUpdate(channel)))
                .await;
        }
        self.sicht.sichtbare_kanaele(&zugang).await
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

        // Hier stand eine eigene Ablehnung fuer einen Kanal ohne Server, mit
        // einer zweiten Abfrage davor, um seine Art zu erfahren. Sie ist
        // weg, weil sie nicht mehr erreichbar war: [`Chat::gildenkanal`]
        // vergleicht `channel.guild_id` mit der genannten Gilde, und `None`
        // ist nie `Some(guild_id)`. Die Antwort ist also schon `404`, bevor
        // diese Stelle etwas sagen koennte -- und `404` ist die bessere der
        // beiden, weil sie nichts darueber verraet, ob es den Kanal gibt.
        //
        // Dass es bei einem Gruppen-DM trotzdem nicht einfach „nichts“
        // bedeutet, steht an [`Chat::leave_dm`]: man verlaesst ihn mit
        // `DELETE /api/v1/channels/{id}/recipients/@me`, und wenn der letzte
        // geht, raeumt der Dienst ihn selbst weg.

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
        // Der Zugang hier und die Rechnung dort. Das ist nicht nur
        // Aufteilung: dieselbe Frage beantwortet das Gateway fuer jede
        // Lieferung mit Kanalinhalt, und zwei Stellen, die Sichtbarkeit
        // rechnen, sind zwei, von denen eine irgendwann anders rechnet.
        //
        // Geladen wird der Zugang **hier**, weil nur dieser Pfad aus der
        // fehlenden Mitgliedschaft ein `404` macht — `visible_channels`
        // liefert dem Fremden die leere Menge, und eine leere Kanalliste
        // saehe aus wie ein Server ohne Kanaele.
        //
        // Was die Rechnung kostet (eine Ueberschreibungsabfrage je Kanal),
        // steht an [`Visibility`].
        let zugang = self.zugang(guild_id, user_id).await?;
        self.sicht.sichtbare_kanaele(&zugang).await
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
    /// `attachments` sind die Dateien, die mit dieser Nachricht hochgeladen
    /// werden — **in derselben Anfrage** und nicht vorher. Der andere Weg
    /// war verworfen: erst hochladen, dann die Schluessel in einem
    /// JSON-Koerper nennen. Die Begruendung steht an der Route
    /// (`POST /api/v1/channels/{id}/messages` in `rookery-api`), kurz: das
    /// waeren zwei Umlaeufe statt einem, und fuer jede abgebrochene
    /// Nachricht laegen Bytes ohne Verweis in `files`, die niemand
    /// aufraeumt.
    ///
    /// Drei Pruefungen, die es ohne Anhaenge nicht gab, und die Reihenfolge
    /// ist Absicht:
    ///
    /// 1. **Das Recht `ATTACH_FILES`**, aber nur, wenn die Anfrage
    ///    ueberhaupt Anhaenge traegt. Ein `deny` auf `attach_files` darf
    ///    niemandem das Schreiben nehmen.
    /// 2. **Zahl und Gesamtgroesse** gegen [`model::ATTACHMENTS_MAX`] und
    ///    [`model::ATTACHMENTS_REQUEST_MAX_BYTES`] — vor dem Ablegen, damit
    ///    eine abgelehnte Anfrage keine Bytes hinterlaesst.
    /// 3. **Text oder Anhang.** Eine Nachricht ohne beides ist nichts.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Kanal nicht gibt, der Aufrufer nicht
    /// Mitglied der Gilde ist oder ihm `VIEW_CHANNEL` fehlt;
    /// [`Error::Forbidden`] ohne `SEND_MESSAGES` oder — mit Anhaengen —
    /// ohne `ATTACH_FILES`; [`Error::InvalidArgument`] bei unbrauchbarem
    /// Text, unbrauchbarem Dateinamen, zu vielen Anhaengen oder einer
    /// Nachricht ohne Text **und** ohne Anhang;
    /// [`Error::PayloadTooLarge`], wenn ein Anhang oder die Summe aller zu
    /// gross ist.
    pub async fn send_message(
        &self,
        channel_id: Snowflake,
        author_id: Snowflake,
        content: &str,
        nonce: &str,
        attachments: Vec<NewAttachment>,
    ) -> Result<Message, Error> {
        let kanal = self.kanalzugang(channel_id, author_id).await?;
        // Alle Rechte in **einem** Aufruf: ohne `VIEW_CHANNEL` liefert die
        // Auswertung die leere Menge, und [`verlangt`] macht daraus das
        // `404`. Getrennt geprueft waere es dieselbe Entscheidung an zwei
        // Stellen.
        //
        // `ATTACH_FILES` kommt nur dazu, wenn die Anfrage Anhaenge traegt,
        // und das ist der Kern der Sache: stuende es immer in der Menge,
        // nähme ein `deny` auf `attach_files` jemandem das Schreiben
        // ueberhaupt — und die Fehlermeldung nannte dann ein Recht, das mit
        // seiner Nachricht nichts zu tun hat. Ein eigener zweiter
        // `verlangt`-Aufruf waere dieselbe Entscheidung an zwei Stellen und
        // dazu in der falschen Reihenfolge: wer `VIEW_CHANNEL` nicht hat,
        // soll `404` sehen und nicht `403` auf `attach_files`.
        //
        // Das ist die Handlung, die `ATTACH_FILES` bewacht. Vorher war das
        // Bit definiert und wurde von niemandem geprueft; in einem Kanal
        // **ohne Server** steht es in [`Permissions::OHNE_SERVER`], ein
        // Teilnehmer darf dort also anhaengen.
        let mut gebraucht = Permissions::VIEW_CHANNEL.union(Permissions::SEND_MESSAGES);
        if !attachments.is_empty() {
            gebraucht |= Permissions::ATTACH_FILES;
        }
        verlangt(kanal.rechte(), gebraucht)?;

        let content = model::normalize_content(content)?;
        model::check_nonce(nonce)?;

        // Zahl und Summe **vor** dem Ablegen. Umgekehrt laegen die ersten
        // zehn Dateien schon in `files`, wenn die elfte die Anfrage
        // ablehnt — und weil nichts aufgeraeumt wird, blieben sie dort.
        if attachments.len() > model::ATTACHMENTS_MAX {
            return Err(Error::invalid(
                "attachments",
                format!("hoechstens {} Anhaenge", model::ATTACHMENTS_MAX),
            ));
        }
        // `u64` und nicht `usize`: auf einem 32-Bit-Ziel liefe die Summe
        // zehnmal 25 MiB nicht ueber, aber die Rechnung soll nicht davon
        // abhaengen, wie breit ein Zeiger ist.
        let summe: u64 = attachments
            .iter()
            .map(|a| a.bytes.len() as u64)
            .sum::<u64>();
        let anfragegrenze = model::ATTACHMENTS_REQUEST_MAX_BYTES as u64;
        if summe > anfragegrenze {
            return Err(Error::PayloadTooLarge {
                size: summe,
                limit: anfragegrenze,
            });
        }

        // Text **oder** mindestens ein Anhang. Diese Pruefung stand bis zu
        // diesem Schritt in `normalize_content`, mit dem Hinweis, dass sie
        // hierher wandert, sobald es Anhaenge gibt — dort ist nur der Text
        // bekannt, und ein Bild ohne Begleittext ist eine gueltige
        // Nachricht.
        if content.is_empty() && attachments.is_empty() {
            return Err(Error::invalid(
                "content",
                "darf nur leer sein, wenn ein Anhang dabei ist",
            ));
        }
        // Geschrieben wird in Textkanaele und in Kanaele ohne Server; nicht
        // in eine Kategorie, die nur gruppiert, und nicht in einen
        // Sprachkanal, der keinen Nachrichtenverlauf hat. Ausgeschrieben und
        // ohne Wildcard-Zweig, damit eine neue Kanalart hier eine
        // Entscheidung erzwingt und nicht stillschweigend schreibbar oder
        // stillschweigend stumm wird.
        let schreibbar = match kanal.channel.kind {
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

        // **Zuletzt** die Dateien, und zwar nachdem jedes Recht geprueft
        // ist und der Kanal als beschreibbar feststeht. Dieselbe
        // Reihenfolge wie bei [`Chat::set_guild_icon`] und aus demselben
        // Grund: umgekehrt koennte jemand die Tabelle `files` mit Bildern
        // fuellen, obwohl er in diesen Kanal nie schreiben darf — und weil
        // heute nichts aufgeraeumt wird, blieben sie liegen.
        //
        // Die Namenspruefung steht **vor** dem Ablegen der ersten Datei:
        // sonst laegen die Bytes schon da, wenn der dritte Dateiname
        // abgelehnt wird. Ein `Result`-Durchlauf in zwei Schritten also,
        // und nicht ein `for`, das beides mischt.
        //
        // Dass eine **wiederholte** Anfrage (gleiche `nonce`) die Bytes
        // erneut ablegt, ist kein Fehler und kostet keine zweite Zeile:
        // eine Datei heisst nach ihrem Inhalt, `FileStore::put` ist
        // idempotent, und `MessageStore::insert` gibt danach die vorhandene
        // Nachricht zurueck. Den Umlauf vorher zu sparen ginge nur mit
        // einer Nonce-Abfrage hier — also mit der Idempotenz an zwei
        // Stellen, und die zweite ist die, die irgendwann anders
        // entscheidet.
        let namen = attachments
            .iter()
            .map(|a| model::normalize_filename(&a.filename))
            .collect::<Result<Vec<_>, _>>()?;

        let mut anhaenge = Vec::with_capacity(attachments.len());
        for (neu, filename) in attachments.into_iter().zip(namen) {
            let size = neu.bytes.len() as u64;
            // `FilePurpose::Attachment` entscheidet ueber die Grenze je
            // Datei **und** darueber, dass die Zeile nur mit Signatur
            // ausgeliefert wird. Der Medientyp kommt aus der Erkennung in
            // `Files::store` und nie aus dem, was der Client behauptet hat.
            let datei = self.files.store(FilePurpose::Attachment, neu.bytes).await?;
            anhaenge.push(Attachment {
                id: self.ids.next_id(),
                file_key: datei.key,
                filename,
                content_type: datei.kind.as_mime().to_owned(),
                size,
            });
        }

        let message = Message {
            id: self.ids.next_id(),
            channel_id,
            guild_id: kanal.channel.guild_id,
            author_id,
            content,
            nonce: nonce.to_owned(),
            mentions,
            // Eine neue Nachricht ist nie angepinnt. Das geht ueber
            // [`Chat::pin_message`] und ist ein zweiter Aufruf — ein
            // `pinned` im Schreibkoerper waere ein Pin ohne das Ereignis,
            // das ihn den anderen sagt.
            pinned: false,
            attachments: anhaenge,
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
        match kanal.channel.guild_id {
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
                for empfaenger in empfaengerkreis(&kanal.channel.recipients, author_id) {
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

    /// Prueft, ob dieser Nutzer diese Datei als Anhang dieses Kanals lesen
    /// darf.
    ///
    /// Die Pruefung, die **vor** dem Ausstellen einer signierten Adresse
    /// steht. Sie ist der ganze Rechteanteil daran, und das muss hier
    /// stehen, weil die Adresse danach weitergebbar ist: wer sie hat, liest
    /// die Datei bis zum Ablauf, auch ohne Mitgliedschaft. Die Signatur ist
    /// keine Rechtepruefung — diese hier ist es.
    ///
    /// Zwei Fragen, und beide muessen ja sagen:
    ///
    /// 1. **Darf er den Kanal sehen?** Das ist [`Chat::channel_access`] und
    ///    damit genau dieselbe Rechnung wie fuer jeden anderen Lesepfad —
    ///    Mitgliedschaft und Rollen im Server, Teilnahme in einem Kanal
    ///    ohne Server.
    /// 2. **Haengt die Datei ueberhaupt in diesem Kanal?** Ohne diese Frage
    ///    waere die Route ein Dienst, der zu jedem Dateischluessel eine
    ///    Adresse ausstellt, sobald der Fragende irgendeinen Kanal sehen
    ///    darf — und weil der Schluessel der Inhalt ist, kann ein Angreifer
    ///    Schluessel von Bildern bilden, die er anderswo gesehen hat.
    ///
    /// Beides ist `404` und nicht `403`, und die zweite Frage ist der
    /// Grund: ein unterscheidbarer Fehler saete die Auskunft „diese Bytes
    /// liegen in dieser Rookery" — genau das Orakel, das ein
    /// inhaltsadressierter Speicher von sich aus anbietet und das die
    /// Auslieferungsroute aus demselben Grund verschweigt.
    ///
    /// Gibt `()` zurueck und keine Adresse: das Signieren ist Sache der
    /// REST-Schicht, die das Geheimnis haelt. Diese Kiste kennt keine
    /// Adressen.
    ///
    /// # Fehler
    ///
    /// [`Error::NotFound`], wenn es den Kanal nicht gibt, der Aufrufer ihn
    /// nicht sehen darf oder die Datei nicht als Anhang darin haengt;
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn attachment_access(
        &self,
        channel_id: Snowflake,
        file_key: &FileKey,
        user_id: Snowflake,
    ) -> Result<(), Error> {
        self.channel_access(channel_id, user_id).await?;
        if !self
            .messages
            .attachment_in_channel(channel_id, file_key)
            .await?
        {
            return Err(Error::not_found("Datei"));
        }
        Ok(())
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
        self.ueberschreibungen_verteilen(&kanal).await?;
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
        self.ueberschreibungen_verteilen(&kanal).await
    }

    // ── Das Innere ──────────────────────────────────────────────────────────
    // ── Pins und Stummschalten ──────────────────────────────────────────
    //
    // Alles hier gilt fuer **Server-Kanaele genauso wie fuer Kanaele ohne
    // Server**, und das ist keine zusaetzliche Zusage, sondern dieselbe
    // Funktion an einer Stelle: [`Chat::channel_access`] traegt beide Faelle
    // schon, also ist es derselbe Pfad. Verzweigt wird nur dort, wo sich der
    // **Empfaengerkreis** wirklich unterscheidet — beim Verteilen eines
    // Pins, weil ein Kanal ohne Server kein Gilden-Subject hat.
    //
    // **Wer darf pinnen: jeder, der den Kanal sehen darf.**
    // [`Chat::channel_access`] verlangt `VIEW_CHANNEL`, und mehr nicht.
    //
    // Das ist eine **benannte Luecke**, keine Entscheidung gegen Rechte: in
    // einem Server gehoerte ein Pin hinter `MANAGE_MESSAGES`, so wie bei
    // Discord. Dieses Recht ist definiert ([`Permissions::MANAGE_MESSAGES`]),
    // aber es bewacht heute keine Handlung, und diese hier mit ihm zu
    // bewachen waere die erste — eingefuehrt beim Zusammenfuehren zweier
    // Zweige und nicht in dem Schritt, der die Pins gebaut hat. Lieber die
    // Luecke sichtbar hier, als eine Durchsetzung, die niemand beschlossen
    // hat.
    //
    // In einem Kanal **ohne** Server bleibt es ohnehin dabei: dort gibt es
    // keine Rollen, an denen ein Verwaltungsrecht haengen koennte, und
    // [`Permissions::OHNE_SERVER`] traegt keines. Ein Pin ist dort eine
    // Absprache zwischen den Beteiligten.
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
    // Besitzerrolle fuer Gruppen (Rollen sind ein Begriff des Servers, und
    // ein Kanal ohne Server hat keinen — es gibt also nichts, woran so ein
    // Recht haengen koennte; jeder Teilnehmer darf, was ein Teilnehmer
    // darf), Sprach- und Videoanrufe (es gibt im ganzen Projekt keine
    // Uebertragung) und ein Gruppenbild (das haengt an den Datei-Uploads).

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
    /// Eine Besitzerrolle fuer Gruppen gibt es nicht, und sie laesst sich
    /// auch nicht aus den Rollen holen: die gibt es nur in einem Server,
    /// und dieser Kanal hat keinen. Dass der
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
        self.sicht.member_of(guild_id, user_id).await
    }

    /// Laedt alles, was eine Rechtepruefung in dieser Gilde braucht.
    ///
    /// Die Mitgliedschaftspruefung steckt darin und steht damit vor jedem
    /// Aufruf von [`crate::permissions::effective`] — warum das eine Falle
    /// ist, steht an [`Visibility::zugang_falls_mitglied`].
    async fn zugang(&self, guild_id: Snowflake, user_id: Snowflake) -> Result<Zugang, Error> {
        self.sicht.zugang(guild_id, user_id).await
    }

    /// Laedt Kanal, Zugang und die Ueberschreibungen des Kanals.
    ///
    /// Die **eine** Verzweigung zwischen einem Kanal in einem Server und
    /// einem Kanal ohne Server. Jeder Lesepfad geht hier durch, damit die
    /// Regel an einer Stelle steht und nicht an fuenf:
    ///
    /// * **In einem Server** entscheidet die Rechnung aus Rollen und
    ///   Ueberschreibungen, und die Mitgliedschaft steckt in [`Chat::zugang`].
    /// * **Ohne Server** entscheidet die Teilnahme an diesem Kanal, und die
    ///   Rechte sind [`Permissions::OHNE_SERVER`] — ein Kanal ohne Server hat
    ///   keine Rollen, an denen eine Rechnung ansetzen koennte.
    ///
    /// Jeder Fehlschlag ist [`Error::NotFound`] auf den **Kanal** und nicht
    /// auf die Gilde: wer einen Kanal anfragt, soll aus der Antwort nicht
    /// ablesen koennen, ob es die Gilde dahinter gibt. Ohne Server ist
    /// dieselbe Regel noch wichtiger — wer nicht teilnimmt, soll nicht
    /// einmal erfahren, dass zwei Leute miteinander schreiben.
    async fn kanalzugang(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Kanalzugang, Error> {
        let Some(channel) = self.channels.by_id(channel_id).await? else {
            return Err(Error::not_found("Kanal"));
        };
        // Kanal ohne Server: Teilnahme ist der ganze Zugang. Keine Abfrage
        // der Ueberschreibungen, und nicht aus Sparsamkeit: es gibt dort
        // keine. Eine Ueberschreibung haengt an einem Kanal, aber sie
        // braucht auch ein Ziel — eine Rolle oder ein Mitglied **dieses
        // Servers**, und den gibt es hier nicht.
        let Some(guild_id) = channel.guild_id else {
            if !self.channels.is_recipient(channel.id, user_id).await? {
                return Err(Error::not_found("Kanal"));
            }
            return Ok(Kanalzugang {
                channel,
                zugang: None,
                regeln: Vec::new(),
            });
        };

        let zugang = self.zugang(guild_id, user_id).await.map_err(|e| match e {
            Error::NotFound(_) => Error::not_found("Kanal"),
            andere => andere,
        })?;
        let regeln = self.overwrites.for_channel(channel_id).await?;
        Ok(Kanalzugang {
            channel,
            zugang: Some(zugang),
            regeln,
        })
    }

    /// Der Kanal selbst, sofern der Aufrufer ihn sehen darf.
    ///
    /// Die Form, die jeder Pfad nimmt, der mit dem Kanal weiterarbeitet und
    /// keine weitere Rechtefrage stellt: Pins, Stummschalten, die
    /// Teilnehmerpfade einer Direktnachricht. `VIEW_CHANNEL` und nicht nur
    /// Mitgliedschaft, denn ein verborgener Kanal ist fuer den, der ihn nicht
    /// sehen darf, kein Kanal; in einem Kanal ohne Server traegt
    /// [`Permissions::OHNE_SERVER`] dieses Recht, also reicht dort die
    /// Teilnahme, die [`Chat::kanalzugang`] schon geprueft hat.
    async fn channel_access(
        &self,
        channel_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Channel, Error> {
        let kanal = self.kanalzugang(channel_id, user_id).await?;
        verlangt(kanal.rechte(), Permissions::VIEW_CHANNEL)?;
        Ok(kanal.channel)
    }

    /// Wie [`Chat::kanalzugang`], aber fuer Pfade, die die Gilde mitnennen.
    ///
    /// Passen Kanal und Gilde nicht zusammen, ist die Antwort `404` und nicht
    /// „geht trotzdem": sonst ginge eine Aenderung an einem Kanal als
    /// Ereignis an eine Gilde, in der er nicht liegt -- und die
    /// Rechtepruefung liefe gegen die Rollen der falschen Gilde.
    ///
    /// Ein Kanal **ohne** Server faellt mit derselben Zeile heraus, denn
    /// `None` ist nie `Some(guild_id)`. Das ist die ganze Absicherung der
    /// Server-Routen gegen eine Direktnachricht.
    async fn gildenkanal(
        &self,
        channel_id: Snowflake,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Kanalzugang, Error> {
        let kanal = self.kanalzugang(channel_id, user_id).await?;
        if kanal.channel.guild_id != Some(guild_id) {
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
        // derselben Hoehe gegenseitig entmachten. Steht seit Kick und Ban in
        // [`Chat::ueber_mitglied`] — dieselbe Frage, dieselbe Antwort, und
        // zwei ausgeschriebene Fassungen davon waeren zwei zu pflegen.
        self.ueber_mitglied(&zugang, member_id).await?;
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
            // `false`, und zwar **unabhaengig davon**, ob dieses Mitglied
            // gerade einen Timeout hat. Hier wird ein Rang gerechnet und
            // kein Recht: [`Rank::of`] liest aus diesem Kontext nur Inhaber
            // und Rollenpositionen, und ein Timeout verschiebt keine davon.
            //
            // Das ist auch fachlich die richtige Antwort und nicht bloss
            // eine, die hier nichts kostet: ein Timeout senkt niemandes
            // Rang. Wer stummgestellt ist, kann nichts schreiben — aber er
            // wird dadurch nicht anfassbar fuer jemanden, der sonst nicht an
            // ihn heranreicht. Sonst waere ein Timeout der erste Zug, mit
            // dem man einen Gleichrangigen hinterher doch kicken kann.
            timed_out: false,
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
    ///
    /// Die Gilde kommt aus dem Zugang und nicht aus `channel.guild_id`: dort
    /// steht ein `Option`, und ein `unwrap_or` darauf waere genau der Weg,
    /// auf dem eine Ueberschreibung im Subject `guild.0.…` landet. Ein
    /// Kanal ohne Server kann hier nicht ankommen — beide Aufrufer haben
    /// `MANAGE_ROLES` verlangt, siehe [`Kanalzugang::gilde`].
    async fn ueberschreibungen_verteilen(&self, kanal: &Kanalzugang) -> Result<(), Error> {
        let guild_id = kanal.gilde()?.guild.id;
        let channel_id = kanal.channel.id;
        let overwrites = self.overwrites.for_channel(channel_id).await?;
        self.events
            .publish(Envelope::to_guild(
                guild_id,
                Event::ChannelOverwritesUpdate {
                    guild_id,
                    channel_id,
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
        let gilde = kanal.gilde()?;
        let guild_id = gilde.guild.id;
        match kind {
            OverwriteKind::Role => {
                let Some(role) = self.roles.by_id(guild_id, target_id).await? else {
                    return Err(Error::not_found("Rolle"));
                };
                // Auch gegen `@everyone` (Position 0): wer die Untergrenze
                // nicht ueberragt, verschiebt sie auch kanalweise nicht.
                rang_reicht(gilde.rang(), role.position)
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

/// Dasselbe fuer einen Kanal: der Kanal, der Gildenzugang und die
/// Ueberschreibungen dieses Kanals.
struct Kanalzugang {
    channel: Channel,
    /// Der Zugang zum Server dieses Kanals — `None` bei einem Kanal ohne
    /// Server.
    ///
    /// Ein `Option` und nicht ein zweiter Typ: so geht jeder Lesepfad durch
    /// dieselbe Tuer, und die Verzweigung steht genau einmal, in
    /// [`Kanalzugang::rechte`]. Zwei Typen haetten jeden Aufrufer verzweigen
    /// lassen — und ein Aufrufer, der den einen Fall vergisst, ist genau
    /// die Luecke, gegen die [`Chat::kanalzugang`] gebaut ist.
    zugang: Option<Zugang>,
    /// Die Ueberschreibungen dieses Kanals; ohne Server immer leer.
    regeln: Vec<Overwrite>,
}

impl Kanalzugang {
    /// Die wirksamen Rechte des Handelnden **in diesem Kanal**.
    fn rechte(&self) -> Permissions {
        match &self.zugang {
            Some(zugang) => zugang.rechte(Some(&self.regeln)),
            // Ohne Server gibt es nichts zu rechnen: keine Rollen, keine
            // Ueberschreibungen, kein Inhaber. Wer teilnimmt, hat genau diese
            // Menge — und wer nicht teilnimmt, ist hier nie angekommen.
            None => Permissions::OHNE_SERVER,
        }
    }

    /// Der Zugang zum Server dieses Kanals.
    ///
    /// Jeder Pfad, der das braucht, fasst Rollen oder Ueberschreibungen an
    /// und hat vorher `MANAGE_ROLES` verlangt — ein Recht, das
    /// [`Permissions::OHNE_SERVER`] nicht enthaelt. Dieser Zweig ist also
    /// nicht erreichbar, solange das so bleibt.
    ///
    /// Trotzdem ein Fehler und kein `expect`: wenn jemand die Menge spaeter
    /// erweitert, soll die Antwort `404` auf den Kanal sein und nicht ein
    /// Absturz. `404` und nicht `400`, weil die Hierarchie, nach der hier
    /// gefragt wird, in diesem Kanal nicht existiert.
    fn gilde(&self) -> Result<&Zugang, Error> {
        self.zugang
            .as_ref()
            .ok_or_else(|| Error::not_found("Kanal"))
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
        // `false`, immer: eine Rollenvorschau hat kein Mitglied, dessen
        // Timeout laufen koennte. Den des **Betrachters** hier einzusetzen
        // waere derselbe Fehler, den Schritt 1 und Schritt 6 in
        // [`effective`] fuer den Inhaber und die Nutzer-Ueberschreibung
        // vermeiden: die Vorschau zeigte dann seine Rechte und nicht die der
        // Rolle — und einem stummgestellten Moderator saehe jede Rolle des
        // Servers stummgestellt aus.
        timed_out: false,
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

/// Keine Massnahme gegen sich selbst.
///
/// `400` und nicht `403`: dass es diesen Nutzer gibt, weiss der Aufrufer, er
/// ist es selbst — hier etwas zu verschweigen waere Verschweigen ohne
/// Geheimnis. Dieselbe Entscheidung wie in [`nicht_man_selbst`] und eine
/// eigene Funktion daneben, weil die Begruendung eine andere ist: dort gibt
/// es die Sache nicht, hier gibt es sie und sie ist eine Tuer, die man hinter
/// sich zuschlaegt.
///
/// Ein Grund je Massnahme:
///
/// * **Kick**: „verlassen" hat seinen eigenen Weg
///   ([`Chat::leave_guild`]), und der prueft, dass der Inhaber nicht gehen
///   kann, solange er Inhaber ist.
/// * **Ban**: ein Selbst-Ban ist die Tuer, die man hinter sich zuschlaegt —
///   herein kommt danach nur, wen ein anderer entsperrt, und im eigenen
///   Server ist das niemand.
/// * **Timeout und sein Aufheben**: hier ist die Pruefung sogar notwendig
///   und nicht nur sinnvoll. [`Permissions::TIMEOUT_ENTZIEHT`] enthaelt
///   `KICK_MEMBERS` **nicht** — ohne diese Zeile koennte sich ein
///   stummgestellter Moderator mit [`Chat::clear_timeout`] selbst
///   freigeben, und die Massnahme gegen ihn waere eine Bitte.
fn nicht_gegen_sich_selbst(actor: Snowflake, ziel: Snowflake) -> Result<(), Error> {
    if actor != ziel {
        return Ok(());
    }
    Err(Error::invalid(
        "user_id",
        "gegen dich selbst geht das nicht; zum Gehen gibt es das Verlassen des Servers",
    ))
}

/// Macht aus „kenne diesen Server nicht" ein `404` auf die **Einladung**.
///
/// Dieselbe Umschreibung wie in [`Chat::kanalzugang`] und aus demselben
/// Grund: wer einen Code einreicht, soll aus der Antwort nicht ablesen
/// koennen, in welchen Server er fuehrt — und ob es ihn gibt. Ein `403`
/// bleibt ein `403`: das bekommt nur, wer Mitglied ist und das Recht nicht
/// hat, und der kennt den Server schon.
fn verborgene_einladung(e: Error) -> Error {
    match e {
        Error::NotFound(_) => Error::not_found("Einladung"),
        andere => andere,
    }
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
