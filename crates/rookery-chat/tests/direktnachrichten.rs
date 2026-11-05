//! Direktnachrichten gegen den Speicher im Arbeitsspeicher.
//!
//! Eigene Datei neben `chat.rs` und `freunde.rs`, weil es hier um das
//! Zusammenspiel von beidem geht: ein Kanal ohne Server entsteht nur unter
//! Freunden, und seine Nachrichten gehen nicht an eine Gilde, sondern an
//! jeden Teilnehmer einzeln.
//!
//! Was alle Tests hier teilen und worum es im ganzen Schritt geht: es darf
//! **kein** Gilden-Empfaengerkreis entstehen. Eine Server-ID, die
//! stillschweigend auf 0 laeuft, wuerde eine Direktnachricht in ein Subject
//! `guild.0.channel.<id>` legen, das jeder abonnieren kann, der `guild.0.>`
//! hoert. Darum prueft fast jeder Test hier die **Empfaengerkreise** der
//! Umschlaege und nicht nur ihre Zahl.
//!
//! Die Abfragen dazu laufen in `rookery-store/tests/pg.rs` gegen ein echtes
//! PostgreSQL; hier geht es um die Regeln.

use std::sync::Arc;

use rookery_chat::model::{ChannelKind, Page, GROUP_DM_RECIPIENTS_MAX};
use rookery_chat::store::{
    ChannelStore, MemoryBanStore, MemoryChannelStore, MemoryGuildStore, MemoryInviteStore,
    MemoryMessageStore, MemoryOverwriteStore, MemoryRelationshipStore, MemoryRoleStore,
};
use rookery_chat::{Audience, Channel, Chat, Envelope, Event, RecordedEvents, Stores};
use rookery_files::{FileStore, Files, MemoryFileStore};
use rookery_id::{Generator, Snowflake};

/// Ein Dienst mit frischem Speicher, dazu die Mitschrift seiner Ereignisse
/// und der Kanalspeicher zum Nachsehen.
///
/// Der Kanalspeicher ist mit in der Hand, weil mehrere Tests nachsehen, was
/// **wirklich** in `channel_recipients` steht — die Antwort des Dienstes ist
/// dafuer kein Beweis, sie kommt aus demselben Aufruf.
fn chat() -> (Chat, Arc<RecordedEvents>, Arc<MemoryChannelStore>) {
    let events = Arc::new(RecordedEvents::new());
    let channels = Arc::new(MemoryChannelStore::new());
    let chat = Chat::new(
        Stores {
            guilds: Arc::new(MemoryGuildStore::new()),
            channels: Arc::clone(&channels) as Arc<dyn ChannelStore>,
            messages: Arc::new(MemoryMessageStore::new()),
            roles: Arc::new(MemoryRoleStore::new()),
            overwrites: Arc::new(MemoryOverwriteStore::new()),
            relationships: Arc::new(MemoryRelationshipStore::new()),
            bans: Arc::new(MemoryBanStore::new()),
            invites: Arc::new(MemoryInviteStore::new()),
        },
        Arc::new(Generator::new(5).unwrap()),
        Arc::clone(&events) as Arc<dyn rookery_chat::EventSink>,
        // Der Dateidienst gehoert zum Chat-Dienst, seit Serverlogo und
        // -banner ueber ihn laufen. Direktnachrichten beruehren ihn nicht --
        // ein Gruppenbild gibt es noch nicht --, hier steht er nur, weil
        // `Chat::new` ihn verlangt.
        Arc::new(Files::new(
            Arc::new(MemoryFileStore::new()) as Arc<dyn FileStore>
        )),
    );
    (chat, events, channels)
}

/// Eine Nutzer-ID. Nutzer selbst kennt dieses Crate nicht — es kennt IDs.
fn nutzer(n: u16) -> Snowflake {
    Snowflake::from_parts(1_767_225_600_000, 1, n).unwrap()
}

/// Macht zwei Nutzer zu Freunden, ohne die Ereignisse dafuer stehen zu
/// lassen.
///
/// Der Weg dorthin ist in `freunde.rs` geprueft; hier ist er Vorbereitung,
/// und die Umschlaege daraus wuerden in jeder Pruefung der Reihenfolge nur
/// stoeren. Darum wird die Mitschrift danach geleert.
async fn freunde(chat: &Chat, events: &RecordedEvents, a: Snowflake, b: Snowflake) {
    chat.request_friendship(a, b).await.unwrap();
    chat.accept_friendship(b, a).await.unwrap();
    while events.next().is_some() {}
}

