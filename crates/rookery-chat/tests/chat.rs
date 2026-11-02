//! Der Chat-Dienst gegen den Speicher im Arbeitsspeicher.
//!
//! Dasselbe Verhalten laeuft in `rookery-store/tests/pg.rs` gegen ein echtes
//! PostgreSQL. Hier geht es um die Regeln, dort um die Abfragen.

use std::sync::Arc;

use rookery_chat::model::{Page, CONTENT_MAX, GUILD_NAME_MAX, PAGE_LIMIT_DEFAULT, PAGE_LIMIT_MAX};
use rookery_chat::store::{MemoryChannelStore, MemoryGuildStore, MemoryMessageStore};
use rookery_chat::{Audience, ChannelKind, Chat, Event, RecordedEvents};
use rookery_id::{Generator, Snowflake};

/// Ein Dienst mit frischem Speicher, dazu die Mitschrift seiner Ereignisse.
fn chat() -> (Chat, Arc<RecordedEvents>) {
    let events = Arc::new(RecordedEvents::new());
    let chat = Chat::new(
        Arc::new(MemoryGuildStore::new()),
        Arc::new(MemoryChannelStore::new()),
        Arc::new(MemoryMessageStore::new()),
        Arc::new(Generator::new(5).unwrap()),
        Arc::clone(&events) as Arc<dyn rookery_chat::EventSink>,
    );
    (chat, events)
}

/// Eine Nutzer-ID. Nutzer selbst kennt dieses Crate nicht — es prueft
/// Mitgliedschaft, nicht Identitaet.
fn nutzer(n: u16) -> Snowflake {
    Snowflake::from_parts(1_767_225_600_000, 1, n).unwrap()
}

#[tokio::test]
async fn gilde_anlegen_macht_den_besitzer_zum_mitglied() {
    let (chat, _) = chat();
    let a = nutzer(1);

    let gilde = chat.create_guild(a, "  Die Kraehen  ").await.unwrap();
    assert_eq!(gilde.name, "Die Kraehen", "Rand wird abgeschnitten");
    assert_eq!(gilde.owner_id, a);
    assert_eq!(gilde.created_at_ms(), gilde.id.timestamp_ms());

    // Besitzer heisst Mitglied: ohne das kaeme er an seine eigenen Kanaele
    // nicht heran.
    assert_eq!(chat.guilds_of(a).await.unwrap(), vec![gilde.id]);
    assert_eq!(chat.guild(gilde.id, a).await.unwrap(), gilde);
}

#[tokio::test]
async fn unbrauchbare_namen_nennen_das_feld() {
    let (chat, _) = chat();
    let a = nutzer(1);

    for name in ["", " ", "a", &"x".repeat(GUILD_NAME_MAX + 1)] {
        let err = chat.create_guild(a, name).await.unwrap_err();
        assert_eq!(err.status().as_u16(), 400, "{name:?}");
        assert_eq!(err.to_problem().field.as_deref(), Some("name"), "{name:?}");
    }

    // Ein Richtungswechsel laesst einen Namen als etwas anderes erscheinen,
    // als er ist.
    let err = chat.create_guild(a, "Kraehen\u{202e}").await.unwrap_err();
    assert_eq!(err.status().as_u16(), 400);
}

#[tokio::test]
async fn beitreten_ist_idempotent_und_braucht_eine_gilde() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let gilde = chat.create_guild(a, "Die Kraehen").await.unwrap();

    let erst = chat.join_guild(gilde.id, b).await.unwrap();
    let nochmal = chat.join_guild(gilde.id, b).await.unwrap();
    assert_eq!(
        erst, nochmal,
        "der zweite Beitritt darf den ersten nicht ueberschreiben",
    );
    assert_eq!(erst.user_id, b);
    assert!(erst.joined_at_ms > 0);

    // Eine Gilde, die es nicht gibt.
    let err = chat.join_guild(nutzer(99), b).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 404, "{err}");
}

#[tokio::test]
async fn ohne_mitgliedschaft_sieht_man_die_gilde_nicht_einmal() {
    // 404 und nicht 403: ein 403 auf eine Gilde, die es gibt, verraet, dass
    // es sie gibt.
    let (chat, _) = chat();
    let a = nutzer(1);
    let fremd = nutzer(2);
    let gilde = chat.create_guild(a, "Die Kraehen").await.unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, "allgemein", ChannelKind::Text, 0)
        .await
        .unwrap();

    for status in [
        chat.guild(gilde.id, fremd).await.unwrap_err().status(),
        chat.channels(gilde.id, fremd).await.unwrap_err().status(),
        chat.create_channel(gilde.id, fremd, "x", ChannelKind::Text, 0)
            .await
            .unwrap_err()
            .status(),
        chat.send_message(kanal.id, fremd, "hallo", "")
            .await
            .unwrap_err()
            .status(),
        chat.messages(kanal.id, fremd, Page::newest(10))
            .await
            .unwrap_err()
            .status(),
    ] {
        assert_eq!(status.as_u16(), 404);
    }
}

