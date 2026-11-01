//! Ein Fehlertyp fuer alle Dienste, mit genau einer Darstellung je Transport:
//! RFC-9457-Problem-JSON fuer REST, [`rookery_proto::v1::Error`] fuer das
//! Gateway.
//!
//! Der wichtigste Punkt steht in [`Error::public_detail`]: was der Client zu
//! sehen bekommt, ist nicht dasselbe wie das, was im Protokoll landet.
//! [`Error::Internal`] traegt oft Datenbankmeldungen, Pfade oder
//! Verbindungszeichenfolgen — nichts davon geht nach draussen.

use http::StatusCode;
use rookery_proto::v1;

/// Ergebnis mit [`Error`] als Standardfehler.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Eine abgelehnte Anfrage.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// Kein oder ein unbrauchbares Anmeldemerkmal.
    #[error("nicht angemeldet: {0}")]
    Unauthenticated(String),
    /// Angemeldet, aber ohne das noetige Recht.
    #[error("nicht erlaubt: {0}")]
    Forbidden(String),
    /// Die angefragte Sache gibt es nicht — oder der Aufrufer darf nicht
    /// wissen, dass es sie gibt.
    #[error("{0} nicht gefunden")]
    NotFound(String),
    /// Ratelimit erreicht.
    #[error("zu viele Anfragen, in {retry_after_ms} ms erneut versuchen")]
    RateLimited {
        /// Wartezeit bis zum naechsten erlaubten Versuch.
        retry_after_ms: u32,
    },
    /// Ein Feld der Anfrage ist unbrauchbar.
    #[error("{field}: {message}")]
    InvalidArgument {
        /// Pfad des Feldes, zum Beispiel `content` oder `user.email`.
        field: String,
        /// Was daran nicht stimmt.
        message: String,
    },
    /// Der Zustand erlaubt die Anfrage nicht, zum Beispiel eine schon
    /// belegte E-Mail-Adresse.
    #[error("Konflikt: {0}")]
    Conflict(String),
    /// Die Nutzlast ueberschreitet das Limit.
    #[error("Nutzlast zu gross: {size} von hoechstens {limit} Bytes")]
    PayloadTooLarge {
        /// Groesse der abgelehnten Nutzlast.
        size: u64,
        /// Erlaubte Hoechstgroesse.
        limit: u64,
    },
    /// Alles, was der Aufrufer nicht beheben kann.
    #[error("interner Fehler: {0}")]
    Internal(String),
}

impl Error {
    /// Ein ungueltiges Feld.
    pub fn invalid(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self::InvalidArgument {
            field: field.into(),
            message: message.into(),
        }
    }

    /// Etwas wurde nicht gefunden.
    pub fn not_found(what: impl Into<String>) -> Self {
        Self::NotFound(what.into())
    }

    /// Ein interner Fehler aus einer beliebigen Fehlerquelle.
    pub fn internal(source: impl std::fmt::Display) -> Self {
        Self::Internal(source.to_string())
    }

