//! Freundschaften und Blocks gegen den Speicher im Arbeitsspeicher.
//!
//! Eigene Datei neben `chat.rs`, weil Freundschaften mit Gilden, Kanaelen
//! und Nachrichten nichts zu tun haben: dort geht es um Mitgliedschaft und
//! Zugang, hier um ein Paar aus zwei Nutzern. Die Abfragen dazu laufen in
//! `rookery-store/tests/pg.rs` gegen ein echtes PostgreSQL.
//!
//! Worum es in jedem Test geht, steht im Test. Was alle teilen: eine
//! Beziehung sind **zwei** Zeilen, eine pro Richtung, und jede traegt die
//! Sicht ihres Besitzers. Darum sieht fast jeder Test hier beide Seiten
//! nach — eine halbe Freundschaft waere ein Zustand, aus dem keine Seite
//! herauskommt, und ein Test, der nur die Seite des Handelnden prueft,
//! wuerde sie nicht bemerken.

use std::sync::Arc;

use rookery_chat::store::{
    MemoryBanStore, MemoryChannelStore, MemoryGuildStore, MemoryInviteStore, MemoryMessageStore,
    MemoryOverwriteStore, MemoryRelationshipStore, MemoryRoleStore, RelationshipStore,
};
use rookery_chat::{
    Chat, Envelope, Event, RecordedEvents, Relationship, RelationshipState, Stores,
};
use rookery_core::Error;
use rookery_files::{FileStore, Files, MemoryFileStore};
use rookery_id::{Generator, Snowflake};

/// Ein Dienst mit frischem Speicher, die Mitschrift seiner Ereignisse und
/// der Beziehungsspeicher zum Nachsehen.
///
/// Der Speicher ist mit in der Hand, weil `relationships_of` nur **eine**
/// Sicht zeigt: die zweite Zeile prueft man an ihm.
fn chat() -> (Chat, Arc<RecordedEvents>, Arc<MemoryRelationshipStore>) {
    let events = Arc::new(RecordedEvents::new());
    let relationships = Arc::new(MemoryRelationshipStore::new());
    let chat = Chat::new(
        Stores {
            guilds: Arc::new(MemoryGuildStore::new()),
            channels: Arc::new(MemoryChannelStore::new()),
            messages: Arc::new(MemoryMessageStore::new()),
            // Rollen und Ueberschreibungen spielen hier keine Rolle: eine
            // Freundschaft kennt keinen Server.
            roles: Arc::new(MemoryRoleStore::new()),
            overwrites: Arc::new(MemoryOverwriteStore::new()),
            relationships: Arc::clone(&relationships) as Arc<dyn RelationshipStore>,
            // Sperren und Einladungen gehoeren zu einem Server; eine
            // Freundschaft kennt keinen. Hier stehen sie nur, weil
            // `Chat::new` sie verlangt.
            bans: Arc::new(MemoryBanStore::new()),
            invites: Arc::new(MemoryInviteStore::new()),
        },
        Arc::new(Generator::new(5).unwrap()),
        Arc::clone(&events) as Arc<dyn rookery_chat::EventSink>,
        // Der Dateidienst gehoert zum Chat-Dienst, seit Serverlogo und
        // -banner ueber ihn laufen. Freundschaften beruehren ihn nicht;
        // hier steht er nur, weil `Chat::new` ihn verlangt.
        Arc::new(Files::new(
            Arc::new(MemoryFileStore::new()) as Arc<dyn FileStore>
        )),
    );
    (chat, events, relationships)
}

/// Eine Nutzer-ID. Nutzer selbst kennt dieses Crate nicht — es kennt IDs.
fn nutzer(n: u16) -> Snowflake {
    Snowflake::from_parts(1_767_225_600_000, 1, n).unwrap()
}

