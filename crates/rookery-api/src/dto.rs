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
    /// Die Serverregeln. **Immer dabei; Leerstring heisst „keine".**
    ///
    /// Kein `skip_serializing_if`, und das ist die bewusste Abweichung von
    /// `icon` und `banner` zwei Felder darueber: dort heisst ein fehlendes
    /// Feld „kein Bild", also etwas, das kein moeglicher Wert sagen koennte
    /// — ein leerer Dateischluessel ist keine gueltige Form. Ein leerer Text
    /// ist eine gueltige Form und heisst genau „keine Regeln". Das Feld
    /// weglassen hiesse also, zwei Schreibweisen fuer eine Aussage zu
    /// liefern, und jede Lesestelle im Client muesste sie mit einem
    /// `?? ""` zusammenfalten. Dieselbe Wahl wie bei
    /// [`MessageBody::pinned`] und aus demselben Grund.
    pub rules: String,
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
            rules: g.rules.clone(),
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
    /// Bis wann dieses Mitglied stummgestellt ist, in Millisekunden seit der
    /// Unix-Epoche. **Fehlt**, wenn kein Timeout gesetzt ist.
    ///
    /// Ein fehlendes Feld und nicht die 0 des Drahts: dort ist die Null
    /// eindeutig, weil ein Timeout in der Vergangenheit nie gesetzt wird, in
    /// JSON saehe sie aber wie ein Zeitstempel aus — 1970. Dass das Feld
    /// fehlen darf, ist hier ausserdem nicht dieselbe Lage wie bei
    /// [`GuildBody::rules`]: „kein Timeout" ist kein moeglicher Zeitpunkt,
    /// und es gibt damit nur **eine** Schreibweise dafuer.
    ///
    /// Der Wert ist der gesetzte Zeitpunkt und nicht „laeuft gerade": ein
    /// abgelaufener Timeout steht hier noch, bis ihn jemand ueberschreibt.
    /// Den Vergleich mit der Uhr macht der Server auf dem Schreibpfad
    /// (`rookery_chat::permissions::effective`), und ein Client, der eine
    /// Restdauer anzeigt, braucht genau diesen Zeitpunkt. Eine zweite,
    /// gerechnete Angabe `timed_out: bool` waere im Augenblick des Lesens
    /// richtig und eine Minute spaeter falsch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_until_ms: Option<u64>,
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
            timeout_until_ms: m.timeout_until_ms,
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
    /// Zu welcher Gilde. **Fehlt**, wenn der Kanal keinen Server hat.
    ///
    /// Kein `"guild_id": "0"` wie auf dem Draht: dort ist die Null
    /// eindeutig, weil eine Snowflake nie 0 ist, in JSON saehe sie aber wie
    /// eine gueltige ID aus — ein Client, der nicht nachdenkt, sortierte den
    /// Kanal unter den Server mit der ID 0. Ein fehlendes Feld zwingt
    /// TypeScript zur Fallunterscheidung.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guild_id: Option<Snowflake>,
    /// Art des Kanals, klein geschrieben: `text`, `dm`, `voice`,
    /// `group_dm`, `category`.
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
    /// Die Teilnehmer eines Kanals ohne Server; bei einem Server-Kanal leer.
    ///
    /// Der Name ist der der Draht-API und nicht `teilnehmer`: in einem DTO
    /// ist der Feldname die Schnittstelle, und sie traegt die Begriffe des
    /// Protokolls.
    #[serde(default)]
    pub recipient_ids: Vec<Snowflake>,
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
            recipient_ids: c.recipients.clone(),
        }
    }
}

