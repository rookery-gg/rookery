//! Die Ereignisverteilung gegen ein echtes NATS.
//!
//! Ohne `ROOKERY_TEST_NATS_URL` tun diese Tests nichts und melden das;
//! `ROOKERY_REQUIRE_NATS` macht aus dem Uebersprung einen Fehlschlag, damit
//! eine CI ohne Dienstcontainer nicht gruen ist, ohne geprueft zu haben.
//! Dasselbe Verfahren wie bei `rookery-store` und `rookery-cache`.
//!
//! Geprueft wird hier, was `LocalBus` nicht zeigen kann: dass ein Ereignis
//! von einem Prozess in einen **anderen** kommt, dass die Drahtform den Weg
//! unveraendert uebersteht, und dass ein Abonnement wirkt, sobald `follow`
//! zurueckkehrt. Das Letzte ist kein Detail — darauf baut die Reihenfolge im
//! Gateway auf: erst folgen, dann `READY`.
//!
//! Jeder Test arbeitet unter eigenen Kennungen und damit unter eigenen
//! Subjects; sie koennen deshalb nebeneinander gegen denselben Server
//! laufen.
//!
//! Wo ein Test zeigen soll, dass etwas **nicht** ankommt, wartet er nicht
//! auf gut Glueck, sondern setzt eine Schranke: erst das Fremde, dann ein
//! Ereignis auf einem abonnierten Subject. NATS bearbeitet die Nachrichten
//! einer Verbindung in der Reihenfolge, in der sie eintreffen — ist die
//! Schranke da, war das Fremde schon dran.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use rookery_bus::{dispatch, Delivery, EventBus, Interest, NatsBus, Publisher};
use rookery_chat::model::{Channel, ChannelKind, Guild, Message};
use rookery_chat::{Audience, Envelope, Event, EventSink as _};
use rookery_id::Snowflake;
use rookery_proto::v1;
use tokio::sync::broadcast::Receiver;

/// Kennungen aus einem Bereich, den sonst nichts benutzt.
fn kennung() -> Snowflake {
    static NAECHSTE: AtomicU64 = AtomicU64::new(0);
    let n = NAECHSTE.fetch_add(1, Ordering::Relaxed);
    let jetzt = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    Snowflake::from_raw(jetzt.wrapping_mul(1024).wrapping_add(n))
}

async fn verbinden() -> Option<NatsBus> {
    let url = std::env::var("ROOKERY_TEST_NATS_URL").ok()?;
    Some(NatsBus::connect(&url).await.expect("Verbindung"))
}

macro_rules! nats {
    ($name:literal) => {
        match verbinden().await {
            Some(b) => Arc::new(b),
            None => {
                assert!(
                    std::env::var_os("ROOKERY_REQUIRE_NATS").is_none(),
                    "ROOKERY_REQUIRE_NATS ist gesetzt, aber ROOKERY_TEST_NATS_URL fehlt",
                );
                eprintln!("ohne ROOKERY_TEST_NATS_URL: {} ausgelassen", $name);
                return;
            }
        }
    };
}

/// Die naechste Lieferung, oder ein Fehlschlag.
async fn naechste(rx: &mut Receiver<Arc<Delivery>>) -> Arc<Delivery> {
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("keine Lieferung innerhalb der Frist")
        .expect("Kanal geschlossen")
}

fn gilde(id: Snowflake) -> Event {
    Event::GuildCreate(Guild {
        id,
        name: "Die Kraehen".to_owned(),
        owner_id: kennung(),
        description: String::new(),
        icon: None,
        banner: None,
        rules: String::new(),
    })
}

fn kanal(guild_id: Snowflake, id: Snowflake) -> Event {
    Event::ChannelCreate(Channel {
        id,
        guild_id: Some(guild_id),
        kind: ChannelKind::Text,
        name: "allgemein".to_owned(),
        topic: String::new(),
        parent_id: None,
        position: 3,
        recipients: Vec::new(),
    })
}

fn nachricht(guild_id: Snowflake, channel_id: Snowflake) -> Event {
    Event::MessageCreate(Message {
        id: kennung(),
        channel_id,
        guild_id: Some(guild_id),
        author_id: kennung(),
        content: "hallo".to_owned(),
        nonce: "n-1".to_owned(),
        mentions: Vec::new(),
        pinned: false,
        attachments: Vec::new(),
    })
}

