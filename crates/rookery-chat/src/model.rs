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
/// Laengster erlaubter Text der Serverregeln, in Zeichen.
///
/// Dieselbe Zahl wie [`CONTENT_MAX`] und aus demselben Grund: das ist die
/// Laenge, bei der ein Text in dieser Oberflaeche noch ein Text und nicht ein
/// Dokument ist. Deutlich mehr als [`GUILD_DESCRIPTION_MAX`], weil eine
/// Beschreibung ein Satz ist und ein Regelwerk eine Liste.
pub const GUILD_RULES_MAX: usize = 4000;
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

/// Wie viele Anhaenge eine Nachricht hoechstens traegt.
///
/// Zehn, und die Grenze ist hier neu: Logo und Banner kommen je einzeln,
/// eine Nachricht kann beliebig viele Dateien mitbringen. Ohne Deckel waere
/// eine Anfrage mit tausend winzigen Teilen tausend Zeilen in
/// `message_attachments` und tausend Hash-Rechnungen, und die
/// Groessengrenze je Datei faengt das nicht — sie gilt je Datei.
///
/// Die Zahl steht im Modell und nicht als Literal im Dienst oder in der
/// Route: die REST-Schicht nennt sie in ihrer Fehlermeldung, und ein
/// zweiter Ort fuer dieselbe Zahl ist der Weg, auf dem die beiden
/// auseinanderlaufen. Dieselbe Begruendung wie bei
/// [`GROUP_DM_RECIPIENTS_MAX`].
pub const ATTACHMENTS_MAX: usize = 10;

/// Wie viel alle Anhaenge **einer Anfrage** zusammen hoechstens wiegen.
///
/// 50 MiB, also nicht zehnmal die Grenze einer einzelnen Datei
/// (`FilePurpose::Attachment.max_bytes()`, 25 MiB). Das ist Absicht: die
/// Bytes liegen beim Annehmen vollstaendig im Arbeitsspeicher des
/// API-Prozesses, und zehn Dateien mit je 25 MiB waeren 250 MiB je
/// gleichzeitiger Anfrage. Zwei grosse Dateien oder zehn mittlere sind
/// das, was diese Anfrage traegt.
///
/// Die Grenze gilt **zweimal**, wie bei jeder Hochlade-Route: die Route
/// setzt sie als `DefaultBodyLimit`, damit ein zu grosser Koerper gar nicht
/// gelesen wird, und [`crate::Chat::send_message`] prueft die Summe noch
/// einmal gegen die wirklichen Laengen — ein Aufrufer ohne Router darf
/// daran nicht vorbeikommen.
pub const ATTACHMENTS_REQUEST_MAX_BYTES: usize = 50 * 1024 * 1024;

/// Laengster erlaubter Dateiname eines Anhangs, in Zeichen.
///
/// 255, weil das die Grenze ist, die jedes gaengige Dateisystem einem
/// Namen setzt — und der Name ist genau dafuer da: der Client schreibt ihn
/// in ein `download`-Attribut, und der Browser legt ihn auf die Platte.
pub const ATTACHMENT_FILENAME_MAX: usize = 255;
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

/// Laengster erlaubter Grund einer Sperre, in Zeichen.
///
/// Kuerzer als eine Beschreibung: ein Grund ist eine Notiz fuer die
/// Verwaltung, kein Protokoll. Wer mehr aufschreiben will, hat kein Feld
/// dafuer — und soll keines haben, solange es kein Audit-Log gibt, in dem
/// das stehen koennte.
pub const BAN_REASON_MAX: usize = 500;

/// Wie viele Zeichen ein **erzeugter** Einladungscode hat.
///
/// Acht aus einem Alphabet von 32, also rund 40 Bit. Siehe [`invite_code`]
/// fuer die ganze Rechnung.
pub const INVITE_CODE_LEN: usize = 8;

/// Wie lang ein **eingegebener** Einladungscode hoechstens sein darf.
///
/// Mehr als [`INVITE_CODE_LEN`], und das ist Absicht: diese Zahl ist eine
/// Eingabepruefung und keine Aussage ueber die Erzeugung. Waere sie gleich,
/// wuerde ein kuenftiger laengerer Code jede alte Einladung ungueltig
/// machen, und zwar an der Pruefung und nicht in der Datenbank — der
/// unangenehmste Ort dafuer.
pub const INVITE_CODE_MAX: usize = 16;