/// Die naechsten `n` mitgeschriebenen Ereignisse.
fn ereignisse(events: &RecordedEvents, n: usize) -> Vec<Envelope> {
    (0..n)
        .map(|i| {
            events
                .next()
                .unwrap_or_else(|| panic!("Ereignis {i} von {n} fehlt"))
        })
        .collect()
}

/// Die Empfaengerkreise einer Reihe von Umschlaegen, aufsteigend.
///
/// Verglichen wird sortiert, weil die Reihenfolge der Umschlaege an der
/// Reihenfolge der Teilnehmerliste haengt und nicht an einer Zusage.
fn kreise(umschlaege: &[Envelope]) -> Vec<Audience> {
    let mut alle: Vec<Audience> = umschlaege.iter().map(|e| e.audience).collect();
    alle.sort_unstable_by_key(|a| match a {
        Audience::User(id) | Audience::Guild(id) => *id,
    });
    alle
}

/// Der Kanal aus einem `DmChannelCreate`, oder `None` bei etwas anderem.
fn aus_create(e: &Envelope) -> Option<&Channel> {
    match &e.event {
        Event::DmChannelCreate(c) => Some(c),
        _ => None,
    }
}

#[tokio::test]
async fn ohne_freundschaft_gibt_es_keine_direktnachricht() {
    // 404 und **nicht** ein eigener Fehler: derselbe Text wie bei einem
    // unbekannten Nutzer. Ein „ihr seid nicht befreundet" waere bei einem
    // Blockierten die Auskunft „dieser Nutzer existiert und will nichts von
    // dir", und das ist genau die Nachricht, die ein Block verhindert.
    let (chat, events, channels) = chat();
    let a = nutzer(1);
    let b = nutzer(2);

    let fehler = chat.open_dm(a, b).await.unwrap_err();
    assert_eq!(fehler.status().as_u16(), 404, "{fehler}");

    // Eine ausstehende Anfrage genuegt auch nicht: zugestimmt hat dabei nur
    // einer.
    chat.request_friendship(a, b).await.unwrap();
    while events.next().is_some() {}
    assert_eq!(chat.open_dm(a, b).await.unwrap_err().status().as_u16(), 404);
    assert_eq!(chat.open_dm(b, a).await.unwrap_err().status().as_u16(), 404);

    // Und nichts ist entstanden.
    assert!(channels.find_dm(a, b).await.unwrap().is_none());
    assert!(events.is_empty());
}

#[tokio::test]
async fn ein_block_verhindert_die_direktnachricht_in_beide_richtungen() {
    // Mit demselben 404 wie ein unbekannter Nutzer, und in beide
    // Richtungen: der Block steht in einer Zeile, wirkt aber fuer beide.
    let (chat, events, _) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    freunde(&chat, &events, a, b).await;

    chat.block_user(a, b).await.unwrap();
    while events.next().is_some() {}

    for (von, zu) in [(a, b), (b, a)] {
        let fehler = chat.open_dm(von, zu).await.unwrap_err();
        assert_eq!(fehler.status().as_u16(), 404, "{von} -> {zu}: {fehler}");
    }
    assert!(events.is_empty());
}

#[tokio::test]
async fn eine_direktnachricht_mit_sich_selbst_wird_abgelehnt() {
    // 400 und nicht 404: dass es den Nutzer gibt, weiss der Aufrufer — er
    // ist es selbst.
    //
    // Geprueft **vor** `find_dm`, und darauf kommt es an: die
    // Teilnehmermenge `{a, a}` ist `{a}`, und ein `find_dm(a, a)` koennte
    // darum auf einen Kanal mit einem Teilnehmer treffen. Sich darauf zu
    // verlassen, dass dort nichts liegt, hiesse die Regel in eine
    // Eigenschaft einer Mengenimplementierung zu legen.
    let (chat, events, channels) = chat();
    let a = nutzer(1);

    let fehler = chat.open_dm(a, a).await.unwrap_err();
    assert_eq!(fehler.status().as_u16(), 400, "{fehler}");
    assert_eq!(fehler.to_problem().field.as_deref(), Some("user_id"));
    assert!(channels.dm_for_user(a).await.unwrap().is_empty());
    assert!(events.is_empty());
}

