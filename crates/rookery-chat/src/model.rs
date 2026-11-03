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
/// Wie viele Teilnehmer ein Gruppen-DM hoechstens hat — den Anlegenden
/// **eingeschlossen**.
///
/// Zehn, und das ist keine technische Grenze: die Teilnehmer stehen in
/// `channel_recipients`, und die Tabelle traegt auch hundert. Die Zahl ist
/// dieselbe wie bei Discord, und sie steht hier aus zwei Gruenden. Erstens
/// baut der Client die Beschriftung eines Gruppenkanals ohne Namen aus den
/// Teilnehmern — bei zehn ist das noch eine Zeile, bei hundert eine Liste.
/// Zweitens ist ein Gruppen-DM ohne Rollen und ohne Moderation nur so lange
/// benutzbar, wie jeder jeden kennt; wer mehr braucht, legt einen Server an,
/// und genau dort gibt es spaeter Rechte.
///
/// Die Grenze steht im Modell und nicht als Zahl im Dienst, weil die REST-
/// Schicht sie in ihrer Fehlermeldung nennen muss und ein zweiter Ort fuer
/// dieselbe Zahl der Weg ist, auf dem die beiden auseinanderlaufen.
pub const GROUP_DM_RECIPIENTS_MAX: usize = 10;

/// Wie viele **andere** ein Gruppen-DM mindestens hat.
///
/// Zwei, denn mit genau einem anderen ist es kein Gruppen-DM, sondern ein
/// 1:1-Kanal — und der entsteht auf seinem eigenen Weg, siehe
/// `Chat::open_dm`.
pub const GROUP_DM_OTHERS_MIN: usize = 2;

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

/// Wie viele Nachrichten ein Kanal hoechstens angepinnt haben kann.
///
/// Die Pin-Liste eines Kanals wird **ungeblaettert** ausgeliefert, und das
/// ist Absicht: eine Pinnwand ist eine Uebersicht, und wer durch sie
/// blaettern muss, hat keine mehr. Dann braucht aber das Pinnen eine
/// Obergrenze, sonst waechst die eine Antwort ohne Deckel -- und eine Liste
/// ohne Grenze **und** ohne Blaettern ist genau die Stelle, an der ein
/// einzelner Kanal eine Antwort von beliebiger Groesse erzeugt.
///
/// Die Grenze steht darum beim Pinnen und nicht beim Lesen: ein Limit auf
/// der Leseseite wuerde Pins verschweigen, die es gibt, und das ist
/// schlechter als ein ehrliches "hier ist Schluss" beim Setzen. Dieselbe
/// Zahl wie bei Discord -- nicht aus Nachahmung, sondern weil sie dort an
/// derselben Abwaegung haengt und sich bewaehrt hat.
pub const PINS_MAX: usize = 50;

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
    /// 1:1-Direktnachricht: ein Kanal ohne Server mit genau zwei
    /// Teilnehmern. Er hat keinen Namen — die Beschriftung baut der Client
    /// aus den Teilnehmern.
    Dm,
    /// Sprachkanal. Angelegt werden kann er noch nicht — das braucht
    /// LiveKit und gehoert in Phase 2.
    Voice,
    /// Gruppen-Direktnachricht: ein Kanal ohne Server mit mehreren
    /// Teilnehmern. Der Name darf leer sein und heisst dann dasselbe wie
    /// bei einem 1:1-Kanal.
    GroupDm,
    /// Kategorie, also ein Kanal, der nur andere gruppiert.
    Category,
}

impl ChannelKind {
    /// Der Wert fuer die `smallint`-Spalte und fuer die Leitung.
    #[must_use]
    pub const fn as_db(self) -> i16 {
        match self {
            Self::Text => 0,
            Self::Dm => 1,
            Self::Voice => 2,
            Self::GroupDm => 3,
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
            1 => Ok(Self::Dm),
            2 => Ok(Self::Voice),
            3 => Ok(Self::GroupDm),
            4 => Ok(Self::Category),
            other => Err(Error::internal(format!("unbekannte Kanalart {other}"))),
        }
    }

    /// Der Name in JSON, klein geschrieben.
    #[must_use]
    pub const fn as_name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Dm => "dm",
            Self::Voice => "voice",
            Self::GroupDm => "group_dm",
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
            "dm" => Ok(Self::Dm),
            "voice" => Ok(Self::Voice),
            "group_dm" => Ok(Self::GroupDm),
            "category" => Ok(Self::Category),
            other => Err(Error::invalid(
                "kind",
                format!("{other} ist keine Kanalart; text, dm, voice, group_dm oder category"),
            )),
        }
    }
}

