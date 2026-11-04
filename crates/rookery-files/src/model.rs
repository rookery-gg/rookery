//! Art, Zweck, Groesse und Name einer Datei — und die Pruefungen, die vor
//! dem Speicher stehen.

use rookery_core::Error;
use sha2::{Digest as _, Sha256};

/// Das Feld, auf das sich eine abgelehnte Datei bezieht.
///
/// Fest und nicht als Parameter: der Hochladeweg hat genau ein Dateifeld,
/// und ein Aufrufer, der hier einen eigenen Namen einsetzen darf, setzt
/// irgendwann an zwei Stellen zwei verschiedene ein.
const FIELD: &str = "file";

/// Die Arten, die hochgeladen werden duerfen.
///
/// **Kein SVG.** Ein SVG ist kein Bild, sondern ein Dokument: es darf
/// `<script>`, `onload` und externe Verweise enthalten, und ein Browser
/// fuehrt das aus, wenn er die Datei direkt oeffnet. Ein hochgeladenes
/// Serverlogo waere damit ein Weg, fremden Quelltext unter unserer Adresse
/// auszuliefern — also XSS. Es gaebe einen Mittelweg (saeubern mit einer
/// Positivliste von Elementen und Attributen), aber ein Saeuberer ist eine
/// eigene Abhaengigkeit mit eigener Angriffsflaeche, und Vektorgrafik bringt
/// einem Logo von 128 Pixeln nichts ein.
// Ausdruecklich nicht `#[non_exhaustive]`, und aus demselben Grund wie bei
// `rookery_chat::ChannelKind`: eine neue Art soll jede Stelle, die Arten
// abbildet — magische Bytes, MIME-Typ, Rueckweg aus der Datenbank —, als
// Uebersetzungsfehler treffen und nicht als stillen Standardfall.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileKind {
    /// PNG.
    Png,
    /// JPEG.
    Jpeg,
    /// WebP.
    Webp,
    /// GIF.
    Gif,
}

impl FileKind {
    /// Der Medientyp, unter dem die Datei ausgeliefert wird.
    #[must_use]
    pub const fn as_mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Gif => "image/gif",
        }
    }
}

/// Wofuer eine Datei hochgeladen wird.
///
/// Der Zweck entscheidet ueber die Grenze, nicht die Art: ein Banner ist
/// breiter als ein Logo und darf darum mehr wiegen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FilePurpose {
    /// Ein Logo, also ein kleines quadratisches Bild.
    Icon,
    /// Ein Banner, also ein breites Bild im Kopf einer Seite.
    Banner,
    /// Ein Anhang an einer Nachricht.
    ///
    /// Der erste **private** Zweck: ein Anhang haengt in einem Kanal, den
    /// eine Rechte-Ueberschreibung verbergen kann, und wird darum nur unter
    /// einer kurzlebig signierten Adresse ausgeliefert. Siehe
    /// [`FilePurpose::public_delivery`].
    Attachment,
}

impl FilePurpose {
    /// Alle Zwecke, damit ein Test ueber sie laufen kann.
    ///
    /// Sie ist die eine bewusste Luecke dieser Datei: eine neue **Art**
    /// faellt in [`FileKind::as_mime`] als Uebersetzungsfehler auf, ein
    /// neuer **Zweck** faellt hier nicht auf — wer einen hinzufuegt und die
    /// Liste vergisst, nimmt ihn nur aus der Pruefung heraus. Darum steht
    /// sie direkt neben [`FilePurpose::max_bytes`] und nicht irgendwo sonst.
    pub const ALL: &'static [Self] = &[Self::Icon, Self::Banner, Self::Attachment];

