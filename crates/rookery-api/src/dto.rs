//! Die Formen, die ueber die Leitung gehen.
//!
//! Absichtlich getrennt von [`rookery_auth::User`]: der enthaelt
//! `password_hash`, und ein `derive(Serialize)` auf dem Speichertyp waere
//! genau die Art Fehler, die niemand im Review sieht.

use rookery_chat::Permissions;
use rookery_id::Snowflake;
use serde::{Deserialize, Serialize};

/// Ein Nutzer, wie ihn die API zeigt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserBody {
    /// Snowflake, als Dezimalstring.
    pub id: Snowflake,
    /// Eindeutiger Name zum Anmelden und Erwaehnen.
    pub username: String,
    /// Name fuer die Anzeige.
    pub display_name: String,
    /// Zeitpunkt der Registrierung, aus der ID gelesen.
    pub created_at_ms: u64,
    /// Nur in der eigenen Auskunft gesetzt, nie bei fremden Nutzern.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}

impl UserBody {
    /// Die Form fuer fremde Augen: ohne E-Mail-Adresse.
    #[must_use]
    pub fn public(user: &rookery_auth::User) -> Self {
        Self {
            id: user.id,
            username: user.username.clone(),
            display_name: user.display_name.clone(),
            created_at_ms: user.created_at_ms(),
            email: None,
        }
    }

    /// Die Form fuer den Nutzer selbst.
    #[must_use]
    pub fn private(user: &rookery_auth::User) -> Self {
        Self {
            email: Some(user.email.clone()),
            ..Self::public(user)
        }
    }
}

/// Anfragekoerper von `POST /api/v1/auth/register`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterBody {
    /// Gewuenschter Nutzername.
    pub username: String,
    /// Anzeigename; fehlt er, wird der Nutzername angezeigt.
    #[serde(default)]
    pub display_name: String,
    /// E-Mail-Adresse.
    pub email: String,
    /// Passwort im Klartext.
    pub password: String,
}

/// Anfragekoerper von `POST /api/v1/auth/login`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginBody {
    /// Nutzername oder E-Mail-Adresse.
    pub identifier: String,
    /// Passwort im Klartext.
    pub password: String,
}

/// Antwort von `POST /api/v1/auth/login`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginResponse {
    /// Das Sitzungstoken. Geht in den `Authorization`-Kopf als
    /// `Bearer <token>` und in `IDENTIFY` des Gateways.
    pub token: String,
    /// Der angemeldete Nutzer.
    pub user: UserBody,
}

/// Eine Gilde, wie sie die API zeigt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuildBody {
    /// Snowflake, als Dezimalstring.
    pub id: Snowflake,
    /// Angezeigter Name.
    pub name: String,
    /// Beschreibung der Gilde.
    pub description: String,
    /// Wer die Gilde angelegt hat.
    pub owner_id: Snowflake,
    /// Zeitpunkt der Gruendung, aus der ID gelesen.
    pub created_at_ms: u64,
    /// Der Schluessel des Serverlogos, nur wenn eines gesetzt ist.
    ///
    /// Der **Schluessel** und keine fertige Adresse. Eine Basisadresse in
    /// jede Antwort zu backen bindet die Antwort an eine Bereitstellung —
    /// hinter einem anderen Namen, einem Pfadpraefix oder einem CDN waere
    /// sie falsch, und sie steht dann in jedem Zwischenspeicher. Der Client
    /// setzt `/api/v1/files/{key}` selbst zusammen; die Regel dafuer steht
    /// an einer Stelle in `clients/core`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Der Schluessel des Serverbanners, nur wenn eines gesetzt ist. Wie
    /// [`GuildBody::icon`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub banner: Option<String>,
}

impl From<&rookery_chat::Guild> for GuildBody {
    fn from(g: &rookery_chat::Guild) -> Self {
        Self {
            id: g.id,
            name: g.name.clone(),
            description: g.description.clone(),
            owner_id: g.owner_id,
            created_at_ms: g.created_at_ms(),
            icon: g.icon.as_ref().map(|k| k.as_str().to_owned()),
            banner: g.banner.as_ref().map(|k| k.as_str().to_owned()),
        }
    }
}

