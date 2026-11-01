//! Snowflakes in einer `bigint`-Spalte.

use rookery_id::{Snowflake, NODE_BITS, ROOKERY_EPOCH_MS, SEQUENCE_BITS};

/// Bis zu diesem Zeitpunkt passt jede Snowflake in ein `i64`.
///
/// `bigint` ist in PostgreSQL vorzeichenbehaftet, eine Snowflake aber ein
/// `u64`. Das Vorzeichenbit wird gesetzt, sobald der Zeitanteil 2^41
/// Millisekunden erreicht — das sind knapp 70 Jahre nach der Epoche, also
/// etwa September 2095. Danach liefe `as i64` in negative Werte, und die
/// Sortierung nach ID waere hin.
///
/// Das ist keine Nachlaessigkeit, sondern die Grenze, die der Plan mit
/// `bigint` selbst gesetzt hat. Wer sie verschieben will, braucht `numeric`
/// oder zwei Spalten — beides kostet bei jeder Abfrage.
pub const I64_SAFE_UNTIL_MS: u64 = ROOKERY_EPOCH_MS + (1 << (63 - SEQUENCE_BITS - NODE_BITS));

/// Eine Snowflake fuer die Datenbank.
#[must_use]
#[allow(clippy::cast_possible_wrap)]
pub const fn to_db(id: Snowflake) -> i64 {
    id.raw() as i64
}

/// Eine Snowflake aus der Datenbank.
#[must_use]
#[allow(clippy::cast_sign_loss)]
pub const fn from_db(raw: i64) -> Snowflake {
    Snowflake::from_raw(raw as u64)
}
