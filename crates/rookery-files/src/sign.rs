//! Kurzlebig signierte Adressen fuer private Dateien.
//!
//! # Was das ist
//!
//! Eine Adresse der Form
//!
//! ```text
//! GET /api/v1/files/{key}?exp=<ms>&sig=<hmac>
//! ```
//!
//! mit `sig` = HMAC-SHA256 ueber Schluessel und Ablauf, unter einem
//! Geheimnis aus der Konfiguration. Wer die Adresse hat, liest die Datei bis
//! `exp`; danach nicht mehr.
//!
//! # Warum kein Nutzer-Token in der Signatur
//!
//! Weil die Adresse in einem `<img src="...">` stehen soll. Ein `<img>`
//! schickt keinen `Authorization`-Kopf, und Cookies gibt es in Rookery
//! nicht. Haengte die Signatur am Nutzer, braeuchte jeder Leser eine eigene
//! Adresse, und der Zwischenspeicher des Browsers haette je Leser einen
//! eigenen Eintrag — bei einer Bildergalerie in einem Kanal ist das der
//! Unterschied zwischen benutzbar und nicht.
//!
//! Der Preis steht deshalb hier, damit ihn niemand uebersieht: eine
//! signierte Adresse ist **weitergebbar**. Wer sie hat, liest die Datei bis
//! zum Ablauf, auch ohne Mitgliedschaft. Das ist dieselbe Zusage, die
//! Discord macht, und sie ist keine Rechtepruefung — gepruefte Rechte
//! stehen davor, naemlich dort, wo die Adresse ausgegeben wird. Die kurze
//! Lebensdauer begrenzt den Schaden, sie verhindert ihn nicht.
//!
//! # Warum das Geheimnis aus der Konfiguration kommt
//!
//! Und nicht je Prozess erzeugt wird, obwohl das bequemer waere: zwei Knoten
//! wuerden einander die Adressen nicht glauben. Der erste gibt eine
//! signierte Adresse heraus, der Lastverteiler schickt den Abruf zum
//! zweiten, und der sieht eine Signatur unter einem Geheimnis, das er nicht
//! hat — ein 404 fuer ein Bild, das es gibt, abhaengig davon, welchen Knoten
//! man erwischt. Das ist genau die Regel „kein Zustand im Prozess, der auch
//! zwischen Knoten gelten muss", und sie faellt in der Entwicklung mit einem
//! Prozess nie auf.
//!
//! Darum bricht `rookery-server` beim Start ab, wenn
//! `ROOKERY_FILE_URL_SECRET` fehlt, statt sich eines zu erzeugen.

use hmac::{Hmac, Mac as _};
use rookery_core::Error;
use sha2::Sha256;
use subtle::ConstantTimeEq as _;

use crate::model::FileKey;

/// Kuerzestes Geheimnis, das angenommen wird, in Bytes.
///
/// 32 Bytes sind die Blockausgabe von SHA-256; weniger ist kein Schutz,
/// sondern ein Gefuehl davon. Die Pruefung steht **nur** hier und nicht
/// zusaetzlich in `rookery_core::Config`: zwei Stellen mit derselben Regel
/// laufen auseinander, und `rookery-core` darf von dieser Kiste nichts
/// wissen — die Abhaengigkeit geht in die andere Richtung.
pub const MIN_SECRET_LEN: usize = 32;

/// Wie lange eine frisch ausgegebene Adresse gilt.
///
/// Minuten und nicht Stunden: die Adresse ist weitergebbar, und die
/// Lebensdauer ist das einzige, was den Schaden einer weitergegebenen
/// Adresse begrenzt. Minuten und nicht Sekunden, weil ein Client, dessen
/// Adresse zwischen Laden der Nachrichtenliste und Laden des Bildes
/// ablaeuft, sie sofort wieder holen muesste — und weil ein Zwischenspeicher
/// sonst gar nichts mehr halten kann.
///
/// Fuer den Ablauf gilt die Uhr des ausliefernden Knotens. Zwei Knoten mit
/// Uhren, die weit auseinanderliegen, lehnen einander die Adressen ab oder
/// halten sie zu lange; dagegen steht NTP und kein Code von uns. Benannte
/// Luecke, weil sie sonst als „manchmal 404" auffaellt.
pub const TTL_MS: u64 = 5 * 60 * 1000;

/// Bereichstrennung der Signatur.
///
/// Damit dasselbe Geheimnis, wenn es je ein zweites Mal benutzt wird, keine
/// Signatur ergibt, die hier durchgeht. Die Fassungsnummer macht einen
/// spaeteren Wechsel des Verfahrens unterscheidbar, ohne dass alte Adressen
/// dabei gueltig bleiben.
const DOMAIN: &[u8] = b"rookery/file-url/v1";

/// Was an einer vorgelegten Signatur nicht stimmt.
///
/// Zwei Faelle und nicht einer, weil der Unterschied im Protokoll des
/// Servers steht: eine abgelaufene Adresse ist der Normalfall eines Clients,
/// der sie zu lange gehalten hat, eine falsche ist ein Versuch oder ein
/// Fehler im Client. **In der Antwort** ist der Unterschied nicht sichtbar;
/// warum nicht, steht am Auslieferungs-Handler in `rookery-api`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SignatureError {
    /// Die Signatur gehoert nicht zu diesem Schluessel, diesem Ablauf oder
    /// diesem Geheimnis.
    #[error("Signatur passt nicht zu Schluessel, Ablauf oder Geheimnis")]
    Mismatch,
    /// Die Signatur war echt, der Ablauf liegt zurueck.
    #[error("Signatur seit {} ms abgelaufen", now_ms.saturating_sub(*exp_ms))]
    Expired {
        /// Der signierte Ablauf, in Millisekunden seit der Unix-Epoche.
        exp_ms: u64,
        /// Die Zeit, gegen die geprueft wurde.
        now_ms: u64,
    },
}