/// Eine Vorlage fuer die Erstbelegung eines Servers, wie sie die API zeigt.
///
/// Dieselben Felder wie [`rookery_chat::GuildTemplate`], nur als eigene
/// Form: dort sind sie `&'static str`, und ein `derive(Serialize)` auf dem
/// Dienstyp waere eine oeffentliche Zusage ueber einen Typ, der dem Dienst
/// gehoert.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuildTemplateBody {
    /// Der technische Name. Genau dieser Wert gehoert ins Feld `template`
    /// von `POST /api/v1/guilds`.
    pub name: String,
    /// Der Titel fuer die Auswahl in der Oberflaeche.
    pub title: String,
    /// Kanaele, die in keiner Kategorie stehen.
    pub channels: Vec<String>,
    /// Die Kategorien, in der Reihenfolge, in der sie entstehen.
    pub categories: Vec<TemplateCategoryBody>,
}

/// Eine Kategorie einer Vorlage samt ihrer Kanaele.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateCategoryBody {
    /// Name der Kategorie.
    pub name: String,
    /// Die Kanaele dieser Kategorie, in der Reihenfolge ihrer Entstehung.
    pub channels: Vec<String>,
}

impl From<&rookery_chat::GuildTemplate> for GuildTemplateBody {
    fn from(t: &rookery_chat::GuildTemplate) -> Self {
        Self {
            name: t.name.to_owned(),
            title: t.title.to_owned(),
            channels: t.channels.iter().map(|c| (*c).to_owned()).collect(),
            categories: t.categories.iter().map(Into::into).collect(),
        }
    }
}

impl From<&rookery_chat::TemplateCategory> for TemplateCategoryBody {
    fn from(k: &rookery_chat::TemplateCategory) -> Self {
        Self {
            name: k.name.to_owned(),
            channels: k.channels.iter().map(|c| (*c).to_owned()).collect(),
        }
    }
}

/// Eine Mitgliedschaft, wie sie die API zeigt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberBody {
    /// In welcher Gilde.
    pub guild_id: Snowflake,
    /// Welcher Nutzer.
    pub user_id: Snowflake,
    /// Beitritt in Millisekunden seit der Unix-Epoche.
    pub joined_at_ms: u64,
    /// Seine Rollen, **ohne** `@everyone`.
    ///
    /// Die Standardrolle ist implizit: jedes Mitglied hat sie, und darum
    /// steht sie nie in dieser Liste. Eine Liste, die sie manchmal traegt,
    /// waere genau die Mehrdeutigkeit, die ein Client nicht aufloesen kann —
    /// er wuesste nicht, ob sie fehlt oder nicht gilt.
    pub role_ids: Vec<Snowflake>,
}

impl MemberBody {
    /// Die Antwortform einer Mitgliedschaft samt ihren Rollen.
    #[must_use]
    pub fn new(m: &rookery_chat::GuildMember, role_ids: Vec<Snowflake>) -> Self {
        Self {
            guild_id: m.guild_id,
            user_id: m.user_id,
            joined_at_ms: m.joined_at_ms,
            role_ids,
        }
    }
}

/// Eine Rolle, wie sie die API zeigt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleBody {
    /// Snowflake, als Dezimalstring. Bei `@everyone` ist das die ID der
    /// Gilde.
    pub id: Snowflake,
    /// Zu welcher Gilde.
    pub guild_id: Snowflake,
    /// Angezeigter Name.
    pub name: String,
    /// `0xRRGGBB`. 0 heisst **keine** Farbe, nicht Schwarz.
    pub color: u32,
    /// Reihenfolge in der Liste. `@everyone` sitzt auf 0.
    pub position: i32,
    /// Die Rechte dieser Rolle, als Dezimalstring.
    pub permissions: Permissions,
    /// Zeitpunkt der Erstellung, aus der ID gelesen.
    pub created_at_ms: u64,
}

impl From<&rookery_chat::Role> for RoleBody {
    fn from(r: &rookery_chat::Role) -> Self {
        Self {
            id: r.id,
            guild_id: r.guild_id,
            name: r.name.clone(),
            color: r.color,
            position: r.position,
            permissions: r.permissions,
            created_at_ms: r.created_at_ms(),
        }
    }
}

/// Anfragekoerper von `POST /api/v1/guilds/{id}/roles`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRoleBody {
    /// Name der Rolle. `@everyone` ist nicht erlaubt.
    pub name: String,
    /// Farbe, `0xRRGGBB`; fehlt sie, hat die Rolle keine.
    #[serde(default)]
    pub color: u32,
    /// Die Rechte; fehlen sie, hat die Rolle keine.
    #[serde(default)]
    pub permissions: Option<Permissions>,
    /// Die Position; fehlt sie, sitzt die Rolle direkt ueber `@everyone`.
    #[serde(default)]
    pub position: Option<i32>,
}