/// Ein Anhang an einer Nachricht, wie ihn die API zeigt.
///
/// **Keine fertige Adresse**, sondern der Dateischluessel — genau wie
/// [`GuildBody::icon`] und aus einem Grund mehr: ein Anhang ist privat und
/// wird nur unter einer kurzlebig signierten Adresse ausgeliefert. Eine
/// Adresse in dieser Antwort waere abgelaufen, sobald der Client die
/// Nachricht aus seinem Zwischenspeicher wieder anzeigt. Der Client baut sie
/// aus dem Schluessel, wie er es beim Serverlogo tut.
///
/// Was hier **fehlt** und in `rookery.v1.Attachment` Feldnummern hat:
/// `width`, `height`, `duration_ms`, `blurhash`, `waveform`. Jedes davon
/// braeuchte einen Dekoder im Annahmepfad, und den gibt es nicht; die
/// Begruendung steht an `rookery_chat::Attachment`. Ein Feld, das die API
/// mit 0 fuellen wuerde, waere eine Zusage, die niemand einloest — und eine
/// Oberflaeche, die darauf ein Layout baut, zeichnet dann jedes Bild in der
/// falschen Groesse.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentBody {
    /// Snowflake, als Dezimalstring.
    pub id: Snowflake,
    /// Der Dateischluessel: der SHA-256 des Inhalts, hexadezimal und klein.
    pub file_key: String,
    /// Der Name, den der Hochladende mitgeschickt hat.
    pub filename: String,
    /// Der **erkannte** Medientyp, nie der behauptete.
    pub content_type: String,
    /// Die Groesse in Bytes.
    ///
    /// Als Zahl und nicht als Dezimalstring, anders als eine Snowflake: die
    /// Grenze liegt bei 25 MiB, und das passt mit grossem Abstand in die
    /// 2^53 einer JavaScript-Zahl. Die Regel „IDs sind Strings" gilt fuer
    /// IDs, weil die bis 2^64 gehen.
    pub size: u64,
}

impl From<&rookery_chat::Attachment> for AttachmentBody {
    fn from(a: &rookery_chat::Attachment) -> Self {
        Self {
            id: a.id,
            file_key: a.file_key.as_str().to_owned(),
            filename: a.filename.clone(),
            content_type: a.content_type.clone(),
            size: a.size,
        }
    }
}

/// Die kurzlebig signierte Adresse eines Anhangs.
///
/// Zwei Felder und nicht nur die Adresse: der Client muss wissen, **wann**
/// sie ablaeuft, ohne `exp` aus der Zeichenkette zu zerlegen. Tut er das
/// selbst, steht das Format der Adresse an zwei Stellen, und eine davon
/// stimmt nach der ersten Aenderung nicht mehr.
///
/// Der Ablauf als Zahl und nicht als Dezimalstring: es ist eine Zeit in
/// Millisekunden, keine Snowflake — die Regel „IDs sind Strings" gilt fuer
/// IDs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentUrlBody {
    /// Die vollstaendige Adresse samt `exp` und `sig`, relativ zur Wurzel
    /// der API (`/api/v1/files/…`).
    ///
    /// Relativ und nicht absolut: der Server kennt seinen von aussen
    /// sichtbaren Namen nicht verlaesslich — hinter einem Lastverteiler
    /// steht im `Host`-Kopf, was der Client geschickt hat, und das darauf
    /// zu bauen hiesse, eine Adresse aus einer Nutzereingabe zu bilden. Der
    /// Client haengt seine Basis davor, wie er es bei jedem anderen Weg
    /// tut.
    pub url: String,
    /// Wann die Adresse ablaeuft, in Millisekunden seit der Unix-Epoche.
    pub expires_at_ms: u64,
}

