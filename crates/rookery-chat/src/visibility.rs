//! Welche Kanaele eines Servers ein Nutzer sehen darf.
//!
//! Zwei Dinge, eine Datei, und das ist derselbe Zuschnitt wie bei
//! [`crate::permissions`]: [`Zugang`] — die Naht zwischen dem Speicher und
//! der reinen Rechnung — und [`Visibility`], die eine Frage, die ein
//! Downstream stellen muss. Beides steht hier, weil es **eine** Antwort geben
//! muss: [`Visibility::sichtbare_kanaele`] ist die einzige Stelle, an der aus
//! `VIEW_CHANNEL` eine Kanalliste wird, und [`crate::Chat::channels`] wie das
//! Gateway lesen dieselbe Stelle. Zwei Stellen, die Sichtbarkeit rechnen,
//! waeren zwei, von denen eine irgendwann anders rechnet — und die falsche
//! davon zeigt Nachrichten, die niemand zeigen wollte.
//!
//! **Nur lesend.** [`Visibility`] bekommt vier Speicherschnittstellen und
//! weder einen [`rookery_id::Generator`] noch eine
//! [`crate::EventSink`]: das Gateway ist reiner Downstream, es schreibt
//! nichts, also darf es nichts in die Hand bekommen, womit man schreiben
//! kann. Den ganzen [`crate::Chat`] dorthin zu geben waere der kuerzere Weg
//! und der falsche.

use std::collections::HashSet;
use std::sync::Arc;

use rookery_core::Error;
use rookery_id::Snowflake;

use crate::model::{Channel, Guild, GuildMember, Overwrite, Role};
use crate::permissions::{effective, PermissionContext, Permissions, Rank, Viewpoint};
use crate::store::{ChannelStore, GuildStore, OverwriteStore, RoleStore};

/// Beantwortet die eine Frage, die der Downstream stellen muss: welche
/// Kanaele eines Servers darf dieser Nutzer sehen?
///
/// Im Schema und in den Bezeichnern heisst ein Server weiter `guild`; was der
/// Nutzer liest, heisst Server.
///
/// **Was es kostet.** Eine Antwort liest die Mitgliedschaft, die
/// Standardrolle, die Rollen des Mitglieds, die Kanaele des Servers und dann
/// **eine Ueberschreibungsabfrage je Kanal** — dasselbe N+1 wie in
/// [`crate::Chat::channels`], und die Abkuerzung ist dieselbe: eine Abfrage,
/// sobald der Speicher sie liefert. Hinnehmbar, weil N die Zahl der Kanaele
/// eines Servers ist, also zweistellig, und weil die Alternative waere, die
/// Rechte zu cachen; ein Cache mit falscher Invalidierung ist ein
/// Rechtesystem, das zufaellig funktioniert.
///
/// Wer die Antwort **nachhalten** will, muss sie selbst invalidieren. Das
/// Gateway tut genau das und kann es, weil es die Ereignisse, die
/// Sichtbarkeit aendern, ohnehin selbst bekommt; hier drin wird nichts
/// gecacht, siehe [`effective`].
pub struct Visibility {
    guilds: Arc<dyn GuildStore>,
    channels: Arc<dyn ChannelStore>,
    roles: Arc<dyn RoleStore>,
    overwrites: Arc<dyn OverwriteStore>,
}

impl Visibility {
    /// Baut den Dienst.
    #[must_use]
    pub const fn new(
        guilds: Arc<dyn GuildStore>,
        channels: Arc<dyn ChannelStore>,
        roles: Arc<dyn RoleStore>,
        overwrites: Arc<dyn OverwriteStore>,
    ) -> Self {
        Self {
            guilds,
            channels,
            roles,
            overwrites,
        }
    }

    /// Die Server, in denen dieser Nutzer Mitglied ist.
    ///
    /// Die Frage eine Ebene darueber, und sie steht hier, weil sie derselben
    /// Regel folgt: ein Server hat kein eigenes Sichtbarkeitsrecht —
    /// Mitgliedschaft ist dort die ganze Pruefung. Ein Aufrufer, der beide
    /// Ebenen braucht (das Gateway braucht sie: `READY` traegt die Liste, und
    /// der grobe Filter liest aus ihr), bekommt sie damit aus einer Hand und
    /// nicht aus einem [`GuildStore`] — der koennte auch eintragen, und wer
    /// nur liest, soll nichts anderes koennen.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern.
    pub async fn member_guilds(&self, user_id: Snowflake) -> Result<Vec<Snowflake>, Error> {
        self.guilds.for_user(user_id).await
    }