#[tokio::test]
async fn unter_freunden_entsteht_der_kanal_und_beide_erfahren_davon() {
    let (chat, events, channels) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    freunde(&chat, &events, a, b).await;

    let kanal = chat.open_dm(a, b).await.unwrap();
    assert_eq!(
        kanal.guild_id, None,
        "eine Direktnachricht hat keinen Server"
    );
    assert_eq!(kanal.kind, ChannelKind::Dm);
    assert!(kanal.name.is_empty(), "ein 1:1-Kanal hat keinen Namen");
    assert_eq!(kanal.recipients, vec![a, b]);
    // Und die Teilnehmerzeilen stehen wirklich da: die Antwort des Dienstes
    // ist dafuer kein Beweis, sie kommt aus demselben Aufruf. Ein Kanal
    // ohne Server und ohne Teilnehmerzeilen waere fuer niemanden
    // zugaenglich -- `channel_access` prueft genau sie.
    assert_eq!(channels.recipients(kanal.id).await.unwrap(), vec![a, b]);

    // Je ein `DmChannelCreate` an **jeden** Teilnehmer: ein Kanal, von dem
    // einer nichts erfaehrt, ist fuer ihn nicht da.
    let gesehen = ereignisse(&events, 2);
    assert_eq!(kreise(&gesehen), vec![Audience::User(a), Audience::User(b)]);
    for e in &gesehen {
        assert_eq!(aus_create(e).map(|c| c.id), Some(kanal.id), "{e:?}");
        assert_eq!(aus_create(e).unwrap().recipients, vec![a, b]);
    }
    assert!(events.is_empty());
}

#[tokio::test]
async fn ein_zweiter_aufruf_gibt_denselben_kanal_und_kein_ereignis() {
    // Idempotent, und das ist nicht Bequemlichkeit: zwei 1:1-Kanaele
    // zwischen denselben zwei Leuten waeren ein Verlauf auf zwei Kanaelen,
    // und keiner von beiden der vollstaendige.
    let (chat, events, channels) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    freunde(&chat, &events, a, b).await;

    let erst = chat.open_dm(a, b).await.unwrap();
    while events.next().is_some() {}

    // Auch von der anderen Seite aus, und auch mehrmals.
    let zweit = chat.open_dm(b, a).await.unwrap();
    let dritt = chat.open_dm(a, b).await.unwrap();
    assert_eq!(zweit.id, erst.id);
    assert_eq!(dritt.id, erst.id);

    // Kein zweiter Kanal im Speicher, und kein Ereignis: der Client hat
    // beides schon.
    assert_eq!(channels.dm_for_user(a).await.unwrap().len(), 1);
    assert_eq!(channels.dm_for_user(b).await.unwrap().len(), 1);
    assert!(events.is_empty(), "{:?}", events.next());
}

#[tokio::test]
async fn eine_nachricht_im_dm_geht_an_jeden_teilnehmer_und_nie_an_eine_gilde() {
    // **Der wichtigste Test dieser Datei.** Hier entscheidet sich, ob die
    // ganze Uebung haelt: je ein `Envelope::to_user` an jeden Teilnehmer,
    // den Verfasser eingeschlossen — seine anderen Geraete sollen die
    // Nachricht sehen —, und kein einziger `Audience::Guild`.
    let (chat, events, _) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let c = nutzer(3);
    freunde(&chat, &events, a, b).await;
    freunde(&chat, &events, a, c).await;

    let kanal = chat
        .create_group_dm(a, &[b, c], "Die Kraehen")
        .await
        .unwrap();
    while events.next().is_some() {}

    let m = chat
        .send_message(kanal.id, a, "hallo", "", Vec::new())
        .await
        .unwrap();
    assert_eq!(m.guild_id, None, "eine Nachricht im DM hat keinen Server");

    let gesehen = ereignisse(&events, 3);
    // Die Empfaengerkreise, nicht ihre Zahl: drei Umschlaege an denselben
    // Nutzer waeren auch drei.
    assert_eq!(
        kreise(&gesehen),
        vec![Audience::User(a), Audience::User(b), Audience::User(c)],
        "jeder Teilnehmer genau einmal, der Verfasser eingeschlossen",
    );
    for e in &gesehen {
        assert_eq!(e.event, Event::MessageCreate(m.clone()));
        assert!(
            !matches!(e.audience, Audience::Guild(_)),
            "keine Gilde: {:?}",
            e.audience,
        );
    }
    assert!(events.is_empty());

    // Und derselbe Kreis, wenn ein anderer schreibt — nicht nur fuer den,
    // der den Kanal angelegt hat.
    let m2 = chat
        .send_message(kanal.id, b, "auch hallo", "", Vec::new())
        .await
        .unwrap();
    let gesehen = ereignisse(&events, 3);
    assert_eq!(
        kreise(&gesehen),
        vec![Audience::User(a), Audience::User(b), Audience::User(c)],
    );
    assert!(gesehen
        .iter()
        .all(|e| e.event == Event::MessageCreate(m2.clone())));
}

