//! Der Chat-Dienst gegen den Speicher im Arbeitsspeicher.
//!
//! Dasselbe Verhalten laeuft in `rookery-store/tests/pg.rs` gegen ein echtes
//! PostgreSQL. Hier geht es um die Regeln, dort um die Abfragen.

use std::sync::Arc;

use rookery_chat::model::normalize_channel_name;
use rookery_chat::model::{Page, CONTENT_MAX, GUILD_NAME_MAX, PAGE_LIMIT_DEFAULT, PAGE_LIMIT_MAX};
use rookery_chat::store::{MemoryChannelStore, MemoryGuildStore, MemoryMessageStore};
use rookery_chat::{
    guild_templates, Audience, Channel, ChannelAttrs, ChannelKind, Chat, Event, RecordedEvents,
};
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

/// Die Kanalfelder, die fast jeder Test braucht: Name und Position, kein
/// Thema und keine Kategorie. Wer eines davon prueft, schreibt sich die
/// `ChannelAttrs` aus -- dann steht im Test, worum es geht.
fn attrs(name: &str, position: i32) -> ChannelAttrs<'_> {
    ChannelAttrs {
        name,
        topic: "",
        position,
        parent_id: None,
    }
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

    let gilde = chat
        .create_guild(a, "  Die Kraehen  ", "", None)
        .await
        .unwrap();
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
        let err = chat.create_guild(a, name, "", None).await.unwrap_err();
        assert_eq!(err.status().as_u16(), 400, "{name:?}");
        assert_eq!(err.to_problem().field.as_deref(), Some("name"), "{name:?}");
    }

    // Ein Richtungswechsel laesst einen Namen als etwas anderes erscheinen,
    // als er ist.
    let err = chat
        .create_guild(a, "Kraehen\u{202e}", "", None)
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 400);
}

#[tokio::test]
async fn beitreten_ist_idempotent_und_braucht_eine_gilde() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();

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
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("allgemein", 0))
        .await
        .unwrap();

    for status in [
        chat.guild(gilde.id, fremd).await.unwrap_err().status(),
        chat.channels(gilde.id, fremd).await.unwrap_err().status(),
        chat.create_channel(gilde.id, fremd, ChannelKind::Text, &attrs("x", 0))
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
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();

    let spaet = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("zuletzt", 5))
        .await
        .unwrap();
    let frueh = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("zuerst", 0))
        .await
        .unwrap();
    let gleich = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("auch zuerst", 0))
        .await
        .unwrap();

    // Der erste Kanal der Liste ist der, den das Anlegen der Gilde
    // mitgeliefert hat: Position 0 und die aelteste ID.
    let liste = chat.channels(gilde.id, a).await.unwrap();
    assert_eq!(
        liste.iter().skip(1).map(|c| c.id).collect::<Vec<_>>(),
        vec![frueh.id, gleich.id, spaet.id],
        "bei gleicher Position entscheidet die ID und damit die Zeit",
    );
}

#[tokio::test]
async fn sprachkanaele_gibt_es_noch_nicht_kategorien_schon() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();

    // Die Art ist im Modell vorhanden, die Sprachuebertragung nicht. Bis
    // es sie gibt, ist ein Sprachkanal nicht anlegbar.
    let err = chat
        .create_channel(gilde.id, a, ChannelKind::Voice, &attrs("reden", 0))
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 400);
    assert_eq!(err.to_problem().field.as_deref(), Some("kind"));

    // Kategorien dagegen ordnen nur die Liste und brauchen nichts, was
    // noch fehlt.
    let kategorie = chat
        .create_channel(gilde.id, a, ChannelKind::Category, &attrs("Allgemeines", 0))
        .await
        .unwrap();
    assert_eq!(kategorie.kind, ChannelKind::Category);

    // Eine Kategorie in einer Kategorie nicht: das waere eine
    // Verschachtelung, die die Kanalliste nicht darstellen kann.
    let err = chat
        .create_channel(
            gilde.id,
            a,
            ChannelKind::Category,
            &ChannelAttrs {
                name: "tiefer",
                topic: "",
                position: 0,
                parent_id: Some(kategorie.id),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 400);
    assert_eq!(err.to_problem().field.as_deref(), Some("parent_id"));

    // Und ein Textkanal unter einem Textkanal auch nicht: Eltern muessen
    // eine Kategorie sein.
    let text = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("plaudern", 0))
        .await
        .unwrap();
    let err = chat
        .create_channel(
            gilde.id,
            a,
            ChannelKind::Text,
            &ChannelAttrs {
                name: "darunter",
                topic: "",
                position: 0,
                parent_id: Some(text.id),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 400);
    assert_eq!(err.to_problem().field.as_deref(), Some("parent_id"));
}