/// Signiert und prueft Datei-Adressen.
///
/// Haelt den vorbereiteten HMAC-Zustand statt der rohen Bytes: das Geheimnis
/// liegt damit genau einmal im Speicher, und jede Signatur ist ein Klon
/// dieses Zustands — billiger als ein Neuaufbau und ohne eine zweite Stelle,
/// an der ein `expect` auf die Schluessellaenge stehen muesste.
#[derive(Clone)]
pub struct UrlSigner {
    mac: Hmac<Sha256>,
}

// Von Hand und absichtlich nutzlos, wie bei `rookery_auth::Token`: ein
// beilaeufiges `dbg!` oder ein Tracing-Feld soll das Geheimnis nicht ins
// Protokoll schreiben.
impl std::fmt::Debug for UrlSigner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UrlSigner(…)")
    }
}

impl UrlSigner {
    /// Baut den Signierer um ein Geheimnis.
    ///
    /// Das Geheimnis ist eine beliebige Bytefolge von mindestens
    /// [`MIN_SECRET_LEN`] Bytes — HMAC nimmt jede Laenge, und ein Format
    /// vorzuschreiben (hex, base64) waere eine Huerde beim Einrichten ohne
    /// Gewinn an Sicherheit.
    ///
    /// # Fehler
    ///
    /// [`Error::InvalidArgument`] mit dem Feld `file_url_secret`, wenn das
    /// Geheimnis zu kurz ist. Der Aufrufer, der die Konfiguration gelesen
    /// hat, haengt den Namen der Umgebungsvariablen davor — diese Kiste
    /// kennt sie nicht.
    pub fn new(secret: &[u8]) -> Result<Self, Error> {
        if secret.len() < MIN_SECRET_LEN {
            return Err(Error::invalid(
                "file_url_secret",
                format!(
                    "mindestens {MIN_SECRET_LEN} Bytes erwartet, {} erhalten",
                    secret.len()
                ),
            ));
        }
        let mac = Hmac::<Sha256>::new_from_slice(secret)
            .map_err(|e| Error::internal(format!("HMAC-Schluessel: {e}")))?;
        Ok(Self { mac })
    }

    /// Die Signatur zu einem Schluessel und einem Ablauf, hexadezimal und
    /// klein geschrieben.
    ///
    /// Signiert wird der **Dezimaltext** des Ablaufs, also genau das, was in
    /// der Adresse steht. Die Zahl zu signieren und den Text zu uebertragen
    /// waere eine zweite Darstellung derselben Angabe, und zwei
    /// Darstellungen sind der Anfang einer Luecke.
    ///
    /// Heute benutzt diese Methode nur der Test: der erste Aufrufer im
    /// Betrieb ist die Route, die einen Anhang herausgibt, und die kommt mit
    /// den Anhaengen. Ohne sie gaebe es nichts zu pruefen, darum steht sie
    /// schon hier.
    #[must_use]
    pub fn sign(&self, key: &FileKey, exp_ms: u64) -> String {
        use std::fmt::Write as _;

        let mut mac = self.mac.clone();
        mac.update(DOMAIN);
        mac.update(b"\n");
        mac.update(key.as_str().as_bytes());
        mac.update(b"\n");
        mac.update(exp_ms.to_string().as_bytes());

        let roh = mac.finalize().into_bytes();
        let mut hex = String::with_capacity(roh.len() * 2);
        for byte in roh {
            // `write!` in einen String kann nicht scheitern.
            let _ = write!(hex, "{byte:02x}");
        }
        hex
    }

    /// Prueft eine vorgelegte Signatur.
    ///
    /// Die Reihenfolge ist Absicht: **zuerst** die Signatur, **dann** der
    /// Ablauf. Ein `exp`, das nicht unter der Signatur steht, ist keine
    /// Angabe, sondern ein Wunsch des Anfragenden — ihn vorher zu
    /// interpretieren hiesse, einer ungepruften Zahl zu glauben.
    ///
    /// Verglichen wird in **konstanter Zeit**. Ein `==` auf Zeichenketten
    /// bricht beim ersten Unterschied ab, und diese Laufzeitdifferenz ist
    /// ueber viele Versuche messbar — bei einer Signatur ist genau das der
    /// Weg, sie Zeichen fuer Zeichen zu erraten.
    ///
    /// Grossbuchstaben in `sig` werden abgelehnt und nicht umgeschrieben,
    /// wie bei [`FileKey::parse`]: sonst haette dieselbe Datei im selben
    /// Zeitfenster mehrere gueltige Adressen und damit mehrere Eintraege in
    /// jedem Zwischenspeicher.
    ///
    /// # Fehler
    ///
    /// [`SignatureError`], in den beiden Faellen, die dort stehen.
    pub fn verify(
        &self,
        key: &FileKey,
        exp_ms: u64,
        sig: &str,
        now_ms: u64,
    ) -> Result<(), SignatureError> {
        let erwartet = self.sign(key, exp_ms);
        // `ct_eq` auf Scheiben prueft die Laenge zuerst und gibt dann 0
        // zurueck; die Laenge einer Signatur ist bekannt und kein Geheimnis.
        let gleich: bool = erwartet.as_bytes().ct_eq(sig.as_bytes()).into();
        if !gleich {
            return Err(SignatureError::Mismatch);
        }
        if now_ms > exp_ms {
            return Err(SignatureError::Expired { exp_ms, now_ms });
        }
        Ok(())
    }
}