#[tokio::test]
async fn ein_nichtteilnehmer_schreibt_und_liest_im_dm_nicht() {
    // 404 auf beiden Wegen, und nicht 403: wer nicht teilnimmt, soll nicht
    // einmal erfahren, dass zwei Leute miteinander schreiben.
    let (chat, events, _) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let fremd = nutzer(3);
    freunde(&chat, &events, a, b).await;

    let kanal = chat.open_dm(a, b).await.unwrap();
    while events.next().is_some() {}

    for status in [
        chat.send_message(kanal.id, fremd, "hallo", "", Vec::new())
            .await
            .unwrap_err()
            .status(),
        chat.messages(kanal.id, fremd, Page::newest(10))
            .await
            .unwrap_err()
            .status(),
        chat.channel_by_id(kanal.id, fremd)
            .await
            .unwrap_err()
            .status(),
        // Auch nicht als Freund eines der beiden: Freundschaft oeffnet
        // einen eigenen Kanal, nicht den von jemand anderem.
        chat.add_dm_recipient(kanal.id, fremd, fremd)
            .await
            .unwrap_err()
            .status(),
        chat.leave_dm(kanal.id, fremd).await.unwrap_err().status(),
        chat.rename_group_dm(kanal.id, fremd, "meins")
            .await
            .unwrap_err()
            .status(),
    ] {
        assert_eq!(status.as_u16(), 404);
    }
    assert!(events.is_empty());
}

#[tokio::test]
async fn ein_gruppenkanal_braucht_zwei_bis_neun_andere() {
    let (chat, events, _) = chat();
    let a = nutzer(1);
    // Neun Freunde, also einer mehr als hineinpasst.
    let andere: Vec<Snowflake> = (2..=10).map(nutzer).collect();
    for other in &andere {
        freunde(&chat, &events, a, *other).await;
    }

    // Keiner und einer sind keine Gruppe. Keiner wird abgelehnt; einer
    // laeuft auf den 1:1-Kanal um, und das prueft der Test darunter.
    let fehler = chat.create_group_dm(a, &[], "leer").await.unwrap_err();
    assert_eq!(fehler.status().as_u16(), 400, "{fehler}");
    assert_eq!(fehler.to_problem().field.as_deref(), Some("recipient_ids"));

    // Zehn andere waeren elf Teilnehmer.
    let zu_viele: Vec<Snowflake> = (2..=11).map(nutzer).collect();
    let fehler = chat
        .create_group_dm(a, &zu_viele, "zu gross")
        .await
        .unwrap_err();
    assert_eq!(fehler.status().as_u16(), 400, "{fehler}");
    assert_eq!(fehler.to_problem().field.as_deref(), Some("recipient_ids"));
    while events.next().is_some() {}

    // Und die Grenze selbst geht: neun andere, zehn Teilnehmer.
    let kanal = chat.create_group_dm(a, &andere, "voll").await.unwrap();
    assert_eq!(kanal.recipients.len(), GROUP_DM_RECIPIENTS_MAX);
}

#[tokio::test]
async fn mit_zwei_anderen_entsteht_die_gruppe_und_alle_erfahren_davon() {
    let (chat, events, _) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let c = nutzer(3);
    freunde(&chat, &events, a, b).await;
    freunde(&chat, &events, a, c).await;

    let kanal = chat
        .create_group_dm(a, &[b, c], "Die Kraehen vom Dach")
        .await
        .unwrap();
    assert_eq!(kanal.guild_id, None);
    assert_eq!(kanal.kind, ChannelKind::GroupDm);
    assert_eq!(kanal.name, "Die Kraehen vom Dach");
    assert_eq!(kanal.recipients, vec![a, b, c]);

    let gesehen = ereignisse(&events, 3);
    assert_eq!(
        kreise(&gesehen),
        vec![Audience::User(a), Audience::User(b), Audience::User(c)],
    );
    assert!(gesehen
        .iter()
        .all(|e| aus_create(e).map(|c| c.id) == Some(kanal.id)));
    assert!(events.is_empty());
}

