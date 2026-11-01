//! Snowflakes in einer vorzeichenbehafteten Spalte. Braucht keine Datenbank.

use rookery_id::{Snowflake, ROOKERY_EPOCH_MS};
use rookery_store::{from_db, to_db, I64_SAFE_UNTIL_MS};

#[test]
fn hin_und_zurueck() {
    for (ms, node, seq) in [
        (ROOKERY_EPOCH_MS, 0, 0),
        (ROOKERY_EPOCH_MS + 1, 7, 42),
        (ROOKERY_EPOCH_MS + 1_000_000_000, 1023, 4095),
    ] {
        let id = Snowflake::from_parts(ms, node, seq).unwrap();
        assert_eq!(from_db(to_db(id)), id, "{ms} {node} {seq}");
        assert!(to_db(id) >= 0, "{id} wurde negativ");
    }
}

#[test]
fn null_ist_darstellbar_aber_unerreichbar() {
    // Die Snowflake zum Epochenzeitpunkt mit Knoten 0 und Sequenz 0 ist 0.
    // Das ist nicht gleichgueltig: das Schema nutzt 0 als "kein Wert", etwa
    // in VoiceState.channel_id fuer "Kanal verlassen".
    assert_eq!(
        Snowflake::from_parts(ROOKERY_EPOCH_MS, 0, 0).unwrap().raw(),
        0
    );

    // Erzeugen kann ein Generator sie nicht mehr: dafuer muesste die Uhr
    // genau auf dem Epochenzeitpunkt stehen, und der liegt in der
    // Vergangenheit. Als Platzhalter ist 0 damit gefahrlos.
    assert!(rookery_id::Generator::new(0).unwrap().next_id().raw() > 0);
}

#[test]
fn die_grenze_liegt_etwa_2095() {
    // Kurz davor passt es noch.
    let knapp = Snowflake::at_ms(I64_SAFE_UNTIL_MS - 1).unwrap();
    assert!(to_db(knapp) > 0);
    assert_eq!(from_db(to_db(knapp)), knapp);

    // Danach kippt das Vorzeichen, und die Sortierung nach ID waere hin.
    let darueber = Snowflake::at_ms(I64_SAFE_UNTIL_MS).unwrap();
    assert!(
        to_db(darueber) < 0,
        "die Grenze liegt woanders als dokumentiert"
    );

    // Das sind knapp 70 Jahre nach der Epoche.
    let jahre = (I64_SAFE_UNTIL_MS - ROOKERY_EPOCH_MS) as f64 / (365.2425 * 86_400_000.0);
    assert!((69.0..71.0).contains(&jahre), "{jahre} Jahre");
}
