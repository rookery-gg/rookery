use std::collections::HashSet;
use std::sync::Arc;
use std::thread;

use rookery_id::{
    Generator, GeneratorError, Snowflake, MAX_NODE, MAX_SEQUENCE, MAX_TIMESTAMP, ROOKERY_EPOCH_MS,
};

#[test]
fn epoch_is_2026_01_01() {
    // 56 Jahre à 365 Tage plus 14 Schalttage seit der Unix-Epoche.
    assert_eq!(ROOKERY_EPOCH_MS, (56 * 365 + 14) * 86_400_000);
}

#[test]
fn fields_round_trip() {
    let id = Snowflake::from_parts(ROOKERY_EPOCH_MS + 1_234_567, 777, 4095).unwrap();
    assert_eq!(id.timestamp_ms(), ROOKERY_EPOCH_MS + 1_234_567);
    assert_eq!(id.node(), 777);
    assert_eq!(id.sequence(), 4095);
}

#[test]
fn zero_id_is_the_epoch() {
    let id = Snowflake::from_raw(0);
    assert_eq!(id.timestamp_ms(), ROOKERY_EPOCH_MS);
    assert_eq!(id.node(), 0);
    assert_eq!(id.sequence(), 0);
    assert_eq!(id.bucket(10), 0);
}

#[test]
fn rejects_out_of_range_parts() {
    assert!(Snowflake::from_parts(ROOKERY_EPOCH_MS, MAX_NODE + 1, 0).is_none());
    assert!(Snowflake::from_parts(ROOKERY_EPOCH_MS, 0, MAX_SEQUENCE + 1).is_none());
    assert!(Snowflake::from_parts(ROOKERY_EPOCH_MS - 1, 0, 0).is_none());
    assert!(Snowflake::from_parts(ROOKERY_EPOCH_MS + MAX_TIMESTAMP + 1, 0, 0).is_none());
    assert!(
        Snowflake::from_parts(ROOKERY_EPOCH_MS + MAX_TIMESTAMP, MAX_NODE, MAX_SEQUENCE).is_some()
    );
}

#[test]
fn ids_sort_by_time() {
    let day = 86_400_000;
    let early = Snowflake::from_parts(ROOKERY_EPOCH_MS + day, MAX_NODE, MAX_SEQUENCE).unwrap();
    let late = Snowflake::from_parts(ROOKERY_EPOCH_MS + day + 1, 0, 0).unwrap();
    // Eine spätere Millisekunde gewinnt gegen jeden Knoten und jede Sequenz.
    assert!(early < late);
}

#[test]
fn bucket_boundaries() {
    let day = 86_400_000;
    let at = |ms: u64| Snowflake::at_ms(ROOKERY_EPOCH_MS + ms).unwrap();

    assert_eq!(at(0).bucket(10), 0);
    assert_eq!(at(10 * day - 1).bucket(10), 0);
    assert_eq!(at(10 * day).bucket(10), 1);
    assert_eq!(at(20 * day).bucket(10), 2);
    // Ein kleineres Fenster teilt dieselbe Zeit feiner auf.
    assert_eq!(at(10 * day).bucket(1), 10);
    assert_eq!(at(365 * day).bucket(10), 36);
}

#[test]
#[should_panic(expected = "bucket_days")]
fn bucket_rejects_zero_window() {
    let _ = Snowflake::from_raw(1).bucket(0);
}

#[test]
fn display_and_parse_round_trip() {
    let id = Snowflake::from_parts(ROOKERY_EPOCH_MS + 999, 3, 7).unwrap();
    let text = id.to_string();
    assert_eq!(text.parse::<Snowflake>().unwrap(), id);
    assert!("".parse::<Snowflake>().is_err());
    assert!("-1".parse::<Snowflake>().is_err());
    assert!("nope".parse::<Snowflake>().is_err());
}

#[test]
fn generator_rejects_oversized_node() {
    assert_eq!(
        Generator::new(MAX_NODE + 1).unwrap_err(),
        GeneratorError::NodeOutOfRange(MAX_NODE + 1)
    );
    assert!(Generator::new(MAX_NODE).is_ok());
}

#[test]
fn ids_increase_strictly() {
    let generator = Generator::new(1).unwrap();
    let mut previous = generator.next_id();
    for _ in 0..50_000 {
        let next = generator.next_id();
        assert!(next > previous, "{next:?} folgt nicht auf {previous:?}");
        previous = next;
    }
}

#[test]
fn ids_carry_the_node() {
    let generator = Generator::new(512).unwrap();
    for _ in 0..1_000 {
        assert_eq!(generator.next_id().node(), 512);
    }
}

#[test]
fn ids_are_unique_across_threads() {
    let generator = Arc::new(Generator::new(42).unwrap());
    let per_thread = 20_000;
    let threads = 8;

    let handles: Vec<_> = (0..threads)
        .map(|_| {
            let generator = Arc::clone(&generator);
            thread::spawn(move || {
                (0..per_thread)
                    .map(|_| generator.next_id().raw())
                    .collect::<Vec<_>>()
            })
        })
        .collect();

    let mut seen = HashSet::with_capacity(threads * per_thread);
    for handle in handles {
        for id in handle.join().unwrap() {
            assert!(seen.insert(id), "doppelte ID {id}");
        }
    }
    assert_eq!(seen.len(), threads * per_thread);
}

#[test]
fn timestamp_is_close_to_now() {
    let generator = Generator::new(0).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let id = generator.next_id();
    let delta = id.timestamp_ms().abs_diff(now);
    assert!(delta < 5_000, "Zeitstempel weicht um {delta} ms ab");
}

#[cfg(feature = "serde")]
#[test]
fn serialises_as_a_string() {
    let id = Snowflake::from_parts(ROOKERY_EPOCH_MS + 1, 9, 9).unwrap();
    let json = serde_json::to_string(&id).unwrap();
    assert_eq!(json, format!("\"{}\"", id.raw()));
    assert_eq!(serde_json::from_str::<Snowflake>(&json).unwrap(), id);
    // Eine rohe Zahl wird ebenfalls akzeptiert, damit ältere Clients nicht brechen.
    let from_number: Snowflake = serde_json::from_str(&id.raw().to_string()).unwrap();
    assert_eq!(from_number, id);
}