/// Eine Nachricht, wie sie die API zeigt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageBody {
    /// Snowflake, als Dezimalstring.
    pub id: Snowflake,
    /// In welchem Kanal.
    pub channel_id: Snowflake,
    /// Zu welcher Gilde. **Fehlt**, wenn der Kanal keinen Server hat — aus
    /// demselben Grund wie bei [`ChannelBody::guild_id`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guild_id: Option<Snowflake>,
    /// Wer sie geschrieben hat.
    pub author_id: Snowflake,
    /// Der Text.
    pub content: String,
    /// Zeitpunkt des Absendens, aus der ID gelesen.
    pub created_at_ms: u64,
    /// Die Kennung des Clients, nur wenn er eine gesetzt hat.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nonce: Option<String>,
    /// Die erwaehnten Nutzer, je als Dezimalstring, in der Reihenfolge ihres
    /// Auftretens im Text und ohne Doppelte.
    ///
    /// **Immer da, notfalls leer** — und nicht wie `nonce` weggelassen, wenn
    /// nichts drinsteht. Bei `nonce` ist das Fehlen die Aussage „der Client
    /// hat keine gesetzt"; hier waere es dieselbe Aussage wie `[]`, also
    /// zwei Formen fuer eine Sache. Dass eine leere Liste da ist und nicht
    /// `null`, erspart jedem Leser das `?? []`.
    ///
    /// Der Name ist der der Draht-API (`mentions`) und nicht
    /// `mention_ids`: in einem DTO ist der Feldname die Schnittstelle.
    ///
    /// Was hier **fehlt**: die Nutzer selbst, also Name und Anzeigename. Aus
    /// demselben Grund, aus dem [`RelationshipBody`] sie nicht traegt — eine
    /// zweite Quelle fuer dieselbe Tatsache. Ob die ID ueberhaupt zu einem
    /// Nutzer gehoert, ist ausserdem nicht geprueft; die Begruendung steht
    /// an `rookery_chat::mentions_in`.
    #[serde(default)]
    pub mentions: Vec<Snowflake>,
    /// Ob die Nachricht in ihrem Kanal angepinnt ist.
    ///
    /// **Immer da, auch wenn `false`.** Das ist die Entscheidung gegen
    /// `skip_serializing_if`, und sie geht anders aus als bei `guild_id`
    /// und `nonce`: bei denen bedeutet das Fehlen etwas anderes als jeder
    /// moegliche Wert („kein Server", „keine Kennung"), hier bedeutet es
    /// genau `false`. Ein weggelassenes Feld waere im erzeugten
    /// TypeScript-Typ `boolean | undefined`, und jede Lesestelle traege ein
    /// `?? false` — fuer eine Ersparnis von rund zwanzig Byte in einer
    /// Antwort, die der Nachrichtentext beherrscht.
    ///
    /// Auf dem Draht steht derselbe Pin als Bit `MESSAGE_FLAG_PINNED` in
    /// `rookery.v1.Message.flags`. Hier ein eigenes Feld und keine
    /// Bitmaske: eine Zahl, aus der ein JSON-Leser Bits holen muss, ist
    /// keine REST-API — dieselbe Entscheidung wie bei
    /// [`ChannelBody::kind`], das auf dem Draht eine Zahl ist und hier ein
    /// Name.
    #[serde(default)]
    pub pinned: bool,
    /// Die Anhaenge, in der Reihenfolge, in der sie hochgeladen wurden.
    ///
    /// **Immer da, notfalls leer**, aus demselben Grund wie bei
    /// [`MessageBody::mentions`]: ein weggelassenes Feld waere im erzeugten
    /// TypeScript-Typ `AttachmentBody[] | undefined`, und jede Lesestelle
    /// traege ein `?? []`.
    #[serde(default)]
    pub attachments: Vec<AttachmentBody>,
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
            mentions: m.mentions.clone(),
            pinned: m.pinned,
            attachments: m.attachments.iter().map(AttachmentBody::from).collect(),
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

/// Anfragekoerper von `PUT /api/v1/guilds/{id}/owner`.
///
/// Ein eigener Koerper und kein Feld in [`UpdateGuildBody`]: dort liegen die
/// Angaben, die jeder mit `MANAGE_GUILD` aendern darf, und die Uebergabe
/// darf **nur** der Inhaber. Ein `owner_id` neben `name` waere ein Koerper,
/// in dem zwei verschiedene Pruefungen nebeneinander stehen — und ein
/// Client, der den Server umbenennt und das Feld mitschickt, verschenkte ihn
/// dabei.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferOwnershipBody {
    /// Der neue Inhaber. Muss Mitglied sein.
    pub user_id: Snowflake,
}

/// Anfragekoerper von `PUT /api/v1/guilds/{id}/rules`.
///
/// Kein `#[serde(default)]`, anders als bei den Feldern von
/// [`UpdateGuildBody`]: ein leerer Koerper `{}` hiesse hier „schaffe die
/// Regeln ab", und das soll niemand aus Versehen tun. Wer sie abschaffen
/// will, schickt den Leerstring — das ist dieselbe Aussage, nur
/// ausgesprochen.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuildRulesBody {
    /// Der neue Regeltext. Der Leerstring schafft die Regeln ab.
    pub rules: String,
}

