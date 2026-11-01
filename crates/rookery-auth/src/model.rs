//! Nutzer, Sitzungen und die Normalisierung der Eingaben.

use rookery_core::Error;
use rookery_id::Snowflake;

use crate::token::SecretHash;

/// Kuerzester erlaubter Nutzername.
pub const USERNAME_MIN: usize = 2;
/// Laengster erlaubter Nutzername.
pub const USERNAME_MAX: usize = 32;
/// Laengster erlaubter Anzeigename.
pub const DISPLAY_NAME_MAX: usize = 64;
/// Laengste erlaubte E-Mail-Adresse. 254 ist die Grenze, die sich aus
/// RFC 5321 fuer den Umschlag ergibt.
pub const EMAIL_MAX: usize = 254;

/// Ein registrierter Nutzer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    /// Snowflake, enthaelt den Zeitpunkt der Registrierung.
    pub id: Snowflake,
    /// Eindeutig, klein geschrieben, zum Anmelden und Erwaehnen.
    pub username: String,
    /// Frei waehlbar, nicht eindeutig, fuer die Anzeige.
    pub display_name: String,
    /// Eindeutig, klein geschrieben.
    pub email: String,
    /// PHC-String aus [`crate::password::Passwords::hash`].
    pub password_hash: String,
}

impl User {
    /// Zeitpunkt der Registrierung in Millisekunden seit der Unix-Epoche.
    ///
    /// Gelesen aus der Snowflake statt in einem eigenen Feld gehalten. Zwei
    /// Felder fuer dieselbe Tatsache koennen auseinanderlaufen, und genau das
    /// taten sie: die ID kommt aus [`rookery_id::Generator`] mit der Uhr des
    /// Systems, ein eigenes Feld aus der Uhr des Dienstes.
    #[must_use]
    pub const fn created_at_ms(&self) -> u64 {
        self.id.timestamp_ms()
    }
}

/// Eine Anmeldung.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// Snowflake, steckt im Token.
    pub id: Snowflake,
    /// Wem die Sitzung gehoert.
    pub user_id: Snowflake,
    /// SHA-256 des Token-Geheimnisses. Das Geheimnis selbst wird nie
    /// gespeichert.
    pub secret_hash: SecretHash,
    /// Letzte Benutzung. Wird nicht bei jeder Anfrage geschrieben, siehe
    /// [`crate::Auth::authenticate`].
    pub last_seen_ms: u64,
    /// Ab hier ist die Sitzung ungueltig.
    pub expires_at_ms: u64,
    /// Was der Client ueber sich gesagt hat, fuer die Geraeteliste in den
    /// Einstellungen. Nicht vertrauenswuerdig.
    pub client: String,
}

impl Session {
    /// Zeitpunkt der Anmeldung, aus der Snowflake gelesen. Siehe
    /// [`User::created_at_ms`].
    #[must_use]
    pub const fn created_at_ms(&self) -> u64 {
        self.id.timestamp_ms()
    }

    /// Ob die Sitzung zum Zeitpunkt `now_ms` abgelaufen ist.
    #[must_use]
    pub const fn is_expired(&self, now_ms: u64) -> bool {
        now_ms >= self.expires_at_ms
    }
}

