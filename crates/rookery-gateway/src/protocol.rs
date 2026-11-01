//! Die reine Protokolllogik: Rahmen kodieren, dekodieren und pruefen.
//!
//! Alles hier ist frei von Ein- und Ausgabe, damit es ohne Socket pruefbar
//! ist. Was einen Socket braucht, steht in `connection`.

use prost::Message as _;
use rookery_core::Error;
use rookery_id::Snowflake;
use rookery_proto::v1;
use serde::Deserialize;

/// Schliesscodes. 1000 bis 2999 gehoeren dem WebSocket-Standard, 4000 bis
/// 4999 der Anwendung — dieselbe Einteilung wie beim Discord-Gateway, damit
/// jemand, der das kennt, nicht neu lernen muss.
pub mod close_code {
    /// Fehler, der in keine andere Schublade passt.
    pub const UNKNOWN_ERROR: u16 = 4000;
    /// Opcode, den der Server in dieser Richtung nicht erwartet.
    pub const UNKNOWN_OPCODE: u16 = 4001;
    /// Der Rahmen liess sich nicht lesen.
    pub const DECODE_ERROR: u16 = 4002;
    /// Es kam etwas anderes als `IDENTIFY` oder `RESUME`.
    pub const NOT_AUTHENTICATED: u16 = 4003;
    /// Das Token wurde abgelehnt.
    pub const AUTHENTICATION_FAILED: u16 = 4004;
    /// Schon identifiziert, trotzdem noch ein `IDENTIFY`.
    pub const ALREADY_AUTHENTICATED: u16 = 4005;
    /// Kein Herzschlag innerhalb der Frist.
    pub const SESSION_TIMED_OUT: u16 = 4009;
    /// `v` oder `encoding` passen nicht.
    pub const INVALID_VERSION: u16 = 4010;
}

/// Die einzige Protokollversion.
pub const VERSION: u32 = 1;

/// Grund, die Verbindung zu schliessen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Closing {
    /// Der Schliesscode aus [`close_code`].
    pub code: u16,
    /// Begruendung fuer den Client. Kurz, weil das WebSocket-Protokoll das
    /// Feld auf 123 Bytes begrenzt.
    pub reason: String,
}

impl Closing {
    /// Baut einen Schliessgrund.
    #[must_use]
    pub fn new(code: u16, reason: impl Into<String>) -> Self {
        let mut reason = reason.into();
        // Ein zu langer Grund macht den Schliessrahmen ungueltig; dann sieht
        // der Client gar keinen Grund mehr.
        if reason.len() > 123 {
            reason.truncate(120);
            reason.push_str("...");
        }
        Self { code, reason }
    }
}

/// Die Abfrageparameter der Verbindung.
#[derive(Debug, Clone, Deserialize)]
pub struct Params {
    /// Protokollversion. Muss [`VERSION`] sein.
    #[serde(default)]
    pub v: Option<u32>,
    /// `proto` fuer Protobuf. `json` ist vorgesehen, aber nicht gebaut.
    #[serde(default)]
    pub encoding: Option<String>,
    /// `zstd` ist vorgesehen, aber nicht gebaut.
    #[serde(default)]
    pub compress: Option<String>,
}

impl Params {
    /// Prueft die Parameter, bevor der Socket aufgebaut wird.
    ///
    /// Eine Ablehnung vor dem Upgrade ist fuer den Client leichter zu lesen
    /// als ein Socket, der sich sofort wieder schliesst: ein `400` mit
    /// Problem-JSON steht in jedem Netzwerk-Werkzeug, ein Schliesscode nicht.
    ///
    /// # Fehler
    ///
    /// [`Error::InvalidArgument`] mit dem Namen des Parameters.
    pub fn check(&self) -> Result<(), Error> {
        match self.v {
            None | Some(VERSION) => {}
            Some(other) => {
                return Err(Error::invalid(
                    "v",
                    format!("Version {other} gibt es nicht, nur {VERSION}"),
                ))
            }
        }
        match self.encoding.as_deref() {
            None | Some("proto") => {}
            Some("json") => {
                return Err(Error::invalid(
                    "encoding",
                    "json ist vorgesehen, aber noch nicht gebaut; proto verwenden",
                ))
            }
            Some(other) => {
                return Err(Error::invalid(
                    "encoding",
                    format!("{other} ist unbekannt, nur proto"),
                ))
            }
        }
        match self.compress.as_deref() {
            None | Some("") | Some("none") => {}
            Some(other) => {
                return Err(Error::invalid(
                    "compress",
                    format!("{other} ist noch nicht gebaut; ohne compress verbinden"),
                ))
            }
        }
        Ok(())
    }
}

/// Kodiert einen Rahmen.
#[must_use]
pub fn encode(frame: &v1::Frame) -> Vec<u8> {
    frame.encode_to_vec()
}

/// Liest einen Rahmen.
///
/// # Fehler
///
/// [`Closing`] mit [`close_code::DECODE_ERROR`], wenn die Bytes kein
/// gueltiger Rahmen sind.
pub fn decode(bytes: &[u8]) -> Result<v1::Frame, Closing> {
    v1::Frame::decode(bytes).map_err(|e| {
        tracing::debug!(fehler = %e, "unlesbarer Rahmen");
        Closing::new(close_code::DECODE_ERROR, "Rahmen unlesbar")
    })
}

/// Ein Rahmen ohne Nutzlast, zum Beispiel `HEARTBEAT_ACK`.
#[must_use]
pub fn bare(op: v1::Opcode) -> v1::Frame {
    v1::Frame {
        op: op as i32,
        seq: 0,
        payload: None,
    }
}

/// `HELLO`, der erste Rahmen jeder Verbindung.
#[must_use]
pub fn hello(heartbeat_interval_ms: u32, node: &str) -> v1::Frame {
    v1::Frame {
        op: v1::Opcode::Hello as i32,
        seq: 0,
        payload: Some(v1::frame::Payload::Hello(v1::Hello {
            heartbeat_interval_ms,
            node: node.to_owned(),
        })),
    }
}

/// `READY`, die Antwort auf ein angenommenes `IDENTIFY`.
#[must_use]
pub fn ready(session_id: Snowflake, user_id: Snowflake, resume_window_s: u32) -> v1::Frame {
    v1::Frame {
        op: v1::Opcode::Dispatch as i32,
        seq: 1,
        payload: Some(v1::frame::Payload::Ready(v1::Ready {
            session_id: session_id.to_string(),
            user_id: user_id.raw(),
            // Gilden und Ungelesen-Zaehler gibt es erst mit Phase 1.
            guild_ids: Vec::new(),
            read_states: Vec::new(),
            resume_window_s,
        })),
    }
}

/// `INVALID_SESSION`, die Antwort auf ein Resume, das nicht geht.
#[must_use]
pub fn invalid_session(resumable: bool) -> v1::Frame {
    v1::Frame {
        op: v1::Opcode::InvalidSession as i32,
        seq: 0,
        payload: Some(v1::frame::Payload::InvalidSession(v1::InvalidSession {
            resumable,
        })),
    }
}

// Einen Fehlerrahmen gibt es absichtlich nicht: in dieser Stufe schliesst
// jeder Fehler die Verbindung, und dann traegt der Schliesscode die Aussage.
// Die Error-Nutzlast des Schemas wird gebraucht, sobald es Rahmen gibt, die
// scheitern koennen, ohne die Verbindung zu beenden — SUBSCRIBE etwa.