/// Anfragekoerper von `PUT /api/v1/guilds/{id}/members/{user_id}/timeout`.
///
/// Ein **Zeitpunkt** und keine Dauer, und das ist die Entscheidung: eine
/// Dauer muesste der Server auf seine eigene Uhr beziehen, und zwischen dem
/// Klick und der Anfrage liegt eine unbekannte Zeit. Der Client rechnet die
/// Auswahl („eine Stunde") in einen Zeitpunkt um und sieht damit selbst,
/// worauf er sich festlegt. Dass der Zeitpunkt nicht in der Vergangenheit
/// und nicht beliebig weit in der Zukunft liegen darf, prueft der Dienst.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct TimeoutBody {
    /// Bis wann, in Millisekunden seit der Unix-Epoche.
    pub until_ms: u64,
}

/// Eine Sperre, wie sie die API zeigt.
///
/// Was hier **fehlt**, ist der Nutzer selbst — Name und Anzeigename. Aus
/// demselben Grund wie bei [`RelationshipBody`]: eine zweite Quelle fuer
/// dieselbe Tatsache. Die Oberflaeche laedt die Nutzer, die sie anzeigt,
/// ueber `GET /api/v1/users/{user_id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BanBody {
    /// In welchem Server.
    pub guild_id: Snowflake,
    /// Wer gesperrt ist.
    pub user_id: Snowflake,
    /// Wer gesperrt hat.
    ///
    /// Die Ban-Liste ist der einzige Ort, an dem eine Verwaltungsmassnahme
    /// dieses Systems ihren Urheber nennt — ein Audit-Log gibt es nicht. Die
    /// Begruendung steht an `rookery_chat::Ban::banned_by`.
    pub banned_by: Snowflake,
    /// Der Grund. Leerstring heisst: keiner angegeben.
    pub reason: String,
    /// Wann gesperrt wurde, in Millisekunden seit der Unix-Epoche.
    ///
    /// Ein eigenes Feld und nicht aus einer ID gelesen: eine Sperre hat
    /// keine eigene Snowflake, sie **ist** das Paar aus Server und Nutzer.
    pub created_at_ms: u64,
}

impl From<&rookery_chat::Ban> for BanBody {
    fn from(b: &rookery_chat::Ban) -> Self {
        Self {
            guild_id: b.guild_id,
            user_id: b.user_id,
            banned_by: b.banned_by,
            reason: b.reason.clone(),
            created_at_ms: b.created_at_ms,
        }
    }
}

/// Anfragekoerper von `PUT /api/v1/guilds/{id}/bans/{user_id}`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CreateBanBody {
    /// Der Grund; fehlt er, ist keiner angegeben.
    ///
    /// `#[serde(default)]`, weil ein Grund wirklich fehlen darf: wer
    /// aussperrt, muss sich nicht erklaeren, und ein Pflichtfeld erzwaenge
    /// nur Leerzeichen. Ein eigener Typ fuer die Eingabe und nicht
    /// [`BanBody`]: dort stehen `guild_id`, `user_id` und `banned_by`, und
    /// alle drei weiss der Server besser als der Aufrufer — zwei aus dem
    /// Pfad, einen aus dem Token. Ein Koerper, der sie traegt, waere die
    /// Einladung, eine Sperre im Namen eines anderen zu setzen.
    #[serde(default)]
    pub reason: String,
}

/// Ein Einladungslink, wie ihn die API zeigt.
///
/// **Zwei Konventionen fuer „keine Grenze" in einem Typ**, und die verlangen
/// die Typen: bei `max_uses` heisst eine 0 unbegrenzt, denn eine Einladung
/// mit null erlaubten Verwendungen gibt es nicht, also ist die 0 dort frei.
/// Bei `expires_at_ms` heisst `null` „laeuft nie ab", denn ein Zeitpunkt
/// „nie" ist kein Zahlenwert — ein Datum weit in der Zukunft waere eine
/// Luege im Wert. Die ausfuehrliche Begruendung steht an
/// `rookery_chat::Invite`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteBody {
    /// Der Code, wie er in der Adresse steht. **Keine Snowflake** — die
    /// Begruendung steht an `rookery_chat::model::invite_code`.
    pub code: String,
    /// In welchen Server er fuehrt.
    pub guild_id: Snowflake,
    /// Wer ihn erzeugt hat.
    pub inviter_id: Snowflake,
    /// Wie viele Verwendungen erlaubt sind. **0 heisst unbegrenzt.**
    pub max_uses: u32,
    /// Wie viele Verwendungen verbraucht sind.
    pub uses: u32,
    /// Wann er ablaeuft. **`null` heisst: laeuft nie ab.**
    ///
    /// Kein `skip_serializing_if`: das `null` ist hier die Aussage und darf
    /// nicht zu einem fehlenden Feld werden, sonst gaebe es zwei
    /// Schreibweisen fuer „laeuft nie ab".
    pub expires_at_ms: Option<u64>,
    /// Wann er erzeugt wurde, in Millisekunden seit der Unix-Epoche.
    pub created_at_ms: u64,
}