/// Anfragekoerper von `PATCH /api/v1/guilds/{id}/roles/{role_id}`.
///
/// Jedes Feld ist einzeln auslassbar: `null` oder weggelassen heisst „nicht
/// angefasst". Ohne das muesste ein Client, der nur die Farbe aendert, den
/// Namen und die Rechte mitschicken — und ueberschriebe damit, was zwischen
/// seinem Laden und seinem Speichern jemand anders geaendert hat.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PatchRoleBody {
    /// Neuer Name.
    #[serde(default)]
    pub name: Option<String>,
    /// Neue Farbe, `0xRRGGBB`.
    #[serde(default)]
    pub color: Option<u32>,
    /// Neue Rechte, als Dezimalstring.
    #[serde(default)]
    pub permissions: Option<Permissions>,
    /// Neue Position.
    #[serde(default)]
    pub position: Option<i32>,
}

/// Ein Eintrag im Koerper von `PATCH /api/v1/guilds/{id}/roles`.
///
/// Die Umsortierung kommt als ganze Liste und nicht als einzelne
/// Verschiebung: einzeln waere es eine Folge von Zustaenden, in denen zwei
/// Rollen dieselbe Position haben.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RolePositionBody {
    /// Welche Rolle.
    pub id: Snowflake,
    /// Ihre neue Position.
    pub position: i32,
}

/// Eine Kanal-Ueberschreibung, wie sie die API zeigt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverwriteBody {
    /// In welchem Kanal.
    pub channel_id: Snowflake,
    /// `role` oder `member`.
    ///
    /// Ein Name und keine Zahl, wie bei [`ChannelBody::kind`] und aus
    /// demselben Grund: die Zahl ist die Drahtkodierung von Protobuf, nicht
    /// die der REST-API.
    pub kind: String,
    /// Die Rolle oder das Mitglied, fuer das sie gilt.
    pub target_id: Snowflake,
    /// Was sie ausdruecklich erlaubt, als Dezimalstring.
    pub allow: Permissions,
    /// Was sie ausdruecklich verbietet, als Dezimalstring.
    pub deny: Permissions,
}

impl From<&rookery_chat::Overwrite> for OverwriteBody {
    fn from(o: &rookery_chat::Overwrite) -> Self {
        Self {
            channel_id: o.channel_id,
            kind: o.kind.as_name().to_owned(),
            target_id: o.target_id,
            allow: o.allow,
            deny: o.deny,
        }
    }
}

/// Anfragekoerper von `PUT /api/v1/channels/{id}/permissions/{target_id}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PutOverwriteBody {
    /// `role` oder `member`. Noetig, weil `target_id` allein nicht sagt, in
    /// welcher Tabelle das Ziel steht.
    pub kind: String,
    /// Was erlaubt wird; fehlt es, ist die Menge leer.
    #[serde(default)]
    pub allow: Option<Permissions>,
    /// Was verboten wird; fehlt es, ist die Menge leer.
    #[serde(default)]
    pub deny: Option<Permissions>,
}

/// Der Abfrageparameter von
/// `DELETE /api/v1/channels/{id}/permissions/{target_id}`.
///
/// Die Art steht im Abfrageparameter und nicht im Koerper: ein `DELETE` mit
/// Koerper geht durch manche Vermittler nicht hindurch.
#[derive(Debug, Clone, Deserialize)]
pub struct OverwriteKindQuery {
    /// `role` oder `member`.
    pub kind: String,
}

/// Antwort von `GET /api/v1/guilds/{id}/permissions/@me`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionsBody {
    /// In welcher Gilde.
    pub guild_id: Snowflake,
    /// Die wirksamen Rechte auf Gildenebene, als Dezimalstring.
    pub permissions: Permissions,
    /// Die Namen derselben Menge, damit ein Client sie nicht selbst
    /// zerlegen muss.
    ///
    /// Zwei Formen derselben Sache, und das ist Absicht: die Bits sind die
    /// verbindliche Form, die Namen sind die lesbare — wer eine Oberflaeche
    /// baut, soll die Bitrechnung nicht nachbauen muessen, und wer ein Bit
    /// prueft, soll nicht an einer Zeichenkette haengen.
    pub names: Vec<String>,
}