#[tokio::test]
async fn nachricht_schreiben_und_wiederfinden() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("allgemein", 0))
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
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("allgemein", 0))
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
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("allgemein", 0))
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
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("allgemein", 0))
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
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("allgemein", 0))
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
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("allgemein", 0))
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

    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("allgemein", 0))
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

    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();
    chat.create_channel(gilde.id, a, ChannelKind::Text, &attrs("allgemein", 0))
        .await
        .unwrap();
    assert_eq!(events.len(), 2);
    assert!(events.next().is_some());
    assert!(events.next().is_some());
    assert!(events.is_empty());
}

/// Legt einen Server mit `vorlage` an und gibt dessen Kanalliste so
/// zurueck, wie ein Client sie bekommt: flach und nach `position`
/// sortiert.
async fn kanaele(vorlage: Option<&str>) -> Vec<Channel> {
    let (chat, _) = chat();
    let a = nutzer(1);
    let gilde = chat
        .create_guild(a, "Die Kraehen", "", vorlage)
        .await
        .unwrap();
    chat.channels(gilde.id, a).await.unwrap()
}

/// Beschreibt eine Kanalliste als Pfade: eine Kategorie endet auf `/`, ein
/// Kanal darunter steht hinter dem Namen seiner Kategorie. Damit steht die
/// erwartete Struktur im Test und nicht eine Reihe von IDs.
fn struktur(liste: &[Channel]) -> Vec<String> {
    liste
        .iter()
        .map(|c| match (c.kind, c.parent_id) {
            (ChannelKind::Category, _) => format!("{}/", c.name),
            (_, Some(eltern)) => {
                let kategorie = liste
                    .iter()
                    .find(|k| k.id == eltern)
                    .expect("die Elternkategorie steht in derselben Liste");
                format!("{}/{}", kategorie.name, c.name)
            }
            (_, None) => c.name.clone(),
        })
        .collect()
}

#[tokio::test]
async fn die_vier_vorlagen_legen_ihre_kategorien_und_kanaele_an() {
    assert_eq!(
        struktur(&kanaele(Some("gaming")).await),
        vec![
            "allgemein",
            "spiele/",
            "spiele/spielsuche",
            "spiele/tipps",
            "spiele/neuigkeiten",
            "organisation/",
            "organisation/termine",
            "organisation/turniere",
        ],
    );

    assert_eq!(
        struktur(&kanaele(Some("schule")).await),
        vec![
            "allgemein",
            "unterricht/",
            "unterricht/mathe",
            "unterricht/deutsch",
            "unterricht/sprachen",
            "unterricht/naturwissenschaften",
            "lernen/",
            "lernen/hausaufgaben",
            "lernen/klausuren",
            "lernen/lerngruppen",
        ],
    );

    assert_eq!(
        struktur(&kanaele(Some("freunde")).await),
        vec![
            "allgemein",
            "alltag/",
            "alltag/plaudern",
            "alltag/musik",
            "alltag/essen",
            "planung/",
            "planung/termine",
            "planung/unternehmungen",
            "planung/urlaub",
        ],
    );

    assert_eq!(
        struktur(&kanaele(Some("clubs")).await),
        vec![
            "allgemein",
            "mitglieder/",
            "mitglieder/vorstellungen",
            "mitglieder/ideen",
            "termine/",
            "termine/treffen",
            "termine/veranstaltungen",
            "organisation/",
            "organisation/aufgaben",
            "organisation/protokolle",
        ],
    );
}