impl From<&rookery_chat::Invite> for InviteBody {
    fn from(i: &rookery_chat::Invite) -> Self {
        Self {
            code: i.code.clone(),
            guild_id: i.guild_id,
            inviter_id: i.inviter_id,
            max_uses: i.max_uses,
            uses: i.uses,
            expires_at_ms: i.expires_at_ms,
            created_at_ms: i.created_at_ms,
        }
    }
}

/// Anfragekoerper von `POST /api/v1/guilds/{id}/invites`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct CreateInviteBody {
    /// Wie viele Verwendungen erlaubt sein sollen. **0 heisst unbegrenzt**,
    /// und das ist auch der Standard.
    #[serde(default)]
    pub max_uses: u32,
    /// Wie lange der Link gelten soll, in Sekunden. **0 heisst: laeuft nie
    /// ab**, und das ist auch der Standard.
    ///
    /// Eine **Dauer** und kein Zeitpunkt, anders als bei [`TimeoutBody`]:
    /// dort nennt ein Moderator das Ende einer Massnahme, hier waehlt
    /// jemand aus einer Liste von Dauern („ein Tag"). Dass der Server den
    /// Zeitpunkt daraus rechnet, ist hier richtig — eine Sekunde Abweichung
    /// macht bei einem Einladungslink keinen Unterschied, bei einem Timeout
    /// faellt sie auf.
    ///
    /// Beide Felder mit `#[serde(default)]`, denn ein leerer Koerper `{}`
    /// ist die haeufigste Anfrage: ein unbegrenzter Link. Dass die Null in
    /// beiden Feldern „keine Grenze" heisst, obwohl die eine ein Zaehler
    /// und die andere eine Dauer ist, ist derselbe Zufall wie bei
    /// [`InviteBody::max_uses`] — eine Einladung mit null Verwendungen und
    /// eine mit null Sekunden Gueltigkeit gibt es beide nicht.
    #[serde(default)]
    pub max_age_s: u64,
}

/// Der Server, wie ihn ein Eingeladener **vor** dem Beitritt sieht.
///
/// Ein eigener, knapper Typ und ausdruecklich **nicht** [`GuildBody`]. Dort
/// stehen `owner_id` und `banner`, und beides gehoert dem, der drin ist: wer
/// den Server verwaltet, ist eine Auskunft ueber seine Mitglieder, und das
/// Banner ist Teil seiner Innenausstattung. Hier stehen genau die fuenf
/// Angaben, auf die jemand ein Recht hat, der noch nicht Mitglied ist.
///
/// Einen `GuildBody` mit dem Hinweis, der Aufrufer moege zwei Felder
/// weglassen, gibt es nicht und darf es nicht geben — wer die ganze Form
/// herausgibt, hat sie herausgegeben. Derselbe Zuschnitt steht im Dienst an
/// `rookery_chat::InvitePreview`; dass er hier ein zweites Mal steht, ist
/// kein Doppel: dort ist es der Typ des Dienstes, hier die Drahtform.
///
/// Was auch hier **fehlt**: die Mitgliederzahl und die Kanalliste. Auf
/// beides hat ein Fremder kein Recht, und eine Zahl, die nur ungefaehr
/// stimmt, waere eine Zusage ohne Deckung.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteGuildBody {
    /// Snowflake, als Dezimalstring.
    pub id: Snowflake,
    /// Angezeigter Name.
    pub name: String,
    /// Beschreibung; Leerstring heisst keine.
    pub description: String,
    /// Der Schluessel des Serverlogos, nur wenn eines gesetzt ist. Wie
    /// [`GuildBody::icon`] — und ohne Signatur erreichbar, damit eine
    /// Beitrittsseite es anzeigen kann.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Die Serverregeln. Immer dabei, wie bei [`GuildBody::rules`].
    ///
    /// Sie stehen **hier** und nicht erst hinter dem Beitritt: sind sie
    /// gesetzt, verlangt `POST /api/v1/invites/{code}` ihre Annahme, und
    /// eine Zustimmung zu einem Text, den man nicht lesen kann, ist keine.
    pub rules: String,
}