/// Antwort von `GET /api/v1/guilds/{id}/roles/{role_id}/view`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleViewBody {
    /// Welche Rolle vorgeschaut wird.
    pub role_id: Snowflake,
    /// Ihre Rechte auf Gildenebene.
    pub permissions: Permissions,
    /// Ihre Rechte in **jedem** Kanal der Gilde. Die leere Menge heisst
    /// „sieht diesen Kanal nicht".
    pub channels: Vec<ChannelPermissionsBody>,
}

/// Die Rechte in **einem** Kanal.
///
/// Antwort von `GET /api/v1/channels/{id}/permissions/@me` und gleichzeitig
/// ein Eintrag in [`RoleViewBody::channels`]. Dieselbe Form fuer beides, weil
/// es dieselbe Auskunft ist — einmal fuer den Fragenden selbst, einmal fuer
/// eine Rolle in der Vorschau.
///
/// Die leere Menge heisst „sieht diesen Kanal nicht". Sie ist hier
/// ausdruecklich **kein** `404`: wer seine Oberflaeche einrichtet, will
/// „sichtbar, aber stummgeschaltet" von „gar nicht da" unterscheiden
/// koennen, und wer prueft, nimmt nicht diese Route, sondern die, die das
/// Recht braucht.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelPermissionsBody {
    /// Welcher Kanal.
    pub channel_id: Snowflake,
    /// Die wirksamen Rechte dort, als Dezimalstring.
    pub permissions: Permissions,
    /// Die Namen derselben Menge, aus demselben Grund wie bei
    /// [`PermissionsBody::names`].
    pub names: Vec<String>,
}

impl ChannelPermissionsBody {
    /// Baut die Antwort und leitet die Namen aus den Bits ab.
    ///
    /// Eine Funktion und nicht zwei Literale: die Namen sind die zweite Form
    /// derselben Menge, und zwei Stellen, die sie ableiten, sind eine
    /// Gelegenheit, dass sie es verschieden tun.
    #[must_use]
    pub fn new(channel_id: Snowflake, permissions: Permissions) -> Self {
        Self {
            channel_id,
            permissions,
            names: permissions
                .names()
                .into_iter()
                .map(ToOwned::to_owned)
                .collect(),
        }
    }
}

/// Ein Kanal, wie ihn die API zeigt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelBody {
    /// Snowflake, als Dezimalstring.
    pub id: Snowflake,
    /// Zu welcher Gilde.
    pub guild_id: Snowflake,
    /// Art des Kanals, klein geschrieben: `text`, `voice`, `category`.
    ///
    /// Ein Name und keine Zahl, anders als auf der Leitung und in der
    /// Datenbank: in einem JSON-Koerper ist `"kind": 0` nicht lesbar, und die
    /// Zahl ist die Drahtkodierung von Protobuf, nicht die der REST-API.
    pub kind: String,
    /// Angezeigter Name.
    pub name: String,
    /// Thema des Kanals.
    pub topic: String,
    /// Id der Elternkategorie, falls vorhanden.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<Snowflake>,
    /// Reihenfolge in der Liste, kleiner zuerst.
    pub position: i32,
    /// Zeitpunkt der Erstellung, aus der ID gelesen.
    pub created_at_ms: u64,
}

impl From<&rookery_chat::Channel> for ChannelBody {
    fn from(c: &rookery_chat::Channel) -> Self {
        Self {
            id: c.id,
            guild_id: c.guild_id,
            kind: c.kind.as_name().to_owned(),
            name: c.name.clone(),
            topic: c.topic.clone(),
            parent_id: c.parent_id,
            position: c.position,
            created_at_ms: c.created_at_ms(),
        }
    }
}

/// Eine Nachricht, wie sie die API zeigt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageBody {
    /// Snowflake, als Dezimalstring.
    pub id: Snowflake,
    /// In welchem Kanal.
    pub channel_id: Snowflake,
    /// Zu welcher Gilde.
    pub guild_id: Snowflake,
    /// Wer sie geschrieben hat.
    pub author_id: Snowflake,
    /// Der Text.
    pub content: String,
    /// Zeitpunkt des Absendens, aus der ID gelesen.
    pub created_at_ms: u64,
    /// Die Kennung des Clients, nur wenn er eine gesetzt hat.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nonce: Option<String>,
}