#[tokio::test]
async fn ein_gruppenkanal_mit_einem_anderen_ist_der_einzelkanal() {
    // Umgelenkt statt abgelehnt, und der Grund liegt auf der anderen Seite:
    // ein `GroupDm` mit zwei Teilnehmern findet `find_dm` nicht, also wuerde
    // ein spaeteres `open_dm` einen **zweiten** Kanal zwischen denselben
    // zwei anlegen und der Verlauf laege auf beiden.
    let (chat, events, channels) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    freunde(&chat, &events, a, b).await;

    let kanal = chat.create_group_dm(a, &[b], "keine Gruppe").await.unwrap();
    assert_eq!(kanal.kind, ChannelKind::Dm);
    // Der Name faellt weg: ein 1:1-Kanal hat keinen.
    assert!(kanal.name.is_empty(), "{:?}", kanal.name);
    while events.next().is_some() {}

    // Und es ist derselbe Kanal, den `open_dm` oeffnet — kein zweiter.
    assert_eq!(chat.open_dm(a, b).await.unwrap().id, kanal.id);
    assert_eq!(channels.dm_for_user(a).await.unwrap().len(), 1);
    assert!(events.is_empty());
}

#[tokio::test]
async fn eine_gruppe_mit_einem_nicht_freund_entsteht_nicht() {
    // Geprueft wird **vor** dem Anlegen: ein Kanal, der entsteht und dann
    // an einem Teilnehmer scheitert, waere ein halber Kanal, den niemand
    // aufraeumt.
    let (chat, events, channels) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let fremd = nutzer(3);
    freunde(&chat, &events, a, b).await;

    let fehler = chat
        .create_group_dm(a, &[b, fremd], "Die Kraehen")
        .await
        .unwrap_err();
    assert_eq!(fehler.status().as_u16(), 404, "{fehler}");
    assert!(channels.dm_for_user(a).await.unwrap().is_empty());
    assert!(channels.dm_for_user(b).await.unwrap().is_empty());
    assert!(events.is_empty());
}

#[tokio::test]
async fn ein_teilnehmer_nimmt_einen_eigenen_freund_auf() {
    // Darf **jeder** Teilnehmer, nicht nur der Anlegende: eine
    // Besitzerrolle fuer Gruppen gibt es nicht. Und der Neue muss ein Freund
    // des Aufnehmenden sein, nicht aller.
    let (chat, events, channels) = chat();
    let (a, b, c, d) = (nutzer(1), nutzer(2), nutzer(3), nutzer(4));
    freunde(&chat, &events, a, b).await;
    freunde(&chat, &events, a, c).await;
    // d ist mit b befreundet, mit a und c nicht.
    freunde(&chat, &events, b, d).await;

    let kanal = chat
        .create_group_dm(a, &[b, c], "Die Kraehen")
        .await
        .unwrap();
    while events.next().is_some() {}

    let erweitert = chat.add_dm_recipient(kanal.id, b, d).await.unwrap();
    assert_eq!(erweitert.recipients, vec![a, b, c, d]);
    assert!(channels.is_recipient(kanal.id, d).await.unwrap());

    // Der Neue bekommt ein `Create`, die drei anderen ein `Update`: fuer
    // ihn ist der Kanal neu, fuer sie hat er sich geaendert.
    let gesehen = ereignisse(&events, 4);
    let create: Vec<&Envelope> = gesehen
        .iter()
        .filter(|e| matches!(e.event, Event::DmChannelCreate(_)))
        .collect();
    let update: Vec<Envelope> = gesehen
        .iter()
        .filter(|e| matches!(e.event, Event::DmChannelUpdate(_)))
        .cloned()
        .collect();
    assert_eq!(create.len(), 1, "{gesehen:?}");
    assert_eq!(create[0].audience, Audience::User(d));
    assert_eq!(
        kreise(&update),
        vec![Audience::User(a), Audience::User(b), Audience::User(c)],
    );
    // Beide tragen die **vollstaendige** neue Teilnehmerliste: der
    // Empfaenger soll nicht raten, was gleich geblieben ist.
    for e in &gesehen {
        let k = match &e.event {
            Event::DmChannelCreate(k) | Event::DmChannelUpdate(k) => k,
            other => panic!("unerwartet: {other:?}"),
        };
        assert_eq!(k.recipients, vec![a, b, c, d], "{e:?}");
    }
    assert!(events.is_empty());

    // Idempotent: zweimal aufnehmen ist kein Fehler und kein Ereignis.
    let noch_mal = chat.add_dm_recipient(kanal.id, b, d).await.unwrap();
    assert_eq!(noch_mal.recipients, erweitert.recipients);
    assert!(events.is_empty());
}

