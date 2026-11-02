//! Gilde, Mitgliedschaft, Kanal, Nachricht, Rolle — und die Pruefung der
//! Eingaben.

use rookery_core::Error;
use rookery_files::FileKey;
use rookery_id::Snowflake;

use crate::permissions::Permissions;

/// Kuerzester erlaubter Gildenname.
pub const GUILD_NAME_MIN: usize = 2;
/// Laengster erlaubter Gildenname.
pub const GUILD_NAME_MAX: usize = 100;
/// Laengster erlaubter Text einer Gildenbeschreibung.
pub const GUILD_DESCRIPTION_MAX: usize = 1000;
/// Kuerzester erlaubter Kanalname.
pub const CHANNEL_NAME_MIN: usize = 1;
/// Laengster erlaubter Kanalname.
pub const CHANNEL_NAME_MAX: usize = 100;
/// Laengster erlaubter Text eines Kanal-Themas.
pub const CHANNEL_TOPIC_MAX: usize = 1024;
/// Laengster erlaubter Nachrichtentext, in Zeichen.
pub const CONTENT_MAX: usize = 4000;
/// Laengste erlaubte Client-Kennung einer Nachricht.
pub const NONCE_MAX: usize = 64;
/// Kuerzester erlaubter Rollenname.
pub const ROLE_NAME_MIN: usize = 1;
/// Laengster erlaubter Rollenname.
pub const ROLE_NAME_MAX: usize = 100;
/// Groesster erlaubter Farbwert: `0xRRGGBB`.
pub const COLOR_MAX: u32 = 0x00FF_FFFF;
/// Name der Standardrolle. Nicht aenderbar.
pub const EVERYONE_NAME: &str = "@everyone";

/// Wie viele Nachrichten eine Seite liefert, wenn der Client nichts sagt.
pub const PAGE_LIMIT_DEFAULT: u32 = 50;
/// Wie viele Nachrichten eine Seite hoechstens liefert.
pub const PAGE_LIMIT_MAX: u32 = 100;

/// Eine Gilde: der Behaelter fuer Kanaele und Mitglieder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Guild {
    /// Snowflake, enthaelt den Zeitpunkt der Gruendung.
    pub id: Snowflake,
    /// Angezeigter Name, nicht eindeutig.
    pub name: String,
    /// Wer die Gilde angelegt hat. Darf alles, und zwar an der Auswertung
    /// vorbei: `effective` gibt dem Eigentuemer alle Rechte, bevor eine
    /// Rolle oder eine Ueberschreibung gelesen wird. Sonst koennte er sich
    /// mit einer Ueberschreibung aus seiner eigenen Gilde aussperren.
    pub owner_id: Snowflake,
    /// Beschreibung der Gilde, frei formatiert.
    pub description: String,
    /// Das Serverlogo, falls eines gesetzt ist: der Schluessel der Datei.
    ///
    /// Der echte Typ und nicht `Option<String>`. Ein Schluessel kommt aus
    /// einem URL-Pfad, und [`FileKey`] ist der einzige Weg dorthin, der
    /// durch eine Pruefung fuehrt — mit einer Zeichenkette koennte an
    /// irgendeiner Stelle `../../etc/passwd` im Modell landen.
    pub icon: Option<FileKey>,
    /// Das Serverbanner, falls eines gesetzt ist. Wie [`Guild::icon`].
    pub banner: Option<FileKey>,
}

impl Guild {
    /// Zeitpunkt der Gruendung, aus der Snowflake gelesen.
    #[must_use]
    pub const fn created_at_ms(&self) -> u64 {
        self.id.timestamp_ms()
    }
}

/// Die Mitgliedschaft eines Nutzers in einer Gilde.
///
/// Eine Mitgliedschaft hat keine eigene Snowflake: sie **ist** das Paar aus
/// Gilde und Nutzer. Darum ist der Beitrittszeitpunkt hier ein eigenes Feld
/// und nicht, wie sonst, aus einer ID gelesen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuildMember {
    /// Zu welcher Gilde.
    pub guild_id: Snowflake,
    /// Welcher Nutzer.
    pub user_id: Snowflake,
    /// Beitritt in Millisekunden seit der Unix-Epoche.
    pub joined_at_ms: u64,
}

