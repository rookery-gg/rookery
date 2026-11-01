//! Passwoerter: Pruefung der Regeln und Hashing mit Argon2id.
//!
//! Die Parameter folgen der OWASP-Empfehlung (19 MiB, zwei Durchgaenge, ein
//! Pfad). Sie sind absichtlich einstellbar: in einem Debug-Build kostet ein
//! Hash mit diesen Werten rund eine Sekunde, was eine Testreihe unbenutzbar
//! macht. [`Passwords::weak_for_tests`] senkt sie darum drastisch — und
//! heisst so, damit niemand sie versehentlich in einen Dienst einbaut.

use argon2::{Algorithm, Argon2, Params, Version};
use password_hash::rand_core::OsRng;
use password_hash::{PasswordHash, PasswordHasher as _, PasswordVerifier as _, SaltString};
use rookery_core::Error;

/// Kuerzestes erlaubtes Passwort in Zeichen.
///
/// Zehn statt acht, weil es keine Regeln zu Gross-, Klein- und Sonderzeichen
/// gibt: Laenge ist das einzige Mass, das hier zaehlt, und auch das einzige,
/// das Menschen nicht zu `Passwort1!` verleitet.
pub const MIN_LEN: usize = 10;

/// Laengstes erlaubtes Passwort in Bytes.
///
/// Argon2 selbst kennt keine sinnvolle Grenze; die hier verhindert nur, dass
/// jemand ein Megabyte schickt und den Server rechnen laesst.
pub const MAX_LEN: usize = 256;

/// Hasher mit festen Parametern.
#[derive(Debug, Clone)]
pub struct Passwords {
    argon2: Argon2<'static>,
}

impl Default for Passwords {
    fn default() -> Self {
        Self::new()
    }
}

impl Passwords {
    /// Parameter fuer den Betrieb: Argon2id, 19 MiB, zwei Durchgaenge.
    ///
    /// # Panics
    ///
    /// Nie: die Werte sind Konstanten und werden von [`Params`] akzeptiert.
    #[must_use]
    pub fn new() -> Self {
        let params = Params::new(19 * 1024, 2, 1, None).expect("feste Argon2-Parameter");
        Self {
            argon2: Argon2::new(Algorithm::Argon2id, Version::V0x13, params),
        }
    }

    /// Absichtlich schwache Parameter fuer Tests.
    ///
    /// Nicht in einem Dienst verwenden. Mit diesen Werten ist ein Hash in
    /// Millisekunden zu knacken.
    ///
    /// # Panics
    ///
    /// Nie, siehe [`Passwords::new`].
    #[must_use]
    pub fn weak_for_tests() -> Self {
        let params = Params::new(Params::MIN_M_COST, 1, 1, None).expect("feste Argon2-Parameter");
        Self {
            argon2: Argon2::new(Algorithm::Argon2id, Version::V0x13, params),
        }
    }

    /// Prueft die Regeln, ohne zu hashen.
    ///
    /// # Fehler
    ///
    /// [`Error::InvalidArgument`] mit dem Feld `password`, wenn das Passwort
    /// zu kurz oder zu lang ist.
    pub fn check(password: &str) -> Result<(), Error> {
        // Zeichen, nicht Bytes: "Pässwörter!" hat zehn Zeichen und dreizehn
        // Bytes, und der Nutzer zaehlt Zeichen.
        let chars = password.chars().count();
        if chars < MIN_LEN {
            return Err(Error::invalid(
                "password",
                format!("mindestens {MIN_LEN} Zeichen, angegeben sind {chars}"),
            ));
        }
        if password.len() > MAX_LEN {
            return Err(Error::invalid(
                "password",
                format!("hoechstens {MAX_LEN} Bytes"),
            ));
        }
        Ok(())
    }

    /// Prueft die Regeln und gibt den PHC-String zurueck.
    ///
    /// # Fehler
    ///
    /// [`Error::InvalidArgument`] bei Regelverstoss, [`Error::Internal`],
    /// wenn Argon2 scheitert.
    pub fn hash(&self, password: &str) -> Result<String, Error> {
        Self::check(password)?;
        let salt = SaltString::generate(&mut OsRng);
        self.argon2
            .hash_password(password.as_bytes(), &salt)
            .map(|h| h.to_string())
            .map_err(|e| Error::internal(format!("argon2: {e}")))
    }

    /// Prueft ein Passwort gegen einen PHC-String.
    ///
    /// Ein unlesbarer Hash gibt `false` und keinen Fehler: aus Sicht des
    /// Anmeldepfades ist ein beschaedigter Datensatz dasselbe wie ein
    /// falsches Passwort, und ein Unterschied im Verhalten waere ein
    /// Orakel.
    #[must_use]
    pub fn verify(&self, password: &str, phc: &str) -> bool {
        let Ok(parsed) = PasswordHash::new(phc) else {
            tracing::warn!("unlesbarer Passwort-Hash im Speicher");
            return false;
        };
        self.argon2
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
    }
}