/// Antwort von `GET /api/v1/invites/{code}`.
///
/// Verschachtelt und nicht flach wie `rookery_chat::InvitePreview`, und das
/// ist der Unterschied zwischen einem Dienstyp mit einem Aufrufer und einer
/// Drahtform mit vielen: ein Client fuehrt Server in seinem Zustand, und
/// `preview.guild` laesst sich dort ablegen, waehrend fuenf lose Felder erst
/// zusammengesetzt werden muessten.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvitePreviewBody {
    /// Der Code, mit dem gefragt wurde. Steht in der Antwort, damit ein
    /// Client, der mehrere Vorschauen haelt, sie auseinanderhaelt.
    pub code: String,
    /// Der Server, knapp zugeschnitten.
    pub guild: InviteGuildBody,
    /// Wie viele Verwendungen verbraucht sind.
    pub uses: u32,
    /// Wie viele erlaubt sind. **0 heisst unbegrenzt.**
    pub max_uses: u32,
    /// Wann die Einladung ablaeuft. **`null` heisst: laeuft nie ab.**
    pub expires_at_ms: Option<u64>,
}

impl From<&rookery_chat::InvitePreview> for InvitePreviewBody {
    fn from(p: &rookery_chat::InvitePreview) -> Self {
        Self {
            code: p.invite.code.clone(),
            guild: InviteGuildBody {
                id: p.guild_id,
                name: p.name.clone(),
                description: p.description.clone(),
                icon: p.icon.as_ref().map(|k| k.as_str().to_owned()),
                rules: p.rules.clone(),
            },
            uses: p.invite.uses,
            max_uses: p.invite.max_uses,
            expires_at_ms: p.invite.expires_at_ms,
        }
    }
}

/// Anfragekoerper von `POST /api/v1/invites/{code}`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct RedeemInviteBody {
    /// Ob der Beitretende die Serverregeln angenommen hat.
    ///
    /// `#[serde(default)]`, also `false`, wenn das Feld fehlt — **ein
    /// fehlender Haken ist kein angenommener Haken.** Das ist der Grund, aus
    /// dem hier kein `Option<bool>` steht: ein `None` muesste jede
    /// Lesestelle erst auf `false` abbilden, und wer das einmal vergisst,
    /// hat die Annahme stillschweigend erteilt.
    ///
    /// Hat der Server keine Regeln, hat das Feld keine Wirkung. Hat er
    /// welche und fehlt es, antwortet der Dienst mit `400` und dem Feldnamen
    /// — damit ein Client sie zeigen und erneut fragen kann.
    #[serde(default)]
    pub rules_accepted: bool,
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

/// Ein Eintrag im Koerper von `PATCH /api/v1/guilds/{id}/channels`.
///
/// Die Umsortierung kommt als ganze Liste und nicht als einzelne
/// Verschiebung, genau wie bei [`RolePositionBody`]: einzeln waere es eine
/// Folge von Zustaenden, in denen zwei Kanaele dieselbe Stelle
/// beanspruchen.
///
/// **`parent_id` muss dastehen und darf `null` sein.** Das ist der
/// Unterschied zwischen einer Aenderung und einer Anordnung: ein Eintrag
/// dieser Liste sagt vollstaendig, wo der Kanal danach steht. Duerfte das
/// Feld fehlen, hiesse „fehlt" dasselbe wie `null`, und ein Client, der nur
/// `position` schickt, zoege seine Kanaele aus ihren Kategorien heraus,
/// ohne dass es an der Anfrage zu sehen waere.
///
/// Das Pflichtfeld kostet die Umschreibung [`pflicht_option`]: serde
/// behandelt ein `Option<T>` von sich aus als auslassbar, auch ohne
/// `#[serde(default)]`, und genau diese Bequemlichkeit ist hier die Falle.
///
/// Der dritte Weg — `Option<Option<Snowflake>>`, um „weggelassen" von
/// `null` zu unterscheiden — ist verworfen: er fuehrt drei Zustaende ein,
/// die eine Anordnung nicht hat.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelPositionBody {
    /// Welcher Kanal.
    pub id: Snowflake,
    /// Seine neue Stelle in der Liste, kleiner zuerst.
    pub position: i32,
    /// Seine Kategorie danach. `null` heisst: in keiner.
    #[serde(deserialize_with = "pflicht_option")]
    pub parent_id: Option<Snowflake>,
}