/// Ein Kanal. Meist in einer Gilde, bei einer Direktnachricht in keiner.
///
/// `guild_id` ist `Option`, und das ist die Entscheidung, die jeden Leser
/// dieses Typs betrifft: **Direktnachrichten sind Kanaele ohne Server**,
/// kein eigener Typ.
///
/// Drei Gruende, in dieser Reihenfolge:
///
/// 1. Das Zielschema in `rookery-docs/schema/postgres.sql` sagt es schon:
///    `guild_id bigint REFERENCES guilds(id) ON DELETE CASCADE` mit dem
///    Zusatz „NULL = DM". Ein eigener Typ waere eine zweite Wahrheit neben
///    dem Datenmodell.
/// 2. `migrations/0002_guilds.sql` hat es angekuendigt: „Mit den
///    Direktnachrichten kommt ein DROP NOT NULL, und das kostet nichts."
/// 3. Die verworfene Alternative — ein eigener Typ `DirectChannel` bzw.
///    `DmChannel` — kostet mehr, als sie spart: jeder Weg, der heute an
///    einer `channel_id` haengt, muesste zwei Varianten fuehren. Das sind
///    der Nachrichtenspeicher, `GET /channels/{id}/messages`, Pins, das
///    Stummschalten und der offene Kanal im Client-Zustand. Eine Nachricht
///    muesste ausserdem wissen, in welcher Tabelle ihr Kanal liegt. Das
///    leere Feld wird **einmal** bezahlt, hier auf der Typebene, wo
///    `Option` jeden Leser zu einer Entscheidung zwingt; zwei Typen wuerden
///    an jeder Aufrufstelle bezahlt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel {
    /// Snowflake, enthaelt den Zeitpunkt der Erstellung.
    pub id: Snowflake,
    /// Die Gilde, oder `None` bei einem Kanal ohne Server — die Begruendung
    /// steht an der Struktur, weil sie jeden Leser betrifft.
    pub guild_id: Option<Snowflake>,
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
    /// Die Teilnehmer, wenn der Kanal keinen Server hat.
    ///
    /// Bei einem Server-Kanal ist die Liste **leer**. Das ist keine Luecke,
    /// sondern die Aussage „dieser Kanal hat keine eigenen Teilnehmer — er
    /// hat die Mitglieder seines Servers". Der Speicher fuellt sie darum nur
    /// fuer Kanaele ohne Server.
    ///
    /// Verworfene Alternative: ein eigener Typ mit Kanalfeldern **und**
    /// Teilnehmern. Das waere ein zweiter Typ fuer dieselbe Sache, bloss
    /// damit ein Feld bei Server-Kanaelen nicht leer steht.
    pub recipients: Vec<Snowflake>,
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
    /// Zu welcher Gilde der Kanal gehoert, oder `None`, wenn er keinen
    /// Server hat. Doppelt gehalten, weil das Verteilen danach entscheidet
    /// und eine Nachricht ihr Ziel kennen soll, ohne den Kanal nachzuladen —
    /// und darum traegt sie auch das leere Feld: eine Nachricht in einer
    /// Direktnachricht hat keinen Server.
    pub guild_id: Option<Snowflake>,
    /// Wer sie geschrieben hat.
    pub author_id: Snowflake,
    /// Der Text.
    pub content: String,
    /// Vom Client gesetzte Kennung, damit seine optimistische Kopie
    /// zusammengefuehrt werden kann. Leer heisst: keine.
    pub nonce: String,
    /// Die erwaehnten Nutzer, in der Reihenfolge ihres Auftretens im Text
    /// und ohne Doppelte.
    ///
    /// Gelesen wird die Liste beim Schreiben aus [`Message::content`], von
    /// [`mentions_in`]; gespeichert wird sie, weil sie die Nachricht
    /// ueberleben muss. Die Begruendung, warum sie neben dem Text steht und
    /// nicht bei jedem Lesen neu zerlegt wird, steht an [`mentions_in`].
    ///
    /// Leer heisst: niemand erwaehnt. Darum `Vec` und nicht
    /// `Option<Vec<..>>` — eine leere Liste und „keine Liste" wuerden
    /// dasselbe bedeuten, und zwei Formen fuer dieselbe Aussage sind eine zu
    /// viel.
    pub mentions: Vec<Snowflake>,
    /// Ob die Nachricht in ihrem Kanal angepinnt ist.
    ///
    /// Ein Feld an der Nachricht und **keine** eigene Tabelle `pins` mit
    /// einem `pinned_at`: die waere eine zweite Quelle fuer dieselbe
    /// Tatsache, und auf dem Draht traegt den Pin ohnehin
    /// `rookery.v1.Message.flags` mit `MESSAGE_FLAG_PINNED` — das Feld
    /// muesste dann aus ihr abgeleitet werden. Wann gepinnt wurde, weiss
    /// damit niemand, und niemand fragt danach: die Pin-Liste eines Kanals
    /// kommt wie jede Seite neueste zuerst, also nach der ID der Nachricht.
    pub pinned: bool,
}

