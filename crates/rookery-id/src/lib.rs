//! Snowflake-IDs für Rookery.
//!
//! Eine ID ist 64 Bit breit und ohne Koordination zwischen Knoten erzeugbar:
//!
//! ```text
//!  63                    22        12         0
//! ┌───────────────────────┬─────────┬──────────┐
//! │ ms seit ROOKERY_EPOCH │ node 10 │ seq 12   │
//! │          42           │         │          │
//! └───────────────────────┴─────────┴──────────┘
//! ```
//!
//! Daraus folgen drei Eigenschaften, auf denen der Rest des Systems aufbaut:
//!
//! * IDs sind **zeitlich sortierbar**. Die Nachrichtenliste eines Kanals ist
//!   damit ein Clustering nach ID, ohne separate Zeitspalte.
//! * Der **Erstellzeitpunkt steckt in der ID** ([`Snowflake::timestamp_ms`]),
//!   wird also nie zusätzlich gespeichert oder übertragen.
//! * Die **Partition** einer Nachricht in ScyllaDB ergibt sich direkt aus der
//!   ID ([`Snowflake::bucket`]).
//!
//! Die Knoten-ID muss aus der Umgebung kommen (Nomad-Index, StatefulSet-Ordinal
//! oder ein Redis-Lease) — niemals zufällig. Zwei Prozesse mit derselben
//! Knoten-ID erzeugen innerhalb derselben Millisekunde doppelte IDs.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

use std::fmt;
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Millisekunden zwischen Unix-Epoche und `2026-01-01T00:00:00Z`.
///
/// Eine eigene Epoche kauft Jahre Laufzeit: 42 Bit reichen ab hier für rund
/// 139 Jahre. Der Wert darf sich nach der ersten erzeugten ID nie ändern.
pub const ROOKERY_EPOCH_MS: u64 = 1_767_225_600_000;

/// Breite des Zeitstempelfeldes in Bit.
pub const TIMESTAMP_BITS: u32 = 42;
/// Breite des Knotenfeldes in Bit.
pub const NODE_BITS: u32 = 10;
/// Breite des Sequenzfeldes in Bit.
pub const SEQUENCE_BITS: u32 = 12;

/// Größte zulässige Knoten-ID (1023).
pub const MAX_NODE: u16 = (1 << NODE_BITS) - 1;
/// Größte Sequenznummer innerhalb einer Millisekunde (4095).
pub const MAX_SEQUENCE: u16 = (1 << SEQUENCE_BITS) - 1;
/// Größter darstellbarer Zeitstempel, relativ zu [`ROOKERY_EPOCH_MS`].
pub const MAX_TIMESTAMP: u64 = (1 << TIMESTAMP_BITS) - 1;

const NODE_SHIFT: u32 = SEQUENCE_BITS;
const TIMESTAMP_SHIFT: u32 = NODE_BITS + SEQUENCE_BITS;
const MS_PER_DAY: u64 = 86_400_000;

/// Eine Snowflake-ID.
///
/// Serialisiert als **Dezimalstring**, nicht als Zahl: JSON-Zahlen verlieren
/// ab 2^53 an Genauigkeit, und eine ID ist größer, sobald die Epoche ein paar
/// Monate zurückliegt.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Snowflake(u64);

impl Snowflake {
    /// Nimmt einen rohen 64-Bit-Wert, ohne ihn zu prüfen.
    #[must_use]
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    /// Gibt den rohen 64-Bit-Wert zurück.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// Setzt eine ID aus ihren Feldern zusammen.
    ///
    /// Gibt `None` zurück, wenn der Zeitstempel vor der Epoche liegt oder
    /// außerhalb des Wertebereichs ist, oder wenn Knoten oder Sequenz zu groß
    /// sind.
    #[must_use]
    pub fn from_parts(unix_ms: u64, node: u16, sequence: u16) -> Option<Self> {
        if node > MAX_NODE || sequence > MAX_SEQUENCE {
            return None;
        }
        let rel = unix_ms.checked_sub(ROOKERY_EPOCH_MS)?;
        if rel > MAX_TIMESTAMP {
            return None;
        }
        Some(Self(
            (rel << TIMESTAMP_SHIFT) | ((node as u64) << NODE_SHIFT) | sequence as u64,
        ))
    }