/// Liest ein `Option<Snowflake>`, das **dastehen** muss.
///
/// serde macht aus einem `Option<T>` im Ableiten von sich aus ein
/// auslassbares Feld. Das ist fast immer bequem und an
/// [`ChannelPositionBody::parent_id`] falsch: dort ist „fehlt" keine
/// Aussage, und sie stillschweigend als `null` zu lesen hiesse, einen Kanal
/// aus seiner Kategorie zu ziehen, weil ein Feld vergessen wurde. Ein
/// eigenes `deserialize_with` hebt die Vorgabe auf — ohne `default` daneben
/// verlangt serde das Feld.
fn pflicht_option<'de, D>(d: D) -> Result<Option<Snowflake>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<Snowflake>::deserialize(d)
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

/// Eine Beziehung, wie sie die API zeigt.
///
/// Immer aus Sicht des Anfragenden: `user_id` ist er selbst, `other_id` der
/// andere, und `state` ist **seine** Sicht. Eine Beziehung sind zwei Zeilen,
/// eine je Richtung, und dies ist seine.
///
/// Was hier ausdruecklich **fehlt**, ist der Anzeigename des anderen. Den
/// gibt `GET /api/v1/users/{user_id}`, und ihn hier ein zweites Mal zu
/// serialisieren waere eine zweite Quelle fuer dieselbe Tatsache — mit der
/// Folge, dass eine Namensaenderung in der Freundesliste anders aussieht als
/// im Profil. Die Oberflaeche laedt die Nutzer, die sie anzeigt, und haelt
/// sie an **einer** Stelle in ihrem Zustand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationshipBody {
    /// Wem die Zeile gehoert — der Anfragende selbst. Als Dezimalstring.
    pub user_id: Snowflake,
    /// Der andere. Als Dezimalstring.
    pub other_id: Snowflake,
    /// Der Zustand, klein geschrieben: `pending_outgoing`,
    /// `pending_incoming`, `friend`, `blocked`.
    ///
    /// Ein Name und keine Zahl, aus demselben Grund wie bei
    /// [`ChannelBody::kind`]: die Zahl ist die Drahtkodierung von Protobuf
    /// und die der Spalte, nicht die der REST-API.
    pub state: String,
    /// Entstehung in Millisekunden seit der Unix-Epoche.
    ///
    /// Ein eigenes Feld und nicht aus der ID gelesen: eine Beziehung hat
    /// keine eigene ID, sie ist das Paar.
    pub created_at_ms: u64,
}

impl From<&rookery_chat::Relationship> for RelationshipBody {
    fn from(r: &rookery_chat::Relationship) -> Self {
        Self {
            user_id: r.user_id,
            other_id: r.other_id,
            state: r.state.as_name().to_owned(),
            created_at_ms: r.created_at_ms,
        }
    }
}

/// Anfragekoerper von `POST /api/v1/users/@me/relationships`.
///
/// Ein **exakter** Benutzername und keine ID: wer jemanden anfragen will,
/// kennt seinen Namen. Es gibt dazu ausdruecklich keine Suchroute — siehe
/// den Kommentar am Handler.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRelationshipBody {
    /// Der exakte Benutzername des anderen.
    pub username: String,
}