/// Art eines Kanals.
///
/// Die Zahlen hinter [`ChannelKind::as_db`] sind die des Datenmodells in
/// `rookery-docs` und gleichzeitig die Drahtkodierung von
/// `rookery.v1.ChannelKind`. Sie aendern sich nie.
// Ausdruecklich nicht `#[non_exhaustive]`: eine neue Kanalart soll jede
// Stelle, die Arten abbildet — Datenbank, Drahtform, JSON —, als
// Uebersetzungsfehler treffen und nicht als stillen Standardfall.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChannelKind {
    /// Textkanal.
    Text,
    /// Sprachkanal. Angelegt werden kann er noch nicht — das braucht
    /// LiveKit und gehoert in Phase 2.
    Voice,
    /// Kategorie, also ein Kanal, der nur andere gruppiert.
    Category,
}

impl ChannelKind {
    /// Der Wert fuer die `smallint`-Spalte und fuer die Leitung.
    #[must_use]
    pub const fn as_db(self) -> i16 {
        match self {
            Self::Text => 0,
            Self::Voice => 2,
            Self::Category => 4,
        }
    }

    /// Die Art aus dem Spaltenwert.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`], wenn die Zahl zu keiner bekannten Art gehoert —
    /// das heisst, eine neuere Fassung des Dienstes hat in diese Datenbank
    /// geschrieben.
    pub fn from_db(raw: i16) -> Result<Self, Error> {
        match raw {
            0 => Ok(Self::Text),
            2 => Ok(Self::Voice),
            4 => Ok(Self::Category),
            other => Err(Error::internal(format!("unbekannte Kanalart {other}"))),
        }
    }

    /// Der Name in JSON, klein geschrieben.
    #[must_use]
    pub const fn as_name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Voice => "voice",
            Self::Category => "category",
        }
    }

    /// Die Art aus ihrem JSON-Namen.
    ///
    /// # Fehler
    ///
    /// [`Error::InvalidArgument`] mit dem Feld `kind`.
    pub fn from_name(raw: &str) -> Result<Self, Error> {
        match raw {
            "text" => Ok(Self::Text),
            "voice" => Ok(Self::Voice),
            "category" => Ok(Self::Category),
            other => Err(Error::invalid(
                "kind",
                format!("{other} ist keine Kanalart; text, voice oder category"),
            )),
        }
    }
}

/// Ein Kanal innerhalb einer Gilde.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel {
    /// Snowflake, enthaelt den Zeitpunkt der Erstellung.
    pub id: Snowflake,
    /// Die Gilde. Direktnachrichten waeren Kanaele ohne Gilde; die gibt es
    /// noch nicht, darum ist das Feld hier nicht optional.
    pub guild_id: Snowflake,
    /// Art des Kanals.
    pub kind: ChannelKind,
    /// Angezeigter Name.
    pub name: String,
    /// Thema des Kanals, frei formatiert — nur fuer Textkanaele sichtbar.
    pub topic: String,
    /// Die uebergeordnete Kategorie; 0 bedeutet keine. Eine Kategorie in
    /// einer Kategorie wird serverseitig abgelehnt.
    pub parent_id: Option<Snowflake>,
    /// Reihenfolge in der Liste, kleiner zuerst.
    pub position: i32,
}

impl Channel {
    /// Zeitpunkt der Erstellung, aus der Snowflake gelesen.
    #[must_use]
    pub const fn created_at_ms(&self) -> u64 {
        self.id.timestamp_ms()
    }
}

/// Die Felder eines Kanals, die der Aufrufer setzen darf.
///
/// Anlegen und Aendern nehmen sie gebuendelt statt als vier einzelne
/// Parameter. Das ist nicht nur gegen die Laenge der Signatur: `name` und
/// `topic` sind beides `&str` und stehen nebeneinander: vertauscht man sie,
/// uebersetzt es, laeuft, und der Kanal heisst dann wie sein Thema. Mit
/// benannten Feldern steht der Fehler im Quelltext.
///
/// `kind` gehoert nicht dazu — die Art eines Kanals steht beim Anlegen fest
/// und laesst sich nicht aendern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelAttrs<'a> {
    /// Angezeigter Name.
    pub name: &'a str,
    /// Thema des Kanals.
    pub topic: &'a str,
    /// Reihenfolge in der Liste, kleiner zuerst.
    pub position: i32,
    /// Die uebergeordnete Kategorie, falls eine gesetzt ist.
    pub parent_id: Option<Snowflake>,
}