    /// Die Kanaele dieses Servers, die dieser Nutzer sehen darf.
    ///
    /// **Leer, wenn er nicht Mitglied ist** — und leer heisst hier wirklich
    /// leer und nicht „Fehler": der Aufrufer ist ein Filter und hat auf diese
    /// Frage keine zweite Antwort. Wer eine Antwort braucht, die zwischen
    /// „nicht Mitglied" und „sieht nichts" unterscheidet, nimmt
    /// [`Visibility::zugang_falls_mitglied`].
    ///
    /// Nur die IDs: ein Filter braucht die Kanaele nicht, und eine Menge
    /// sagt genau, was er fragt.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`] bei Speicherfehlern. Ausdruecklich **kein**
    /// „dann eben leer": eine Menge, die bei einem Lesefehler leer
    /// zurueckkommt, verbirgt stillschweigend jeden Kanal, und der Aufrufer
    /// haelt das fuer eine Rechteentscheidung.
    pub async fn visible_channels(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<HashSet<Snowflake>, Error> {
        let Some(zugang) = self.zugang_falls_mitglied(guild_id, user_id).await? else {
            return Ok(HashSet::new());
        };
        let kanaele = self.sichtbare_kanaele(&zugang).await?;
        Ok(kanaele.into_iter().map(|kanal| kanal.id).collect())
    }

    /// Dieselbe Rechnung, aber mit den ganzen Kanaelen — was
    /// [`crate::Chat::channels`] braucht.
    ///
    /// Nimmt den [`Zugang`] herein und laedt ihn nicht selbst: der Dienst hat
    /// ihn schon, weil er aus der fehlenden Mitgliedschaft ein `404` machen
    /// muss und die oeffentliche Form darueber eine leere Menge. Ohne das
    /// stuende die Mitgliedschaftsabfrage zweimal im Pfad der REST-API.
    ///
    /// Die oeffentliche Form wirft die Kanaele weg und behaelt die IDs. So
    /// gibt es eine Rechnung und zwei Zuschnitte, und nicht zwei Rechnungen.
    pub(crate) async fn sichtbare_kanaele(&self, zugang: &Zugang) -> Result<Vec<Channel>, Error> {
        let alle = self.channels.for_guild(zugang.guild.id).await?;

        // Eine Ueberschreibungsabfrage je Kanal. Das ist N+1 und wird eine
        // Abfrage, sobald der Speicher sie liefert — so wie `my_guilds` in
        // `rookery-api`. Siehe den Doc-Kommentar an [`Visibility`] fuer den
        // Preis und die Abkuerzung.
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

    /// Laedt alles, was eine Rechtepruefung in diesem Server braucht — oder
    /// `None`, wenn es ihn nicht gibt oder der Nutzer nicht Mitglied ist.
    ///
    /// **Die Mitgliedschaftspruefung steht hier und damit vor jedem Aufruf
    /// von [`effective`].** Das ist eine Falle, und sie ist dort
    /// dokumentiert: die Rechnung kann „nicht Mitglied" nicht ausdruecken —
    /// fuer einen Fremden liefert sie die Rechte von `@everyone` zurueck, und
    /// das sieht wie eine Erlaubnis aus. Darum gibt es diese Form und keine,
    /// die einen `Zugang` auch ohne Mitgliedschaft baut.
    ///
    /// Die beiden Faelle „gibt es nicht" und „nicht Mitglied" fallen
    /// zusammen, und zwar absichtlich: wer sie unterscheiden koennte, haette
    /// ein Orakel ueber private Server.
    pub(crate) async fn zugang_falls_mitglied(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Option<Zugang>, Error> {
        let Some(guild) = self.guilds.by_id(guild_id).await? else {
            return Ok(None);
        };
        // Die Zeile wird **behalten** und nicht weggeworfen. Bis zu diesem
        // Schritt stand hier ein `is_none()` — sie trug nichts, was eine
        // Rechnung brauchte. Jetzt traegt sie den Timeout, und der gehoert
        // in jede Rechtepruefung dieses Servers.
        let Some(member) = self.guilds.member(guild_id, user_id).await? else {
            return Ok(None);
        };
        let everyone = match self.roles.by_id(guild_id, guild_id).await? {
            Some(rolle) => rolle,
            // Eine Gilde ohne Standardrolle gibt es nur, wenn der zweite
            // Schreibvorgang von `Chat::create_guild` gescheitert ist. Dann
            // gilt die leere Menge und nicht die Vorgabe: dort darf niemand
            // ausser dem Inhaber etwas, und das ist der Fehlfall, auf den
            // `create_guild` ausgelegt ist. Mit `Role::everyone` hier
            // stuende die Vorgabe wieder da, und der Fehler waere unsichtbar.
            None => Role {
                permissions: Permissions::NONE,
                ..Role::everyone(guild_id)
            },
        };
        let rollen = self.roles.of_member(guild_id, user_id).await?;
        Ok(Some(Zugang {
            guild,
            everyone,
            rollen,
            member,
        }))
    }

    /// Wie [`Visibility::zugang_falls_mitglied`], aber „nicht Mitglied" ist
    /// [`Error::NotFound`].
    ///
    /// Die Form, die der Dienst braucht: ein Nichtmitglied bekommt `404` und
    /// nicht `403`, denn ein `403` auf einen Server, den es gibt, verraet,
    /// dass es ihn gibt. Das ist bei privaten Servern genau die Auskunft, die
    /// niemand geben will.
    pub(crate) async fn zugang(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Zugang, Error> {
        self.zugang_falls_mitglied(guild_id, user_id)
            .await?
            .ok_or_else(|| Error::not_found("Gilde"))
    }

    /// Prueft die Mitgliedschaft und gibt den Server zurueck.
    ///
    /// Dasselbe `404` wie in [`Visibility::zugang`], und derselbe Grund.
    pub(crate) async fn member_of(
        &self,
        guild_id: Snowflake,
        user_id: Snowflake,
    ) -> Result<Guild, Error> {
        Ok(self.zugang(guild_id, user_id).await?.guild)
    }
}

impl std::fmt::Debug for Visibility {
    /// Die Speicher dahinter sind `dyn` und sagen nichts ueber sich; der
    /// Name allein ist in einem Log mehr wert als vier Zeiger.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Visibility")
    }
}

/// Alles, was eine Rechtepruefung in einem Server braucht, in einem Zug
/// geladen.
///
/// Eingesammelt und nicht nachgeladen, weil [`effective`] rein ist: kein
/// Speicherzugriff, kein `async`, kein Fehler. Diese Struktur ist die Naht
/// zwischen dem Speicher und der Rechnung.
///
/// Sie steht hier und nicht im Dienst, obwohl der Dienst sie ueberall
/// benutzt: der Dienst und [`Visibility`] rechnen dieselbe Sichtbarkeit, und
/// solange beide dieselbe Naht benutzen, kann es keine zweite Rechnung
/// geben.
pub(crate) struct Zugang {
    pub(crate) guild: Guild,
    pub(crate) everyone: Role,
    /// Die Rollen des Handelnden, ohne `@everyone`.
    pub(crate) rollen: Vec<Role>,
    /// Die Mitgliedschaft des Handelnden.
    ///
    /// Die Zeile, die [`Visibility::zugang_falls_mitglied`] ohnehin liest —
    /// bis zu diesem Schritt wurde sie weggeworfen, weil nur zaehlte, *dass*
    /// es sie gibt. Jetzt traegt sie den Timeout, und damit gehoert sie
    /// hierher: in die Naht, durch die jede Rechtepruefung dieses Servers
    /// geht.
    ///
    /// Sie ist gleichzeitig die eine Quelle fuer „wer handelt". Ein eigenes
    /// `user_id` daneben waere ein zweiter Ort fuer dieselbe ID, und ein
    /// Zugang, dessen ID nicht zu seiner Mitgliedschaft gehoert, pruefte die
    /// Rechte des einen gegen den Timeout des anderen.
    pub(crate) member: GuildMember,
}

impl Zugang {
    /// Die Sicht des Handelnden, auf Serverebene (`None`) oder in einem
    /// Kanal.
    pub(crate) fn sicht<'a>(&'a self, kanal: Option<&'a [Overwrite]>) -> PermissionContext<'a> {
        PermissionContext {
            owner_id: self.guild.owner_id,
            everyone: &self.everyone,
            viewpoint: Viewpoint::Member {
                user_id: self.member.user_id,
                roles: &self.rollen,
            },
            channel: kanal,
            // **Die Uhr wird hier gelesen und nicht in [`effective`]**,
            // damit die Rechnung rein bleibt: kein Speicher, kein `async`,
            // kein Fehler, und darum ohne Datenbank pruefbar.
            //
            // Und hier und nicht im Dienst, damit jeder Aufrufer derselben
            // Naht denselben Vergleich bekommt. Ein Pfad, der den Timeout
            // vergisst, ist genau die Luecke, gegen die diese Naht gebaut
            // ist — und es gibt viele Pfade.
            timed_out: self.member.timed_out_at(crate::store::now_ms()),
        }
    }

    /// Die wirksamen Rechte des Handelnden.
    pub(crate) fn rechte(&self, kanal: Option<&[Overwrite]>) -> Permissions {
        effective(&self.sicht(kanal))
    }

    /// Sein Rang. Immer auf Serverebene: eine Hierarchie ist nichts, was ein
    /// Kanal drehen kann.
    pub(crate) fn rang(&self) -> Rank {
        Rank::of(&self.sicht(None))
    }
}