impl Message {
    /// Zeitpunkt des Absendens, aus der Snowflake gelesen.
    #[must_use]
    pub const fn created_at_ms(&self) -> u64 {
        self.id.timestamp_ms()
    }
}

/// Die Nutzer, die ein Text erwaehnt — in der Reihenfolge ihres Auftretens
/// und ohne Doppelte.
///
/// Die Form ist `<@` + Dezimalzahl + `>`, wie bei Discord. Sie ist nicht
/// schoen und darum die richtige: sie enthaelt keinen Namen. Ein
/// `@benutzername` im Text waere eine Erwaehnung, die bricht, sobald der
/// Nutzer sich umbenennt; die ID bricht nie, und den Namen dazu holt der
/// Client aus dem Nutzer, den er ohnehin laedt.
///
/// **Geprueft wird nicht, ob die ID ueberhaupt ein Nutzer ist oder Zugang zu
/// dem Kanal hat, in dem die Nachricht steht.** Das waere je Erwaehnung eine
/// Abfrage, und sie kaufte nichts: eine Erwaehnung, die ins Leere zeigt,
/// zeigt ins Leere — der Client stellt sie dann als ID dar, so wie er jede
/// ID darstellt, zu der er keinen Nutzer kennt. Eine Pruefung waere
/// ausserdem die Auskunft „diese ID gehoert einem Nutzer", und zwar an
/// jeden, der eine Nachricht schreiben darf. Das ist eine **bewusste
/// Luecke**, kein Versehen.
///
/// Was es ausdruecklich nicht gibt: `@everyone` und Erwaehnungen von Rollen.
/// Rollen **gibt** es inzwischen, aber eine Rollenerwaehnung ist nicht
/// dasselbe wie eine Nutzererwaehnung: sie braucht die Rollenliste des
/// Servers zum Aufloesen, und `@everyone` waere eine Erwaehnung aller, also
/// eine, die hinter ein Recht gehoert. Beides gehoert in den Schritt, der
/// Erwaehnungen anzeigt und zaehlt.
/// `rookery.v1.Message.mention_roles` (Feld 13) bleibt darum leer.
///
/// Und es gibt **keinen Erwaehnungszaehler**.
/// `rookery.v1.ReadState.mention_count` steht im Gateway-Protokoll, aber ein
/// Schreibpfad dafuer haengt am Ungelesen-Zaehler, und den gibt es nicht:
/// ohne ihn ist nicht bekannt, bis wohin ein Nutzer gelesen hat, also auch
/// nicht, wie viele Erwaehnungen danach kamen. Eine Zahl, die immer 0 ist,
/// ist schlechter als keine.
///
/// Gezaehlt wird in **Bytes** und nicht in Zeichen: `<`, `@`, `>` und die
/// Ziffern sind alle ASCII, und ein Byte-Scan ueber einen UTF-8-Text kann
/// an keiner Mehrbytefolge in die Mitte eines Zeichens geraten — die
/// Folgebytes haben alle das hohe Bit gesetzt und sehen keiner Ziffer
/// gleich.
#[must_use]
pub fn mentions_in(text: &str) -> Vec<Snowflake> {
    let bytes = text.as_bytes();
    let mut gefunden: Vec<Snowflake> = Vec::new();
    let mut i = 0;

    while i + 2 < bytes.len() {
        if bytes[i] != b'<' || bytes[i + 1] != b'@' {
            i += 1;
            continue;
        }
        let anfang = i + 2;
        let mut ende = anfang;
        while ende < bytes.len() && bytes[ende].is_ascii_digit() {
            ende += 1;
        }
        // Keine Ziffer oder kein `>` dahinter: das sieht nur aus wie eine
        // Erwaehnung. Weiter **beim naechsten Byte** und nicht hinter dem
        // Fehlschlag, denn in `<<@1>` beginnt die Erwaehnung am zweiten `<`.
        if ende == anfang || ende >= bytes.len() || bytes[ende] != b'>' {
            i += 1;
            continue;
        }
        // Eine Zahl, die in keine `u64` passt, ist keine Snowflake und damit
        // keine Erwaehnung. Uebersprungen und nicht abgelehnt: eine
        // Nachricht wegen einer Ziffernfolge im Text zurueckzuweisen waere
        // eine Pruefung des Textes, und der Text ist frei.
        //
        // Die 0 faellt mit heraus, und zwar nicht nebenbei: eine Snowflake
        // ist nie 0, weil sie immer einen Zeitanteil traegt, und genau
        // darauf beruht die Konvention „0 heisst kein Server" bzw. „keine
        // Kategorie" auf dem Draht. Ein `<@0>` im Text in die Liste zu
        // nehmen hiesse, diese Null in ein Feld zu tragen, in dem sie
        // anderswo das Fehlen bedeutet.
        match text[anfang..ende].parse::<u64>() {
            Ok(roh) if roh != 0 => {
                let id = Snowflake::from_raw(roh);
                // Entdoppelt ueber eine lineare Suche und nicht ueber ein
                // Set: die Reihenfolge des Auftretens ist die Zusage dieser
                // Funktion, und bei hoechstens einer Handvoll Erwaehnungen
                // je Nachricht ist `contains` der kuerzere Weg zu ihr.
                if !gefunden.contains(&id) {
                    gefunden.push(id);
                }
            }
            _ => {}
        }
        i = ende + 1;
    }
    gefunden
}