/// Wie weit ein Timeout hoechstens in die Zukunft reichen darf.
///
/// 28 Tage, dieselbe Grenze wie bei Discord. Eine Obergrenze muss es geben,
/// weil ein Timeout ohne Ende ein Ban ohne Ban-Liste waere: er stuende in
/// keiner Liste, die jemand durchsieht, und niemand fiele darueber, dass
/// dieses Mitglied seit einem Jahr nichts schreiben darf. Wer jemanden
/// dauerhaft draussen haben will, bannt ihn — und das steht dann in der
/// Ban-Liste.
pub const TIMEOUT_MAX_MS: u64 = 28 * 24 * 60 * 60 * 1000;

/// Wie viele Verwendungen eine Einladung hoechstens erlauben darf.
///
/// Die Zahl bewacht nichts Sicherheitsrelevantes — wer unbegrenzt will,
/// nimmt 0 und bekommt es. Sie faengt den Zahlendreher: `max_uses` kommt aus
/// einem Eingabefeld, und `100000` statt `10` ist dort ein Tippfehler und
/// keine Absicht.
pub const INVITE_MAX_USES_MAX: u32 = 1000;

/// Wie weit der Ablauf einer Einladung hoechstens in der Zukunft liegen darf,
/// in Sekunden.
///
/// 30 Tage. Wer laenger will, nimmt „laeuft nie ab" (0) — das ist die
/// ehrlichere Angabe als ein Ablauf in zehn Jahren, der dasselbe meint und
/// anders aussieht.
pub const INVITE_MAX_AGE_MAX_S: u64 = 30 * 24 * 60 * 60;

/// Das Alphabet eines Einladungscodes: genau 32 Zeichen.
///
/// Die Begruendung fuer Groesse und Auswahl steht an [`invite_code`]. Der
/// Typ ist `&[u8; 32]` und nicht `&[u8]`, und das ist hier die Pruefung
/// selbst: an der 32 haengt die Gleichverteilung, und ein Alphabet mit 31
/// oder 33 Zeichen uebersetzt nicht mehr. Ein Test dafuer waere eine
/// Zusicherung, die der Uebersetzer schon gibt.
const INVITE_ALPHABET: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";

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
    /// Die Serverregeln, frei formatiert. **Leerstring heisst: keine.**
    ///
    /// `String` und nicht `Option<String>`, anders als bei
    /// [`Guild::icon`]: dort heisst das Fehlen „kein Bild", und ein leerer
    /// Dateischluessel waere keine gueltige Form. Ein leerer Text ist aber
    /// eine gueltige Form und heisst dasselbe wie „kein Text" — zwei
    /// Schreibweisen fuer eine Aussage waeren eine zu viel, und jede
    /// Lesestelle muesste sie zusammenfalten. Dieselbe Wahl wie bei
    /// [`Guild::description`].
    ///
    /// Sind sie gesetzt, verlangt der Beitritt ihre Annahme. Eine **Fassung**
    /// tragen sie nicht: eine erneute Annahme geaenderter Regeln braeuchte
    /// eine Fassung je Regelwerk und eine Mitgliedschaft im Zustand
    /// „wartet". Das ist eine benannte Luecke und kein Versehen.
    pub rules: String,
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
    /// Bis wann dieses Mitglied stummgestellt ist, oder `None` fuer „kein
    /// Timeout".
    ///
    /// Ein **Zeitstempel an der Mitgliedschaft** und kein Loeschen und
    /// Wiederanlegen: Rollen, Beitrittszeitpunkt und die Mitgliedschaft
    /// selbst bleiben stehen. Das ist der ganze Unterschied zu einem Kick —
    /// ein Timeout endet von selbst, und danach ist alles wie vorher.
    ///
    /// `Option` und nicht ein Zeitpunkt in der Vergangenheit fuer „kein
    /// Timeout": in der Datenbank ist die Spalte `NULL`-faehig, und ein
    /// Vorgabewert waere dieselbe Aussage mit einer Luege im Wert. Auf dem
    /// Draht steht dafuer 0 — die Umrechnung macht `rookery-bus` an einer
    /// Stelle.
    ///
    /// Durchgesetzt wird er in [`crate::permissions::effective`] und damit
    /// auf dem Schreibpfad; abgefragt wird er dafuer ueber
    /// [`GuildMember::timed_out_at`].
    pub timeout_until_ms: Option<u64>,
}