/// Eine Rolle einer Gilde.
///
/// Eine Rolle traegt einen Satz Rechte, eine Farbe und eine Position. Die
/// Position entscheidet die Hierarchie — wer wen anfassen darf — und die
/// Ordnung in der Liste; fuer die Vereinigung der Rechte ist sie
/// gleichgueltig.
///
/// Die Standardrolle `@everyone` ist eine Zeile wie jede andere und hat
/// `id == guild_id`. Das spart die Sonderbehandlung an jeder Stelle, die
/// Rollen laedt: sie kann Ziel einer Kanal-Ueberschreibung sein, braucht
/// keine Zuweisung — jedes Mitglied hat sie — und ist an
/// [`Role::is_everyone`] erkennbar, ohne den Namen zu vergleichen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Role {
    /// Snowflake, enthaelt den Zeitpunkt der Erstellung. Bei `@everyone` ist
    /// das die ID der Gilde, und damit ihr Gruendungszeitpunkt.
    pub id: Snowflake,
    /// Zu welcher Gilde.
    pub guild_id: Snowflake,
    /// Angezeigter Name, nicht eindeutig.
    pub name: String,
    /// `0xRRGGBB`. 0 heisst **keine** Farbe, nicht Schwarz — dieselbe
    /// Bedeutung wie bei Discord, und eine Oberflaeche erbt dann die Farbe
    /// der naechsten Rolle, die eine hat.
    pub color: u32,
    /// Reihenfolge in der Liste. `@everyone` sitzt definitionsgemaess auf 0,
    /// alles andere darueber.
    pub position: i32,
    /// Die Rechte dieser Rolle.
    pub permissions: Permissions,
}

impl Role {
    /// Die Standardrolle einer Gilde, mit der Vorgabe aus
    /// [`Permissions::EVERYONE_DEFAULT`].
    ///
    /// Der Name wird hier gesetzt und laeuft **nicht** durch
    /// [`normalize_role_name`] — die Pruefung verbietet `@everyone` gerade,
    /// damit keine zweite Rolle so heissen kann.
    #[must_use]
    pub fn everyone(guild_id: Snowflake) -> Self {
        Self {
            id: guild_id,
            guild_id,
            name: EVERYONE_NAME.to_owned(),
            color: 0,
            position: 0,
            permissions: Permissions::EVERYONE_DEFAULT,
        }
    }

    /// Ob das die Standardrolle ist.
    ///
    /// Geprueft wird die ID und nicht der Name: der Name steht in der
    /// Datenbank und koennte dort — durch eine Migration, ein Werkzeug, eine
    /// spaetere Nachlaessigkeit — etwas anderes sein. Die ID kann es nicht.
    #[must_use]
    pub const fn is_everyone(&self) -> bool {
        self.id.raw() == self.guild_id.raw()
    }

    /// Zeitpunkt der Erstellung, aus der Snowflake gelesen.
    #[must_use]
    pub const fn created_at_ms(&self) -> u64 {
        self.id.timestamp_ms()
    }
}

/// Was eine Kanal-Ueberschreibung meint: eine Rolle oder ein Mitglied.
///
/// Die Zahlen hinter [`OverwriteKind::as_db`] sind die der `smallint`-Spalte
/// und gleichzeitig die Drahtkodierung von `rookery.v1.OverwriteKind`. Sie
/// aendern sich nie.
// Ausdruecklich nicht `#[non_exhaustive]`, wie [`ChannelKind`] und aus
// demselben Grund: eine neue Zielart soll jede Stelle, die Arten abbildet —
// Datenbank, Drahtform, JSON —, als Uebersetzungsfehler treffen und nicht als
// stillen Standardfall.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OverwriteKind {
    /// Das Ziel ist eine Rolle.
    Role,
    /// Das Ziel ist ein einzelnes Mitglied.
    Member,
}

impl OverwriteKind {
    /// Der Wert fuer die `smallint`-Spalte und fuer die Leitung.
    #[must_use]
    pub const fn as_db(self) -> i16 {
        match self {
            Self::Role => 1,
            Self::Member => 2,
        }
    }

