//! Erwaehnungen, Pins und das Stummschalten gegen den Speicher im
//! Arbeitsspeicher.
//!
//! Eigene Datei neben `chat.rs`, `freunde.rs` und `direktnachrichten.rs`,
//! weil es hier um die drei Dinge geht, die eine Nachricht und ein Kanal
//! **ueber sich hinaus** tragen — und weil fast jeder Test hier beides
//! braucht: einen Server-Kanal und einen Kanal ohne Server. Das ist der
//! Punkt des ganzen Teilauftrags: es ist derselbe Code, weil
//! `Chat::channel_access` beide Faelle schon traegt, und geprueft wird, dass
//! er sich auch wirklich gleich verhaelt.
//!
//! Die Randfaelle der Zerlegefunktion stehen hier und nicht in einem
//! `mod tests` von `model.rs`: in diesem Crate gibt es keinen einzigen
//! `#[cfg(test)]`-Block, alle Tests liegen in `tests/`. Die Funktion ist
//! oeffentlich (`rookery_chat::mentions_in`), ein Integrationstest kommt also
//! heran, und ein erster Inline-Block waere ein zweiter Ort fuer Tests
//! derselben Kiste.
//!
//! Die Abfragen dazu laufen in `rookery-store/tests/pg.rs` gegen ein echtes
//! PostgreSQL; hier geht es um die Regeln.

use std::sync::Arc;

use rookery_chat::model::{ChannelAttrs, ChannelKind, Page, PINS_MAX};
use rookery_chat::store::{
    ChannelStore, MemoryBanStore, MemoryChannelStore, MemoryGuildStore, MemoryInviteStore,
    MemoryMessageStore, MemoryOverwriteStore, MemoryRelationshipStore, MemoryRoleStore,
};
use rookery_chat::{
    mentions_in, Audience, Chat, Envelope, Event, OverwriteKind, Permissions, RecordedEvents,
    Stores,
};
use rookery_core::Error;
use rookery_files::{FileStore, Files, MemoryFileStore};
use rookery_id::{Generator, Snowflake};

/// Ein Dienst mit frischem Speicher, dazu die Mitschrift seiner Ereignisse.
fn chat() -> (Chat, Arc<RecordedEvents>) {
    let events = Arc::new(RecordedEvents::new());
    let chat = Chat::new(
        Stores {
            guilds: Arc::new(MemoryGuildStore::new()),
            channels: Arc::new(MemoryChannelStore::new()) as Arc<dyn ChannelStore>,
            messages: Arc::new(MemoryMessageStore::new()),
            roles: Arc::new(MemoryRoleStore::new()),
            overwrites: Arc::new(MemoryOverwriteStore::new()),
            relationships: Arc::new(MemoryRelationshipStore::new()),
            bans: Arc::new(MemoryBanStore::new()),
            invites: Arc::new(MemoryInviteStore::new()),
        },
        Arc::new(Generator::new(6).unwrap()),
        Arc::clone(&events) as Arc<dyn rookery_chat::EventSink>,
        // Der Dateidienst gehoert zum Chat-Dienst, seit Serverlogo und
        // -banner ueber ihn laufen. Erwaehnungen, Pins und Stummschalten
        // beruehren ihn nicht; hier steht er nur, weil `Chat::new` ihn
        // verlangt.
        Arc::new(Files::new(
            Arc::new(MemoryFileStore::new()) as Arc<dyn FileStore>
        )),
    );
    (chat, events)
}

/// Eine Nutzer-ID. Nutzer selbst kennt dieses Crate nicht — es kennt IDs.
fn nutzer(n: u16) -> Snowflake {
    Snowflake::from_parts(1_767_225_600_000, 1, n).unwrap()
}

/// Ein Server mit einem Textkanal, dazu ein zweites Mitglied.
///
/// Gibt `(gilde, kanal)` zurueck. Die Ereignisse der Vorbereitung werden
/// weggeraeumt, weil sie in jeder Pruefung der Reihenfolge nur stoeren
/// wuerden.
async fn server_kanal(
    chat: &Chat,
    events: &RecordedEvents,
    besitzer: Snowflake,
    weitere: &[Snowflake],
) -> (Snowflake, Snowflake) {
    let gilde = chat
        .create_guild(besitzer, "Die Kraehen", "", None)
        .await
        .unwrap();
    for wer in weitere {
        chat.join_guild(gilde.id, *wer, false).await.unwrap();
    }
    let kanal = chat
        .channels(gilde.id, besitzer)
        .await
        .unwrap()
        .first()
        .unwrap()
        .id;
    while events.next().is_some() {}
    (gilde.id, kanal)
}