impl GuildMember {
    /// Ob zu diesem Zeitpunkt ein Timeout laeuft.
    ///
    /// Nimmt die Uhrzeit herein und liest sie nicht selbst: der Vergleich
    /// gehoert dorthin, wo er einmal gemacht wird — in
    /// [`crate::visibility::Zugang::sicht`] —, und ein Modell, das die Uhr
    /// liest, ist eines, das sich nicht ohne Warten pruefen laesst.
    ///
    /// **Strikt groesser**: genau in der Millisekunde, in der der Timeout
    /// ablaeuft, ist er vorbei. Bei `>=` haette ein Timeout auf „jetzt" noch
    /// eine Millisekunde Wirkung, und das waere ein Zustand, den niemand
    /// setzen wollte.
    #[must_use]
    pub fn timed_out_at(&self, jetzt_ms: u64) -> bool {
        self.timeout_until_ms.is_some_and(|bis| bis > jetzt_ms)
    }
}

/// Eine Sperre: dieser Nutzer kommt in diesen Server nicht mehr hinein.
///
/// Sie haengt an der **Nutzer-ID** und an nichts sonst. Kein Feld fuer eine
/// IP, und das ist eine Entscheidung mit zwei Gruenden: es wird im ganzen
/// Projekt nirgends eine IP gespeichert, also waere das Feld eine Zusage
/// ohne Deckung — und selbst mit Daten waere es das falsche Werkzeug. Ein
/// IP-Ban trifft bei Mobilfunk und geteilten Anschluessen Fremde, die nie in
/// diesem Server waren, und ist gegen den Gemeinten wirkungslos, sobald
/// seine Adresse wechselt.
///
/// Eine eigene Snowflake hat sie nicht: sie **ist** das Paar aus Server und
/// Nutzer, dieselbe Lage wie bei [`GuildMember`]. Den Zeitpunkt traegt sie
/// darum als eigenes Feld — in einer Liste steht er neben dem Grund, und
/// ohne ihn waere die Ban-Liste eine Menge ohne Ordnung.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ban {
    /// In welchem Server.
    pub guild_id: Snowflake,
    /// Wer gesperrt ist.
    pub user_id: Snowflake,
    /// Wer gesperrt hat.
    ///
    /// Steht hier, obwohl es kein Audit-Log gibt — und genau deswegen: die
    /// Ban-Liste ist der **einzige** Ort, an dem eine Verwaltungsmassnahme
    /// dieses Systems ihren Urheber nennt. Beim Kick steht er nur im
    /// tracing-Log; dass das eine Luecke ist, steht an [`crate::Chat`].
    pub banned_by: Snowflake,
    /// Der Grund, frei formatiert. Leerstring heisst: keiner angegeben.
    pub reason: String,
    /// Wann gesperrt wurde, in Millisekunden seit der Unix-Epoche.
    pub created_at_ms: u64,
}

/// Ein Einladungslink.
///
/// Der Code ist der Schluessel und **keine Snowflake** — die Begruendung
/// steht an [`invite_code`], und sie ist der Grund, warum dieser Typ als
/// einziger im Modell nicht ueber eine ID identifiziert wird.
///
/// Eine aufgebrauchte Einladung wird **nicht** geloescht: sie bleibt mit
/// `uses == max_uses` stehen und ist damit ungueltig. So sieht ein Verwalter
/// in der Liste, dass sein Link benutzt wurde, statt dass er verschwindet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invite {
    /// Der Code, wie er in der Adresse steht.
    pub code: String,
    /// In welchen Server er fuehrt.
    pub guild_id: Snowflake,
    /// Wer ihn erzeugt hat.
    pub inviter_id: Snowflake,
    /// Wie viele Verwendungen erlaubt sind. **0 heisst unbegrenzt.**
    pub max_uses: u32,
    /// Wie viele Verwendungen verbraucht sind.
    pub uses: u32,
    /// Wann er ablaeuft, oder `None` fuer „laeuft nie ab".
    ///
    /// Zwei Konventionen fuer „keine Grenze" in einem Typ — hier ein `None`,
    /// bei [`Invite::max_uses`] eine 0 —, und das verlangen die Typen: eine
    /// Einladung mit null erlaubten Verwendungen gibt es nicht, also ist die
    /// 0 dort frei. Ein Zeitpunkt „nie" ist dagegen kein Zahlenwert, und ein
    /// Datum weit in der Zukunft waere eine Luege im Wert.
    pub expires_at_ms: Option<u64>,
    /// Wann er erzeugt wurde, in Millisekunden seit der Unix-Epoche.
    pub created_at_ms: u64,
}