/// Anfragekoerper von `POST /api/v1/users/@me/channels`.
///
/// **Ein** DTO fuer beide Faelle, mit `Option`-Feldern, und der Handler
/// verzweigt: `{"recipient_id": "…"}` ist der 1:1-Kanal,
/// `{"recipient_ids": ["…", "…"], "name": "…"}` die Gruppe. Genau **eines**
/// von beidem muss gesetzt sein; sonst gibt es [`rookery_core::Error`] mit
/// dem Feldnamen.
///
/// Warum eine Route und nicht zwei: es ist dieselbe Sache mit einer anderen
/// Zahl von Teilnehmern. Zwei Routen waeren zwei Namen fuer einen Vorgang,
/// und die Grenze zwischen ihnen laege genau dort, wo dieser Dienst sie
/// ohnehin verschiebt — mit **einem** anderen in `recipient_ids` entsteht
/// kein Gruppenkanal, sondern der 1:1-Kanal, weil ein Gruppenkanal mit zwei
/// Teilnehmern ein zweiter Verlauf neben dem ersten waere. Discord macht es
/// aus demselben Grund mit einer Route.
///
/// Das zweite Feld heisst `recipient_ids` und nicht `recipient_id` mit
/// einer Liste darin: ein Feld, das einmal eine ID und einmal eine Liste
/// traegt, muesste jeder Leser erst auf seinen Typ pruefen, und ein Client,
/// der die Liste vergisst, legte stillschweigend den falschen Kanal an.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CreateDmChannelBody {
    /// Der andere Teilnehmer eines 1:1-Kanals, als Dezimalstring.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient_id: Option<Snowflake>,
    /// Die anderen Teilnehmer eines Gruppenkanals, je als Dezimalstring.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipient_ids: Option<Vec<Snowflake>>,
    /// Der Name des Gruppenkanals. Leer ist erlaubt und heisst: der Client
    /// baut die Beschriftung aus den Teilnehmern. Bei einem 1:1-Kanal hat
    /// das Feld keine Wirkung — der hat keinen Namen.
    #[serde(default)]
    pub name: String,
}

/// Die persoenlichen Einstellungen eines Nutzers zu **einem** Kanal.
///
/// Die Antwort von `PUT /api/v1/channels/{channel_id}/settings`: was nach dem
/// Aufruf gilt. Der Nutzer steht nicht darin — es ist der Anfragende, und
/// ihm seine eigene ID zurueckzuschicken sagt ihm nichts; dieselbe
/// Entscheidung wie auf dem Draht an `rookery.v1.ChannelSettingsUpdate`.
///
/// `GET /api/v1/users/@me/channel-settings` antwortet **nicht** mit einer
/// Liste davon, und das ist bewusst: dort sind nur die stummen Kanaele
/// gespeichert, `muted` waere also in jeder Zeile `true` — ein Feld, das
/// immer dasselbe sagt, ist schlechter als keines. Die Route gibt darum eine
/// Liste von IDs. Zwei Formen fuer zwei Fragen: „was gilt hier jetzt" gegen
/// „welche Kanaele sind stumm".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelSettingsBody {
    /// Fuer welchen Kanal, als Dezimalstring.
    pub channel_id: Snowflake,
    /// Ob der Kanal fuer den Anfragenden stummgeschaltet ist.
    ///
    /// Was das heute bewirkt, und was nicht, steht an
    /// `rookery_chat::Chat::set_channel_muted`: es ist eine gespeicherte
    /// Einstellung und sonst nichts — es gibt serverseitig keine
    /// Benachrichtigung, die sie unterdruecken koennte.
    pub muted: bool,
}

impl From<&rookery_chat::ChannelSettings> for ChannelSettingsBody {
    fn from(s: &rookery_chat::ChannelSettings) -> Self {
        Self {
            channel_id: s.channel_id,
            muted: s.muted,
        }
    }
}

/// Anfragekoerper von `PUT /api/v1/channels/{channel_id}/settings`.
///
/// Ein Feld, und kein `Option<bool>` mit „fehlt heisst: nicht aendern": bei
/// genau einer Einstellung waere der leere Koerper ein Aufruf, der nichts
/// tut, und `PUT` sagt ohnehin „so soll es danach sein" und nicht „aendere
/// das hier". Kommt eine zweite Einstellung dazu, wird daraus ein `PATCH`
/// mit `Option`-Feldern — und das ist dann eine sichtbare Aenderung der
/// Route und kein stilles Umdeuten dieser.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct UpdateChannelSettingsBody {
    /// Ob der Kanal stummgeschaltet sein soll.
    pub muted: bool,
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