/// Ein Kanal ohne Server zwischen zwei Freunden.
async fn dm_kanal(chat: &Chat, events: &RecordedEvents, a: Snowflake, b: Snowflake) -> Snowflake {
    chat.request_friendship(a, b).await.unwrap();
    chat.accept_friendship(b, a).await.unwrap();
    let kanal = chat.open_dm(a, b).await.unwrap();
    while events.next().is_some() {}
    kanal.id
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

/// Die Empfaengerkreise einer Reihe von Umschlaegen, aufsteigend sortiert.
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

// ── Erwaehnungen: die Zerlegefunktion ───────────────────────────────────

#[test]
fn ohne_erwaehnung_kommt_eine_leere_liste() {
    // Und nicht „keine Liste": leer ist die Aussage, und zwei Formen
    // dafuer waeren eine zu viel.
    for text in ["", "hallo", "hallo @kraehe", "e-mail@example.com"] {
        assert!(mentions_in(text).is_empty(), "{text:?}");
    }
}

#[test]
fn eine_doppelte_erwaehnung_steht_nur_einmal_in_der_liste() {
    // In der Reihenfolge des **ersten** Auftretens: wer zweimal genannt
    // wird, ist einmal erwaehnt, und der Platz in der Liste ist der, an dem
    // er zuerst stand.
    let a = nutzer(1);
    let b = nutzer(2);
    let text = format!("<@{a}> und <@{b}> und nochmal <@{a}>");
    assert_eq!(mentions_in(&text), vec![a, b]);
}

#[test]
fn was_nur_aussieht_wie_eine_erwaehnung_ist_keine() {
    let a = nutzer(1);
    for text in [
        // Keine Ziffern.
        "<@>".to_owned(),
        "<@kraehe>".to_owned(),
        // Kein schliessendes Zeichen.
        format!("<@{a}"),
        format!("<@{a} ist da"),
        // Das `@` fehlt, oder das `<`.
        format!("<{a}>"),
        format!("@{a}>"),
        // Rollen- und Kanalerwaehnungen von Discord: `<@&…>` und `<#…>`.
        // Beide gibt es hier nicht, und beide duerfen nicht als
        // Nutzererwaehnung durchgehen. Rollen gibt es im ganzen Projekt
        // nicht — `mention_roles` bleibt leer.
        format!("<@&{a}>"),
        format!("<#{a}>"),
        // Die 0 ist keine Snowflake: sie traegt keinen Zeitanteil, und auf
        // dem Draht heisst sie an anderen Feldern „nichts". Sie hier
        // durchzulassen hiesse, diese Null in eine Liste von IDs zu tragen.
        "<@0>".to_owned(),
        "<@000>".to_owned(),
    ] {
        assert!(mentions_in(&text).is_empty(), "{text:?}");
    }

    // Aber ein zweites `<` davor verdeckt die Erwaehnung **nicht**: der
    // Scan setzt nach einem Fehlschlag am naechsten Byte wieder an und
    // nicht hinter ihm.
    assert_eq!(mentions_in(&format!("<<@{a}>")), vec![a]);
}

#[test]
fn eine_zahl_die_in_keine_u64_passt_ist_keine_erwaehnung() {
    // Uebersprungen und **nicht** abgelehnt: eine Nachricht wegen einer
    // Ziffernfolge im Text zurueckzuweisen waere eine Pruefung des Textes,
    // und der Text ist frei.
    let a = nutzer(1);
    let zu_gross = "99999999999999999999999999";
    assert!(
        zu_gross.parse::<u64>().is_err(),
        "sonst prueft der Test nichts"
    );
    assert!(mentions_in(&format!("<@{zu_gross}>")).is_empty());

    // Und die gueltige Erwaehnung daneben bleibt.
    assert_eq!(mentions_in(&format!("<@{zu_gross}> <@{a}>")), vec![a]);
}

#[test]
fn erwaehnungen_am_rand_und_mitten_im_text() {
    let a = nutzer(1);
    let b = nutzer(2);
    assert_eq!(mentions_in(&format!("<@{a}>")), vec![a]);
    assert_eq!(mentions_in(&format!("<@{a}><@{b}>")), vec![a, b]);
    // Mehrbyte-Zeichen rundherum: der Scan laeuft ueber Bytes, und er darf
    // an keiner UTF-8-Folge in die Mitte eines Zeichens geraten.
    assert_eq!(
        mentions_in(&format!("Grüße \u{1f426} <@{a}> \u{200d} Köln")),
        vec![a]
    );
}

// ── Erwaehnungen: der Weg durch den Dienst ──────────────────────────────

#[tokio::test]
async fn eine_nachricht_mit_zwei_erwaehnungen_traegt_beide_auch_nach_dem_wiederlesen() {
    // Gelesen wird beim Schreiben, gespeichert wird die Liste — nicht bei
    // jedem Lesen neu zerlegt. Also muss sie das Wiederlesen ueberstehen,
    // und zwar auf beiden Lesepfaden: der Seite und der Einzelnachricht.
    let (chat, events) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let c = nutzer(3);
    let (_, kanal) = server_kanal(&chat, &events, a, &[b, c]).await;

    let text = format!("hallo <@{b}> und <@{c}>");
    let m = chat
        .send_message(kanal, a, &text, "", Vec::new())
        .await
        .unwrap();
    assert_eq!(m.mentions, vec![b, c]);

    let seite = chat.messages(kanal, a, Page::newest(10)).await.unwrap();
    assert_eq!(seite.len(), 1);
    assert_eq!(seite[0].mentions, vec![b, c]);
    assert_eq!(seite[0], m, "gelesen ist, was geschrieben wurde");
}

#[tokio::test]
async fn eine_nachricht_ohne_erwaehnung_traegt_eine_leere_liste() {
    let (chat, events) = chat();
    let a = nutzer(1);
    let (_, kanal) = server_kanal(&chat, &events, a, &[]).await;

    let m = chat
        .send_message(kanal, a, "hallo", "", Vec::new())
        .await
        .unwrap();
    assert!(m.mentions.is_empty());

    let seite = chat.messages(kanal, a, Page::newest(10)).await.unwrap();
    assert!(seite[0].mentions.is_empty());
}

#[tokio::test]
async fn eine_erwaehnung_wird_nicht_gegen_die_teilnehmer_geprueft() {
    // Das ist die **bewusste Luecke** dieses Teilauftrags, und sie ist
    // geprueft, damit niemand sie fuer ein Versehen haelt und
    // „nachbessert": wer erwaehnt wird, muss weder ein Nutzer sein noch
    // Zugang zu dem Kanal haben. Eine Pruefung waere je Erwaehnung eine
    // Abfrage und gleichzeitig die Auskunft „diese ID gehoert einem
    // Nutzer", an jeden, der schreiben darf.
    let (chat, events) = chat();
    let a = nutzer(1);
    let fremder = nutzer(99);
    let gibt_es_nicht = nutzer(100);
    let (_, kanal) = server_kanal(&chat, &events, a, &[]).await;

    let text = format!("<@{fremder}> <@{gibt_es_nicht}>");
    let m = chat
        .send_message(kanal, a, &text, "", Vec::new())
        .await
        .unwrap();
    assert_eq!(m.mentions, vec![fremder, gibt_es_nicht]);

    // Und der Fremde kommt dadurch **nicht** an den Kanal: eine Erwaehnung
    // ist kein Zugang.
    assert_eq!(
        chat.messages(kanal, fremder, Page::newest(10))
            .await
            .unwrap_err()
            .status()
            .as_u16(),
        404
    );
}

#[tokio::test]
async fn erwaehnungen_gelten_in_einem_kanal_ohne_server_genauso() {
    // Derselbe Code, weil derselbe Pfad: `send_message` liest die
    // Erwaehnungen vor der Verzweigung an `guild_id`.
    let (chat, events) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let kanal = dm_kanal(&chat, &events, a, b).await;

    let m = chat
        .send_message(kanal, a, &format!("hallo <@{b}>"), "", Vec::new())
        .await
        .unwrap();
    assert_eq!(m.mentions, vec![b]);
    assert_eq!(m.guild_id, None);
}

// ── Pins ────────────────────────────────────────────────────────────────

#[tokio::test]
async fn pinnen_setzt_das_bit_loesen_nimmt_es_weg_und_die_liste_zeigt_es() {
    let (chat, events) = chat();
    let a = nutzer(1);
    let (_, kanal) = server_kanal(&chat, &events, a, &[]).await;

    let erste = chat
        .send_message(kanal, a, "erste", "", Vec::new())
        .await
        .unwrap();
    let zweite = chat
        .send_message(kanal, a, "zweite", "", Vec::new())
        .await
        .unwrap();
    while events.next().is_some() {}
    assert!(!erste.pinned, "eine neue Nachricht ist nie angepinnt");
    assert!(chat.pins(kanal, a).await.unwrap().is_empty());

    // Anpinnen.
    let gepinnt = chat.pin_message(kanal, erste.id, a, true).await.unwrap();
    assert!(gepinnt.pinned);
    assert_eq!(
        chat.pins(kanal, a).await.unwrap(),
        vec![gepinnt.clone()],
        "die Pin-Liste zeigt genau die angepinnte"
    );
    // Und der Verlauf zeigt denselben Zustand: es gibt nur eine Quelle
    // dafuer.
    let seite = chat.messages(kanal, a, Page::newest(10)).await.unwrap();
    assert!(seite.iter().find(|m| m.id == erste.id).unwrap().pinned);
    assert!(!seite.iter().find(|m| m.id == zweite.id).unwrap().pinned);

    // Neueste zuerst, wie jede Seite.
    chat.pin_message(kanal, zweite.id, a, true).await.unwrap();
    let liste = chat.pins(kanal, a).await.unwrap();
    assert_eq!(
        liste.iter().map(|m| m.id).collect::<Vec<_>>(),
        vec![zweite.id, erste.id]
    );

    // Loesen.
    let geloest = chat.pin_message(kanal, erste.id, a, false).await.unwrap();
    assert!(!geloest.pinned);
    assert_eq!(
        chat.pins(kanal, a)
            .await
            .unwrap()
            .iter()
            .map(|m| m.id)
            .collect::<Vec<_>>(),
        vec![zweite.id]
    );
}

#[tokio::test]
async fn die_pinnwand_hat_einen_deckel_und_sagt_es() {
    // Die Pin-Liste wird ungeblaettert ausgeliefert. Ohne Grenze beim
    // Setzen waere sie die eine Antwort in dieser API, die ohne Deckel
    // waechst -- und eine Grenze beim *Lesen* wuerde Pins verschweigen, die
    // es gibt. Darum steht sie beim Setzen, und das wird hier geprueft.
    let (chat, events) = chat();
    let a = nutzer(1);
    let (_, kanal) = server_kanal(&chat, &events, a, &[]).await;

    let mut gepinnt = Vec::new();
    for i in 0..PINS_MAX {
        let m = chat
            .send_message(kanal, a, &format!("Nummer {i}"), "", Vec::new())
            .await
            .unwrap();
        chat.pin_message(kanal, m.id, a, true).await.unwrap();
        gepinnt.push(m.id);
    }
    assert_eq!(chat.pins(kanal, a).await.unwrap().len(), PINS_MAX);

    // Der naechste geht nicht mehr, und der Fehler nennt das Feld.
    let eine_zu_viel = chat
        .send_message(kanal, a, "eine zu viel", "", Vec::new())
        .await
        .unwrap();
    let fehler = chat
        .pin_message(kanal, eine_zu_viel.id, a, true)
        .await
        .expect_err("ueber der Grenze wird nicht mehr angepinnt");
    assert!(
        matches!(&fehler, Error::InvalidArgument { field, .. } if field == "message_id"),
        "{fehler:?}"
    );
    assert_eq!(
        chat.pins(kanal, a).await.unwrap().len(),
        PINS_MAX,
        "und es ist nichts dazugekommen"
    );

    // Loesen geht weiterhin -- die Grenze darf einen vollen Kanal nicht
    // festsetzen --, und danach ist wieder Platz fuer genau einen.
    chat.pin_message(kanal, gepinnt[0], a, false).await.unwrap();
    chat.pin_message(kanal, eine_zu_viel.id, a, true)
        .await
        .unwrap();
    assert_eq!(chat.pins(kanal, a).await.unwrap().len(), PINS_MAX);
}

#[tokio::test]
async fn pinnen_ist_idempotent_und_schickt_dann_kein_zweites_ereignis() {
    let (chat, events) = chat();
    let a = nutzer(1);
    let (_, kanal) = server_kanal(&chat, &events, a, &[]).await;
    let m = chat
        .send_message(kanal, a, "hallo", "", Vec::new())
        .await
        .unwrap();
    while events.next().is_some() {}

    chat.pin_message(kanal, m.id, a, true).await.unwrap();
    assert_eq!(events.len(), 1, "das erste Pinnen ist eine Aenderung");
    assert!(events.next().is_some());

    // Zweimal dasselbe: dieselbe Nachricht zurueck, und **kein** Ereignis —
    // eine Aenderung, die keine war, soll niemandem gemeldet werden.
    let nochmal = chat.pin_message(kanal, m.id, a, true).await.unwrap();
    assert!(nochmal.pinned);
    assert!(events.is_empty(), "nichts geaendert, nichts zu verteilen");

    // Und einen Pin zu loesen, den es nicht gibt, ist kein Fehler.
    chat.pin_message(kanal, m.id, a, false).await.unwrap();
    assert!(events.next().is_some(), "das Loesen ist eine Aenderung");
    chat.pin_message(kanal, m.id, a, false).await.unwrap();
    assert!(events.is_empty());
}

#[tokio::test]
async fn eine_nachricht_aus_einem_fremden_kanal_laesst_sich_nicht_anpinnen() {
    // **Der wichtigste Test dieser Datei.** Ohne die Pruefung „liegt die
    // Nachricht in diesem Kanal" waere der Kanal im Pfad reine Zierde:
    // `MessageStore::set_pinned` nimmt nur eine Nachrichten-ID, also
    // koennte wer Zugang zu Kanal A hat eine Nachricht aus Kanal B
    // anpinnen — ihren Inhalt in der Antwort lesen und den Pin allen
    // Teilnehmern von B zustellen lassen.
    //
    // Geprueft wird das in drei Richtungen: zwei Kanaele desselben Servers,
    // ein Kanal eines fremden Servers und ein Kanal ohne Server.
    let (chat, events) = chat();
    let a = nutzer(1);
    let b = nutzer(2);

    // Zugang hat `a` zu `mein`; `fremd` ist ein zweiter Kanal desselben
    // Servers, `anderer` gehoert einem Server, in dem `a` nicht ist.
    let (gilde, mein) = server_kanal(&chat, &events, a, &[]).await;
    let fremd = chat
        .create_channel(
            gilde,
            a,
            ChannelKind::Text,
            &ChannelAttrs {
                name: "woanders",
                topic: "",
                position: 1,
                parent_id: None,
            },
        )
        .await
        .unwrap()
        .id;
    let (_, anderer) = server_kanal(&chat, &events, b, &[]).await;
    let dm = dm_kanal(&chat, &events, a, b).await;

    let in_fremd = chat
        .send_message(fremd, a, "woanders", "", Vec::new())
        .await
        .unwrap();
    let in_anderer = chat
        .send_message(anderer, b, "fremder Server", "", Vec::new())
        .await
        .unwrap();
    let in_dm = chat
        .send_message(dm, a, "unter uns", "", Vec::new())
        .await
        .unwrap();
    while events.next().is_some() {}

    // Alle drei ueber `mein` anzupinnen scheitert — und zwar mit **404**,
    // nicht 400: dass die Nachricht woanders liegt, waere die Auskunft
    // „diese Nachricht gibt es, nur nicht hier".
    for andere in [in_fremd.id, in_anderer.id, in_dm.id] {
        let fehler = chat.pin_message(mein, andere, a, true).await.unwrap_err();
        assert_eq!(fehler.status().as_u16(), 404, "{fehler}");
    }

    // Und nichts ist gepinnt, nirgends, und kein Ereignis gelaufen.
    assert!(chat.pins(mein, a).await.unwrap().is_empty());
    assert!(chat.pins(fremd, a).await.unwrap().is_empty());
    assert!(chat.pins(anderer, b).await.unwrap().is_empty());
    assert!(chat.pins(dm, a).await.unwrap().is_empty());
    assert!(events.is_empty(), "ein abgelehnter Pin verteilt nichts");

    // Dieselbe Nachricht ueber **ihren** Kanal geht.
    assert!(
        chat.pin_message(fremd, in_fremd.id, a, true)
            .await
            .unwrap()
            .pinned
    );
}

#[tokio::test]
async fn eine_nachricht_die_es_nicht_gibt_laesst_sich_nicht_anpinnen() {
    // Dieselbe Antwort wie bei einer fremden Nachricht, mit demselben
    // Text: die beiden Faelle muessen ununterscheidbar sein.
    let (chat, events) = chat();
    let a = nutzer(1);
    let (_, kanal) = server_kanal(&chat, &events, a, &[]).await;

    let fehler = chat
        .pin_message(kanal, nutzer(77), a, true)
        .await
        .unwrap_err();
    assert_eq!(fehler.status().as_u16(), 404, "{fehler}");
}

#[tokio::test]
async fn ein_nichtmitglied_kann_nicht_pinnen_und_die_pins_nicht_lesen() {
    // 404 und nicht 403, wie ueberall: ein 403 auf einen Kanal, den es
    // gibt, verraet, dass es ihn gibt.
    let (chat, events) = chat();
    let a = nutzer(1);
    let fremder = nutzer(9);
    let (_, kanal) = server_kanal(&chat, &events, a, &[]).await;
    let m = chat
        .send_message(kanal, a, "hallo", "", Vec::new())
        .await
        .unwrap();
    chat.pin_message(kanal, m.id, a, true).await.unwrap();
    while events.next().is_some() {}

    assert_eq!(
        chat.pin_message(kanal, m.id, fremder, false)
            .await
            .unwrap_err()
            .status()
            .as_u16(),
        404
    );
    assert_eq!(
        chat.pins(kanal, fremder)
            .await
            .unwrap_err()
            .status()
            .as_u16(),
        404
    );
    // Der Pin steht noch, und nichts ist verteilt worden.
    assert_eq!(chat.pins(kanal, a).await.unwrap().len(), 1);
    assert!(events.is_empty());
}

#[tokio::test]
async fn ein_nichtteilnehmer_kann_in_einem_kanal_ohne_server_nicht_pinnen() {
    // Dieselbe Pruefung und derselbe Code wie beim Server-Kanal — nur der
    // andere Zweig von `channel_access`.
    let (chat, events) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let fremder = nutzer(9);
    let kanal = dm_kanal(&chat, &events, a, b).await;
    let m = chat
        .send_message(kanal, a, "unter uns", "", Vec::new())
        .await
        .unwrap();
    while events.next().is_some() {}

    assert_eq!(
        chat.pin_message(kanal, m.id, fremder, true)
            .await
            .unwrap_err()
            .status()
            .as_u16(),
        404
    );
    assert_eq!(
        chat.pins(kanal, fremder)
            .await
            .unwrap_err()
            .status()
            .as_u16(),
        404
    );
    assert!(events.is_empty());

    // Beide Teilnehmer duerfen, und zwar beide: es gibt keine
    // Besitzerrolle und keine Rechtepruefung.
    assert!(chat.pin_message(kanal, m.id, b, true).await.unwrap().pinned);
    assert_eq!(chat.pins(kanal, a).await.unwrap().len(), 1);
}

#[tokio::test]
async fn ein_pin_in_einem_server_kanal_geht_an_die_gilde() {
    // Geprueft wird der **Empfaengerkreis** und nicht nur die Zahl: ein Pin
    // passiert *in* einem Kanal, also geht er an die Gilde — und das
    // Subject daraus ist das des Kanals, was `rookery-bus` prueft.
    let (chat, events) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let (gilde, kanal) = server_kanal(&chat, &events, a, &[b]).await;
    let m = chat
        .send_message(kanal, a, "hallo", "", Vec::new())
        .await
        .unwrap();
    while events.next().is_some() {}

    chat.pin_message(kanal, m.id, a, true).await.unwrap();
    let umschlaege = ereignisse(&events, 1);
    assert_eq!(kreise(&umschlaege), vec![Audience::Guild(gilde)]);
    assert_eq!(
        umschlaege[0].event,
        Event::MessagePinUpdate {
            message_id: m.id,
            channel_id: kanal,
            pinned: true,
        }
    );
    assert!(events.is_empty(), "genau ein Umschlag an die Gilde");
}

#[tokio::test]
async fn ein_pin_in_einem_kanal_ohne_server_geht_an_jeden_teilnehmer() {
    // Je **ein** Umschlag an jeden, den Pinnenden eingeschlossen — seine
    // anderen Geraete sollen den Pin sehen. Und **kein**
    // Gilden-Empfaengerkreis: eine 0 im Routing waere das Subject
    // `guild.0.channel.<id>`, das jeder abonnieren kann, der `guild.0.>`
    // hoert.
    let (chat, events) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let c = nutzer(3);
    chat.request_friendship(a, b).await.unwrap();
    chat.accept_friendship(b, a).await.unwrap();
    chat.request_friendship(a, c).await.unwrap();
    chat.accept_friendship(c, a).await.unwrap();
    let kanal = chat
        .create_group_dm(a, &[b, c], "Die Kraehen vom Dach")
        .await
        .unwrap();
    let m = chat
        .send_message(kanal.id, a, "hallo", "", Vec::new())
        .await
        .unwrap();
    while events.next().is_some() {}

    chat.pin_message(kanal.id, m.id, b, true).await.unwrap();
    let umschlaege = ereignisse(&events, 3);
    assert_eq!(
        kreise(&umschlaege),
        vec![Audience::User(a), Audience::User(b), Audience::User(c)],
        "je ein Umschlag an jeden Teilnehmer, den Pinnenden eingeschlossen"
    );
    for u in &umschlaege {
        assert_eq!(
            u.event,
            Event::MessagePinUpdate {
                message_id: m.id,
                channel_id: kanal.id,
                pinned: true,
            }
        );
        assert!(
            !matches!(u.audience, Audience::Guild(_)),
            "ein Kanal ohne Server hat keinen Gilden-Empfaengerkreis"
        );
    }
    assert!(events.is_empty());
}

// ── Stummschalten ───────────────────────────────────────────────────────

#[tokio::test]
async fn stummschalten_ist_idempotent_und_geht_nur_an_den_nutzer_selbst() {
    let (chat, events) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    // Ein Server mit **zwei** Mitgliedern, denn darum geht es: auch bei
    // einem Server-Kanal darf die Stummschaltung nicht an die Gilde gehen.
    let (_, kanal) = server_kanal(&chat, &events, a, &[b]).await;

    assert!(chat.muted_channels_of(a).await.unwrap().is_empty());

    let gesetzt = chat.set_channel_muted(kanal, a, true).await.unwrap();
    assert!(gesetzt.muted);
    assert_eq!(gesetzt.channel_id, kanal);
    assert_eq!(gesetzt.user_id, a);
    assert_eq!(chat.muted_channels_of(a).await.unwrap(), vec![kanal]);

    // **Nur** an den Nutzer selbst und an niemanden sonst: dass ein
    // Mitglied einen Kanal nicht liest, ist seine Sache.
    let umschlaege = ereignisse(&events, 1);
    assert_eq!(kreise(&umschlaege), vec![Audience::User(a)]);
    assert_eq!(
        umschlaege[0].event,
        Event::ChannelSettingsUpdate {
            user_id: a,
            channel_id: kanal,
            muted: true,
        }
    );
    assert!(events.is_empty(), "genau ein Umschlag, und zwar an ihn");

    // Idempotent: zweimal dasselbe, und beim zweiten Mal kein Ereignis.
    let nochmal = chat.set_channel_muted(kanal, a, true).await.unwrap();
    assert!(nochmal.muted);
    assert_eq!(chat.muted_channels_of(a).await.unwrap(), vec![kanal]);
    assert!(events.is_empty(), "nichts geaendert, nichts zu verteilen");

    // Und die Einstellung des einen gilt nicht fuer den anderen.
    assert!(chat.muted_channels_of(b).await.unwrap().is_empty());

    // Wieder laut: die ID faellt aus der Liste, und das Ereignis geht
    // wieder nur an ihn.
    chat.set_channel_muted(kanal, a, false).await.unwrap();
    assert!(chat.muted_channels_of(a).await.unwrap().is_empty());
    let umschlaege = ereignisse(&events, 1);
    assert_eq!(kreise(&umschlaege), vec![Audience::User(a)]);
    assert!(events.is_empty());

    // Und zweimal „laut" genauso idempotent.
    chat.set_channel_muted(kanal, a, false).await.unwrap();
    assert!(events.is_empty());
}

#[tokio::test]
async fn ein_nichtmitglied_kann_einen_kanal_nicht_stummschalten() {
    // 404, und das ist nicht Formsache: sonst waere „stummgeschaltet,
    // ja/nein" eine Auskunft darueber, ob der Kanal ueberhaupt existiert.
    let (chat, events) = chat();
    let a = nutzer(1);
    let fremder = nutzer(9);
    let (_, kanal) = server_kanal(&chat, &events, a, &[]).await;

    let fehler = chat
        .set_channel_muted(kanal, fremder, true)
        .await
        .unwrap_err();
    assert_eq!(fehler.status().as_u16(), 404, "{fehler}");
    assert!(chat.muted_channels_of(fremder).await.unwrap().is_empty());
    assert!(events.is_empty());

    // Einen Kanal, den es gar nicht gibt, genauso — ununterscheidbar.
    assert_eq!(
        chat.set_channel_muted(nutzer(88), a, true)
            .await
            .unwrap_err()
            .status()
            .as_u16(),
        404
    );
}

#[tokio::test]
async fn ein_nichtteilnehmer_kann_einen_kanal_ohne_server_nicht_stummschalten() {
    // Hier ist die Pruefung am wichtigsten: wer nicht teilnimmt, soll nicht
    // einmal erfahren, dass zwei Leute miteinander schreiben.
    let (chat, events) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let fremder = nutzer(9);
    let kanal = dm_kanal(&chat, &events, a, b).await;

    assert_eq!(
        chat.set_channel_muted(kanal, fremder, true)
            .await
            .unwrap_err()
            .status()
            .as_u16(),
        404
    );
    assert!(events.is_empty());

    // Die Teilnehmer duerfen, und jeder nur fuer sich.
    chat.set_channel_muted(kanal, a, true).await.unwrap();
    assert_eq!(chat.muted_channels_of(a).await.unwrap(), vec![kanal]);
    assert!(chat.muted_channels_of(b).await.unwrap().is_empty());
}

#[tokio::test]
async fn meine_stummen_kanaele_mischen_server_und_direktnachrichten() {
    // Die Einstellung gehoert dem Nutzer, nicht dem Server — also stehen
    // beide Arten in **einer** Liste, aufsteigend nach ID.
    let (chat, events) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let (_, server) = server_kanal(&chat, &events, a, &[]).await;
    let dm = dm_kanal(&chat, &events, a, b).await;

    chat.set_channel_muted(dm, a, true).await.unwrap();
    chat.set_channel_muted(server, a, true).await.unwrap();

    let mut erwartet = vec![server, dm];
    erwartet.sort_unstable();
    assert_eq!(chat.muted_channels_of(a).await.unwrap(), erwartet);
}

#[tokio::test]
async fn ein_verborgener_kanal_laesst_sich_nicht_anpinnen_und_seine_pinnwand_nicht_lesen() {
    // Die Naht zwischen zwei Schritten, und darum ein eigener Test: die
    // Pins sind gebaut worden, als es noch keine Rechte gab, und ihre
    // Pruefung war „wer in einem Server ist, darf dort alles". Seit den
    // Rollen verlangt `Chat::channel_access` `VIEW_CHANNEL`. Ohne diesen
    // Test wuerde ein spaeterer Umbau, der die Pruefung wieder herausnimmt,
    // von nichts bemerkt -- und die Pinnwand waere der zweite Weg, den
    // Inhalt eines verborgenen Kanals zu lesen.
    //
    // 404 und nicht 403, wie ueberall: ein verborgener Kanal ist fuer den,
    // der ihn nicht sehen darf, kein Kanal.
    let (chat, events) = chat();
    let besitzer = nutzer(1);
    let andere = nutzer(2);
    let (gilde, kanal) = server_kanal(&chat, &events, besitzer, &[andere]).await;

    // Eine Nachricht, solange der Kanal noch sichtbar ist. Sonst pruefte der
    // Test danach nur, dass es sie nicht gibt.
    let nachricht = chat
        .send_message(kanal, besitzer, "bleibt hier", "", Vec::new())
        .await
        .unwrap();
    chat.pin_message(kanal, nachricht.id, besitzer, true)
        .await
        .unwrap();

    // `@everyone` traegt in jeder Gilde die ID der Gilde; der Besitzer
    // umgeht die Ueberschreibung ohnehin, also trifft sie nur den anderen.
    chat.set_overwrite(
        kanal,
        besitzer,
        OverwriteKind::Role,
        gilde,
        Permissions::NONE,
        Permissions::VIEW_CHANNEL,
    )
    .await
    .unwrap();

    for status in [
        chat.pins(kanal, andere).await.unwrap_err().status(),
        chat.pin_message(kanal, nachricht.id, andere, false)
            .await
            .unwrap_err()
            .status(),
        chat.set_channel_muted(kanal, andere, true)
            .await
            .unwrap_err()
            .status(),
    ] {
        assert_eq!(status.as_u16(), 404);
    }

    // Und der Besitzer kommt weiter heran: die Ueberschreibung hat die
    // Pinnwand nicht fuer alle zugemacht.
    assert_eq!(chat.pins(kanal, besitzer).await.unwrap().len(), 1);
}

#[tokio::test]
async fn in_einem_kanal_ohne_server_darf_jeder_teilnehmer_pinnen_und_stummschalten() {
    // Die andere Haelfte derselben Naht. `Permissions::OHNE_SERVER` traegt
    // `VIEW_CHANNEL`, also kommt ein Teilnehmer durch dieselbe Pruefung, die
    // den Fremden im Server aussperrt -- ohne dass es dafuer eine Rolle, eine
    // Ueberschreibung oder einen Sonderzweig im Dienst gibt.
    let (chat, events) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let fremd = nutzer(3);
    let kanal = dm_kanal(&chat, &events, a, b).await;

    let nachricht = chat
        .send_message(kanal, a, "merk dir das", "", Vec::new())
        .await
        .unwrap();
    while events.next().is_some() {}

    // Nicht der Verfasser, sondern der andere Teilnehmer: Pinnen haengt am
    // Zugang zum Kanal und nicht daran, wer geschrieben hat.
    chat.pin_message(kanal, nachricht.id, b, true)
        .await
        .unwrap();
    assert_eq!(chat.pins(kanal, a).await.unwrap().len(), 1);
    assert!(chat.set_channel_muted(kanal, b, true).await.unwrap().muted);

    // Der Fremde nicht, und wieder mit 404.
    for status in [
        chat.pins(kanal, fremd).await.unwrap_err().status(),
        chat.pin_message(kanal, nachricht.id, fremd, false)
            .await
            .unwrap_err()
            .status(),
    ] {
        assert_eq!(status.as_u16(), 404);
    }
}
