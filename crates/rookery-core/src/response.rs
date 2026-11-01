//! Der Weg von [`Error`] in eine HTTP-Antwort.
//!
//! Hinter dem Feature `axum`, weil nicht jeder Dienst ein Webserver ist: ein
//! Medien-Worker oder der Suchindexer braucht denselben Fehlertyp, aber kein
//! HTTP.

use crate::error::PROBLEM_JSON;
use crate::Error;
use axum::response::{IntoResponse, Response};
use http::header::{CONTENT_TYPE, RETRY_AFTER};
use http::HeaderValue;

/// Huelle um [`Error`], damit `?` in axum-Handlern funktioniert.
///
/// Dass es diese Huelle gibt und nicht `impl IntoResponse for Error`, liegt
/// an der Waisenregel: `IntoResponse` und `Error` kommen aus verschiedenen
/// Kisten, sobald axum optional ist.
pub struct ApiError(pub Error);

impl From<Error> for ApiError {
    fn from(e: Error) -> Self {
        Self(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let err = self.0;

        // Nur Serverfehler ins Protokoll, und zwar mit der vollen Meldung.
        // Was der Client sieht, ist eine andere Zeichenkette; siehe
        // rookery_core::Error::public_detail.
        if err.is_internal() {
            tracing::error!(fehler = %err, "Anfrage mit Serverfehler beendet");
        } else {
            tracing::debug!(fehler = %err, "Anfrage abgelehnt");
        }

        let problem = err.to_problem();
        let body = serde_json::to_vec(&problem).unwrap_or_else(|_| {
            // Kann nicht scheitern; der Rueckfall macht aus einem
            // hypothetischen Serialisierungsfehler keinen Absturz.
            br#"{"type":"urn:rookery:error:internal","status":500}"#.to_vec()
        });

        let mut res = Response::builder()
            .status(err.status())
            .body(axum::body::Body::from(body))
            .unwrap_or_else(|_| Response::new(axum::body::Body::empty()));

        res.headers_mut()
            .insert(CONTENT_TYPE, HeaderValue::from_static(PROBLEM_JSON));

        if let Error::RateLimited { retry_after_ms } = err {
            // Retry-After zaehlt in Sekunden und wird aufgerundet: 1200 ms
            // als "1" waere eine Einladung, zu frueh wiederzukommen.
            let secs = retry_after_ms.div_ceil(1000).max(1);
            if let Ok(v) = HeaderValue::from_str(&secs.to_string()) {
                res.headers_mut().insert(RETRY_AFTER, v);
            }
        }

        res
    }
}