    /// Die Art aus dem Spaltenwert.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`], wenn die Zahl zu keiner bekannten Art gehoert —
    /// das heisst, eine neuere Fassung des Dienstes hat in diese Datenbank
    /// geschrieben.
    pub fn from_db(raw: i16) -> Result<Self, Error> {
        match raw {
            1 => Ok(Self::Role),
            2 => Ok(Self::Member),
            other => Err(Error::internal(format!(
                "unbekannte Art einer Ueberschreibung {other}"
            ))),
        }
    }

    /// Der Name in JSON, klein geschrieben.
    #[must_use]
    pub const fn as_name(self) -> &'static str {
        match self {
            Self::Role => "role",
            Self::Member => "member",
        }
    }

    /// Die Art aus ihrem JSON-Namen.
    ///
    /// # Fehler
    ///
    /// [`Error::InvalidArgument`] mit dem Feld `kind`.
    pub fn from_name(raw: &str) -> Result<Self, Error> {
        match raw {
            "role" => Ok(Self::Role),
            "member" => Ok(Self::Member),
            other => Err(Error::invalid(
                "kind",
                format!("{other} ist kein Ziel einer Ueberschreibung; role oder member"),
            )),
        }
    }
}

/// Eine Kanal-Ueberschreibung: was in **diesem** Kanal erlaubt und was
/// verboten ist.
///
/// Drei Zustaende je Recht und nicht zwei: ein Recht steht in `allow`, in
/// `deny` oder in keinem von beiden. Nur das Letzte laesst die naechsthoehere
/// Ebene stehen, und genau daran haengt, dass eine Ueberschreibung ein Recht
/// aendern kann, ohne alle anderen mitzuentscheiden.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overwrite {
    /// In welchem Kanal.
    pub channel_id: Snowflake,
    /// Ob `target_id` eine Rolle oder ein Mitglied meint.
    pub kind: OverwriteKind,
    /// Die Rolle oder der Nutzer. Welche Tabelle gemeint ist, sagt `kind` —
    /// darum traegt die Spalte auch keinen Fremdschluessel.
    pub target_id: Snowflake,
    /// Was dieser Kanal zusaetzlich erlaubt.
    pub allow: Permissions,
    /// Was dieser Kanal verbietet.
    pub deny: Permissions,
}

/// Die Aenderung an einer Rolle: nur die Felder, die mitkommen.
///
/// `None` heisst „nicht angefasst" und nicht „leeren". Ohne diese
/// Unterscheidung muesste ein Client, der nur die Farbe aendert, den Namen
/// und die Rechte mitschicken — und ueberschriebe damit, was zwischen seinem
/// Laden und seinem Speichern jemand anders geaendert hat.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RolePatch {
    /// Neuer Name.
    pub name: Option<String>,
    /// Neue Farbe, `0xRRGGBB`.
    pub color: Option<u32>,
    /// Neue Rechte.
    pub permissions: Option<Permissions>,
    /// Neue Position.
    pub position: Option<i32>,
}

/// Eine Nachricht in einem Kanal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// Snowflake. Sie ist gleichzeitig der Sortierschluessel des Kanals und
    /// der Zeitstempel — eine `created_at`-Spalte gibt es darum nicht.
    pub id: Snowflake,
    /// In welchem Kanal.
    pub channel_id: Snowflake,
    /// Zu welcher Gilde der Kanal gehoert. Doppelt gehalten, weil das
    /// Verteilen danach entscheidet und eine Nachricht ihr Ziel kennen soll,
    /// ohne den Kanal nachzuladen.
    pub guild_id: Snowflake,
    /// Wer sie geschrieben hat.
    pub author_id: Snowflake,
    /// Der Text.
    pub content: String,
    /// Vom Client gesetzte Kennung, damit seine optimistische Kopie
    /// zusammengefuehrt werden kann. Leer heisst: keine.
    pub nonce: String,
}

impl Message {
    /// Zeitpunkt des Absendens, aus der Snowflake gelesen.
    #[must_use]
    pub const fn created_at_ms(&self) -> u64 {
        self.id.timestamp_ms()
    }
}