    /// Ob eine Datei dieses Zwecks **ohne Signatur** ausgeliefert werden
    /// darf.
    ///
    /// Das ist die Unterscheidung, an der die signierte Auslieferung haengt,
    /// und sie haengt am **Zweck** und nicht an der Route. Der Grund ist,
    /// dass es nur eine Route gibt: `GET /api/v1/files/{key}` liefert heute
    /// Serverlogo und Serverbanner aus, und die sind absichtlich
    /// oeffentlich. Ein Logo, das nur mit kurzlebiger Signatur laedt, bricht
    /// jede Einladungsseite und jeden Zwischenspeicher — eine
    /// signaturpflichtige Route waere also keine Verschaerfung, sondern ein
    /// Rueckschritt.
    ///
    /// Verworfen: die Signatur an der Route festmachen und private Dateien
    /// unter einem zweiten Pfad ausliefern. Dann waere jeder Anhang unter
    /// dem **ersten** Pfad weiter ohne Signatur zu holen, und die Pruefung
    /// am zweiten waere Zierde.
    ///
    /// Dieser `match` hat bewusst **keinen** `_`-Zweig: ein neuer Zweck soll
    /// hier als Uebersetzungsfehler auftauchen und nicht still auf
    /// „oeffentlich" fallen. Das ist genau die Luecke, die
    /// [`FilePurpose::ALL`] hat und die dort benannt ist.
    #[must_use]
    pub const fn public_delivery(self) -> bool {
        match self {
            // Ein Logo und ein Banner sieht jeder, der den Server sieht —
            // auf der Einladungsseite auch, wer ihn nicht sieht. Beides
            // steht in einem `<img>`, das keinen Kopf schicken kann.
            Self::Icon | Self::Banner => true,
            // Ein Anhang haengt in einem Kanal, und wer ihn sehen darf,
            // entscheidet die Rechnung aus Rollen und Ueberschreibungen —
            // oder, ohne Server, die Teilnahme. Beides kann die
            // Auslieferungsroute nicht wissen, sie hat nur den Schluessel.
            // Also die Signatur, und die Rechtepruefung dort, wo die
            // Adresse ausgegeben wird.
            //
            // Der Preis steht in 11-datei-uploads.md §11.6 und gehoert
            // hierher, weil er jetzt eintritt: „oeffentlich gewinnt" heisst,
            // dass ein Anhang ohne Signatur lesbar ist, *wenn* Byte fuer
            // Byte dasselbe Bild in dieser Rookery schon als Logo oder
            // Banner liegt. Wer das ausnutzen will, muss die Bytes vorher
            // haben — also schon kennen, was er damit erfaehrt.
            Self::Attachment => false,
        }
    }

    /// Die groesste Datei, die fuer diesen Zweck angenommen wird.
    ///
    /// Zahlen und **kein** Wert in `rookery_core::Config`: eine Grenze ist
    /// eine Eigenschaft des Formats, ein Schalter waere die Gelegenheit, 0
    /// oder ein Gigabyte einzutragen — das erste macht jeden Upload
    /// unmoeglich, das zweite den Prozess angreifbar, und beides faellt
    /// erst im Betrieb auf. Was Betreiber wirklich begrenzen wollen, ist
    /// der Platz je Server; dieses Kontingent steht in der Roadmap und
    /// bringt dann seine eigene Konfiguration mit, samt Zaehlung und
    /// Fehlermeldung.
    ///
    /// Die Grenze gilt zweimal: die Hochlade-Route setzt sie als
    /// `DefaultBodyLimit`, damit ein zu grosser Koerper gar nicht gelesen
    /// wird, und [`crate::Files::store`] prueft sie noch einmal gegen die
    /// wirkliche Laenge — ein Aufrufer ohne Router darf daran nicht
    /// vorbeikommen.
    #[must_use]
    pub const fn max_bytes(self) -> usize {
        match self {
            // Ein Logo wird in 128 Pixeln angezeigt. 2 MiB sind dafuer
            // grosszuegig und fangen trotzdem die Kamera-Aufnahme ab, die
            // jemand versehentlich hochlaedt.
            Self::Icon => 2 * 1024 * 1024,
            // Ein Banner ist breit, und ein Foto in Bannerbreite ist
            // schnell ein paar Megabyte.
            Self::Banner => 8 * 1024 * 1024,
            // 25 MiB, und das ist **nicht** grosszuegig gewaehlt, sondern
            // so klein, wie der Speicher es verlangt: die Bytes liegen in
            // PostgreSQL, und es wird nicht gestreamt — beim Annehmen wie
            // beim Ausliefern steht die ganze Datei im Arbeitsspeicher des
            // API-Prozesses. Hier ist PostgreSQL als Bytespeicher am Ende,
            // und die Zahl sagt das. S3/Garage hinter derselben Naht
            // (`FileStore`) ist der Weg, auf dem sie steigen darf; das ist
            // ein eigenes Vorhaben und nicht dieser Schritt.
            //
            // Ueber dieser Grenze stehen zwei weitere, die es bei Logo und
            // Banner nicht gab, weil dort eine Anfrage genau eine Datei
            // traegt: hoechstens zehn Anhaenge je Nachricht und hoechstens
            // 50 MiB je Anfrage. Beide stehen in `rookery_chat::model`
            // neben der Pruefung, die sie zieht — hier waeren sie eine
            // Aussage ueber eine Anfrage, und diese Kiste kennt keine.
            Self::Attachment => 25 * 1024 * 1024,
        }
    }
}