/// Der Zustand, den die Zeile eines Nutzers gerade hat.
async fn zustand(
    speicher: &MemoryRelationshipStore,
    user_id: Snowflake,
    other_id: Snowflake,
) -> Option<RelationshipState> {
    speicher
        .between(user_id, other_id)
        .await
        .unwrap()
        .map(|r| r.state)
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

/// Ein `RelationshipUpdate` an diesen Nutzer mit diesem Zustand.
fn aktualisierung(user_id: Snowflake, other_id: Snowflake, state: RelationshipState) -> Envelope {
    Envelope::to_user(
        user_id,
        Event::RelationshipUpdate(Relationship {
            user_id,
            other_id,
            state,
            // Der Zeitpunkt setzt der Speicher; verglichen wird er nicht,
            // darum traegt der Vergleich den gelesenen Wert nachher ein.
            created_at_ms: 0,
        }),
    )
}

/// Dasselbe wie [`aktualisierung`], aber mit dem Zeitpunkt aus dem
/// mitgeschriebenen Ereignis.
///
/// Der Zeitpunkt kommt aus der Uhr des Speichers und ist in einem Test
/// nicht vorhersagbar. Ihn aus dem Ereignis zu uebernehmen prueft ihn nicht
/// — er wird eigens geprueft, dort, wo es um ihn geht — und macht den
/// Vergleich der uebrigen Felder vollstaendig statt feldweise.
fn mit_zeitpunkt(erwartet: Envelope, gesehen: &Envelope) -> Envelope {
    match (&erwartet.event, &gesehen.event) {
        (Event::RelationshipUpdate(e), Event::RelationshipUpdate(g)) => Envelope {
            audience: erwartet.audience,
            event: Event::RelationshipUpdate(Relationship {
                created_at_ms: g.created_at_ms,
                ..*e
            }),
        },
        _ => erwartet,
    }
}

/// Ein `RelationshipDelete` an diesen Nutzer.
fn loeschung(user_id: Snowflake, other_id: Snowflake) -> Envelope {
    Envelope::to_user(user_id, Event::RelationshipDelete { user_id, other_id })
}

#[tokio::test]
async fn eine_anfrage_an_sich_selbst_wird_abgelehnt() {
    // InvalidArgument und nicht 404: dass es den Nutzer gibt, weiss der
    // Aufrufer — er ist es selbst. Hier etwas zu verschweigen waere
    // Verschweigen ohne Geheimnis.
    let (chat, events, _) = chat();
    let a = nutzer(1);

    let fehler = chat.request_friendship(a, a).await.unwrap_err();
    assert!(
        matches!(fehler, Error::InvalidArgument { .. }),
        "{fehler:?}"
    );
    // Und auch die anderen Uebergaenge nicht.
    assert!(matches!(
        chat.accept_friendship(a, a).await.unwrap_err(),
        Error::InvalidArgument { .. }
    ));
    assert!(matches!(
        chat.remove_friendship(a, a).await.unwrap_err(),
        Error::InvalidArgument { .. }
    ));
    assert!(matches!(
        chat.block_user(a, a).await.unwrap_err(),
        Error::InvalidArgument { .. }
    ));
    assert!(events.is_empty(), "nichts davon verteilt ein Ereignis");
}

#[tokio::test]
async fn eine_anfrage_schreibt_zwei_zeilen_und_verteilt_zwei_ereignisse() {
    // Der Kern des Datenmodells: zwei Zeilen, je mit **ihrer** Sicht, und je
    // ein Ereignis an den, dem die Zeile gehoert. Wuerde nur eine Zeile
    // geschrieben, saehe der Gefragte keine Anfrage; ginge nur ein Ereignis
    // hinaus, saehe einer von beiden sie erst beim naechsten Neuladen.
    let (chat, events, speicher) = chat();
    let a = nutzer(1);
    let b = nutzer(2);

    let meine = chat.request_friendship(a, b).await.unwrap();
    assert_eq!(meine.user_id, a);
    assert_eq!(meine.other_id, b);
    assert_eq!(meine.state, RelationshipState::PendingOutgoing);
    // Der Speicher setzt den Zeitpunkt, nicht der Dienst — er ist gesetzt.
    assert!(meine.created_at_ms > 0, "{}", meine.created_at_ms);

    assert_eq!(
        zustand(&speicher, a, b).await,
        Some(RelationshipState::PendingOutgoing)
    );
    assert_eq!(
        zustand(&speicher, b, a).await,
        Some(RelationshipState::PendingIncoming)
    );

    let gesehen = ereignisse(&events, 2);
    assert_eq!(
        gesehen[0],
        mit_zeitpunkt(
            aktualisierung(a, b, RelationshipState::PendingOutgoing),
            &gesehen[0]
        )
    );
    assert_eq!(
        gesehen[1],
        mit_zeitpunkt(
            aktualisierung(b, a, RelationshipState::PendingIncoming),
            &gesehen[1]
        )
    );
    assert!(events.is_empty(), "und keines mehr");

    // Zweimal fragen ist kein Fehler und kein zweites Ereignis: der Client
    // hat die Anfrage schon.
    let nochmal = chat.request_friendship(a, b).await.unwrap();
    assert_eq!(nochmal, meine);
    assert!(events.is_empty());
}

#[tokio::test]
async fn zwei_gegenlaeufige_anfragen_ergeben_eine_freundschaft() {
    // Wer fragt, waehrend der andere schon gefragt hat, will offensichtlich
    // befreundet sein. Dafuer noch einen Klick auf "Annehmen" zu verlangen
    // waere eine Huerde ohne Zweck.
    let (chat, events, speicher) = chat();
    let a = nutzer(1);
    let b = nutzer(2);

    chat.request_friendship(a, b).await.unwrap();
    let _ = ereignisse(&events, 2);

    let bs_sicht = chat.request_friendship(b, a).await.unwrap();
    assert_eq!(bs_sicht.state, RelationshipState::Friend);

    assert_eq!(
        zustand(&speicher, a, b).await,
        Some(RelationshipState::Friend)
    );
    assert_eq!(
        zustand(&speicher, b, a).await,
        Some(RelationshipState::Friend)
    );

    // Beide erfahren es, und niemand musste annehmen.
    let gesehen = ereignisse(&events, 2);
    assert_eq!(
        gesehen[0],
        mit_zeitpunkt(aktualisierung(b, a, RelationshipState::Friend), &gesehen[0])
    );
    assert_eq!(
        gesehen[1],
        mit_zeitpunkt(aktualisierung(a, b, RelationshipState::Friend), &gesehen[1])
    );
    assert!(events.is_empty());
}

#[tokio::test]
async fn annehmen_setzt_beide_seiten_auf_friend() {
    let (chat, events, speicher) = chat();
    let a = nutzer(1);
    let b = nutzer(2);

    chat.request_friendship(a, b).await.unwrap();
    let _ = ereignisse(&events, 2);

    let bs_sicht = chat.accept_friendship(b, a).await.unwrap();
    assert_eq!(bs_sicht.user_id, b);
    assert_eq!(bs_sicht.state, RelationshipState::Friend);
    assert_eq!(
        zustand(&speicher, a, b).await,
        Some(RelationshipState::Friend)
    );
    assert_eq!(
        zustand(&speicher, b, a).await,
        Some(RelationshipState::Friend)
    );
    let _ = ereignisse(&events, 2);

    // Zweimal annehmen ist kein Fehler: eine Oberflaeche, deren Liste einen
    // Augenblick alt ist, soll keinen Fehler zeigen fuer etwas, das schon
    // so ist, wie der Nutzer es wollte.
    assert_eq!(chat.accept_friendship(b, a).await.unwrap(), bs_sicht);

    // Die eigene **ausgehende** Anfrage kann man nicht annehmen — es gibt
    // nichts anzunehmen, und die Antwort ist dieselbe wie bei keiner
    // Anfrage.
    let c = nutzer(3);
    chat.request_friendship(a, c).await.unwrap();
    assert!(matches!(
        chat.accept_friendship(a, c).await.unwrap_err(),
        Error::NotFound(_)
    ));
}

#[tokio::test]
async fn ablehnen_loescht_beide_zeilen() {
    // Ablehnen, Zuruecknehmen und Entfernen sind derselbe Vorgang, und
    // darum prueft dieser Test alle drei Wege auf dieselbe Wirkung: keine
    // Zeile mehr, und beide Seiten erfahren es.
    let (chat, events, speicher) = chat();
    let a = nutzer(1);
    let b = nutzer(2);

    chat.request_friendship(a, b).await.unwrap();
    let _ = ereignisse(&events, 2);

    // Der Gefragte lehnt ab.
    chat.decline_friendship(b, a).await.unwrap();
    assert_eq!(zustand(&speicher, a, b).await, None);
    assert_eq!(zustand(&speicher, b, a).await, None);
    let gesehen = ereignisse(&events, 2);
    assert_eq!(gesehen[0], loeschung(b, a));
    assert_eq!(gesehen[1], loeschung(a, b));

    // Noch einmal ablehnen: nichts da, nichts zu tun, kein Fehler — und
    // kein Ereignis ueber eine Beziehung, die es nicht gab.
    chat.decline_friendship(b, a).await.unwrap();
    assert!(events.is_empty());

    // Der Fragende nimmt zurueck: dieselbe Wirkung.
    chat.request_friendship(a, b).await.unwrap();
    let _ = ereignisse(&events, 2);
    chat.remove_friendship(a, b).await.unwrap();
    assert_eq!(zustand(&speicher, b, a).await, None);
    let _ = ereignisse(&events, 2);

    // Und eine bestehende Freundschaft wird beendet: wieder dieselbe.
    chat.request_friendship(a, b).await.unwrap();
    chat.accept_friendship(b, a).await.unwrap();
    let _ = ereignisse(&events, 4);
    chat.remove_friendship(a, b).await.unwrap();
    assert_eq!(zustand(&speicher, a, b).await, None);
    assert_eq!(zustand(&speicher, b, a).await, None);
    let gesehen = ereignisse(&events, 2);
    assert_eq!(gesehen[0], loeschung(a, b));
    assert_eq!(gesehen[1], loeschung(b, a));
}

#[tokio::test]
async fn ein_block_beendet_die_freundschaft_und_sperrt_beide_richtungen() {
    // Der wichtigste Test dieser Datei: ein Block wirkt in **beide**
    // Richtungen, obwohl er nur in einer Zeile steht. Und er antwortet mit
    // NotFound und nicht mit einem eigenen Fehler — wer blockiert wurde,
    // soll es nicht an einer anderen Antwort merken.
    let (chat, events, speicher) = chat();
    let a = nutzer(1);
    let b = nutzer(2);

    chat.request_friendship(a, b).await.unwrap();
    chat.accept_friendship(b, a).await.unwrap();
    let _ = ereignisse(&events, 4);

    let meine = chat.block_user(a, b).await.unwrap();
    assert_eq!(meine.state, RelationshipState::Blocked);
    assert_eq!(
        zustand(&speicher, a, b).await,
        Some(RelationshipState::Blocked)
    );
    // Die Gegenzeile ist weg. Ein Zustand "blockiert von" gibt es nicht.
    assert_eq!(zustand(&speicher, b, a).await, None);

    // Der Blockierende sieht den Block; der Blockierte sieht, dass die
    // Freundschaft weg ist, und nicht, warum.
    let gesehen = ereignisse(&events, 2);
    assert_eq!(
        gesehen[0],
        mit_zeitpunkt(
            aktualisierung(a, b, RelationshipState::Blocked),
            &gesehen[0]
        )
    );
    assert_eq!(gesehen[1], loeschung(b, a));
    assert!(events.is_empty(), "und nichts ueber den Block an b");

    // Jetzt kommt in **beide** Richtungen keine Anfrage mehr durch, und
    // zwar mit NotFound.
    for (von, zu) in [(a, b), (b, a)] {
        let fehler = chat.request_friendship(von, zu).await.unwrap_err();
        assert!(
            matches!(fehler, Error::NotFound(_)),
            "{von}->{zu}: {fehler:?}"
        );
    }
    assert!(
        events.is_empty(),
        "eine abgewiesene Anfrage verteilt nichts"
    );
}

#[tokio::test]
async fn der_blockierte_erfaehrt_aus_seiner_liste_nicht_dass_er_blockiert_wurde() {
    // Die Kehrseite der einseitigen Zeile: in der Liste des Blockierten
    // steht nichts. Stuende dort "blockiert von", waere die Liste selbst die
    // Auskunft, die der Block verhindert.
    let (chat, _, _) = chat();
    let a = nutzer(1);
    let b = nutzer(2);

    chat.request_friendship(a, b).await.unwrap();
    chat.accept_friendship(b, a).await.unwrap();
    chat.block_user(a, b).await.unwrap();

    let seine = chat.relationships_of(b).await.unwrap();
    assert!(seine.is_empty(), "{seine:?}");

    // Beim Blockierenden steht er dagegen, sonst koennte er nicht
    // entblocken.
    let meine = chat.relationships_of(a).await.unwrap();
    assert_eq!(meine.len(), 1);
    assert_eq!(meine[0].other_id, b);
    assert_eq!(meine[0].state, RelationshipState::Blocked);
}

#[tokio::test]
async fn ein_aufgehobener_block_laesst_wieder_eine_anfrage_zu() {
    let (chat, events, speicher) = chat();
    let a = nutzer(1);
    let b = nutzer(2);

    chat.block_user(a, b).await.unwrap();
    let _ = ereignisse(&events, 1);

    chat.unblock_user(a, b).await.unwrap();
    assert_eq!(zustand(&speicher, a, b).await, None);
    // Nur der Blockierende erfaehrt es: der andere hat nie ein Ereignis
    // ueber den Block bekommen, also gibt es bei ihm nichts
    // zurueckzunehmen.
    assert_eq!(ereignisse(&events, 1)[0], loeschung(a, b));
    assert!(events.is_empty());

    // Und jetzt geht es wieder.
    let wieder = chat.request_friendship(b, a).await.unwrap();
    assert_eq!(wieder.state, RelationshipState::PendingOutgoing);

    // Die Freundschaft von vorher kommt dabei **nicht** zurueck: ein
    // Entblocken stellt nichts wieder her, es nimmt nur den Block weg.
    assert_eq!(
        zustand(&speicher, a, b).await,
        Some(RelationshipState::PendingIncoming)
    );

    // Was es nicht gibt, kann man nicht aufheben.
    assert!(matches!(
        chat.unblock_user(a, nutzer(9)).await.unwrap_err(),
        Error::NotFound(_)
    ));
}

#[tokio::test]
async fn eine_freundschaft_wird_nicht_ueber_den_block_pfad_geloescht_und_umgekehrt() {
    // Zwei Pfade, zwei Wirkungen. Liefen sie zusammen, waere jeder von
    // beiden ein unbeabsichtigter Weg zum anderen: `DELETE
    // /relationships/{id}` wuerde einen Block aufheben, und `DELETE
    // /blocks/{id}` eine Freundschaft beenden.
    let (chat, _, speicher) = chat();
    let a = nutzer(1);
    let b = nutzer(2);

    // Ein Block wird nicht ueber den Beziehungspfad aufgehoben.
    chat.block_user(a, b).await.unwrap();
    assert!(matches!(
        chat.remove_friendship(a, b).await.unwrap_err(),
        Error::NotFound(_)
    ));
    assert_eq!(
        zustand(&speicher, a, b).await,
        Some(RelationshipState::Blocked)
    );

    // Und eine Freundschaft nicht ueber den Blockpfad.
    let c = nutzer(3);
    chat.request_friendship(a, c).await.unwrap();
    chat.accept_friendship(c, a).await.unwrap();
    assert!(matches!(
        chat.unblock_user(a, c).await.unwrap_err(),
        Error::NotFound(_)
    ));
    assert_eq!(
        zustand(&speicher, a, c).await,
        Some(RelationshipState::Friend)
    );
}

#[tokio::test]
async fn ein_gegenseitiger_block_gehoert_beiden_einzeln() {
    // Wer blockiert wird, darf zurueckblockieren — und darf dabei nicht den
    // Block des anderen aufheben. Sonst koennte ein Blockierter den Block
    // gegen sich loswerden, indem er blockiert und gleich wieder entblockt.
    let (chat, _, speicher) = chat();
    let a = nutzer(1);
    let b = nutzer(2);

    chat.block_user(a, b).await.unwrap();
    chat.block_user(b, a).await.unwrap();

    assert_eq!(
        zustand(&speicher, a, b).await,
        Some(RelationshipState::Blocked)
    );
    assert_eq!(
        zustand(&speicher, b, a).await,
        Some(RelationshipState::Blocked)
    );

    // b nimmt seinen Block zurueck: der von a bleibt, und damit bleibt es
    // auch bei NotFound auf jede Anfrage.
    chat.unblock_user(b, a).await.unwrap();
    assert_eq!(
        zustand(&speicher, a, b).await,
        Some(RelationshipState::Blocked)
    );
    assert!(matches!(
        chat.request_friendship(b, a).await.unwrap_err(),
        Error::NotFound(_)
    ));
}

#[tokio::test]
async fn die_liste_ist_nach_dem_anderen_sortiert_und_zeigt_alle_zustaende() {
    // Eine Liste fuer alle Reiter: welcher eine Zeile zeigt, entscheidet
    // ihr Zustand. Die Ordnung haengt an `other_id`, damit sie stabil ist —
    // eine Liste, deren Reihenfolge sich bei jedem Laden aendert, laesst
    // Eintraege unter dem Finger wegspringen.
    let (chat, _, _) = chat();
    let ich = nutzer(1);
    let freund = nutzer(2);
    let fragt_mich = nutzer(3);
    let frage_ich = nutzer(4);
    let blockiert = nutzer(5);

    chat.request_friendship(ich, freund).await.unwrap();
    chat.accept_friendship(freund, ich).await.unwrap();
    chat.request_friendship(fragt_mich, ich).await.unwrap();
    chat.request_friendship(ich, frage_ich).await.unwrap();
    chat.block_user(ich, blockiert).await.unwrap();

    let liste = chat.relationships_of(ich).await.unwrap();
    assert_eq!(
        liste
            .iter()
            .map(|r| (r.other_id, r.state))
            .collect::<Vec<_>>(),
        vec![
            (freund, RelationshipState::Friend),
            (fragt_mich, RelationshipState::PendingIncoming),
            (frage_ich, RelationshipState::PendingOutgoing),
            (blockiert, RelationshipState::Blocked),
        ]
    );
    // Jede Zeile gehoert dem, der sie liest.
    assert!(liste.iter().all(|r| r.user_id == ich));
}