#[tokio::test]
async fn kanaele_kommen_nach_position_und_dann_nach_id() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let gilde = chat.create_guild(a, "Die Kraehen").await.unwrap();

    let spaet = chat
        .create_channel(gilde.id, a, "zuletzt", ChannelKind::Text, 5)
        .await
        .unwrap();
    let frueh = chat
        .create_channel(gilde.id, a, "zuerst", ChannelKind::Text, 0)
        .await
        .unwrap();
    let gleich = chat
        .create_channel(gilde.id, a, "auch zuerst", ChannelKind::Text, 0)
        .await
        .unwrap();

    let liste = chat.channels(gilde.id, a).await.unwrap();
    assert_eq!(
        liste.iter().map(|c| c.id).collect::<Vec<_>>(),
        vec![frueh.id, gleich.id, spaet.id],
        "bei gleicher Position entscheidet die ID und damit die Zeit",
    );
}

#[tokio::test]
async fn nur_textkanaele_lassen_sich_anlegen() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let gilde = chat.create_guild(a, "Die Kraehen").await.unwrap();

    for kind in [ChannelKind::Voice, ChannelKind::Category] {
        let err = chat
            .create_channel(gilde.id, a, "irgendwas", kind, 0)
            .await
            .unwrap_err();
        assert_eq!(err.status().as_u16(), 400, "{kind:?}");
        assert_eq!(err.to_problem().field.as_deref(), Some("kind"));
    }
}

#[tokio::test]
async fn nachricht_schreiben_und_wiederfinden() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let gilde = chat.create_guild(a, "Die Kraehen").await.unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, "allgemein", ChannelKind::Text, 0)
        .await
        .unwrap();

    let m = chat
        .send_message(kanal.id, a, "  hallo Welt  ", "n-1")
        .await
        .unwrap();
    assert_eq!(m.content, "hallo Welt");
    assert_eq!(m.guild_id, gilde.id, "die Gilde wird aus dem Kanal gelesen");
    assert_eq!(m.author_id, a);
    assert_eq!(m.created_at_ms(), m.id.timestamp_ms());

    let seite = chat.messages(kanal.id, a, Page::newest(10)).await.unwrap();
    assert_eq!(seite, vec![m]);
}

#[tokio::test]
async fn dieselbe_kennung_ergibt_keine_zweite_nachricht() {
    // Der Client schickt erneut, weil seine Antwort im Netz verloren ging.
    // Ohne diese Zusage stuende die Nachricht zweimal im Kanal — der
    // klassische Fehler jedes Chats.
    let (chat, _) = chat();
    let a = nutzer(1);
    let gilde = chat.create_guild(a, "Die Kraehen").await.unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, "allgemein", ChannelKind::Text, 0)
        .await
        .unwrap();

    let erst = chat
        .send_message(kanal.id, a, "hallo", "n-1")
        .await
        .unwrap();
    let nochmal = chat
        .send_message(kanal.id, a, "hallo", "n-1")
        .await
        .unwrap();
    assert_eq!(erst.id, nochmal.id);

    // Ohne Kennung ist jede Nachricht eine neue, auch bei gleichem Text.
    let x = chat.send_message(kanal.id, a, "hallo", "").await.unwrap();
    let y = chat.send_message(kanal.id, a, "hallo", "").await.unwrap();
    assert_ne!(x.id, y.id);

    assert_eq!(
        chat.messages(kanal.id, a, Page::newest(10))
            .await
            .unwrap()
            .len(),
        3,
    );
}

#[tokio::test]
async fn unbrauchbarer_text_wird_abgelehnt() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let gilde = chat.create_guild(a, "Die Kraehen").await.unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, "allgemein", ChannelKind::Text, 0)
        .await
        .unwrap();

    for text in ["", "   ", "\n\t "] {
        let err = chat.send_message(kanal.id, a, text, "").await.unwrap_err();
        assert_eq!(
            err.to_problem().field.as_deref(),
            Some("content"),
            "{text:?}"
        );
    }

    // Gezaehlt werden Zeichen, nicht Bytes: wer kyrillisch schreibt, darf
    // genauso viel schreiben.
    let grenze = "ж".repeat(CONTENT_MAX);
    assert!(chat.send_message(kanal.id, a, &grenze, "").await.is_ok());
    let zu_lang = "ж".repeat(CONTENT_MAX + 1);
    assert_eq!(
        chat.send_message(kanal.id, a, &zu_lang, "")
            .await
            .unwrap_err()
            .to_problem()
            .field
            .as_deref(),
        Some("content"),
    );

    // Nullbreitenverbinder sind im Text erlaubt — sonst zerfaellt jede
    // Emoji-Familie in Einzelpersonen.
    assert!(chat
        .send_message(
            kanal.id,
            a,
            "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}",
            ""
        )
        .await
        .is_ok());
}