/// Prueft und normalisiert einen Nutzernamen.
///
/// Erlaubt sind Kleinbuchstaben, Ziffern, Punkt, Unterstrich und
/// Bindestrich. Gross geschriebene Eingaben werden klein geschrieben, nicht
/// abgelehnt — sonst scheitert die Anmeldung an der Umschalttaste.
///
/// Zwei Punkte hintereinander sind verboten, ebenso Satzzeichen am Anfang
/// oder Ende: `a..b` und `.a` sind in Logdateien und URLs unangenehm und
/// laden zu Verwechslungen ein.
///
/// # Fehler
///
/// [`Error::InvalidArgument`] mit dem Feld `username`.
pub fn normalize_username(raw: &str) -> Result<String, Error> {
    let name = raw.trim().to_lowercase();
    let invalid = |msg: &str| Error::invalid("username", msg.to_owned());

    let len = name.chars().count();
    if len < USERNAME_MIN {
        return Err(invalid(&format!("mindestens {USERNAME_MIN} Zeichen")));
    }
    if len > USERNAME_MAX {
        return Err(invalid(&format!("hoechstens {USERNAME_MAX} Zeichen")));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
    {
        return Err(invalid(
            "nur Kleinbuchstaben, Ziffern, Punkt, Unterstrich und Bindestrich",
        ));
    }
    if name.contains("..") {
        return Err(invalid("keine zwei Punkte hintereinander"));
    }
    let first = name.chars().next().unwrap_or('.');
    let last = name.chars().next_back().unwrap_or('.');
    if matches!(first, '.' | '_' | '-') || matches!(last, '.' | '_' | '-') {
        return Err(invalid(
            "darf nicht mit einem Satzzeichen beginnen oder enden",
        ));
    }
    Ok(name)
}

/// Prueft und normalisiert einen Anzeigenamen.
///
/// Leer heisst: der Nutzername wird angezeigt.
///
/// # Fehler
///
/// [`Error::InvalidArgument`] mit dem Feld `display_name`.
pub fn normalize_display_name(raw: &str, username: &str) -> Result<String, Error> {
    let name = raw.trim();
    if name.is_empty() {
        return Ok(username.to_owned());
    }
    if name.chars().count() > DISPLAY_NAME_MAX {
        return Err(Error::invalid(
            "display_name",
            format!("hoechstens {DISPLAY_NAME_MAX} Zeichen"),
        ));
    }
    if name.chars().any(is_unsichtbar) {
        return Err(Error::invalid(
            "display_name",
            "keine Steuer- oder Richtungszeichen",
        ));
    }
    Ok(name.to_owned())
}

/// Zeichen, die einen Namen anders aussehen lassen, als er ist.
///
/// `char::is_control` deckt nur die Unicode-Kategorie Cc ab, also die alten
/// ASCII-Steuerzeichen. Die gefaehrlicheren Zeichen stehen in Cf: U+202E
/// dreht die Leserichtung um, sodass eine Zeichenkette als etwas voellig
/// anderes erscheint, als sie ist, und die Nullbreitenzeichen erlauben zwei
/// Namen, die identisch aussehen und verschieden sind. In einer
/// Mitgliederliste ist beides eine Einladung zur Verwechslung.
///
/// Wie ernst das gemeint ist, zeigt der Compiler selbst: ein echtes U+202E
/// in diesem Kommentar laesst `rustc` die Uebersetzung mit
/// `text_direction_codepoint_in_literal` abbrechen.
fn is_unsichtbar(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{200b}'..='\u{200f}'   // Nullbreite und Richtungsmarken
            | '\u{202a}'..='\u{202e}' // Einbettung und Ueberschreibung
            | '\u{2060}'..='\u{2064}' // Verbinder ohne Breite
            | '\u{2066}'..='\u{2069}' // isolierte Richtungswechsel
            | '\u{feff}'               // Byte-Order-Mark
        )
}

/// Prueft und normalisiert eine E-Mail-Adresse.
///
/// Die Pruefung ist bewusst grob. Eine vollstaendige Umsetzung von RFC 5322
/// akzeptiert Adressen, die kein Mailserver der Welt annimmt, und lehnt
/// keine ab, die wirklich falsch sind. Ob eine Adresse existiert, zeigt
/// allein eine zugestellte Bestaetigungsmail.
///
/// # Fehler
///
/// [`Error::InvalidArgument`] mit dem Feld `email`.
pub fn normalize_email(raw: &str) -> Result<String, Error> {
    let email = raw.trim().to_lowercase();
    let invalid = |msg: &str| Error::invalid("email", msg.to_owned());

    if email.len() > EMAIL_MAX {
        return Err(invalid(&format!("hoechstens {EMAIL_MAX} Zeichen")));
    }
    if email.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(invalid("keine Leer- oder Steuerzeichen"));
    }
    let Some((local, domain)) = email.split_once('@') else {
        return Err(invalid("muss ein @ enthalten"));
    };
    if local.is_empty() || domain.is_empty() || domain.contains('@') {
        return Err(invalid("genau ein @, mit Text davor und dahinter"));
    }
    if !domain.contains('.') || domain.starts_with('.') || domain.ends_with('.') {
        return Err(invalid("der Teil hinter dem @ braucht einen Punkt"));
    }
    Ok(email)
}