impl Invite {
    /// Ob diese Einladung zu diesem Zeitpunkt noch gilt.
    ///
    /// Nimmt die Uhrzeit herein und liest sie nicht selbst, wie
    /// [`GuildMember::timed_out_at`] und aus demselben Grund.
    ///
    /// Das ist die Pruefung fuer die **Vorschau**. Der Beitritt prueft
    /// nicht hiermit, sondern ueber
    /// [`crate::store::InviteStore::consume`] — pruefend und erhoehend in
    /// einem Schritt, weil zwei Beitritte im selben Augenblick sonst beide
    /// hier bestehen und beide erhoehen. Wer das hier fuer die
    /// Zugangspruefung benutzt, baut genau diesen Wettlauf.
    #[must_use]
    pub fn valid_at(&self, jetzt_ms: u64) -> bool {
        let verbraucht = self.max_uses != 0 && self.uses >= self.max_uses;
        let abgelaufen = self.expires_at_ms.is_some_and(|bis| bis <= jetzt_ms);
        !verbraucht && !abgelaufen
    }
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

/// Ein Eintrag einer Umsortierung der Kanalliste.
///
/// Die **vollstaendige** Aussage ueber einen Kanal in der neuen Ordnung:
/// wohin er gehoert und an welche Stelle. `parent_id: None` heisst „in
/// keiner Kategorie" und nicht „unveraendert" — eine Umsortierung ist eine
/// Aussage ueber die Anordnung, und ein Eintrag, der die Kategorie
/// offenlaesst, machte aus „schiebe ihn nach oben" und „zieh ihn aus der
/// Kategorie" dieselbe Anfrage.
///
/// Ein eigener Typ und nicht ein Tripel wie `(Snowflake, i32,
/// Option<Snowflake>)` bei [`crate::Chat::reorder_roles`]: dort sind es
/// zwei Werte verschiedenen Typs, hier drei, und die beiden Snowflakes
/// darin sind vertauschbar, ohne dass es auffiele.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelPosition {
    /// Welcher Kanal.
    pub id: Snowflake,
    /// Seine neue Stelle in der Liste, kleiner zuerst.
    pub position: i32,
    /// Seine Kategorie danach; `None` heisst: in keiner.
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

/// Eine hochzuladende Datei, so wie sie an der Route ankommt.
///
/// Der Eingabetyp zu [`Attachment`], und absichtlich ein eigener: hier
/// stehen die Bytes und ein Name, den der Hochladende bestimmt, und sonst
/// nichts. Weder ID noch Schluessel noch Medientyp — die entstehen erst in
/// [`crate::Chat::send_message`], die ID aus dem Generator und die anderen
/// zwei aus dem Inhalt. Ein gemeinsamer Typ mit [`Attachment`] haette
/// Felder, die der Aufrufer fuellen *darf*, und damit die Gelegenheit, dem
/// Server den Medientyp einer Datei zu diktieren — geprueft wird er aber an
/// den magischen Bytes, nie an einer Behauptung.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAttachment {
    /// Der Name, den der Hochladende mitschickt. Geht durch
    /// [`normalize_filename`].
    pub filename: String,
    /// Der Inhalt.
    pub bytes: Vec<u8>,
}