#[tokio::test]
async fn ein_ereignis_kommt_im_anderen_prozess_an() {
    // Das Abnahmekriterium dieser Stufe: zwei getrennte Verbindungen zu
    // NATS, eine schreibt, die andere hoert. Mehr als das kann `LocalBus`
    // nicht leisten, und genau daran hing, dass API und Gateway zusammen
    // starten mussten.
    let schreiber = nats!("ein_ereignis_kommt_im_anderen_prozess_an");
    let leser = nats!("ein_ereignis_kommt_im_anderen_prozess_an");
    let g = kennung();
    let k = kennung();

    let mut rx = leser.deliveries();
    let mut interesse = Interest::new(Arc::clone(&leser) as Arc<dyn EventBus>);
    interesse.follow_guild(g).await.unwrap();

    Publisher::new(Arc::clone(&schreiber) as Arc<dyn EventBus>)
        .publish(Envelope::to_guild(g, nachricht(g, k)))
        .await;

    let geliefert = naechste(&mut rx).await;
    assert_eq!(geliefert.audience, Audience::Guild(g));
    let ereignis = geliefert.dispatch.event.clone().expect("Ereignis");
    let v1::dispatch::Event::MessageCreate(m) = ereignis else {
        panic!("kein MessageCreate: {ereignis:?}");
    };
    assert_eq!(m.content, "hallo");
    assert_eq!(m.channel_id, k.raw());
    assert_eq!(m.nonce, "n-1");
}

#[tokio::test]
async fn die_drahtform_uebersteht_den_weg_unveraendert() {
    let bus = nats!("die_drahtform_uebersteht_den_weg_unveraendert");
    let g = kennung();
    let mut rx = bus.deliveries();
    let mut interesse = Interest::new(Arc::clone(&bus) as Arc<dyn EventBus>);
    interesse.follow_guild(g).await.unwrap();

    // Ein Ereignis mit allen Feldern, die der Dienst heute fuellt — eines
    // davon unterwegs verloren, und der Client zeigte stillschweigend
    // etwas anderes.
    let ereignis = kanal(g, kennung());
    let erwartet = dispatch(&ereignis);
    bus.publish(&rookery_bus::subject::meta(g), &erwartet)
        .await
        .unwrap();

    assert_eq!(naechste(&mut rx).await.dispatch, erwartet);
}

#[tokio::test]
async fn das_gildenmuster_deckt_meta_und_kanaele() {
    // Ein Abonnement je Gilde, nicht eines je Kanal: `guild.<id>.>` muss
    // beides treffen, sonst braeuchte ein Knoten ein Abonnement je offenem
    // Kanal.
    let bus = nats!("das_gildenmuster_deckt_meta_und_kanaele");
    let g = kennung();
    let k = kennung();
    let mut rx = bus.deliveries();
    let mut interesse = Interest::new(Arc::clone(&bus) as Arc<dyn EventBus>);
    interesse.follow_guild(g).await.unwrap();
    assert_eq!(bus.followed(), 1, "ein Abonnement fuer die ganze Gilde");

    let schreiber = Publisher::new(Arc::clone(&bus) as Arc<dyn EventBus>);
    let kanal_ereignis = kanal(g, k);
    schreiber
        .publish(Envelope::to_guild(g, kanal_ereignis.clone()))
        .await;
    let nachricht_ereignis = nachricht(g, k);
    schreiber
        .publish(Envelope::to_guild(g, nachricht_ereignis.clone()))
        .await;

    assert_eq!(naechste(&mut rx).await.dispatch, dispatch(&kanal_ereignis));
    assert_eq!(
        naechste(&mut rx).await.dispatch,
        dispatch(&nachricht_ereignis)
    );
}

#[tokio::test]
async fn ein_knoten_hoert_eine_gilde_einmal() {
    // Die Zahl, um die es bei der ganzen Uebung geht: sie waechst mit den
    // Gilden eines Knotens, nicht mit seinen Sitzungen.
    let bus = nats!("ein_knoten_hoert_eine_gilde_einmal");
    let g = kennung();

    let mut erste = Interest::new(Arc::clone(&bus) as Arc<dyn EventBus>);
    erste.follow_guild(g).await.unwrap();
    {
        let mut zweite = Interest::new(Arc::clone(&bus) as Arc<dyn EventBus>);
        zweite.follow_guild(g).await.unwrap();
        let mut dritte = Interest::new(Arc::clone(&bus) as Arc<dyn EventBus>);
        dritte.follow_guild(g).await.unwrap();
        assert_eq!(bus.followed(), 1, "drei Sitzungen, ein Abonnement");
    }
    assert_eq!(bus.followed(), 1, "die erste Sitzung haelt es");

    drop(erste);
    assert_eq!(bus.followed(), 0, "kein Abonnement bleibt stehen");
}

#[tokio::test]
async fn wer_nicht_folgt_hoert_nichts() {
    let bus = nats!("wer_nicht_folgt_hoert_nichts");
    let gehoert = kennung();
    let fremd = kennung();
    let mut rx = bus.deliveries();
    let mut interesse = Interest::new(Arc::clone(&bus) as Arc<dyn EventBus>);
    interesse.follow_guild(gehoert).await.unwrap();

    let schreiber = Publisher::new(Arc::clone(&bus) as Arc<dyn EventBus>);
    schreiber
        .publish(Envelope::to_guild(fremd, gilde(fremd)))
        .await;
    let schranke = gilde(gehoert);
    schreiber
        .publish(Envelope::to_guild(gehoert, schranke.clone()))
        .await;

    let erste = naechste(&mut rx).await;
    assert_eq!(
        erste.dispatch,
        dispatch(&schranke),
        "die fremde Gilde kam durch"
    );
    assert_eq!(erste.audience, Audience::Guild(gehoert));
}