#[tokio::test]
async fn einen_nicht_freund_aufzunehmen_wird_abgelehnt() {
    // 404 mit demselben Text wie ein unbekannter Nutzer — aus demselben
    // Grund wie beim Oeffnen eines 1:1-Kanals.
    let (chat, events, channels) = chat();
    let (a, b, c, fremd) = (nutzer(1), nutzer(2), nutzer(3), nutzer(4));
    freunde(&chat, &events, a, b).await;
    freunde(&chat, &events, a, c).await;

    let kanal = chat
        .create_group_dm(a, &[b, c], "Die Kraehen")
        .await
        .unwrap();
    while events.next().is_some() {}

    let fehler = chat.add_dm_recipient(kanal.id, a, fremd).await.unwrap_err();
    assert_eq!(fehler.status().as_u16(), 404, "{fehler}");
    assert!(!channels.is_recipient(kanal.id, fremd).await.unwrap());
    assert!(events.is_empty());
}

#[tokio::test]
async fn zu_einem_einzelkanal_laesst_sich_niemand_hinzufuegen() {
    // Was Discord tut — aus dem 1:1 einen neuen Gruppenkanal machen — ist
    // hier ausdruecklich nicht gebaut: das waere ein zweiter Kanal mit einem
    // Verlauf, der im ersten liegt.
    let (chat, events, channels) = chat();
    let (a, b, c) = (nutzer(1), nutzer(2), nutzer(3));
    freunde(&chat, &events, a, b).await;
    freunde(&chat, &events, a, c).await;

    let kanal = chat.open_dm(a, b).await.unwrap();
    while events.next().is_some() {}

    let fehler = chat.add_dm_recipient(kanal.id, a, c).await.unwrap_err();
    assert_eq!(fehler.status().as_u16(), 400, "{fehler}");
    assert_eq!(fehler.to_problem().field.as_deref(), Some("channel_id"));

    // Und der Kanal ist unberuehrt: keine Teilnehmerzeile, kein zweiter
    // Kanal, kein Ereignis.
    assert_eq!(
        channels.recipients(kanal.id).await.unwrap(),
        vec![a, b],
        "unveraendert",
    );
    assert_eq!(channels.dm_for_user(c).await.unwrap().len(), 0);
    assert!(events.is_empty());
}

#[tokio::test]
async fn verlassen_nimmt_den_teilnehmer_heraus_und_sperrt_ihn_aus() {
    let (chat, events, channels) = chat();
    let (a, b, c) = (nutzer(1), nutzer(2), nutzer(3));
    freunde(&chat, &events, a, b).await;
    freunde(&chat, &events, a, c).await;

    let kanal = chat
        .create_group_dm(a, &[b, c], "Die Kraehen")
        .await
        .unwrap();
    while events.next().is_some() {}

    chat.leave_dm(kanal.id, c).await.unwrap();
    assert_eq!(channels.recipients(kanal.id).await.unwrap(), vec![a, b]);

    // Die Bleibenden bekommen ein `Update` ohne ihn. Er selbst bekommt
    // **nichts** — ein `Update`, in dem er nicht vorkommt, waere
    // widerspruechlich, und ein eigenes Loeschereignis kostet eine
    // Feldnummer, die dieser Schritt nicht vergibt. Die Luecke steht am
    // `Event::DmChannelUpdate`.
    let gesehen = ereignisse(&events, 2);
    assert_eq!(kreise(&gesehen), vec![Audience::User(a), Audience::User(b)]);
    for e in &gesehen {
        match &e.event {
            Event::DmChannelUpdate(k) => assert_eq!(k.recipients, vec![a, b], "{e:?}"),
            other => panic!("unerwartet: {other:?}"),
        }
    }
    assert!(events.is_empty());

    // Und danach kommt er nicht mehr an den Kanal: 404, wie jeder andere
    // Fremde auch.
    for status in [
        chat.channel_by_id(kanal.id, c).await.unwrap_err().status(),
        chat.send_message(kanal.id, c, "hallo", "", Vec::new())
            .await
            .unwrap_err()
            .status(),
        chat.messages(kanal.id, c, Page::newest(10))
            .await
            .unwrap_err()
            .status(),
    ] {
        assert_eq!(status.as_u16(), 404);
    }
    assert!(chat.dm_channels_of(c).await.unwrap().is_empty());
}