    /// Kurzname der Fehlerklasse, stabil und Teil der oeffentlichen API.
    #[must_use]
    pub fn slug(&self) -> &'static str {
        match self {
            Self::Unauthenticated(_) => "unauthenticated",
            Self::Forbidden(_) => "forbidden",
            Self::NotFound(_) => "not-found",
            Self::RateLimited { .. } => "rate-limited",
            Self::InvalidArgument { .. } => "invalid-argument",
            Self::Conflict(_) => "conflict",
            Self::PayloadTooLarge { .. } => "payload-too-large",
            Self::Internal(_) => "internal",
        }
    }

    /// Kurzer Titel fuer die Anzeige.
    #[must_use]
    pub fn title(&self) -> &'static str {
        match self {
            Self::Unauthenticated(_) => "Nicht angemeldet",
            Self::Forbidden(_) => "Nicht erlaubt",
            Self::NotFound(_) => "Nicht gefunden",
            Self::RateLimited { .. } => "Zu viele Anfragen",
            Self::InvalidArgument { .. } => "Ungueltige Angabe",
            Self::Conflict(_) => "Konflikt",
            Self::PayloadTooLarge { .. } => "Nutzlast zu gross",
            Self::Internal(_) => "Interner Fehler",
        }
    }

    /// Der HTTP-Status fuer die REST-Antwort.
    #[must_use]
    pub fn status(&self) -> StatusCode {
        match self {
            Self::Unauthenticated(_) => StatusCode::UNAUTHORIZED,
            Self::Forbidden(_) => StatusCode::FORBIDDEN,
            Self::NotFound(_) => StatusCode::NOT_FOUND,
            Self::RateLimited { .. } => StatusCode::TOO_MANY_REQUESTS,
            Self::InvalidArgument { .. } => StatusCode::BAD_REQUEST,
            Self::Conflict(_) => StatusCode::CONFLICT,
            Self::PayloadTooLarge { .. } => StatusCode::PAYLOAD_TOO_LARGE,
            Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    /// Die Fehlerklasse in der Drahtkodierung des Gateways.
    #[must_use]
    pub fn code(&self) -> v1::ErrorCode {
        match self {
            Self::Unauthenticated(_) => v1::ErrorCode::Unauthenticated,
            Self::Forbidden(_) => v1::ErrorCode::Forbidden,
            Self::NotFound(_) => v1::ErrorCode::NotFound,
            Self::RateLimited { .. } => v1::ErrorCode::RateLimited,
            Self::InvalidArgument { .. } => v1::ErrorCode::InvalidArgument,
            Self::Conflict(_) => v1::ErrorCode::Conflict,
            Self::PayloadTooLarge { .. } => v1::ErrorCode::PayloadTooLarge,
            Self::Internal(_) => v1::ErrorCode::Internal,
        }
    }

    /// Ob dieser Fehler auf einen Serverfehler zurueckgeht und darum ins
    /// Protokoll gehoert.
    #[must_use]
    pub fn is_internal(&self) -> bool {
        matches!(self, Self::Internal(_))
    }

    /// Der Text, den der Client sehen darf.
    ///
    /// Bei [`Error::Internal`] ist das absichtlich eine feste Zeile und nicht
    /// die eigentliche Meldung: die kommt aus der Tiefe des Systems und
    /// enthaelt regelmaessig Tabellennamen, Dateipfade oder Teile von
    /// Verbindungszeichenfolgen. Wer sie braucht, findet sie im Protokoll des
    /// Servers.
    #[must_use]
    pub fn public_detail(&self) -> String {
        if self.is_internal() {
            "Unerwarteter Fehler. Die Einzelheiten stehen im Protokoll des Servers.".to_owned()
        } else {
            self.to_string()
        }
    }

    /// Die Fehlerantwort fuer REST.
    #[must_use]
    pub fn to_problem(&self) -> Problem {
        Problem {
            type_: format!("urn:rookery:error:{}", self.slug()),
            title: self.title(),
            status: self.status().as_u16(),
            detail: self.public_detail(),
            code: self.code() as i32,
            field: match self {
                Self::InvalidArgument { field, .. } => Some(field.clone()),
                _ => None,
            },
            retry_after_ms: match self {
                Self::RateLimited { retry_after_ms } => Some(*retry_after_ms),
                _ => None,
            },
        }
    }

    /// Die Fehlerantwort fuer das Gateway.
    #[must_use]
    pub fn to_proto(&self) -> v1::Error {
        v1::Error {
            code: self.code() as i32,
            message: self.public_detail(),
            retry_after_ms: match self {
                Self::RateLimited { retry_after_ms } => *retry_after_ms,
                _ => 0,
            },
            field: match self {
                Self::InvalidArgument { field, .. } => field.clone(),
                _ => String::new(),
            },
        }
    }
}

/// Fehlerkoerper nach RFC 9457, ausgeliefert als `application/problem+json`.
///
/// `type` ist eine URN und keine URL: eine `https://`-Adresse waere ein
/// Versprechen, dass dort eine Seite steht, und bindet das Fehlerformat an
/// eine Domain.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Problem {
    /// Stabiler Bezeichner der Fehlerklasse, `urn:rookery:error:<slug>`.
    #[serde(rename = "type")]
    pub type_: String,
    /// Kurzer Titel.
    pub title: &'static str,
    /// Der HTTP-Status, wiederholt im Koerper.
    pub status: u16,
    /// Text fuer Menschen. Nie parsen.
    pub detail: String,
    /// Die Fehlerklasse als Zahl, identisch zur Gateway-Kodierung.
    pub code: i32,
    /// Betroffenes Feld, nur bei `invalid-argument`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// Wartezeit, nur bei `rate-limited`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u32>,
}

/// Der Medientyp, unter dem [`Problem`] ausgeliefert wird.
pub const PROBLEM_JSON: &str = "application/problem+json";