/// Ein Anhang an einer Nachricht.
///
/// Der Verweis geht von hier zur Datei und nicht umgekehrt, wie bei jedem
/// Upload dieses Projekts: die Bytes liegen unter ihrem SHA-256 in `files`,
/// und diese Zeile sagt, dass eine Nachricht sie zeigt.
///
/// `filename` und `content_type` stehen **hier** und nicht in `files`, und
/// das ist die Entscheidung dieser Struktur: der Name gehoert dem Anhang und
/// nicht dem Inhalt. Zwei Nachrichten mit derselben Datei unter
/// verschiedenen Namen sind eine Zeile in `files` und zwei hier. Der
/// Medientyp steht aus demselben Grund dabei, obwohl `files` ihn auch
/// kennt — so kommt eine Anhangliste ohne einen Verbund (JOIN) ueber den
/// Bytespeicher aus, und ein Lesepfad fuer Anhaenge liest nie die Bytes.
///
/// Was hier **fehlt** und in `rookery.v1.Attachment` schon Feldnummern hat:
/// `width`, `height`, `duration_ms`, `blurhash`, `waveform`. Jedes davon
/// braeuchte einen Dekoder im Annahmepfad, und den verweigert
/// `11-datei-uploads.md` §11.4 mit Begruendung — ein Dekoder ist historisch
/// genau die Stelle, an der die Luecken sassen. Ein Feld, das der Dienst
/// heute mit 0 fuellen wuerde, waere eine Zusage, die niemand einloest; die
/// Oberflaeche zeigt darum einen Anhang ohne bekannte Masse als Datei und
/// nicht als Kachel in erfundener Groesse.
///
/// Und es fehlt die **Adresse**. `rookery.v1.Attachment.url` bleibt leer,
/// weil die Adresse einer privaten Datei kurzlebig signiert ist und ein
/// Ereignis aus dem Resume-Puffer sie abgelaufen ausliefern wuerde. Der
/// Client baut sie aus [`Attachment::file_key`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    /// Eigene Snowflake.
    ///
    /// Eine eigene und nicht der Dateischluessel als Kennung: auf dem Draht
    /// ist `rookery.v1.Attachment.id` eine `fixed64`, und derselbe Inhalt
    /// darf zweimal in derselben Nachricht haengen (zwei Namen, eine Zeile
    /// in `files`). Der Schluessel waere dann kein Schluessel.
    pub id: Snowflake,
    /// Wo die Bytes liegen: der SHA-256 ihres Inhalts.
    pub file_key: FileKey,
    /// Der Name, den der Hochladende mitgeschickt hat.
    pub filename: String,
    /// Der **erkannte** Medientyp, aus `rookery_files::sniff` und nie aus
    /// einer Behauptung des Clients.
    pub content_type: String,
    /// Die Groesse in Bytes.
    ///
    /// Gespeichert und nicht aus den Bytes gerechnet: eine Anhangliste soll
    /// „1,2 MiB" sagen koennen, ohne die Datei zu laden. Dass derselbe
    /// Inhalt in `files` dieselbe Laenge hat, ist dabei kein Widerspruch,
    /// sondern der Grund, warum die Zahl hier nie falsch werden kann — die
    /// Bytes unter einem Schluessel aendern sich nicht.
    pub size: u64,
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
    /// Die Anhaenge, **in der Reihenfolge, in der sie hochgeladen wurden**.
    ///
    /// Leer heisst: keine. Darum `Vec` und nicht `Option<Vec<..>>`, mit
    /// derselben Begruendung wie bei [`Message::mentions`] — eine leere
    /// Liste und „keine Liste" wuerden dasselbe bedeuten.
    ///
    /// Die Reihenfolge ist eine Zusage und keine Nebenwirkung: sie steht in
    /// `message_attachments.position`, und der Lesepfad sortiert danach.
    /// Ohne sie haengte die Abfolge an der Rueckgabeordnung einer Abfrage
    /// ohne `ORDER BY`, und die ist in PostgreSQL ausdruecklich keine.
    pub attachments: Vec<Attachment>,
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

/// Prueft und normalisiert die Serverregeln.
///
/// Leerstring ist erlaubt und bedeutet: **keine Regeln** — und damit auch,
/// dass der Beitritt keine Annahme verlangt. Das ist der Weg, Regeln wieder
/// abzuschaffen, und darum darf er nicht an einer Mindestlaenge scheitern.
///
/// Unsichtbare Zeichen werden abgelehnt, wie bei
/// [`normalize_guild_description`] und aus demselben Grund: ein Regelwerk
/// wird gelesen, und ein Richtungszeichen darin kann den Text in der Anzeige
/// umdrehen. Anders als bei [`normalize_content`], wo U+200D Emoji-Sequenzen
/// verbindet — ein Regelwerk braucht das nicht.
///
/// # Fehler
///
/// [`Error::InvalidArgument`] mit dem Feld `rules`.
pub fn normalize_guild_rules(raw: &str) -> Result<String, Error> {
    let rules = raw.trim().to_owned();
    if rules.chars().count() > GUILD_RULES_MAX {
        return Err(Error::invalid(
            "rules",
            format!("hoechstens {GUILD_RULES_MAX} Zeichen"),
        ));
    }
    if rookery_core::text::has_invisible(&rules) {
        return Err(Error::invalid(
            "rules",
            "keine Steuer- oder Richtungszeichen".to_owned(),
        ));
    }
    Ok(rules)
}