/// Ein Fenster in die Nachrichten eines Kanals.
///
/// `around` aus `rookery.v1.Page` fehlt hier noch: es ist der Sprung zu einer
/// verlinkten Nachricht und braucht zwei Abfragen in beide Richtungen um
/// einen Mittelpunkt. Das ist eine eigene Funktion, nicht ein drittes `if`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Page {
    /// Nur Nachrichten aelter als diese ID.
    pub before: Option<Snowflake>,
    /// Nur Nachrichten neuer als diese ID.
    pub after: Option<Snowflake>,
    /// Wie viele hoechstens. 0 heisst [`PAGE_LIMIT_DEFAULT`].
    pub limit: u32,
}

impl Page {
    /// Die neuesten `limit` Nachrichten.
    #[must_use]
    pub const fn newest(limit: u32) -> Self {
        Self {
            before: None,
            after: None,
            limit,
        }
    }

    /// Prueft die Angaben und setzt den Standard fuer `limit`.
    ///
    /// # Fehler
    ///
    /// [`Error::InvalidArgument`], wenn `before` und `after` zusammen
    /// gesetzt sind oder `limit` ueber [`PAGE_LIMIT_MAX`] liegt.
    pub fn check(self) -> Result<Self, Error> {
        if self.before.is_some() && self.after.is_some() {
            return Err(Error::invalid(
                "before",
                "entweder before oder after, nicht beides",
            ));
        }
        if self.limit > PAGE_LIMIT_MAX {
            return Err(Error::invalid(
                "limit",
                format!("hoechstens {PAGE_LIMIT_MAX}"),
            ));
        }
        Ok(Self {
            limit: if self.limit == 0 {
                PAGE_LIMIT_DEFAULT
            } else {
                self.limit
            },
            ..self
        })
    }
}

/// Prueft und normalisiert einen Gildennamen.
///
/// # Fehler
///
/// [`Error::InvalidArgument`] mit dem Feld `name`.
pub fn normalize_guild_name(raw: &str) -> Result<String, Error> {
    normalize_name(raw, GUILD_NAME_MIN, GUILD_NAME_MAX)
}

/// Prueft und normalisiert eine Gildenbeschreibung.
///
/// Leerstring ist erlaubt und bedeutet: keine Beschreibung. Unsichtbare
/// Zeichen werden entfernt, weil eine Beschreibung ohne sichtbaren Inhalt
/// nur Platz verschwendet.
///
/// # Fehler
///
/// [`Error::InvalidArgument`] mit dem Feld `description`.
pub fn normalize_guild_description(raw: &str) -> Result<String, Error> {
    let description = raw.trim().to_owned();
    if description.chars().count() > GUILD_DESCRIPTION_MAX {
        return Err(Error::invalid(
            "description",
            format!("hoechstens {GUILD_DESCRIPTION_MAX} Zeichen"),
        ));
    }
    if rookery_core::text::has_invisible(&description) {
        return Err(Error::invalid(
            "description",
            "keine Steuer- oder Richtungszeichen".to_owned(),
        ));
    }
    Ok(description)
}

/// Prueft und normalisiert einen Kanalnamen.
///
/// Anders als bei Discord wird nicht klein geschrieben und werden keine
/// Leerzeichen zu Bindestrichen: ein Kanal heisst, wie er heissen soll. Die
/// Eindeutigkeit haengt nicht am Namen, sondern an der ID.
///
/// # Fehler
///
/// [`Error::InvalidArgument`] mit dem Feld `name`.
pub fn normalize_channel_name(raw: &str) -> Result<String, Error> {
    normalize_name(raw, CHANNEL_NAME_MIN, CHANNEL_NAME_MAX)
}

/// Prueft und normalisiert ein Kanal-Thema.
///
/// Leerstring ist erlaubt und bedeutet: kein Thema.
///
/// # Fehler
///
/// [`Error::InvalidArgument`] mit dem Feld `topic`.
pub fn normalize_channel_topic(raw: &str) -> Result<String, Error> {
    let topic = raw.trim().to_owned();
    if topic.chars().count() > CHANNEL_TOPIC_MAX {
        return Err(Error::invalid(
            "topic",
            format!("hoechstens {CHANNEL_TOPIC_MAX} Zeichen"),
        ));
    }
    Ok(topic)
}