    /// Die kleinste ID, die zu diesem Zeitpunkt gehören kann.
    ///
    /// Nützlich als untere Grenze für Bereichsabfragen („alles seit Montag“),
    /// ohne eine zweite Zeitspalte abzufragen.
    #[must_use]
    pub fn at_ms(unix_ms: u64) -> Option<Self> {
        Self::from_parts(unix_ms, 0, 0)
    }

    /// Erzeugungszeitpunkt in Millisekunden seit der Unix-Epoche.
    #[must_use]
    pub const fn timestamp_ms(self) -> u64 {
        (self.0 >> TIMESTAMP_SHIFT) + ROOKERY_EPOCH_MS
    }

    /// Erzeugungszeitpunkt als [`SystemTime`].
    #[must_use]
    pub fn created_at(self) -> SystemTime {
        UNIX_EPOCH + Duration::from_millis(self.timestamp_ms())
    }

    /// Die Knoten-ID, die diese ID erzeugt hat.
    #[must_use]
    pub const fn node(self) -> u16 {
        ((self.0 >> NODE_SHIFT) & MAX_NODE as u64) as u16
    }

    /// Die Sequenznummer innerhalb ihrer Millisekunde.
    #[must_use]
    pub const fn sequence(self) -> u16 {
        (self.0 & MAX_SEQUENCE as u64) as u16
    }

    /// Die ScyllaDB-Partition, in die diese ID fällt.
    ///
    /// `bucket_days` ist das Zeitfenster einer Partition — 10 Tage ist der
    /// Standard. Der Wert eines Kanals darf nachträglich nie geändert werden,
    /// sonst sind ältere Nachrichten nicht mehr auffindbar.
    ///
    /// # Panics
    ///
    /// Wenn `bucket_days` null ist.
    #[must_use]
    pub fn bucket(self, bucket_days: u32) -> u32 {
        assert!(bucket_days > 0, "bucket_days muss groesser als null sein");
        let window = bucket_days as u64 * MS_PER_DAY;
        ((self.0 >> TIMESTAMP_SHIFT) / window) as u32
    }
}

impl fmt::Display for Snowflake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl fmt::Debug for Snowflake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Snowflake({}, ts={}, node={}, seq={})",
            self.0,
            self.timestamp_ms(),
            self.node(),
            self.sequence()
        )
    }
}

impl From<Snowflake> for u64 {
    fn from(id: Snowflake) -> Self {
        id.0
    }
}

impl From<u64> for Snowflake {
    fn from(raw: u64) -> Self {
        Self(raw)
    }
}

/// Fehler beim Parsen einer ID aus einem String.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseSnowflakeError;

impl fmt::Display for ParseSnowflakeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("keine gueltige Snowflake-ID")
    }
}

impl std::error::Error for ParseSnowflakeError {}

impl FromStr for Snowflake {
    type Err = ParseSnowflakeError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        s.parse::<u64>().map(Self).map_err(|_| ParseSnowflakeError)
    }
}

/// Fehler beim Anlegen eines [`Generator`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GeneratorError {
    /// Die Knoten-ID ist größer als [`MAX_NODE`].
    NodeOutOfRange(u16),
}

impl fmt::Display for GeneratorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NodeOutOfRange(n) => {
                write!(f, "Knoten-ID {n} liegt ueber dem Maximum {MAX_NODE}")
            }
        }
    }
}

impl std::error::Error for GeneratorError {}

/// Erzeugt Snowflake-IDs für genau einen Knoten.
///
/// Der Generator ist sperrfrei und darf von beliebig vielen Threads
/// gleichzeitig benutzt werden; ein Prozess braucht genau eine Instanz.
///
/// Der gesamte veränderliche Zustand steckt in einem einzigen atomaren Wort:
/// 42 Bit Zeitstempel, darunter 12 Bit Sequenz. Dadurch bleibt der Übergang
/// „neue Millisekunde, Sequenz auf null“ eine einzige Vergleichs-Tausch-
/// Operation und kann nicht halb sichtbar werden.
#[derive(Debug)]
pub struct Generator {
    node: u16,
    state: AtomicU64,
}