// Hier stand eine Konstante MAX_UPLOAD_BYTES: das Maximum ueber alle
// Zwecke, als eine Grenze fuer die ganze /api/v1-Ebene. Sie ist weg, und
// zwar nicht aus Ordnungsliebe. Eine Grenze an der Ebene hat auch
// /auth/register und jeden anderen JSON-Pfad von axums 2 MiB auf 8 MiB
// gehoben — eine Erlaubnis fuer Pfade, die keine Datei annehmen. Seit jede
// Hochlade-Route die Grenze ihres Zwecks selbst setzt, hatte die Konstante
// keinen Nutzer mehr ausser ihrem eigenen Test, und eine oeffentliche
// Konstante, die niemand benutzt, ist eine Zusage, die niemand einloest.
// Wer eine Obergrenze ueber alle Zwecke braucht, bildet sie aus
// FilePurpose::ALL an der Stelle, die sie braucht.

/// Erkennt die Art einer Datei an ihren ersten Bytes.
///
/// Geprueft wird der Inhalt, **nie** die Endung des Dateinamens und nie der
/// `Content-Type`, den der Client mitschickt: beides bestimmt der Hochladende,
/// und wer eine HTML-Datei `logo.png` nennt, hat damit keine PNG-Datei
/// gemacht. Die Kennungen sind die der jeweiligen Formatbeschreibung.
///
/// Mehr als die Kennung wird nicht geprueft. Dass eine Datei mit PNG-Kennung
/// auch ein vollstaendiges, dekodierbares PNG ist, sagt diese Funktion nicht
/// zu — das wuerde einen Dekoder im Annahmepfad bedeuten, und ein Dekoder ist
/// genau die Stelle, an der sich historisch die Luecken fanden. Ausgeliefert
/// wird darum mit `nosniff` und einer Content-Security-Policy, die auch ein
/// als Bild getarntes Dokument nicht ausfuehren laesst.
///
/// # Fehler
///
/// [`Error::InvalidArgument`] mit dem Feld `file`, wenn die Bytes zu keiner
/// erlaubten Art gehoeren — auch bei einer leeren oder abgeschnittenen Datei.
pub fn sniff(bytes: &[u8]) -> Result<FileKind, Error> {
    // PNG: die acht Bytes sind mit Absicht so gewaehlt, dass eine
    // Uebertragung, die Zeilenenden umschreibt, sie zerstoert.
    if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Ok(FileKind::Png);
    }
    // JPEG: SOI, danach der erste Marker. Das vierte Byte unterscheidet
    // JFIF, Exif und die uebrigen Varianten und interessiert hier nicht.
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Ok(FileKind::Jpeg);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Ok(FileKind::Gif);
    }
    // WebP sitzt in einem RIFF-Behaelter: `RIFF`, vier Bytes Laenge, dann
    // die Art des Behaelters. Die Laenge wird uebersprungen und nicht
    // geprueft — sie gegen die wirkliche Groesse zu halten waere der Anfang
    // eines Parsers, und der gehoert nicht in diese Funktion.
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return Ok(FileKind::Webp);
    }
    Err(Error::invalid(
        FIELD,
        "kein erlaubtes Bildformat; erlaubt sind PNG, JPEG, WebP und GIF",
    ))
}

/// Der Name einer Datei im Speicher: der SHA-256 ihres Inhalts, hexadezimal
/// und klein geschrieben.
///
/// **Inhaltsadressiert**, und das aus drei Gruenden:
///
/// 1. Gleicher Inhalt ergibt gleichen Schluessel. Laden hundert Server
///    dasselbe Logo hoch, liegt es einmal im Speicher.
/// 2. Die Adresse aendert sich mit dem Inhalt. Darum darf jeder
///    Zwischenspeicher — Browser, CDN, Proxy — sie **unbegrenzt** halten:
///    eine Antwort kann nie veralten, weil ein geaendertes Bild unter einer
///    anderen Adresse steht. Ohne das braeuchte jedes Logo eine Abfrage mit
///    `If-Modified-Since` bei jedem Seitenaufbau.
/// 3. Der Schluessel kommt aus einem URL-Pfad. Ohne die Pruefung in
///    [`FileKey::parse`] waere `../../etc/passwd` ein Schluessel, und was
///    ein nachgereichter Speicher daraus macht — ein Dateiname, ein
///    S3-Objektpfad —, entscheidet dann der Anfragende. Darum gibt es keinen
///    Weg zu einem `FileKey`, der nicht durch eine Pruefung fuehrt.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileKey(String);