#[tokio::test]
async fn der_letzte_der_geht_nimmt_den_kanal_mit() {
    // Ein Kanal ohne Teilnehmer waere eine Zeile ohne Weg zu ihr: der
    // Zugang prueft die Teilnahme, und aufnehmen darf nur ein Teilnehmer.
    // Er waere unsichtbar, unloeschbar und wuerde seine Nachrichten fuer
    // immer halten.
    let (chat, events, channels) = chat();
    let (a, b, c) = (nutzer(1), nutzer(2), nutzer(3));
    freunde(&chat, &events, a, b).await;
    freunde(&chat, &events, a, c).await;

    let kanal = chat
        .create_group_dm(a, &[b, c], "Die Kraehen")
        .await
        .unwrap();
    chat.send_message(kanal.id, a, "hallo", "", Vec::new())
        .await
        .unwrap();
    while events.next().is_some() {}

    chat.leave_dm(kanal.id, b).await.unwrap();
    chat.leave_dm(kanal.id, c).await.unwrap();
    assert!(channels.by_id(kanal.id).await.unwrap().is_some(), "noch a");
    while events.next().is_some() {}

    chat.leave_dm(kanal.id, a).await.unwrap();
    assert!(
        channels.by_id(kanal.id).await.unwrap().is_none(),
        "der Kanal ist weg",
    );
    assert!(channels.recipients(kanal.id).await.unwrap().is_empty());
    // Kein Ereignis: es ist niemand mehr da, dem man es sagen koennte.
    assert!(events.is_empty(), "{:?}", events.next());
}

#[tokio::test]
async fn ein_einzelkanal_laesst_sich_nicht_verlassen() {
    // Er haette danach einen Teilnehmer, und `find_dm` findet ihn nicht
    // mehr — ein neuer Kanal mit demselben Gegenueber waere ein zweiter,
    // und der Verlauf laege auf beiden. „Aus meiner Liste nehmen" ist eine
    // persoenliche Einstellung und gehoert zum Stummschalten.
    let (chat, events, channels) = chat();
    let (a, b) = (nutzer(1), nutzer(2));
    freunde(&chat, &events, a, b).await;

    let kanal = chat.open_dm(a, b).await.unwrap();
    while events.next().is_some() {}

    let fehler = chat.leave_dm(kanal.id, a).await.unwrap_err();
    assert_eq!(fehler.status().as_u16(), 400, "{fehler}");
    assert_eq!(fehler.to_problem().field.as_deref(), Some("channel_id"));
    assert_eq!(channels.recipients(kanal.id).await.unwrap(), vec![a, b]);
    assert!(events.is_empty());
}

#[tokio::test]
async fn der_gruppenname_laesst_sich_aendern_und_wegnehmen() {
    let (chat, events, _) = chat();
    let (a, b, c) = (nutzer(1), nutzer(2), nutzer(3));
    freunde(&chat, &events, a, b).await;
    freunde(&chat, &events, a, c).await;

    let kanal = chat
        .create_group_dm(a, &[b, c], "Die Kraehen")
        .await
        .unwrap();
    while events.next().is_some() {}

    // Darf jeder Teilnehmer, nicht nur der Anlegende.
    let umbenannt = chat
        .rename_group_dm(kanal.id, c, "  Die Kraehen vom Dach  ")
        .await
        .unwrap();
    assert_eq!(umbenannt.name, "Die Kraehen vom Dach", "getrimmt");

    let gesehen = ereignisse(&events, 3);
    assert_eq!(
        kreise(&gesehen),
        vec![Audience::User(a), Audience::User(b), Audience::User(c)],
    );
    for e in &gesehen {
        match &e.event {
            Event::DmChannelUpdate(k) => assert_eq!(k.name, "Die Kraehen vom Dach"),
            other => panic!("unerwartet: {other:?}"),
        }
    }

    // Leer ist erlaubt und nimmt den Namen weg: danach baut der Client die
    // Beschriftung wieder aus den Teilnehmern. `normalize_channel_name`
    // wuerde hier mindestens ein Zeichen verlangen — darum hat ein
    // Gruppenname seine eigene Pruefung.
    let ohne = chat.rename_group_dm(kanal.id, a, "").await.unwrap();
    assert!(ohne.name.is_empty(), "{:?}", ohne.name);
    assert_eq!(ereignisse(&events, 3).len(), 3);
    assert!(events.is_empty());
}