#[tokio::test]
async fn vorlagenkanaele_haengen_unter_ihrer_kategorie() {
    for vorlage in guild_templates() {
        let liste = kanaele(Some(vorlage.name)).await;

        for kategorie in vorlage.categories {
            let eltern = liste
                .iter()
                .find(|c| c.kind == ChannelKind::Category && c.name == kategorie.name)
                .unwrap_or_else(|| {
                    panic!("{}: die Kategorie {} fehlt", vorlage.name, kategorie.name)
                });
            let darunter: Vec<&str> = liste
                .iter()
                .filter(|c| c.parent_id == Some(eltern.id))
                .map(|c| c.name.as_str())
                .collect();
            assert_eq!(darunter.as_slice(), kategorie.channels, "{}", vorlage.name);
        }

        // Die Gegenrichtung: was eine `parent_id` hat, haengt an einem
        // Kanal der Art `Category`. Ein Textkanal unter einem Textkanal
        // waere eine Verschachtelung, die es im Modell nicht gibt --
        // `create_channel` lehnt sie ab, und eine Vorlage, die den Speicher
        // direkt belegt, darf sie erst recht nicht erzeugen.
        for kanal in &liste {
            if let Some(eltern) = kanal.parent_id {
                let kategorie = liste.iter().find(|c| c.id == eltern).unwrap_or_else(|| {
                    panic!("{}: Eltern von {} fehlen", vorlage.name, kanal.name)
                });
                assert_eq!(
                    kategorie.kind,
                    ChannelKind::Category,
                    "{}: {} haengt an {}",
                    vorlage.name,
                    kanal.name,
                    kategorie.name,
                );
            }
        }

        // `position` zaehlt in Anzeigereihenfolge hoch, ueber Kategorien und
        // ihre Kanaele hinweg: so liest auch ein Client die Liste richtig,
        // der noch nicht nach `parent_id` gruppiert.
        for (idx, kanal) in liste.iter().enumerate() {
            assert_eq!(
                kanal.position,
                i32::try_from(idx).unwrap(),
                "{}: {}",
                vorlage.name,
                kanal.name,
            );
        }
    }
}

#[tokio::test]
async fn keine_vorlage_legt_einen_sprachkanal_an() {
    // `create_channel` lehnt `Voice` ab, solange es keine
    // Sprachuebertragung gibt. Eine Vorlage, die den Speicher direkt
    // belegt, geht an dieser Pruefung vorbei -- gerade die Gaming-Vorlage,
    // in der man zuerst einen Sprachkanal erwartet, darf darum keinen
    // mitbringen.
    for vorlage in guild_templates() {
        for kanal in kanaele(Some(vorlage.name)).await {
            assert_ne!(
                kanal.kind,
                ChannelKind::Voice,
                "{}: {}",
                vorlage.name,
                kanal.name,
            );
        }
    }
}

#[tokio::test]
async fn die_vorlage_leer_legt_keinen_kanal_an() {
    // Ohne Vorlage entsteht `allgemein`. `leer` ist damit der einzige Weg
    // zu einem Server ohne jeden Kanal -- und wer die Struktur selbst baut,
    // will genau den.
    assert!(kanaele(Some("leer")).await.is_empty());
}

#[tokio::test]
async fn ohne_vorlage_entsteht_allgemein() {
    let liste = kanaele(None).await;
    assert_eq!(struktur(&liste), vec!["allgemein"]);
    assert_eq!(liste[0].kind, ChannelKind::Text);
    assert_eq!(liste[0].parent_id, None, "in keiner Kategorie");
    assert_eq!(liste[0].position, 0);
}

#[tokio::test]
async fn eine_unbekannte_vorlage_nennt_das_feld_template() {
    let (chat, _) = chat();
    let a = nutzer(1);

    // `gemeinschaft` und `projekt` waren Vorlagen und sind keine mehr; wer
    // sie wieder einbaut, soll an diesem Test vorbeimuessen.
    for name in ["gilde", "gemeinschaft", "projekt", ""] {
        let err = chat
            .create_guild(a, "Die Kraehen", "", Some(name))
            .await
            .unwrap_err();
        assert_eq!(err.status().as_u16(), 400, "{name:?}");
        assert_eq!(
            err.to_problem().field.as_deref(),
            Some("template"),
            "{name:?}"
        );
    }
}

#[tokio::test]
async fn die_vorlagenliste_ist_die_auswahl_des_clients() {
    let namen: Vec<&str> = guild_templates().iter().map(|t| t.name).collect();
    assert_eq!(namen, vec!["gaming", "schule", "freunde", "clubs", "leer"]);

    for vorlage in guild_templates() {
        assert!(!vorlage.title.is_empty(), "{}", vorlage.name);
        for kategorie in vorlage.categories {
            assert!(
                !kategorie.channels.is_empty(),
                "{}: die Kategorie {} ist leer",
                vorlage.name,
                kategorie.name,
            );
        }

        // Jeder Name einer Vorlage muss die Kanalnamenspruefung bestehen:
        // `create_guild` belegt den Speicher direkt, ein zu langer oder
        // leerer Name faellt also erst dem Nutzer auf.
        let alle = vorlage
            .channels
            .iter()
            .chain(vorlage.categories.iter().map(|k| &k.name))
            .chain(vorlage.categories.iter().flat_map(|k| k.channels.iter()));
        for name in alle {
            assert_eq!(
                normalize_channel_name(name).unwrap(),
                *name,
                "{}",
                vorlage.name
            );
        }
    }
}