/// Prueft und normalisiert den Grund einer Sperre.
///
/// Leerstring ist erlaubt und bedeutet: keiner angegeben. Ein Grund zur
/// Pflicht zu machen klingt gut und ergibt „asdf" — die Zahl der Baene mit
/// echtem Grund steigt davon nicht.
///
/// # Fehler
///
/// [`Error::InvalidArgument`] mit dem Feld `reason`.
pub fn normalize_ban_reason(raw: &str) -> Result<String, Error> {
    let reason = raw.trim().to_owned();
    if reason.chars().count() > BAN_REASON_MAX {
        return Err(Error::invalid(
            "reason",
            format!("hoechstens {BAN_REASON_MAX} Zeichen"),
        ));
    }
    if rookery_core::text::has_invisible(&reason) {
        return Err(Error::invalid(
            "reason",
            "keine Steuer- oder Richtungszeichen".to_owned(),
        ));
    }
    Ok(reason)
}

/// Prueft den Endzeitpunkt eines Timeouts gegen die Uhr des Aufrufers.
///
/// Zwei Grenzen, und beide haben einen Grund:
///
/// - **Ein Zeitpunkt in der Vergangenheit wird abgelehnt** und nicht als
///   „Timeout aufheben" gelesen. Das Aufheben hat seinen eigenen Weg (ein
///   `DELETE`), und zwei Bedeutungen fuer einen Aufruf waeren die
///   Gelegenheit, mit einer falsch gerechneten Dauer versehentlich zu
///   entsperren.
/// - **Nicht weiter als [`TIMEOUT_MAX_MS`] in die Zukunft.** Die Begruendung
///   steht an der Konstante: ein Timeout ohne Ende waere ein Ban ohne
///   Ban-Liste.
///
/// Die Uhr kommt herein und wird nicht gelesen, wie bei
/// [`GuildMember::timed_out_at`] — so laesst sich die Grenze pruefen, ohne
/// 28 Tage zu warten.
///
/// # Fehler
///
/// [`Error::InvalidArgument`] mit dem Feld `until_ms`.
pub fn check_timeout(bis_ms: u64, jetzt_ms: u64) -> Result<u64, Error> {
    if bis_ms <= jetzt_ms {
        return Err(Error::invalid(
            "until_ms",
            "muss in der Zukunft liegen; zum Aufheben gibt es DELETE".to_owned(),
        ));
    }
    if bis_ms - jetzt_ms > TIMEOUT_MAX_MS {
        return Err(Error::invalid(
            "until_ms",
            format!(
                "hoechstens {} Tage in der Zukunft",
                TIMEOUT_MAX_MS / (24 * 60 * 60 * 1000)
            ),
        ));
    }
    Ok(bis_ms)
}

/// Prueft einen Einladungscode, **bevor** er in eine Abfrage geht.
///
/// Die Pruefung steht vor der Datenbank und nicht hinter ihr, damit kein
/// beliebiger Pfad zur Abfrage wird: `code` kommt aus einem URL-Segment, und
/// ein zehn Kilobyte langes Segment soll nicht zum Primaerschluesselvergleich
/// einer Tabelle werden. Dasselbe Argument wie bei
/// [`rookery_files::FileKey`], nur eine Ebene weniger scharf — hier geht es
/// nicht um einen Pfad, sondern um Arbeit.
///
/// Geprueft wird gegen das Alphabet der Erzeugung, nicht gegen die Laenge der
/// Erzeugung: siehe [`INVITE_CODE_MAX`].
///
/// # Fehler
///
/// [`Error::InvalidArgument`] mit dem Feld `code`.
pub fn check_invite_code(raw: &str) -> Result<(), Error> {
    if raw.is_empty() || raw.len() > INVITE_CODE_MAX {
        return Err(Error::invalid(
            "code",
            format!("1 bis {INVITE_CODE_MAX} Zeichen"),
        ));
    }
    // Byteweise und nicht zeichenweise: das Alphabet ist ASCII, und ein
    // Mehrbyte-Zeichen hat in jedem seiner Bytes das hohe Bit gesetzt — es
    // kann also keinem Alphabetzeichen gleichen und faellt hier heraus.
    if !raw.bytes().all(|b| INVITE_ALPHABET.contains(&b)) {
        return Err(Error::invalid(
            "code",
            "kein gueltiger Einladungscode".to_owned(),
        ));
    }
    Ok(())
}