impl From<&rookery_chat::Message> for MessageBody {
    fn from(m: &rookery_chat::Message) -> Self {
        Self {
            id: m.id,
            channel_id: m.channel_id,
            guild_id: m.guild_id,
            author_id: m.author_id,
            content: m.content.clone(),
            created_at_ms: m.created_at_ms(),
            nonce: (!m.nonce.is_empty()).then(|| m.nonce.clone()),
        }
    }
}

/// Anfragekoerper von `POST /api/v1/guilds`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateGuildBody {
    /// Name der Gilde.
    pub name: String,
    /// Beschreibung der Gilde.
    #[serde(default)]
    pub description: String,
    /// Vorlage, die Kanaele anlegt (z. B. `leer`, `gemeinschaft`, `projekt`).
    /// Fehlend oder leer: ein Textkanal `allgemein`.
    #[serde(default)]
    pub template: Option<String>,
}

/// Anfragekoerper von `PATCH /api/v1/guilds/{id}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateGuildBody {
    /// Neuer Name der Gilde.
    #[serde(default)]
    pub name: String,
    /// Neue Beschreibung der Gilde.
    #[serde(default)]
    pub description: String,
}

/// Anfragekoerper von `PATCH /api/v1/channels/{id}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateChannelBody {
    /// Neuer Name des Kanals.
    #[serde(default)]
    pub name: String,
    /// Neues Thema des Kanals.
    #[serde(default)]
    pub topic: String,
    /// Neue Reihenfolge in der Liste.
    #[serde(default)]
    pub position: i32,
    /// Neue Elternkategorie, falls vorhanden.
    #[serde(default)]
    pub parent_id: Option<Snowflake>,
}

/// Anfragekoerper von `POST /api/v1/guilds/{id}/channels`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateChannelBody {
    /// Name des Kanals.
    pub name: String,
    /// Art des Kanals; fehlt sie, wird ein Textkanal angelegt.
    #[serde(default)]
    pub kind: Option<String>,
    /// Thema des Kanals.
    #[serde(default)]
    pub topic: String,
    /// Reihenfolge in der Liste.
    #[serde(default)]
    pub position: i32,
    /// Elternkategorie, falls vorhanden.
    #[serde(default)]
    pub parent_id: Option<Snowflake>,
}

/// Anfragekoerper von `POST /api/v1/channels/{id}/messages`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateMessageBody {
    /// Der Text.
    pub content: String,
    /// Kennung des Clients, damit ein wiederholter Aufruf nicht eine zweite
    /// Nachricht erzeugt.
    #[serde(default)]
    pub nonce: String,
}

/// Die Abfrageparameter von `GET /api/v1/channels/{id}/messages`.
///
/// Die IDs kommen als Dezimalstrings, wie ueberall in dieser API.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PageQuery {
    /// Nur Nachrichten aelter als diese ID.
    #[serde(default)]
    pub before: Option<Snowflake>,
    /// Nur Nachrichten neuer als diese ID.
    #[serde(default)]
    pub after: Option<Snowflake>,
    /// Wie viele hoechstens. Fehlt der Wert, gilt der Standard des Modells.
    #[serde(default)]
    pub limit: Option<u32>,
}

/// Anfragekoerper von `PATCH /api/v1/users/@me`.
#[derive(Debug, Clone, Deserialize)]
pub struct DisplayNameBody {
    /// Neuer Anzeigename. Leer heisst: den Nutzernamen anzeigen.
    pub display_name: String,
}

/// Anfragekoerper von `POST /api/v1/users/@me/password`.
#[derive(Debug, Clone, Deserialize)]
pub struct PasswordBody {
    /// Bisheriges Passwort.
    pub old_password: String,
    /// Neues Passwort.
    pub new_password: String,
}

/// Eine Sitzung, wie sie die Geraeteliste zeigt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionBody {
    /// Snowflake, als Dezimalstring.
    pub id: Snowflake,
    /// Erstellungszeitpunkt.
    pub created_at_ms: u64,
    /// Letzte Benutzung.
    pub last_used_ms: u64,
    /// Client (User-Agent).
    pub client: String,
    /// Ob dies die Sitzung ist, die die Anfrage gestellt hat.
    ///
    /// Der Name ist der des Protokolls, nicht ein deutscher mit `rename`
    /// darueber: in einem DTO ist der Feldname die Draht-API.
    pub is_current: bool,
}
