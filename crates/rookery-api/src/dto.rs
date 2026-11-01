//! Die Formen, die ueber die Leitung gehen.
//!
//! Absichtlich getrennt von [`rookery_auth::User`]: der enthaelt
//! `password_hash`, und ein `derive(Serialize)` auf dem Speichertyp waere
//! genau die Art Fehler, die niemand im Review sieht.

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