#[tokio::test]
async fn blaettern_vorwaerts_und_rueckwaerts() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let gilde = chat.create_guild(a, "Die Kraehen").await.unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, "allgemein", ChannelKind::Text, 0)
        .await
        .unwrap();

    let mut alle = Vec::new();
    for i in 0..10 {
        alle.push(
            chat.send_message(kanal.id, a, &format!("Nr. {i}"), "")
                .await
                .unwrap(),
        );
    }

    // Die neuesten zuerst, ohne Angaben.
    let seite = chat.messages(kanal.id, a, Page::newest(3)).await.unwrap();
    assert_eq!(
        seite.iter().map(|m| m.id).collect::<Vec<_>>(),
        vec![alle[9].id, alle[8].id, alle[7].id],
    );

    // Weiter nach hinten.
    let weiter = chat
        .messages(
            kanal.id,
            a,
            Page {
                before: Some(alle[7].id),
                after: None,
                limit: 3,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        weiter.iter().map(|m| m.id).collect::<Vec<_>>(),
        vec![alle[6].id, alle[5].id, alle[4].id],
    );

    // Nachholen nach einem Abbruch: die aeltesten hinter einer ID — aber in
    // derselben Ordnung ausgeliefert wie jede andere Seite.
    let nachgeholt = chat
        .messages(
            kanal.id,
            a,
            Page {
                before: None,
                after: Some(alle[1].id),
                limit: 3,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        nachgeholt.iter().map(|m| m.id).collect::<Vec<_>>(),
        vec![alle[4].id, alle[3].id, alle[2].id],
    );
}

#[tokio::test]
async fn unbrauchbare_seitenangaben() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let gilde = chat.create_guild(a, "Die Kraehen").await.unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, "allgemein", ChannelKind::Text, 0)
        .await
        .unwrap();

    let err = chat
        .messages(
            kanal.id,
            a,
            Page {
                before: Some(kanal.id),
                after: Some(kanal.id),
                limit: 10,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.to_problem().field.as_deref(), Some("before"));

    let err = chat
        .messages(kanal.id, a, Page::newest(PAGE_LIMIT_MAX + 1))
        .await
        .unwrap_err();
    assert_eq!(err.to_problem().field.as_deref(), Some("limit"));

    // Die Pruefung laeuft vor der Zugangspruefung — eine unbrauchbare
    // Anfrage soll nicht erst eine Datenbankrunde kosten.
    assert_eq!(
        chat.messages(nutzer(99), a, Page::newest(PAGE_LIMIT_MAX + 1))
            .await
            .unwrap_err()
            .status()
            .as_u16(),
        400,
    );
}

#[tokio::test]
async fn null_als_grenze_heisst_der_standard() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let gilde = chat.create_guild(a, "Die Kraehen").await.unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, "allgemein", ChannelKind::Text, 0)
        .await
        .unwrap();
    for i in 0..(PAGE_LIMIT_DEFAULT + 5) {
        chat.send_message(kanal.id, a, &format!("Nr. {i}"), "")
            .await
            .unwrap();
    }

    let seite = chat.messages(kanal.id, a, Page::newest(0)).await.unwrap();
    assert_eq!(seite.len(), PAGE_LIMIT_DEFAULT as usize);
}

#[tokio::test]
async fn jeder_schreibvorgang_erzeugt_sein_ereignis() {
    let (chat, events) = chat();
    let a = nutzer(1);
    let b = nutzer(2);

    let gilde = chat.create_guild(a, "Die Kraehen").await.unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, "allgemein", ChannelKind::Text, 0)
        .await
        .unwrap();
    chat.join_guild(gilde.id, b).await.unwrap();
    let m = chat.send_message(kanal.id, a, "hallo", "").await.unwrap();

    // Eine neue Gilde geht an ihren Besitzer; er hat zu diesem Zeitpunkt
    // noch keine Verbindung, die sie kennt.
    let e = events.next().unwrap();
    assert_eq!(e.audience, Audience::User(a));
    assert_eq!(e.event, Event::GuildCreate(gilde.clone()));

    // Ein Kanal geht an die Gilde.
    let e = events.next().unwrap();
    assert_eq!(e.audience, Audience::Guild(gilde.id));
    assert_eq!(e.event, Event::ChannelCreate(kanal.clone()));

    // Ein Beitritt geht an den Beigetretenen, damit seine offene Verbindung
    // die Gilde in ihren Filter aufnimmt.
    let e = events.next().unwrap();
    assert_eq!(e.audience, Audience::User(b));
    assert_eq!(e.event, Event::GuildCreate(gilde.clone()));

    let e = events.next().unwrap();
    assert_eq!(e.audience, Audience::Guild(gilde.id));
    assert_eq!(e.event, Event::MessageCreate(m));
}

#[tokio::test]
async fn mehr_als_ein_ereignis_je_schreibvorgang_gibt_es_nicht() {
    // Die Gegenprobe zum Test darueber: die Mitschrift ist danach leer,
    // und zwar genau dann, wenn kein Schreibvorgang doppelt verteilt.
    let (chat, events) = chat();
    let a = nutzer(1);

    let gilde = chat.create_guild(a, "Die Kraehen").await.unwrap();
    chat.create_channel(gilde.id, a, "allgemein", ChannelKind::Text, 0)
        .await
        .unwrap();
    assert_eq!(events.len(), 2);
    assert!(events.next().is_some());
    assert!(events.next().is_some());
    assert!(events.is_empty());
}