/// Prueft die Grenzen, mit denen eine Einladung angelegt wird.
///
/// Beide Nullen heissen „keine Grenze" — `max_uses == 0` unbegrenzt,
/// `max_age_s == 0` laeuft nie ab —, und beide sind damit immer erlaubt.
/// Geprueft wird nur die Obergrenze; die Begruendung steht an
/// [`INVITE_MAX_USES_MAX`] und [`INVITE_MAX_AGE_MAX_S`].
///
/// # Fehler
///
/// [`Error::InvalidArgument`] mit dem Feld `max_uses` oder `max_age_s`.
pub fn check_invite_limits(max_uses: u32, max_age_s: u64) -> Result<(), Error> {
    if max_uses > INVITE_MAX_USES_MAX {
        return Err(Error::invalid(
            "max_uses",
            format!("hoechstens {INVITE_MAX_USES_MAX}; 0 heisst unbegrenzt"),
        ));
    }
    if max_age_s > INVITE_MAX_AGE_MAX_S {
        return Err(Error::invalid(
            "max_age_s",
            format!("hoechstens {INVITE_MAX_AGE_MAX_S} Sekunden; 0 heisst: laeuft nie ab"),
        ));
    }
    Ok(())
}

/// Ein neuer Einladungscode.
///
/// Acht Zeichen aus einem Alphabet von 32 — rund 40 Bit. „Nicht erratbar"
/// heisst hier: wer alle Codes durchprobieren will, braucht im Schnitt 2^39
/// Versuche, und jeder davon ist eine Anfrage.
///
/// **Woher die Zufaelligkeit kommt:** `getrandom`, also der CSPRNG des
/// Betriebssystems (`getrandom(2)` bzw. `arc4random`) — dieselbe Quelle, aus
/// der das Argon2-Salz der Anmeldung kommt. Ausdruecklich **keine**
/// Snowflake: die traegt ihren Entstehungszeitpunkt, und wer einen Code
/// kennt, koennte die Codes der Nachbarmillisekunden aufzaehlen. Und
/// ausdruecklich nicht ein Zaehler oder ein Hash aus der Server-ID — beides
/// ist ableitbar.
///
/// Das Alphabet laesst `l`, `1`, `O` und `0` weg: ein Code wird vorgelesen
/// und abgetippt, und zwei Zeichen, die gleich aussehen, sind ein
/// Supportfall. Keine Grossbuchstaben neben Kleinbuchstaben, aus demselben
/// Grund. Das `i` **bleibt** drin, und das ist die eine Stelle, an der die
/// Lesbarkeit der Rechnung weichen musste: ohne `i`, `l` und `o` bliebe das
/// Alphabet bei 31 Zeichen, und 31 teilt 256 nicht.
///
/// Die Verteilung ist gleichmaessig, weil 256 ohne Rest durch 32 teilbar ist
/// — ein `% 32` auf ein Byte waere sonst leicht zugunsten der ersten Zeichen
/// verzerrt. Das ist bei 40 Bit kein Sicherheitsproblem, aber es waere eine
/// Stelle, an der jemand spaeter ein Alphabet mit 33 Zeichen einsetzt und
/// die Verzerrung nicht sieht. Darum **genau 32**, und der Typ von
/// [`INVITE_ALPHABET`] haelt es fest.
///
/// # Fehler
///
/// [`Error::Internal`], wenn das Betriebssystem keine Zufallsbytes liefert.
/// Das ist kein Eingabefehler und keiner, an dem der Aufrufer etwas aendern
/// kann — aber ein Code aus einer Ersatzquelle waere schlimmer als keiner.
pub fn invite_code() -> Result<String, Error> {
    let mut rohe = [0_u8; INVITE_CODE_LEN];
    getrandom::getrandom(&mut rohe)
        .map_err(|e| Error::internal(format!("keine Zufallsbytes fuer den Einladungscode: {e}")))?;
    Ok(rohe
        .iter()
        .map(|b| char::from(INVITE_ALPHABET[usize::from(*b) % INVITE_ALPHABET.len()]))
        .collect())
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
/// **Leer ist erlaubt**, und das war es nicht immer. Hier stand die Pruefung
/// „darf nicht leer sein" samt dem Hinweis, dass sie wandert, sobald es
/// Anhaenge gibt. Jetzt gibt es sie: eine Nachricht braucht Text **oder**
/// mindestens einen Anhang, und diese Funktion sieht nur den Text. Geprueft
/// wird es darum in [`crate::Chat::send_message`], wo beides zusammen
/// bekannt ist. Ein `if content.is_empty()` hier **und** dort waeren zwei
/// Pruefungen fuer eine Regel, und die zweite entscheidet irgendwann
/// anders.
///
/// # Fehler
///
/// [`Error::InvalidArgument`] mit dem Feld `content`.
pub fn normalize_content(raw: &str) -> Result<String, Error> {
    let content = raw.trim();
    if content.chars().count() > CONTENT_MAX {
        return Err(Error::invalid(
            "content",
            format!("hoechstens {CONTENT_MAX} Zeichen"),
        ));
    }
    Ok(content.to_owned())
}

/// Prueft und normalisiert den Dateinamen eines Anhangs.
///
/// Der Name kommt vom Hochladenden und wird **nicht** erfunden: ein Anhang
/// ohne Namen wird abgelehnt und bekommt nicht seinen Dateischluessel als
/// Beschriftung. Ein 64-Zeichen-Hexwort an einer Datei saehe aus wie ein
/// Name und waere keiner.
///
/// Was geprueft wird und warum:
///
/// * **Leer nicht.** Siehe oben.
/// * **Hoechstens [`ATTACHMENT_FILENAME_MAX`] Zeichen**, in Zeichen und
///   nicht in Bytes — dieselbe Begruendung wie bei [`normalize_content`].
/// * **Keine Steuer- und Richtungszeichen.** U+202E dreht die Anzeige des
///   Namens um; damit sieht `gpj.exe` wie `exe.jpg` aus. Das ist der
///   klassische Weg, eine Datei als etwas anderes auszugeben, und er faellt
///   hier und nicht in jeder Oberflaeche einzeln.
/// * **Kein `/`, kein `\`, kein `..` als ganzer Name.** Der Name ist
///   **kein** Pfad und wird nirgends einer: die Bytes liegen unter ihrem
///   Hash, und ausgeliefert wird nach [`Attachment::file_key`]. Die
///   Pruefung steht trotzdem, weil der Client den Namen in ein
///   `download`-Attribut schreibt und ein Browser daraus einen Pfad auf der
///   Platte des Lesers macht. Verworfen: Verzeichnisanteile abschneiden
///   (`basename`). Das waere stillschweigend ein anderer Name als der
///   geschickte, und wer `a/b.png` hochlaedt, bekaeme `b.png` ohne zu
///   erfahren, dass etwas passiert ist.
///
/// # Fehler
///
/// [`Error::InvalidArgument`] mit dem Feld `filename`.
pub fn normalize_filename(raw: &str) -> Result<String, Error> {
    let name = raw.trim();
    let unbrauchbar = |msg: String| Error::invalid("filename", msg);

    if name.is_empty() {
        return Err(unbrauchbar("darf nicht leer sein".to_owned()));
    }
    if name.chars().count() > ATTACHMENT_FILENAME_MAX {
        return Err(unbrauchbar(format!(
            "hoechstens {ATTACHMENT_FILENAME_MAX} Zeichen"
        )));
    }
    if rookery_core::text::has_invisible(name) {
        return Err(unbrauchbar(
            "keine Steuer- oder Richtungszeichen".to_owned(),
        ));
    }
    if name.contains('/') || name.contains('\\') || name == ".." || name == "." {
        return Err(unbrauchbar("ein Dateiname und kein Pfad".to_owned()));
    }
    Ok(name.to_owned())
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