#[tokio::test]
async fn ein_einzelkanal_laesst_sich_nicht_umbenennen() {
    // Der Name steht am Kanal und damit bei beiden: einen zu setzen hiesse,
    // dass einer der zwei die Beschriftung des anderen bestimmt.
    let (chat, events, channels) = chat();
    let (a, b) = (nutzer(1), nutzer(2));
    freunde(&chat, &events, a, b).await;

    let kanal = chat.open_dm(a, b).await.unwrap();
    while events.next().is_some() {}

    let fehler = chat
        .rename_group_dm(kanal.id, a, "mein Liebling")
        .await
        .unwrap_err();
    assert_eq!(fehler.status().as_u16(), 400, "{fehler}");
    assert_eq!(fehler.to_problem().field.as_deref(), Some("channel_id"));
    assert!(channels
        .by_id(kanal.id)
        .await
        .unwrap()
        .unwrap()
        .name
        .is_empty());
    assert!(events.is_empty());
}

#[tokio::test]
async fn meine_kanaele_ohne_server_sind_meine_und_nur_meine() {
    let (chat, events, _) = chat();
    let (a, b, c) = (nutzer(1), nutzer(2), nutzer(3));
    freunde(&chat, &events, a, b).await;
    freunde(&chat, &events, a, c).await;

    let einzel = chat.open_dm(a, b).await.unwrap();
    let gruppe = chat
        .create_group_dm(a, &[b, c], "Die Kraehen")
        .await
        .unwrap();
    // Ein Server-Kanal von a gehoert nicht in diese Liste: er hat einen
    // Server, und die Liste ist die der Kanaele ohne.
    chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();
    while events.next().is_some() {}

    let meine = chat.dm_channels_of(a).await.unwrap();
    assert_eq!(
        meine.iter().map(|k| k.id).collect::<Vec<_>>(),
        vec![einzel.id, gruppe.id],
        "aeltester zuerst, und kein Server-Kanal dabei",
    );
    assert!(meine.iter().all(|k| k.guild_id.is_none()));
    // c ist nur in der Gruppe.
    assert_eq!(
        chat.dm_channels_of(c)
            .await
            .unwrap()
            .iter()
            .map(|k| k.id)
            .collect::<Vec<_>>(),
        vec![gruppe.id],
    );
    // Und wer in keinem ist, hat eine leere Liste und keine Auskunft.
    assert!(chat.dm_channels_of(nutzer(9)).await.unwrap().is_empty());
}

#[tokio::test]
async fn eine_nachricht_in_einer_gilde_geht_weiter_an_die_gilde() {
    // Die Gegenprobe: das Verteilen je Teilnehmer gilt nur fuer Kanaele
    // ohne Server. Ein Server-Kanal bekommt weiter **einen** Umschlag an
    // seine Gilde, und nicht einen je Mitglied — sonst waere der Gewinn der
    // ganzen Subject-Rechnung weg.
    let (chat, events, _) = chat();
    let a = nutzer(1);
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();
    let kanal = chat.channels(gilde.id, a).await.unwrap()[0].id;
    while events.next().is_some() {}

    let m = chat
        .send_message(kanal, a, "hallo", "", Vec::new())
        .await
        .unwrap();
    let gesehen = ereignisse(&events, 1);
    assert_eq!(gesehen[0].audience, Audience::Guild(gilde.id));
    assert_eq!(gesehen[0].event, Event::MessageCreate(m));
    assert!(events.is_empty());
}
