//! Der Resume-Puffer gegen ein echtes Redis.
//!
//! Ohne `ROOKERY_TEST_REDIS_URL` tun diese Tests nichts und melden das;
//! `ROOKERY_REQUIRE_REDIS` macht aus dem Uebersprung einen Fehlschlag,
//! damit eine CI ohne Dienstcontainer nicht gruen ist, ohne geprueft zu
//! haben. Dasselbe Verfahren wie bei `rookery-store`.
//!
//! Jeder Test arbeitet unter eigenen Sitzungskennungen, deshalb brauchen
//! sie weder getrennte Datenbanken noch Aufraeumen: die Schluessel laufen
//! von selbst ab. Die Kennungen kommen aus einem Zaehler statt aus einem
//! Generator, damit zwei Laeufe nebeneinander sich nicht begegnen.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rookery_cache::RedisResumeBuffer;
use rookery_gateway::resume::{Replay, ResumeBuffer as _};
use rookery_id::Snowflake;

/// Sitzungskennungen aus einem Bereich, den sonst nichts benutzt.
fn kennung() -> Snowflake {
    static NAECHSTE: AtomicU64 = AtomicU64::new(0);
    let n = NAECHSTE.fetch_add(1, Ordering::Relaxed);
    // Zeit im Vorsatz, damit ein zweiter Lauf andere Schluessel bekommt.
    let jetzt = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    Snowflake::from_raw(jetzt.wrapping_mul(1024).wrapping_add(n))
}

async fn puffer(laenge: usize) -> Option<RedisResumeBuffer> {
    let url = std::env::var("ROOKERY_TEST_REDIS_URL").ok()?;
    Some(
        RedisResumeBuffer::connect(&url, Duration::from_secs(120), laenge)
            .await
            .expect("Verbindung"),
    )
}

macro_rules! redis {
    ($name:literal, $laenge:expr) => {
        match puffer($laenge).await {
            Some(p) => p,
            None => {
                assert!(
                    std::env::var_os("ROOKERY_REQUIRE_REDIS").is_none(),
                    "ROOKERY_REQUIRE_REDIS ist gesetzt, aber ROOKERY_TEST_REDIS_URL fehlt",
                );
                eprintln!("ohne ROOKERY_TEST_REDIS_URL: {} ausgelassen", $name);
                return;
            }
        }
    };
}

#[tokio::test]
async fn unbekannte_sitzung_laesst_sich_nicht_fortsetzen() {
    let p = redis!("unbekannt", 1000);
    let s = kennung();
    assert_eq!(p.owner(s).await.unwrap(), None);
    assert_eq!(p.replay(s, 0).await.unwrap(), Replay::Impossible);
}

#[tokio::test]
async fn der_besitzer_wird_festgehalten() {
    let p = redis!("besitzer", 1000);
    let (s, u) = (kennung(), kennung());
    p.open(s, u).await.unwrap();
    assert_eq!(p.owner(s).await.unwrap(), Some(u));
    assert_eq!(p.owner(kennung()).await.unwrap(), None);
}

#[tokio::test]
async fn nachgespielt_wird_nur_was_fehlt_und_in_reihenfolge() {
    let p = redis!("reihenfolge", 1000);
    let s = kennung();
    p.open(s, kennung()).await.unwrap();
    for seq in 1..=5u64 {
        p.append(s, seq, format!("rahmen-{seq}").as_bytes())
            .await
            .unwrap();
    }
    let Replay::Frames(f) = p.replay(s, 2).await.unwrap() else {
        panic!("erwartete Rahmen");
    };
    assert_eq!(
        f,
        (3..=5u64)
            .map(|n| (n, format!("rahmen-{n}").into_bytes()))
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn wer_nichts_verpasst_hat_bekommt_nichts() {
    let p = redis!("nichts", 1000);
    let s = kennung();
    p.open(s, kennung()).await.unwrap();
    p.append(s, 1, b"a").await.unwrap();
    assert_eq!(p.replay(s, 1).await.unwrap(), Replay::Frames(vec![]));
}

#[tokio::test]
async fn eine_eben_eroeffnete_sitzung_ist_fortsetzbar() {
    // Zwischen READY und dem ersten Ereignis ist der Puffer leer. Das
    // darf kein INVALID_SESSION ergeben.
    let p = redis!("leer", 1000);
    let s = kennung();
    p.open(s, kennung()).await.unwrap();
    assert_eq!(p.replay(s, 1).await.unwrap(), Replay::Frames(vec![]));
}

#[tokio::test]
async fn der_puffer_wird_auf_laenge_gekuerzt() {
    let p = redis!("kuerzen", 3);
    let s = kennung();
    p.open(s, kennung()).await.unwrap();
    for seq in 1..=6u64 {
        p.append(s, seq, b"x").await.unwrap();
    }
    // 1 bis 3 sind verdraengt, ein Client beim Stand 1 kann nicht aufholen.
    assert_eq!(p.replay(s, 1).await.unwrap(), Replay::Impossible);
    // Ab 3 geht es gerade noch: 4 ist der aelteste erhaltene.
    let Replay::Frames(f) = p.replay(s, 3).await.unwrap() else {
        panic!("erwartete Rahmen");
    };
    assert_eq!(
        f.iter().map(|(seq, _)| *seq).collect::<Vec<_>>(),
        vec![4, 5, 6]
    );
}

#[tokio::test]
async fn gleiche_rahmen_mit_verschiedener_nummer_bleiben_zwei() {
    // Ein sortierter Satz haelt Dubletten nicht zweimal. Deshalb traegt
    // das Element die Sequenznummer im Vorsatz — ohne die waere das
    // zweite GuildCreate mit gleichem Inhalt verschwunden.
    let p = redis!("dubletten", 1000);
    let s = kennung();
    p.open(s, kennung()).await.unwrap();
    p.append(s, 1, b"gleich").await.unwrap();
    p.append(s, 2, b"gleich").await.unwrap();
    let Replay::Frames(f) = p.replay(s, 0).await.unwrap() else {
        panic!("erwartete Rahmen");
    };
    assert_eq!(f, vec![(1, b"gleich".to_vec()), (2, b"gleich".to_vec())]);
}

#[tokio::test]
async fn eine_neue_sitzung_erbt_nichts() {
    let p = redis!("erben", 1000);
    let s = kennung();
    p.open(s, kennung()).await.unwrap();
    p.append(s, 1, b"alt").await.unwrap();
    // Dieselbe Kennung noch einmal eroeffnen — kommt nicht vor, weil
    // Snowflakes nicht wieder vergeben werden, und soll trotzdem nicht
    // die alten Rahmen zeigen.
    p.open(s, kennung()).await.unwrap();
    assert_eq!(p.replay(s, 0).await.unwrap(), Replay::Frames(vec![]));
}

#[tokio::test]
async fn ein_rahmen_in_binaerform_kommt_unveraendert_zurueck() {
    // Protobuf ist binaer und enthaelt Nullbytes. Ein Umweg ueber
    // Zeichenketten wuerde das zerstoeren.
    let p = redis!("binaer", 1000);
    let s = kennung();
    p.open(s, kennung()).await.unwrap();
    let roh: Vec<u8> = (0..=255u8).chain(0..=255u8).collect();
    p.append(s, 1, &roh).await.unwrap();
    let Replay::Frames(f) = p.replay(s, 0).await.unwrap() else {
        panic!("erwartete Rahmen");
    };
    assert_eq!(f, vec![(1, roh)]);
}