impl Generator {
    /// Legt einen Generator für `node` an.
    ///
    /// # Errors
    ///
    /// [`GeneratorError::NodeOutOfRange`], wenn `node` größer als
    /// [`MAX_NODE`] ist.
    pub fn new(node: u16) -> Result<Self, GeneratorError> {
        if node > MAX_NODE {
            return Err(GeneratorError::NodeOutOfRange(node));
        }
        Ok(Self {
            node,
            state: AtomicU64::new(0),
        })
    }

    /// Die Knoten-ID dieses Generators.
    #[must_use]
    pub const fn node(&self) -> u16 {
        self.node
    }

    /// Erzeugt die nächste ID.
    ///
    /// Blockiert nie auf einer Sperre. Sind in der laufenden Millisekunde
    /// bereits alle 4096 Sequenznummern vergeben, dreht die Funktion bis zur
    /// nächsten Millisekunde — bei 4,1 Millionen IDs pro Sekunde und Knoten
    /// ein Fall, den normaler Betrieb nicht erreicht.
    #[must_use]
    pub fn next_id(&self) -> Snowflake {
        loop {
            if let Some(id) = self.try_next_id() {
                return id;
            }
            std::hint::spin_loop();
        }
    }

    /// Wie [`Generator::next_id`], gibt aber `None` zurück, statt zu warten,
    /// wenn die Sequenz dieser Millisekunde erschöpft ist.
    #[must_use]
    pub fn try_next_id(&self) -> Option<Snowflake> {
        loop {
            let now = Self::now_relative();
            let current = self.state.load(Ordering::Acquire);
            let last_ts = current >> SEQUENCE_BITS;
            let last_seq = current & MAX_SEQUENCE as u64;

            // Geht die Uhr rückwärts — NTP-Sprung, Suspend —, bleiben wir auf
            // dem zuletzt vergebenen Zeitstempel stehen und zählen die Sequenz
            // weiter. IDs dürfen kleiner werden als die Wanduhr, aber nie
            // kleiner als eine bereits vergebene ID.
            let (timestamp, sequence) = if now > last_ts {
                (now, 0)
            } else if last_seq < MAX_SEQUENCE as u64 {
                (last_ts, last_seq + 1)
            } else {
                return None;
            };

            let next = (timestamp << SEQUENCE_BITS) | sequence;
            if self
                .state
                .compare_exchange_weak(current, next, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
            {
                return Some(Snowflake(
                    (timestamp << TIMESTAMP_SHIFT) | ((self.node as u64) << NODE_SHIFT) | sequence,
                ));
            }
        }
    }

    /// Millisekunden seit [`ROOKERY_EPOCH_MS`], begrenzt auf das Zeitfeld.
    fn now_relative() -> u64 {
        let unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        unix_ms.saturating_sub(ROOKERY_EPOCH_MS).min(MAX_TIMESTAMP)
    }
}

#[cfg(feature = "serde")]
mod serde_impl {
    use super::Snowflake;
    use serde::de::{self, Visitor};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::fmt;

    impl Serialize for Snowflake {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.collect_str(&self.0)
        }
    }

    struct SnowflakeVisitor;

    impl<'de> Visitor<'de> for SnowflakeVisitor {
        type Value = Snowflake;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("eine Snowflake als Dezimalstring oder vorzeichenlose Zahl")
        }

        fn visit_str<E: de::Error>(self, v: &str) -> Result<Snowflake, E> {
            v.parse::<u64>().map(Snowflake::from_raw).map_err(E::custom)
        }

        fn visit_u64<E: de::Error>(self, v: u64) -> Result<Snowflake, E> {
            Ok(Snowflake::from_raw(v))
        }
    }

    impl<'de> Deserialize<'de> for Snowflake {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Snowflake, D::Error> {
            deserializer.deserialize_any(SnowflakeVisitor)
        }
    }
}