/// Prueft und normalisiert einen Rollennamen.
///
/// `@everyone` ist ausgeschlossen, in jeder Schreibweise: zwei Rollen mit
/// diesem Namen waeren fuer jeden Leser der Rollenliste eine Faelschung —
/// die eine ist die Untergrenze aller Rechte, die andere eine beliebige
/// Rolle, und in der Oberflaeche sehen sie gleich aus.
/// [`Role::everyone`] baut den Namen selbst und geht nicht durch diese
/// Pruefung.
///
/// # Fehler
///
/// [`Error::InvalidArgument`] mit dem Feld `name`.
pub fn normalize_role_name(raw: &str) -> Result<String, Error> {
    let name = normalize_name(raw, ROLE_NAME_MIN, ROLE_NAME_MAX)?;
    if name.eq_ignore_ascii_case(EVERYONE_NAME) {
        return Err(Error::invalid(
            "name",
            format!("{EVERYONE_NAME} ist der Name der Standardrolle"),
        ));
    }
    Ok(name)
}

/// Prueft einen Farbwert.
///
/// Ueber `0xRRGGBB` hinaus wird abgelehnt und nicht abgeschnitten: ein
/// Alphakanal, den jemand mitschickt, ist eine Erwartung, die diese
/// Oberflaeche nicht erfuellt, und eine stillschweigend halbierte Farbe
/// sieht nach einem Fehler in der Anzeige aus.
///
/// # Fehler
///
/// [`Error::InvalidArgument`] mit dem Feld `color`.
pub fn check_color(raw: u32) -> Result<u32, Error> {
    if raw > COLOR_MAX {
        return Err(Error::invalid(
            "color",
            format!("hoechstens {COLOR_MAX:#08x}, also 0xRRGGBB"),
        ));
    }
    Ok(raw)
}

/// Der gemeinsame Teil aller Namenspruefungen.
fn normalize_name(raw: &str, min: usize, max: usize) -> Result<String, Error> {
    let name = raw.trim();
    let invalid = |msg: String| Error::invalid("name", msg);

    let len = name.chars().count();
    if len < min {
        return Err(invalid(format!("mindestens {min} Zeichen")));
    }
    if len > max {
        return Err(invalid(format!("hoechstens {max} Zeichen")));
    }
    if rookery_core::text::has_invisible(name) {
        return Err(invalid("keine Steuer- oder Richtungszeichen".to_owned()));
    }
    Ok(name.to_owned())
}

/// Prueft und normalisiert einen Nachrichtentext.
///
/// Geprueft wird die Zahl der **Zeichen**, nicht der Bytes: ein Limit in
/// Bytes waere je nach Schrift unterschiedlich grosszuegig, und wer kyrillisch
/// oder japanisch schreibt, duerfte dann die Haelfte.
///
/// Unsichtbare Zeichen sind hier ausdruecklich **nicht** verboten. U+200D
/// verbindet Emoji-Sequenzen; wer es im Text verbietet, zerlegt jede Familie
/// in Einzelpersonen.
///
/// # Fehler
///
/// [`Error::InvalidArgument`] mit dem Feld `content`.
pub fn normalize_content(raw: &str) -> Result<String, Error> {
    let content = raw.trim();
    if content.is_empty() {
        // Anhaenge und Embeds gibt es noch nicht; sobald es sie gibt, ist
        // eine Nachricht ohne Text mit Bild erlaubt und diese Pruefung
        // wandert dorthin, wo beides zusammen bekannt ist.
        return Err(Error::invalid("content", "darf nicht leer sein"));
    }
    if content.chars().count() > CONTENT_MAX {
        return Err(Error::invalid(
            "content",
            format!("hoechstens {CONTENT_MAX} Zeichen"),
        ));
    }
    Ok(content.to_owned())
}

/// Prueft die Client-Kennung einer Nachricht.
///
/// # Fehler
///
/// [`Error::InvalidArgument`] mit dem Feld `nonce`.
pub fn check_nonce(raw: &str) -> Result<(), Error> {
    if raw.chars().count() > NONCE_MAX {
        return Err(Error::invalid(
            "nonce",
            format!("hoechstens {NONCE_MAX} Zeichen"),
        ));
    }
    Ok(())
}