#[tokio::test]
async fn ein_persoenliches_subject_traegt_nur_seinen_nutzer() {
    let bus = nats!("ein_persoenliches_subject_traegt_nur_seinen_nutzer");
    let ich = kennung();
    let anderer = kennung();
    let mut rx = bus.deliveries();
    let mut interesse = Interest::new(Arc::clone(&bus) as Arc<dyn EventBus>);
    interesse.follow_user(ich).await.unwrap();

    let schreiber = Publisher::new(Arc::clone(&bus) as Arc<dyn EventBus>);
    schreiber
        .publish(Envelope::to_user(anderer, gilde(kennung())))
        .await;
    let meine = gilde(kennung());
    schreiber
        .publish(Envelope::to_user(ich, meine.clone()))
        .await;

    let erste = naechste(&mut rx).await;
    assert_eq!(erste.audience, Audience::User(ich));
    assert_eq!(erste.dispatch, dispatch(&meine), "fremde Post kam durch");
}

#[tokio::test]
async fn was_vor_dem_abonnement_entsteht_ist_weg() {
    // Kern-NATS haelt nichts vor, und das ist die Begruendung fuer die
    // Reihenfolge im Gateway: erst folgen, dann READY. Wer umgekehrt
    // vorgeht, verliert genau dieses Zeitfenster — lautlos.
    let bus = nats!("was_vor_dem_abonnement_entsteht_ist_weg");
    let g = kennung();
    let mut rx = bus.deliveries();
    let schreiber = Publisher::new(Arc::clone(&bus) as Arc<dyn EventBus>);

    schreiber.publish(Envelope::to_guild(g, gilde(g))).await;

    let mut interesse = Interest::new(Arc::clone(&bus) as Arc<dyn EventBus>);
    interesse.follow_guild(g).await.unwrap();

    let danach = kanal(g, kennung());
    schreiber
        .publish(Envelope::to_guild(g, danach.clone()))
        .await;

    assert_eq!(
        naechste(&mut rx).await.dispatch,
        dispatch(&danach),
        "etwas von vor dem Abonnement kam an"
    );
}

#[tokio::test]
async fn nach_dem_folgen_geht_nichts_mehr_verloren() {
    // Die Gegenprobe und der eigentliche Vertrag von `follow`: kehrt es
    // zurueck, wirkt das Abonnement. Ohne den Flush darin laege das SUB
    // noch im Ausgang des Clients, und diese Nachricht waere weg — mal.
    // Zwanzig Runden, weil ein Rennen einmal auch von selbst gutgeht.
    let bus = nats!("nach_dem_folgen_geht_nichts_mehr_verloren");
    let mut rx = bus.deliveries();

    for runde in 0..20 {
        let g = kennung();
        let mut interesse = Interest::new(Arc::clone(&bus) as Arc<dyn EventBus>);
        interesse.follow_guild(g).await.unwrap();

        let sofort = gilde(g);
        Publisher::new(Arc::clone(&bus) as Arc<dyn EventBus>)
            .publish(Envelope::to_guild(g, sofort.clone()))
            .await;

        assert_eq!(
            naechste(&mut rx).await.dispatch,
            dispatch(&sofort),
            "Runde {runde}"
        );
    }
}

#[tokio::test]
async fn ein_beendetes_abonnement_liefert_nicht_mehr() {
    let bus = nats!("ein_beendetes_abonnement_liefert_nicht_mehr");
    let beendet = kennung();
    let bleibt = kennung();
    let mut rx = bus.deliveries();

    let mut bleibend = Interest::new(Arc::clone(&bus) as Arc<dyn EventBus>);
    bleibend.follow_guild(bleibt).await.unwrap();
    {
        let mut vergaenglich = Interest::new(Arc::clone(&bus) as Arc<dyn EventBus>);
        vergaenglich.follow_guild(beendet).await.unwrap();
        assert_eq!(bus.followed(), 2);
    }
    assert_eq!(bus.followed(), 1);

    let schreiber = Publisher::new(Arc::clone(&bus) as Arc<dyn EventBus>);
    schreiber
        .publish(Envelope::to_guild(beendet, gilde(beendet)))
        .await;
    let schranke = gilde(bleibt);
    schreiber
        .publish(Envelope::to_guild(bleibt, schranke.clone()))
        .await;

    assert_eq!(
        naechste(&mut rx).await.dispatch,
        dispatch(&schranke),
        "die beendete Gilde lieferte weiter"
    );
}
