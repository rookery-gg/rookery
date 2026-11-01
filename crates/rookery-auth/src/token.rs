//! Sitzungstoken.
//!
//! Ein Token ist `rky_<sitzungs-id>.<geheimnis>`, beide Teile base64url ohne
//! Polsterung. Dass die Sitzungs-ID im Token steht, ist Absicht: der Server
//! findet die Sitzung mit einem Punktzugriff und vergleicht dann das
//! Geheimnis. Ohne diesen Teil muesste er ueber alle Sitzungen suchen oder
//! einen zweiten Index pflegen.
//!
//! Gespeichert wird nie das Geheimnis, sondern sein SHA-256. Ein Angreifer
//! mit Leseblick auf die Datenbank bekommt damit keine benutzbaren Token.
//! Ein langsames Verfahren wie Argon2 braucht es hier nicht: anders als ein
//! Passwort hat ein Geheimnis aus 32 Zufallsbytes keine Struktur, gegen die
//! sich ein Woerterbuch richten liesse.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use rookery_core::Error;
use rookery_id::Snowflake;
use sha2::{Digest as _, Sha256};
use subtle::ConstantTimeEq as _;

/// Praefix jedes Tokens. Hilft Secret-Scannern und macht in einem Protokoll
/// auf den ersten Blick klar, was da steht.
pub const PREFIX: &str = "rky_";

/// Laenge des Geheimnisses in Bytes.
pub const SECRET_LEN: usize = 32;

/// Ein Token, wie der Client es haelt.
///
/// Die [`std::fmt::Debug`]-Ausgabe ist bewusst nutzlos, damit ein Token nicht
/// ueber ein beilaeufiges `dbg!` oder ein Tracing-Feld im Protokoll landet.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(…)")
    }
}

impl Token {
    /// Die Zeichenkette, die an den Client geht.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

/// Der gespeicherte SHA-256 des Geheimnisses.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SecretHash([u8; 32]);

impl std::fmt::Debug for SecretHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretHash(…)")
    }
}

impl SecretHash {
    /// Als Hexadezimalzeichenkette, zum Ablegen in einer Textspalte.
    #[must_use]
    pub fn to_hex(&self) -> String {
        self.0.iter().fold(String::with_capacity(64), |mut s, b| {
            use std::fmt::Write as _;
            let _ = write!(s, "{b:02x}");
            s
        })
    }

    /// Die 32 rohen Bytes, fuer eine `bytea`-Spalte.
    #[must_use]
    pub const fn to_bytes(&self) -> [u8; 32] {
        self.0
    }

    /// Liest die rohen Bytes zurueck.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`], wenn es nicht genau 32 sind — dann ist die Zeile
    /// beschaedigt, und das ist kein Anmeldefehler, sondern ein Defekt.
    pub fn from_bytes(raw: &[u8]) -> Result<Self, Error> {
        <[u8; 32]>::try_from(raw).map(Self).map_err(|_| {
            Error::internal(format!(
                "SecretHash: 32 Bytes erwartet, {} erhalten",
                raw.len()
            ))
        })
    }

    /// Liest die Hexadezimalfassung zurueck.
    ///
    /// # Fehler
    ///
    /// [`Error::Internal`], wenn die Zeichenkette keine 64 Hexziffern sind.
    pub fn from_hex(hex: &str) -> Result<Self, Error> {
        if hex.len() != 64 {
            return Err(Error::internal("SecretHash: 64 Hexziffern erwartet"));
        }
        let mut out = [0u8; 32];
        for (i, byte) in out.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16)
                .map_err(|e| Error::internal(format!("SecretHash: {e}")))?;
        }
        Ok(Self(out))
    }
}

/// Erzeugt ein neues Token fuer eine Sitzung.
///
/// # Panics
///
/// Wenn das Betriebssystem keine Zufallszahlen liefert. Ohne die gibt es
/// kein sicheres Token, und ein unsicheres auszugeben waere schlimmer als
/// der Abbruch.
#[must_use]
pub fn mint(session_id: Snowflake) -> (Token, SecretHash) {
    let mut secret = [0u8; SECRET_LEN];
    getrandom::getrandom(&mut secret).expect("Zufallsquelle des Betriebssystems");
    let token = Token(format!(
        "{PREFIX}{}.{}",
        URL_SAFE_NO_PAD.encode(session_id.raw().to_be_bytes()),
        URL_SAFE_NO_PAD.encode(secret),
    ));
    (token, hash_secret(&secret))
}

/// SHA-256 ueber das Geheimnis.
#[must_use]
pub fn hash_secret(secret: &[u8]) -> SecretHash {
    let mut h = Sha256::new();
    h.update(secret);
    SecretHash(h.finalize().into())
}

/// Zerlegt ein Token in Sitzungs-ID und Geheimnis.
///
/// # Fehler
///
/// [`Error::Unauthenticated`] bei jeder Abweichung von der Form. Der Grund
/// steht absichtlich nicht in der Meldung: ob das Praefix fehlte, die
/// Base64-Kodierung kaputt war oder das Geheimnis die falsche Laenge hatte,
/// ist fuer einen ehrlichen Client gleich uninteressant und fuer einen
/// unehrlichen ein Hinweis.
pub fn parse(raw: &str) -> Result<(Snowflake, [u8; SECRET_LEN]), Error> {
    let invalid = || Error::Unauthenticated("Token unbrauchbar".to_owned());

    let rest = raw.strip_prefix(PREFIX).ok_or_else(invalid)?;
    let (id_part, secret_part) = rest.split_once('.').ok_or_else(invalid)?;

    let id_bytes: [u8; 8] = URL_SAFE_NO_PAD
        .decode(id_part)
        .map_err(|_| invalid())?
        .try_into()
        .map_err(|_| invalid())?;
    let secret: [u8; SECRET_LEN] = URL_SAFE_NO_PAD
        .decode(secret_part)
        .map_err(|_| invalid())?
        .try_into()
        .map_err(|_| invalid())?;

    Ok((Snowflake::from_raw(u64::from_be_bytes(id_bytes)), secret))
}

/// Vergleicht ein vorgelegtes Geheimnis mit dem gespeicherten Hash.
///
/// Der Vergleich laeuft in konstanter Zeit. Ein `==` auf Byte-Folgen bricht
/// beim ersten Unterschied ab, und diese Laufzeitdifferenz ist ueber viele
/// Versuche messbar.
#[must_use]
pub fn verify(secret: &[u8], stored: &SecretHash) -> bool {
    hash_secret(secret).0.ct_eq(&stored.0).into()
}