/// Laenge eines SHA-256 in Hexadezimalschreibweise.
const KEY_LEN: usize = 64;

impl FileKey {
    /// Der Schluessel zu einem Inhalt.
    #[must_use]
    pub fn from_content(bytes: &[u8]) -> Self {
        use std::fmt::Write as _;

        let hash = Sha256::digest(bytes);
        let mut hex = String::with_capacity(KEY_LEN);
        for byte in hash {
            // `write!` in einen String kann nicht scheitern; das Ergebnis
            // wird darum verworfen und nicht in einen Fehler verwandelt, den
            // kein Aufrufer behandeln koennte.
            let _ = write!(hex, "{byte:02x}");
        }
        Self(hex)
    }

    /// Ein Schluessel aus einer Zeichenkette, etwa aus einem URL-Pfad.
    ///
    /// Akzeptiert genau 64 kleine Hexadezimalzeichen. Grossbuchstaben werden
    /// **nicht** umgeschrieben, sondern abgelehnt: sonst haette derselbe
    /// Inhalt mehrere gueltige Adressen, und damit mehrere Eintraege in
    /// jedem Zwischenspeicher und mehrere ETags fuer dieselben Bytes.
    ///
    /// # Fehler
    ///
    /// [`Error::InvalidArgument`] mit dem Feld `key`.
    pub fn parse(raw: &str) -> Result<Self, Error> {
        let unbrauchbar = || {
            Error::invalid(
                "key",
                format!("{KEY_LEN} kleine Hexadezimalzeichen erwartet"),
            )
        };
        if raw.len() != KEY_LEN {
            return Err(unbrauchbar());
        }
        // Ausgeschrieben als Bereich und nicht ueber `is_ascii_hexdigit`:
        // das wuerde auch `A`–`F` durchlassen, und genau die sollen hier
        // scheitern.
        if !raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(unbrauchbar());
        }
        Ok(Self(raw.to_owned()))
    }

    /// Der Schluessel als Zeichenkette.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for FileKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Eine Datei, wie sie im Speicher liegt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredFile {
    /// Der Schluessel, also der Hash des Inhalts.
    pub key: FileKey,
    /// Die erkannte Art. Kommt aus [`sniff`] und nie vom Client.
    pub kind: FileKind,
    /// Der Inhalt.
    pub bytes: Vec<u8>,
    /// Ob diese Bytes ohne Signatur ausgeliefert werden duerfen.
    ///
    /// Kommt beim Ablegen aus [`FilePurpose::public_delivery`]. Dass das
    /// **hier** steht und nicht in der Zeile des Servers, ist eine
    /// Entscheidung mit einem Preis, und beides gehoert benannt:
    ///
    /// Die Auslieferungsroute hat nur den Schluessel. Woher sie wissen
    /// soll, ob er zu einem Logo oder zu einem Anhang gehoert, hat genau
    /// zwei Antworten: entweder sie fragt die Verweistabellen („ist dieser
    /// Schluessel irgendwo ein Serverlogo?"), oder es steht an der Datei.
    /// Die erste waere die genauere — der Verweis geht ohnehin von der
    /// Gilde zur Datei und nicht umgekehrt (`0005_files.sql`) — kostet aber
    /// eine zweite Abfrage je Abruf und je neuem oeffentlichen Zweck eine
    /// weitere Tabelle in derselben Abfrage. Also hier.
    ///
    /// Der Preis: der Schluessel ist der Inhalt, und derselbe Inhalt ist
    /// **eine** Zeile. Wer dieselben Bytes einmal als Logo und einmal als
    /// Anhang ablegt, hat eine Datei mit zwei Zwecken. Die Regel dafuer
    /// steht in [`crate::FileStore::put`] und lautet „oeffentlich
    /// gewinnt" — die andere Richtung waere die schlimmere, weil sie einem
    /// Logo die oeffentliche Auslieferung nehmen koennte, indem jemand
    /// dieselben Bytes als Anhang schickt.
    pub public_delivery: bool,
}