/// Was ein Nutzer fuer **einen** Kanal persoenlich eingestellt hat.
///
/// Steht in `model.rs` und nicht in einer eigenen Datei im Ton von
/// [`crate::relationship`]: dort war die eigene Datei richtig, weil eine
/// Freundschaft zu Gilde, Kanal und Nachricht gleich weit entfernt ist — sie
/// ist das Paar aus zwei Nutzern und haengt an keinem davon. Eine
/// Kanaleinstellung haengt an genau einem Ding dieser Datei, am [`Channel`],
/// und sie steht darum daneben.
///
/// **Kein Feld am [`Channel`]**, und das ist die Entscheidung dahinter: die
/// Einstellung gehoert dem Nutzer. Stuende sie am Kanal, muesste jeder Leser
/// von [`Channel`] wissen, fuer wen sie gilt — in der Kanalliste eines
/// Servers fuer den Anfragenden, in einem Ereignis an eine Gilde fuer
/// niemanden.
///
/// Eine eigene Snowflake hat sie nicht: sie **ist** das Paar aus Nutzer und
/// Kanal, dieselbe Lage wie bei [`GuildMember`] und
/// [`crate::Relationship`]. Einen Zeitpunkt traegt sie anders als die beiden
/// trotzdem nicht — niemand fragt, seit wann ein Kanal stumm ist, und eine
/// Spalte dafuer waere ein Feld, das heute leer bliebe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelSettings {
    /// Wem die Einstellung gehoert.
    pub user_id: Snowflake,
    /// Fuer welchen Kanal sie gilt.
    pub channel_id: Snowflake,
    /// Ob der Kanal fuer diesen Nutzer stummgeschaltet ist.
    ///
    /// Was das heute **bewirkt**, steht an
    /// [`crate::Chat::set_channel_muted`], und es ist weniger, als der Name
    /// verspricht.
    pub muted: bool,
}

impl ChannelSettings {
    /// Der Zustand eines Kanals, zu dem ein Nutzer nichts eingestellt hat.
    ///
    /// Keine Zeile heisst „nicht stummgeschaltet", und nicht „unbekannt":
    /// eine Einstellung, die es nicht gibt, ist die Vorgabe. Darum steht der
    /// Standard hier und nicht als `unwrap_or_else` an jeder Lesestelle —
    /// die zweite davon wuerde ihn irgendwann anders setzen.
    #[must_use]
    pub const fn vorgabe(user_id: Snowflake, channel_id: Snowflake) -> Self {
        Self {
            user_id,
            channel_id,
            muted: false,
        }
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

/// Prueft und normalisiert den Namen eines Gruppen-DM.
///
/// Eigene Pruefung und nicht [`normalize_channel_name`], obwohl es um
/// dasselbe Feld derselben Struktur geht: diese verlangt mindestens
/// [`CHANNEL_NAME_MIN`] Zeichen, und bei einem Gruppen-DM ist **leer
/// erlaubt** und heisst etwas — „dieser Kanal hat keinen Namen, der Client
/// baut die Beschriftung aus den Teilnehmern". Das ist dieselbe Bedeutung
/// wie bei einem 1:1-Kanal, der nie einen Namen hat.
///
/// Darum im Ton von [`normalize_channel_topic`], das Leerstring ebenfalls
/// erlaubt, und nicht als Sonderfall im Dienst: ein `if name.is_empty()`
/// neben dem Aufruf von [`normalize_channel_name`] waere eine Pruefung an
/// zwei Stellen, und die zweite vergisst irgendwann jemand.
///
/// # Fehler
///
/// [`Error::InvalidArgument`] mit dem Feld `name`.
pub fn normalize_group_dm_name(raw: &str) -> Result<String, Error> {
    let name = raw.trim();
    if name.chars().count() > CHANNEL_NAME_MAX {
        return Err(Error::invalid(
            "name",
            format!("hoechstens {CHANNEL_NAME_MAX} Zeichen"),
        ));
    }
    if rookery_core::text::has_invisible(name) {
        return Err(Error::invalid(
            "name",
            "keine Steuer- oder Richtungszeichen".to_owned(),
        ));
    }
    Ok(name.to_owned())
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
