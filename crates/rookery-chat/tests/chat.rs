//! Der Chat-Dienst gegen den Speicher im Arbeitsspeicher.
//!
//! Dasselbe Verhalten laeuft in `rookery-store/tests/pg.rs` gegen ein echtes
//! PostgreSQL. Hier geht es um die Regeln, dort um die Abfragen.

use std::collections::HashSet;
use std::sync::Arc;

use rookery_chat::model::normalize_channel_name;
use rookery_chat::model::{
    NewAttachment, Page, RolePatch, ATTACHMENTS_MAX, CONTENT_MAX, GUILD_NAME_MAX,
    PAGE_LIMIT_DEFAULT, PAGE_LIMIT_MAX,
};
use rookery_chat::store::{
    BanStore as _, ChannelStore as _, GuildStore as _, MemoryBanStore, MemoryChannelStore,
    MemoryGuildStore, MemoryInviteStore, MemoryMessageStore, MemoryOverwriteStore,
    MemoryRelationshipStore, MemoryRoleStore, MessageStore as _,
};
use rookery_chat::{
    guild_templates, Audience, Ban, Channel, ChannelAttrs, ChannelKind, ChannelPosition, Chat,
    Envelope, Event, Guild, Message, OverwriteKind, Permissions, RecordedEvents, Role, Stores,
};
use rookery_files::{FileKey, FilePurpose, FileStore, Files, MemoryFileStore};
use rookery_id::{Generator, Snowflake};

/// Ein Dienst mit frischem Speicher, dazu die Mitschrift seiner Ereignisse.
fn chat() -> (Chat, Arc<RecordedEvents>) {
    let (chat, events, _, _, _) = chat_mit_speichern();
    (chat, events)
}

/// Wie [`chat`], gibt aber auch den Dateispeicher heraus.
///
/// Den brauchen die Tests zu Logo und Banner: ob eine abgewiesene Anfrage
/// eine Datei abgelegt hat, steht nicht am Fehler, sondern im Speicher.
fn chat_mit_dateien() -> ((Chat, Arc<RecordedEvents>), Arc<MemoryFileStore>) {
    let (chat, events, _, _, dateien) = chat_mit_speichern();
    ((chat, events), dateien)
}

/// Derselbe Dienst, aber mit den Speichern in der Hand.
///
/// Fuer die Tests zu Kanaelen ohne Server: es gibt noch keinen Weg, einen
/// anzulegen — `create_channel` lehnt die Arten ausdruecklich ab —, also
/// wird er direkt in den Speicher gelegt. Damit prueft der Test den Zugang
/// und nicht einen Anlegepfad, den es noch nicht gibt.
fn chat_mit_speichern() -> (
    Chat,
    Arc<RecordedEvents>,
    Arc<MemoryChannelStore>,
    Arc<MemoryMessageStore>,
    Arc<MemoryFileStore>,
) {
    let events = Arc::new(RecordedEvents::new());
    let channels = Arc::new(MemoryChannelStore::new());
    let messages = Arc::new(MemoryMessageStore::new());
    let dateispeicher = Arc::new(MemoryFileStore::new());
    let chat = Chat::new(
        Stores {
            guilds: Arc::new(MemoryGuildStore::new()),
            channels: Arc::clone(&channels) as Arc<dyn rookery_chat::store::ChannelStore>,
            messages: Arc::clone(&messages) as Arc<dyn rookery_chat::store::MessageStore>,
            roles: Arc::new(MemoryRoleStore::new()),
            overwrites: Arc::new(MemoryOverwriteStore::new()),
            // Freundschaften spielen in dieser Datei keine Rolle; sie haben
            // ihre eigene, `freunde.rs`.
            relationships: Arc::new(MemoryRelationshipStore::new()),
            bans: Arc::new(MemoryBanStore::new()),
            invites: Arc::new(MemoryInviteStore::new()),
        },
        Arc::new(Generator::new(5).unwrap()),
        Arc::clone(&events) as Arc<dyn rookery_chat::EventSink>,
        Arc::new(Files::new(Arc::clone(&dateispeicher) as Arc<dyn FileStore>)),
    );
    (chat, events, channels, messages, dateispeicher)
}

/// Derselbe Dienst mit Gildenspeicher und Sperrliste in der Hand.
///
/// Eigener Aufbau statt eines sechsten und siebten Rueckgabewerts an
/// [`chat_mit_speichern`]: dort haengt an jedem `_` ein Aufrufer, der von
/// Sperren nichts wissen will, und ein Tupel mit sieben Stellen sagt am
/// Aufrufort nicht mehr, was es herausgibt.
///
/// Die beiden Speicher werden hier gebraucht, weil es den Weg zu ihnen noch
/// nicht gibt: `ban_member` und das Setzen einer Auszeit kommen erst mit den
/// REST-Routen. Der Test legt die Zeile also direkt und prueft damit genau
/// das, was es schon gibt — die Tuer, die `join_guild` ist, und die Wirkung
/// einer Auszeit auf das Rechteergebnis.
fn chat_mit_verwaltung() -> (
    Chat,
    Arc<RecordedEvents>,
    Arc<MemoryGuildStore>,
    Arc<MemoryBanStore>,
) {
    let events = Arc::new(RecordedEvents::new());
    let guilds = Arc::new(MemoryGuildStore::new());
    let bans = Arc::new(MemoryBanStore::new());
    let chat = Chat::new(
        Stores {
            guilds: Arc::clone(&guilds) as Arc<dyn rookery_chat::store::GuildStore>,
            channels: Arc::new(MemoryChannelStore::new()),
            messages: Arc::new(MemoryMessageStore::new()),
            roles: Arc::new(MemoryRoleStore::new()),
            overwrites: Arc::new(MemoryOverwriteStore::new()),
            relationships: Arc::new(MemoryRelationshipStore::new()),
            bans: Arc::clone(&bans) as Arc<dyn rookery_chat::store::BanStore>,
            invites: Arc::new(MemoryInviteStore::new()),
        },
        Arc::new(Generator::new(5).unwrap()),
        Arc::clone(&events) as Arc<dyn rookery_chat::EventSink>,
        Arc::new(Files::new(
            Arc::new(MemoryFileStore::new()) as Arc<dyn FileStore>
        )),
    );
    (chat, events, guilds, bans)
}

/// Ein Kanal ohne Server mit genau diesen Teilnehmern.
fn dm(id: Snowflake, teilnehmer: &[Snowflake]) -> Channel {
    Channel {
        id,
        guild_id: None,
        kind: ChannelKind::Dm,
        // Ein 1:1-Kanal hat keinen Namen; die Beschriftung baut der Client
        // aus den Teilnehmern.
        name: String::new(),
        topic: String::new(),
        parent_id: None,
        position: 0,
        recipients: teilnehmer.to_vec(),
    }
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

/// Legt eine Rolle an und gibt sie `wem` — immer vom Inhaber aus, der jedes
/// Recht hat und jede Position ueberragt. Die Tests, die um Rechte gehen,
/// sollen nicht an der Einrichtung scheitern.
async fn rolle_fuer(
    chat: &Chat,
    gilde: Snowflake,
    inhaber: Snowflake,
    wem: Option<Snowflake>,
    name: &str,
    rechte: Permissions,
    position: i32,
) -> Role {
    let rolle = chat
        .create_role(gilde, inhaber, name, 0, rechte, position)
        .await
        .unwrap();
    if let Some(wem) = wem {
        chat.assign_role(gilde, inhaber, wem, rolle.id)
            .await
            .unwrap();
    }
    rolle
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

    let erst = chat.join_guild(gilde.id, b, false).await.unwrap();
    let nochmal = chat.join_guild(gilde.id, b, false).await.unwrap();
    assert_eq!(
        erst, nochmal,
        "der zweite Beitritt darf den ersten nicht ueberschreiben",
    );
    assert_eq!(erst.user_id, b);
    assert!(erst.joined_at_ms > 0);

    // Eine Gilde, die es nicht gibt.
    let err = chat.join_guild(nutzer(99), b, false).await.unwrap_err();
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
        chat.send_message(kanal.id, fremd, "hallo", "", Vec::new())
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
        .send_message(kanal.id, a, "  hallo Welt  ", "n-1", Vec::new())
        .await
        .unwrap();
    assert_eq!(m.content, "hallo Welt");
    assert_eq!(
        m.guild_id,
        Some(gilde.id),
        "die Gilde wird aus dem Kanal gelesen"
    );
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
        .send_message(kanal.id, a, "hallo", "n-1", Vec::new())
        .await
        .unwrap();
    let nochmal = chat
        .send_message(kanal.id, a, "hallo", "n-1", Vec::new())
        .await
        .unwrap();
    assert_eq!(erst.id, nochmal.id);

    // Ohne Kennung ist jede Nachricht eine neue, auch bei gleichem Text.
    let x = chat
        .send_message(kanal.id, a, "hallo", "", Vec::new())
        .await
        .unwrap();
    let y = chat
        .send_message(kanal.id, a, "hallo", "", Vec::new())
        .await
        .unwrap();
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
        let err = chat
            .send_message(kanal.id, a, text, "", Vec::new())
            .await
            .unwrap_err();
        assert_eq!(
            err.to_problem().field.as_deref(),
            Some("content"),
            "{text:?}"
        );
    }

    // Gezaehlt werden Zeichen, nicht Bytes: wer kyrillisch schreibt, darf
    // genauso viel schreiben.
    let grenze = "ж".repeat(CONTENT_MAX);
    assert!(chat
        .send_message(kanal.id, a, &grenze, "", Vec::new())
        .await
        .is_ok());
    let zu_lang = "ж".repeat(CONTENT_MAX + 1);
    assert_eq!(
        chat.send_message(kanal.id, a, &zu_lang, "", Vec::new())
            .await
            .unwrap_err()
            .to_problem()
            .field
            .as_deref(),
        Some("content"),
    );

    // Nullbreitenverbinder sind im Text erlaubt — sonst zerfaellt jede
    // Emoji-Familie in Einzelpersonen.
    //
    // Geprueft wird nicht nur, dass es durchgeht, sondern dass **genau
    // dieselben** Zeichen zurueckkommen. Das ist die Naht, auf der das
    // Auswahlfeld im Client sitzt: es setzt zusammengesetzte Folgen in
    // den Text — Verbinder, Variationsselektor, Hautton, Keycap,
    // Regionalindikatoren —, und jede davon ist kaputt, wenn der Server
    // ein Zeichen daraus wegnimmt. Ein `is_ok` allein hiesse nur, dass
    // er nicht nein sagt.
    for folge in [
        "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}", // Familie
        "\u{2764}\u{fe0f}",                            // Herz mit Variationsselektor
        "\u{1f44d}\u{1f3fd}",                          // Daumen mit Hautton
        "\u{0023}\u{fe0f}\u{20e3}",                    // Rautezeichen als Keycap
        "\u{1f1e9}\u{1f1ea}",                          // Flagge aus zwei Indikatoren
    ] {
        let m = chat
            .send_message(kanal.id, a, folge, "", Vec::new())
            .await
            .unwrap();
        assert_eq!(m.content, folge, "{folge:?}");
    }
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
            chat.send_message(kanal.id, a, &format!("Nr. {i}"), "", Vec::new())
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
        chat.send_message(kanal.id, a, &format!("Nr. {i}"), "", Vec::new())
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
    let mitgliedschaft = chat.join_guild(gilde.id, b, false).await.unwrap();
    let m = chat
        .send_message(kanal.id, a, "hallo", "", Vec::new())
        .await
        .unwrap();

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

    // Und als zweites an die Gilde, damit ihre Mitgliederlisten den Neuen
    // zeigen. Zwei Umschlaege und nicht einer: der Beigetretene hoert die
    // Gilde in diesem Augenblick noch nicht, und die Gilde braucht nicht
    // den ganzen Server, sondern das neue Mitglied.
    let e = events.next().unwrap();
    assert_eq!(e.audience, Audience::Guild(gilde.id));
    assert_eq!(e.event, Event::MemberAdd(mitgliedschaft));

    let e = events.next().unwrap();
    assert_eq!(e.audience, Audience::Guild(gilde.id));
    assert_eq!(e.event, Event::MessageCreate(m));
}

// ── Rollen und Rechte ────────────────────────────────────────────────────────

#[tokio::test]
async fn eine_neue_gilde_hat_genau_eine_rolle_und_das_ist_everyone() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let gilde = chat
        .create_guild(a, "Die Kraehen", "", Some("leer"))
        .await
        .unwrap();

    let rollen = chat.roles(gilde.id, a).await.unwrap();
    assert_eq!(rollen.len(), 1);
    assert!(rollen[0].is_everyone());
    assert_eq!(rollen[0].id, gilde.id, "@everyone hat id == guild_id");
    assert_eq!(rollen[0].position, 0);
    assert_eq!(rollen[0].permissions, Permissions::EVERYONE_DEFAULT);

    // Der Inhaber umgeht die Auswertung vollstaendig.
    assert_eq!(
        chat.permissions(gilde.id, a).await.unwrap(),
        Permissions::ALL
    );
}

#[tokio::test]
async fn ein_nichtmitglied_bekommt_auf_jeden_rollenpfad_404() {
    // 404 und nicht 403, wie bei der Gilde selbst — und zwar **bevor**
    // gerechnet wird: fuer einen Fremden liefert die Rechnung die Rechte von
    // @everyone, und das saehe wie eine Erlaubnis aus.
    let (chat, _) = chat();
    let a = nutzer(1);
    let fremd = nutzer(2);
    let gilde = chat
        .create_guild(a, "Die Kraehen", "", Some("leer"))
        .await
        .unwrap();
    let rolle = rolle_fuer(&chat, gilde.id, a, None, "Wache", Permissions::NONE, 3).await;

    for status in [
        chat.roles(gilde.id, fremd).await.unwrap_err().status(),
        chat.members(gilde.id, fremd).await.unwrap_err().status(),
        chat.permissions(gilde.id, fremd)
            .await
            .unwrap_err()
            .status(),
        chat.create_role(gilde.id, fremd, "x", 0, Permissions::NONE, 1)
            .await
            .unwrap_err()
            .status(),
        chat.update_role(gilde.id, fremd, rolle.id, RolePatch::default())
            .await
            .unwrap_err()
            .status(),
        chat.delete_role(gilde.id, fremd, rolle.id)
            .await
            .unwrap_err()
            .status(),
        chat.view_as_role(gilde.id, fremd, rolle.id)
            .await
            .unwrap_err()
            .status(),
        chat.assign_role(gilde.id, fremd, a, rolle.id)
            .await
            .unwrap_err()
            .status(),
    ] {
        assert_eq!(status.as_u16(), 404);
    }
}

#[tokio::test]
async fn ohne_manage_channels_laesst_sich_kein_kanal_anlegen() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let gilde = chat
        .create_guild(a, "Die Kraehen", "", Some("leer"))
        .await
        .unwrap();
    chat.join_guild(gilde.id, b, false).await.unwrap();

    // 403 und nicht 404: b sieht die Gilde, ihm fehlt nur das Recht. Dass es
    // sie gibt, weiss er schon.
    let err = chat
        .create_channel(gilde.id, b, ChannelKind::Text, &attrs("allgemein", 0))
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");

    rolle_fuer(
        &chat,
        gilde.id,
        a,
        Some(b),
        "Baumeister",
        Permissions::MANAGE_CHANNELS,
        3,
    )
    .await;
    assert!(chat
        .create_channel(gilde.id, b, ChannelKind::Text, &attrs("allgemein", 0))
        .await
        .is_ok());
}

#[tokio::test]
async fn ein_kanal_ohne_view_channel_fehlt_in_der_liste_und_gibt_404() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let gilde = chat
        .create_guild(a, "Die Kraehen", "", Some("leer"))
        .await
        .unwrap();
    chat.join_guild(gilde.id, b, false).await.unwrap();
    let offen = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("allgemein", 0))
        .await
        .unwrap();
    let geheim = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("rat", 1))
        .await
        .unwrap();

    chat.set_overwrite(
        geheim.id,
        a,
        OverwriteKind::Role,
        gilde.id,
        Permissions::NONE,
        Permissions::VIEW_CHANNEL,
    )
    .await
    .unwrap();

    // Ohne diesen Filter waere die ganze Ueberschreibungsebene wirkungslos.
    let sichtbar = chat.channels(gilde.id, b).await.unwrap();
    assert_eq!(
        sichtbar.iter().map(|c| c.id).collect::<Vec<_>>(),
        vec![offen.id]
    );

    // Und 404 und nicht 403: ein 403 verraete, dass es den Kanal gibt.
    for status in [
        chat.messages(geheim.id, b, Page::newest(10))
            .await
            .unwrap_err()
            .status(),
        chat.send_message(geheim.id, b, "hallo", "", Vec::new())
            .await
            .unwrap_err()
            .status(),
        chat.channel_overwrites(geheim.id, b)
            .await
            .unwrap_err()
            .status(),
    ] {
        assert_eq!(status.as_u16(), 404);
    }

    // Der Inhaber umgeht auch das: sonst sperrte ihn ein falsch gesetztes
    // deny aus seinem eigenen Server aus.
    assert_eq!(chat.channels(gilde.id, a).await.unwrap().len(), 2);
    assert!(chat.messages(geheim.id, a, Page::newest(10)).await.is_ok());

    // Und die lesende Haelfte antwortet auf dieselbe Frage dasselbe. Sie
    // muss es, denn das Gateway filtert damit seine Zustellung: fiele sie
    // auseinander, verbaerge die REST-API einen Kanal, dessen Nachrichten
    // ueber den WebSocket weiter ankaemen. Darum rechnen beide dieselbe
    // Stelle — dieser Test haelt fest, dass es dabei bleibt.
    let sicht = chat.visibility();
    assert_eq!(
        sicht.visible_channels(gilde.id, b).await.unwrap(),
        HashSet::from([offen.id]),
    );
    assert_eq!(
        sicht.visible_channels(gilde.id, a).await.unwrap(),
        HashSet::from([offen.id, geheim.id]),
        "der Inhaber umgeht die Auswertung auch hier",
    );

    // Ein Fremder bekommt die **leere** Menge und nicht die Sicht von
    // `@everyone`. Das ist die Falle an `effective`: die Rechnung kann
    // „nicht Mitglied" nicht ausdruecken, und fuer einen Fremden liefert sie
    // die Rechte der Standardrolle — was wie eine Erlaubnis aussieht. Steht
    // die Mitgliedschaftspruefung nicht davor, liest ein Fremder jeden
    // offenen Kanal jedes Servers mit.
    let fremd = nutzer(9);
    assert!(sicht
        .visible_channels(gilde.id, fremd)
        .await
        .unwrap()
        .is_empty());
    // Dieselbe Antwort fuer einen Server, den es nicht gibt: wer die beiden
    // Faelle unterscheiden koennte, haette ein Orakel ueber private Server.
    assert!(sicht
        .visible_channels(nutzer(99), b)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn ohne_send_messages_gibt_es_403_und_nicht_404() {
    // Der Unterschied zum Test darueber ist der Punkt: wer den Kanal sehen
    // darf, weiss, dass es ihn gibt — ihm das fehlende Recht zu verschweigen
    // hilft niemandem.
    let (chat, _) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let gilde = chat
        .create_guild(a, "Die Kraehen", "", Some("leer"))
        .await
        .unwrap();
    chat.join_guild(gilde.id, b, false).await.unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("ankuendigungen", 0))
        .await
        .unwrap();
    chat.set_overwrite(
        kanal.id,
        a,
        OverwriteKind::Role,
        gilde.id,
        Permissions::NONE,
        Permissions::SEND_MESSAGES,
    )
    .await
    .unwrap();

    let err = chat
        .send_message(kanal.id, b, "hallo", "", Vec::new())
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");
    assert!(chat.messages(kanal.id, b, Page::newest(10)).await.is_ok());
    assert_eq!(chat.channels(gilde.id, b).await.unwrap().len(), 1);

    // Eine Nutzer-Ueberschreibung schlaegt die Rollen-Ueberschreibung.
    chat.set_overwrite(
        kanal.id,
        a,
        OverwriteKind::Member,
        b,
        Permissions::SEND_MESSAGES,
        Permissions::NONE,
    )
    .await
    .unwrap();
    assert!(chat
        .send_message(kanal.id, b, "hallo", "", Vec::new())
        .await
        .is_ok());
}

#[tokio::test]
async fn niemand_setzt_rechte_die_er_selbst_nicht_hat() {
    // Die wichtigste Pruefung des ganzen Systems: ohne sie ist MANAGE_ROLES
    // die Erlaubnis, sich ADMINISTRATOR zu geben.
    let (chat, _) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let gilde = chat
        .create_guild(a, "Die Kraehen", "", Some("leer"))
        .await
        .unwrap();
    chat.join_guild(gilde.id, b, false).await.unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("allgemein", 0))
        .await
        .unwrap();
    rolle_fuer(
        &chat,
        gilde.id,
        a,
        Some(b),
        "Wache",
        Permissions::MANAGE_ROLES,
        5,
    )
    .await;

    let err = chat
        .create_role(gilde.id, b, "Allmacht", 0, Permissions::ADMINISTRATOR, 3)
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");

    // Und auch nicht nachtraeglich an einer Rolle, die er anfassen darf.
    let harmlos = rolle_fuer(&chat, gilde.id, a, None, "Farbe", Permissions::NONE, 2).await;
    let err = chat
        .update_role(
            gilde.id,
            b,
            harmlos.id,
            RolePatch {
                permissions: Some(Permissions::BAN_MEMBERS),
                ..RolePatch::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");

    // Und nicht ueber eine Kanal-Ueberschreibung — weder als allow noch als
    // deny: ein Verbot auf ein Recht, das man nicht hat, ist dieselbe
    // Verfuegung ueber etwas, das einem nicht zusteht.
    for (allow, deny) in [
        (Permissions::ADMINISTRATOR, Permissions::NONE),
        (Permissions::NONE, Permissions::BAN_MEMBERS),
    ] {
        let err = chat
            .set_overwrite(kanal.id, b, OverwriteKind::Role, harmlos.id, allow, deny)
            .await
            .unwrap_err();
        assert_eq!(err.status().as_u16(), 403, "{err}");
    }

    // Was er selbst hat, darf er weitergeben.
    assert!(chat
        .update_role(
            gilde.id,
            b,
            harmlos.id,
            RolePatch {
                permissions: Some(Permissions::MANAGE_ROLES),
                ..RolePatch::default()
            },
        )
        .await
        .is_ok());
}

#[tokio::test]
async fn die_hierarchie_entscheidet_bei_der_zuweisung() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let c = nutzer(3);
    let gilde = chat
        .create_guild(a, "Die Kraehen", "", Some("leer"))
        .await
        .unwrap();
    chat.join_guild(gilde.id, b, false).await.unwrap();
    chat.join_guild(gilde.id, c, false).await.unwrap();

    rolle_fuer(
        &chat,
        gilde.id,
        a,
        Some(b),
        "Wache",
        Permissions::MANAGE_ROLES,
        5,
    )
    .await;
    let hoch = rolle_fuer(&chat, gilde.id, a, None, "Rat", Permissions::NONE, 9).await;
    let tief = rolle_fuer(&chat, gilde.id, a, None, "Gast", Permissions::NONE, 3).await;

    // Eine Rolle ueber der eigenen gibt man sich nicht selbst.
    let err = chat.assign_role(gilde.id, b, b, hoch.id).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");

    // Eine darunter schon, und an ein Mitglied ohne eigene Rolle.
    assert_eq!(
        chat.assign_role(gilde.id, b, c, tief.id).await.unwrap(),
        vec![tief.id],
    );

    // Gleichstand verliert: zwei auf derselben Hoehe entmachten sich nicht
    // gegenseitig.
    let gleich = rolle_fuer(
        &chat,
        gilde.id,
        a,
        Some(c),
        "Zweite Wache",
        Permissions::NONE,
        5,
    )
    .await;
    let err = chat
        .unassign_role(gilde.id, b, c, tief.id)
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");

    // Der Inhaber darf immer, und gegen ihn niemand.
    chat.unassign_role(gilde.id, a, c, gleich.id).await.unwrap();
    assert_eq!(
        chat.unassign_role(gilde.id, b, c, tief.id).await.unwrap(),
        Vec::<Snowflake>::new(),
    );
    let err = chat.assign_role(gilde.id, b, a, tief.id).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");
}

#[tokio::test]
async fn eine_zuweisung_ohne_rolle_oder_mitglied_ist_kein_serverfehler() {
    // RoleStore::assign meldet beides als Verstoss gegen einen
    // Fremdschluessel, also als 500. Fuer eine Eingabe, die ein Nutzer
    // beheben kann, ist das die falsche Antwort.
    let (chat, _) = chat();
    let a = nutzer(1);
    let gilde = chat
        .create_guild(a, "Die Kraehen", "", Some("leer"))
        .await
        .unwrap();
    let rolle = rolle_fuer(&chat, gilde.id, a, None, "Wache", Permissions::NONE, 3).await;

    let err = chat
        .assign_role(gilde.id, a, a, nutzer(99))
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 404, "unbekannte Rolle: {err}");

    let err = chat
        .assign_role(gilde.id, a, nutzer(98), rolle.id)
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 404, "Nichtmitglied: {err}");

    // @everyone hat jedes Mitglied; eine Zeile dafuer waere ein Rest, den
    // nichts liest.
    let err = chat
        .assign_role(gilde.id, a, a, gilde.id)
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 400, "{err}");
    assert_eq!(err.to_problem().field.as_deref(), Some("role_id"));
}

#[tokio::test]
async fn an_everyone_lassen_sich_nur_die_rechte_aendern() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let gilde = chat
        .create_guild(a, "Die Kraehen", "", Some("leer"))
        .await
        .unwrap();
    chat.join_guild(gilde.id, b, false).await.unwrap();

    // Der Inhaber darf die Untergrenze verschieben.
    let neu = Permissions::EVERYONE_DEFAULT.union(Permissions::MANAGE_ROLES);
    let rolle = chat
        .update_role(
            gilde.id,
            a,
            gilde.id,
            RolePatch {
                permissions: Some(neu),
                ..RolePatch::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(rolle.permissions, neu);

    // Name, Farbe und Position nicht — auch nicht fuer ihn. Die
    // Standardrolle sitzt definitionsgemaess auf 0, und ein umbenanntes
    // @everyone wuerde in jeder Oberflaeche luegen.
    for (feld, patch) in [
        (
            "name",
            RolePatch {
                name: Some("Alle".to_owned()),
                ..RolePatch::default()
            },
        ),
        (
            "color",
            RolePatch {
                color: Some(0x00ff_00ff & 0x00ff_ffff),
                ..RolePatch::default()
            },
        ),
        (
            "position",
            RolePatch {
                position: Some(4),
                ..RolePatch::default()
            },
        ),
    ] {
        let err = chat
            .update_role(gilde.id, a, gilde.id, patch)
            .await
            .unwrap_err();
        assert_eq!(err.status().as_u16(), 400, "{feld}");
        assert_eq!(err.to_problem().field.as_deref(), Some(feld));
    }

    // Und loeschen gar nicht.
    let err = chat.delete_role(gilde.id, a, gilde.id).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 400, "{err}");
    assert_eq!(err.to_problem().field.as_deref(), Some("role_id"));

    // b hat jetzt MANAGE_ROLES — ueber @everyone, also ohne eigene Rolle.
    // Damit ueberragt er die Position 0 nicht und kann die Untergrenze nicht
    // verschieben. Sonst duerfte jedes Mitglied allen Mitgliedern Rechte
    // geben.
    assert!(chat
        .permissions(gilde.id, b)
        .await
        .unwrap()
        .contains(Permissions::MANAGE_ROLES));
    let err = chat
        .update_role(
            gilde.id,
            b,
            gilde.id,
            RolePatch {
                permissions: Some(Permissions::EVERYONE_DEFAULT),
                ..RolePatch::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");
}

#[tokio::test]
async fn allow_und_deny_derselben_ueberschreibung_duerfen_sich_nicht_schneiden() {
    // Die Auswertung loest es (allow gewinnt) — aber ein Client, der ein Bit
    // in beide Mengen schreibt, meint etwas, das er nicht haben kann.
    let (chat, _) = chat();
    let a = nutzer(1);
    let gilde = chat
        .create_guild(a, "Die Kraehen", "", Some("leer"))
        .await
        .unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("allgemein", 0))
        .await
        .unwrap();

    let err = chat
        .set_overwrite(
            kanal.id,
            a,
            OverwriteKind::Role,
            gilde.id,
            Permissions::SEND_MESSAGES.union(Permissions::ADD_REACTIONS),
            Permissions::SEND_MESSAGES,
        )
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 400, "{err}");
    assert_eq!(err.to_problem().field.as_deref(), Some("allow"));
}

#[tokio::test]
async fn ueberschreibungen_brauchen_ein_ziel_das_es_gibt() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let gilde = chat
        .create_guild(a, "Die Kraehen", "", Some("leer"))
        .await
        .unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("allgemein", 0))
        .await
        .unwrap();

    for kind in [OverwriteKind::Role, OverwriteKind::Member] {
        let err = chat
            .set_overwrite(
                kanal.id,
                a,
                kind,
                nutzer(99),
                Permissions::NONE,
                Permissions::NONE,
            )
            .await
            .unwrap_err();
        assert_eq!(err.status().as_u16(), 404, "{kind:?}: {err}");
    }

    // Und loeschen, was es nicht gibt, ist 404 und nicht stillschweigend ok.
    let err = chat
        .delete_overwrite(kanal.id, a, OverwriteKind::Role, gilde.id)
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 404, "{err}");
}

#[tokio::test]
async fn eine_rolle_loeschen_raeumt_ihre_ueberschreibungen_weg() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let gilde = chat
        .create_guild(a, "Die Kraehen", "", Some("leer"))
        .await
        .unwrap();
    chat.join_guild(gilde.id, b, false).await.unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("allgemein", 0))
        .await
        .unwrap();
    let rolle = rolle_fuer(&chat, gilde.id, a, Some(b), "Wache", Permissions::NONE, 3).await;
    chat.set_overwrite(
        kanal.id,
        a,
        OverwriteKind::Role,
        rolle.id,
        Permissions::MANAGE_MESSAGES,
        Permissions::NONE,
    )
    .await
    .unwrap();
    assert_eq!(chat.channel_overwrites(kanal.id, a).await.unwrap().len(), 1);

    chat.delete_role(gilde.id, a, rolle.id).await.unwrap();

    // Die Zuweisung geht mit der Rolle, die Ueberschreibung raeumt der
    // Dienst: channel_overwrites.target_id kann keinen Fremdschluessel
    // haben.
    assert!(chat
        .channel_overwrites(kanal.id, a)
        .await
        .unwrap()
        .is_empty());
    assert!(chat
        .members(gilde.id, a)
        .await
        .unwrap()
        .iter()
        .all(|(_, rollen)| rollen.is_empty()));
}

#[tokio::test]
async fn umsortieren_prueft_jede_alte_und_jede_neue_position() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let gilde = chat
        .create_guild(a, "Die Kraehen", "", Some("leer"))
        .await
        .unwrap();
    chat.join_guild(gilde.id, b, false).await.unwrap();
    let wache = rolle_fuer(
        &chat,
        gilde.id,
        a,
        Some(b),
        "Wache",
        Permissions::MANAGE_ROLES,
        5,
    )
    .await;
    let tief = rolle_fuer(&chat, gilde.id, a, None, "Gast", Permissions::NONE, 2).await;
    let hoch = rolle_fuer(&chat, gilde.id, a, None, "Rat", Permissions::NONE, 9).await;

    // Ueber sich schieben geht nicht — sonst waere die Hierarchie eine
    // Formalie, die man in einem Zug aushebelt.
    let err = chat
        .reorder_roles(gilde.id, b, &[(tief.id, 7)])
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");

    // Und eine Rolle ueber der eigenen bewegt man ueberhaupt nicht.
    let err = chat
        .reorder_roles(gilde.id, b, &[(hoch.id, 1)])
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");

    // @everyone sitzt auf 0 und bleibt dort.
    let err = chat
        .reorder_roles(gilde.id, a, &[(gilde.id, 2)])
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 400, "{err}");

    // Unter @everyone geht auch nichts.
    let err = chat
        .reorder_roles(gilde.id, a, &[(tief.id, 0)])
        .await
        .unwrap_err();
    assert_eq!(err.to_problem().field.as_deref(), Some("position"), "{err}");

    // Was darunter liegt, laesst sich umsortieren, und die Antwort ist die
    // ganze Liste.
    let liste = chat
        .reorder_roles(gilde.id, b, &[(tief.id, 4)])
        .await
        .unwrap();
    assert_eq!(
        liste.iter().map(|r| (r.id, r.position)).collect::<Vec<_>>(),
        vec![(gilde.id, 0), (tief.id, 4), (wache.id, 5), (hoch.id, 9)],
        "aufsteigend nach Position",
    );
}

#[tokio::test]
async fn als_rolle_anzeigen_rechnet_auf_dem_server_und_schreibt_nichts() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let gilde = chat
        .create_guild(a, "Die Kraehen", "", Some("leer"))
        .await
        .unwrap();
    chat.join_guild(gilde.id, b, false).await.unwrap();
    let offen = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("allgemein", 0))
        .await
        .unwrap();
    let geheim = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("rat", 1))
        .await
        .unwrap();
    let rolle = rolle_fuer(&chat, gilde.id, a, None, "Rat", Permissions::NONE, 3).await;

    // Der Kanal ist fuer alle zu, fuer diese Rolle offen.
    chat.set_overwrite(
        geheim.id,
        a,
        OverwriteKind::Role,
        gilde.id,
        Permissions::NONE,
        Permissions::VIEW_CHANNEL,
    )
    .await
    .unwrap();
    chat.set_overwrite(
        geheim.id,
        a,
        OverwriteKind::Role,
        rolle.id,
        Permissions::VIEW_CHANNEL,
        Permissions::NONE,
    )
    .await
    .unwrap();

    let (gildenebene, kanaele) = chat.view_as_role(gilde.id, a, rolle.id).await.unwrap();
    assert_eq!(
        gildenebene,
        Permissions::EVERYONE_DEFAULT,
        "@everyone plus nichts"
    );
    assert_eq!(kanaele.len(), 2, "alle Kanaele, nicht nur die sichtbaren");
    let je_kanal: std::collections::HashMap<_, _> = kanaele.into_iter().collect();
    assert!(je_kanal[&offen.id].contains(Permissions::VIEW_CHANNEL));
    assert!(je_kanal[&geheim.id].contains(Permissions::VIEW_CHANNEL));

    // Ohne MANAGE_ROLES gibt es keine Vorschau.
    let err = chat.view_as_role(gilde.id, b, rolle.id).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");

    // Und die Vorschau erbt nichts vom Betrachter: der Inhaber sieht die
    // Rechte der Rolle und nicht seine eigenen.
    assert_ne!(gildenebene, Permissions::ALL);
}

#[tokio::test]
async fn die_mitgliederliste_traegt_die_rollen_ohne_everyone() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let gilde = chat
        .create_guild(a, "Die Kraehen", "", Some("leer"))
        .await
        .unwrap();
    chat.join_guild(gilde.id, b, false).await.unwrap();
    let rolle = rolle_fuer(&chat, gilde.id, a, Some(b), "Wache", Permissions::NONE, 3).await;

    let liste = chat.members(gilde.id, b).await.unwrap();
    assert_eq!(liste.len(), 2);
    for (mitglied, rollen) in liste {
        assert!(
            !rollen.contains(&gilde.id),
            "@everyone ist implizit und steht nie in der Liste",
        );
        if mitglied.user_id == b {
            assert_eq!(rollen, vec![rolle.id]);
        } else {
            assert!(rollen.is_empty(), "auch der Inhaber hat keine Rolle");
        }
    }
}

#[tokio::test]
async fn jede_rollenaenderung_erzeugt_ihr_ereignis() {
    let (chat, events) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let gilde = chat
        .create_guild(a, "Die Kraehen", "", Some("leer"))
        .await
        .unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("allgemein", 0))
        .await
        .unwrap();
    chat.join_guild(gilde.id, b, false).await.unwrap();
    while events.next().is_some() {}

    let rolle = chat
        .create_role(gilde.id, a, "Wache", 0, Permissions::NONE, 3)
        .await
        .unwrap();
    let e = events.next().unwrap();
    assert_eq!(e.audience, Audience::Guild(gilde.id));
    assert_eq!(e.event, Event::RoleCreate(rolle.clone()));

    let geaendert = chat
        .update_role(
            gilde.id,
            a,
            rolle.id,
            RolePatch {
                name: Some("Rat".to_owned()),
                ..RolePatch::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(events.next().unwrap().event, Event::RoleUpdate(geaendert));

    chat.assign_role(gilde.id, a, b, rolle.id).await.unwrap();
    assert_eq!(
        events.next().unwrap().event,
        Event::MemberRolesUpdate {
            guild_id: gilde.id,
            user_id: b,
            role_ids: vec![rolle.id],
        },
    );

    let regel = chat
        .set_overwrite(
            kanal.id,
            a,
            OverwriteKind::Role,
            rolle.id,
            Permissions::MANAGE_MESSAGES,
            Permissions::NONE,
        )
        .await
        .unwrap();
    assert_eq!(
        events.next().unwrap().event,
        Event::ChannelOverwritesUpdate {
            guild_id: gilde.id,
            channel_id: kanal.id,
            overwrites: vec![regel],
        },
    );

    chat.delete_overwrite(kanal.id, a, OverwriteKind::Role, rolle.id)
        .await
        .unwrap();
    assert_eq!(
        events.next().unwrap().event,
        Event::ChannelOverwritesUpdate {
            guild_id: gilde.id,
            channel_id: kanal.id,
            overwrites: Vec::new(),
        },
        "vollstaendig, auch wenn die Liste leer ist",
    );

    chat.unassign_role(gilde.id, a, b, rolle.id).await.unwrap();
    assert_eq!(
        events.next().unwrap().event,
        Event::MemberRolesUpdate {
            guild_id: gilde.id,
            user_id: b,
            role_ids: Vec::new(),
        },
    );

    chat.delete_role(gilde.id, a, rolle.id).await.unwrap();
    assert_eq!(
        events.next().unwrap().event,
        Event::RoleDelete {
            guild_id: gilde.id,
            role_id: rolle.id,
        },
    );

    assert!(events.is_empty(), "kein Schreibvorgang verteilt doppelt");
}

#[tokio::test]
async fn ein_kanal_ohne_server_entsteht_nicht_in_einem_server() {
    // Die Arten gibt es im Modell und auf dem Draht, und die Zugangspruefung
    // kennt sie — aber ueber die Server-Routen entsteht nur ein Kanal **in
    // einem Server**. Ein `POST /guilds/{id}/channels` mit `"kind": "dm"`
    // waere ein Kanal mit Server und der Art Direktnachricht, also keines
    // von beidem richtig.
    let (chat, _) = chat();
    let a = nutzer(1);
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();

    for kind in [ChannelKind::Dm, ChannelKind::GroupDm] {
        let err = chat
            .create_channel(gilde.id, a, kind, &attrs("heimlich", 0))
            .await
            .unwrap_err();
        assert_eq!(err.status().as_u16(), 400, "{kind:?}");
        assert_eq!(err.to_problem().field.as_deref(), Some("kind"), "{kind:?}");
    }
}

#[tokio::test]
async fn die_kanalliste_eines_servers_zeigt_keinen_kanal_ohne_server() {
    // Die Falle, um die es bei der ganzen Uebung geht: eine fehlende
    // Server-ID, die als 0 weiterlaeuft und den Kanal in die Liste eines
    // Servers haengt, den es nicht gibt. `for_guild` filtert auf
    // `Some(guild_id)`, und hier steht, dass das geprueft ist.
    let (chat, _, channels, _, _) = chat_mit_speichern();
    let a = nutzer(1);
    let b = nutzer(2);
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();

    channels.insert(dm(nutzer(50), &[a, b])).await.unwrap();

    let liste = chat.channels(gilde.id, a).await.unwrap();
    assert_eq!(liste.len(), 1, "nur der Kanal aus der Gilde");
    assert_eq!(liste[0].guild_id, Some(gilde.id));
    assert!(
        liste.iter().all(|c| c.guild_id.is_some()),
        "kein Kanal ohne Server in der Liste eines Servers",
    );
    // Und der Kanal ohne Server steht trotzdem im Speicher — er ist nicht
    // weg, er gehoert nur nicht in diese Liste.
    assert!(channels.by_id(nutzer(50)).await.unwrap().is_some());
}

#[tokio::test]
async fn ein_nichtteilnehmer_sieht_einen_kanal_ohne_server_nicht_einmal() {
    // 404 und nicht 403, aus demselben Grund wie bei einer Gilde — hier
    // sogar dringender: wer nicht teilnimmt, soll nicht einmal erfahren,
    // dass zwei Leute miteinander schreiben.
    let (chat, _, channels, _, _) = chat_mit_speichern();
    let a = nutzer(1);
    let b = nutzer(2);
    let fremd = nutzer(3);
    let kanal = nutzer(50);
    channels.insert(dm(kanal, &[a, b])).await.unwrap();

    for status in [
        chat.channel_by_id(kanal, fremd).await.unwrap_err().status(),
        chat.messages(kanal, fremd, Page::newest(10))
            .await
            .unwrap_err()
            .status(),
        chat.send_message(kanal, fremd, "hallo", "", Vec::new())
            .await
            .unwrap_err()
            .status(),
    ] {
        assert_eq!(status.as_u16(), 404);
    }
}

#[tokio::test]
async fn ein_teilnehmer_kommt_an_den_kanal_und_an_seine_nachrichten() {
    let (chat, _, channels, messages, _) = chat_mit_speichern();
    let a = nutzer(1);
    let b = nutzer(2);
    let kanal = nutzer(50);
    channels.insert(dm(kanal, &[a, b])).await.unwrap();

    // Die Nachricht kommt direkt in den Speicher: dieser Test prueft den
    // **Zugang** zu Kanal und Verlauf, und der soll nicht daran haengen,
    // dass der Schreibpfad funktioniert. Den prueft `direktnachrichten.rs`.
    let m = messages
        .insert(Message {
            id: nutzer(60),
            channel_id: kanal,
            guild_id: None,
            author_id: a,
            content: "hallo".to_owned(),
            nonce: String::new(),
            mentions: Vec::new(),
            pinned: false,
            attachments: Vec::new(),
        })
        .await
        .unwrap();
    assert_eq!(m.guild_id, None, "eine Nachricht im DM hat keinen Server");

    for wer in [a, b] {
        let gelesen = chat.channel_by_id(kanal, wer).await.unwrap();
        assert_eq!(gelesen.id, kanal);
        assert_eq!(gelesen.guild_id, None);
        assert_eq!(gelesen.recipients, vec![a, b], "{wer}");
        assert_eq!(
            chat.messages(kanal, wer, Page::newest(10)).await.unwrap(),
            vec![m.clone()],
            "{wer}",
        );
    }
}

// Dass in einen Kanal ohne Server geschrieben **wird** und die Nachricht an
// jeden Teilnehmer geht, prueft `direktnachrichten.rs`. Hier stand dafuer
// ein Test, der die Luecke festhielt: `send_message` gab einen 500, weil es
// das Verteilen je Teilnehmer nicht gab. Die Luecke ist geschlossen, und ein
// Test auf den Fehler von damals waere jetzt ein Test auf das Gegenteil der
// Zusage.

#[tokio::test]
async fn mehr_als_ein_ereignis_je_schreibvorgang_gibt_es_nicht() {
    // Die Gegenprobe zum Test darueber: die Mitschrift ist danach leer,
    // und zwar genau dann, wenn kein Schreibvorgang doppelt verteilt.
    let (chat, events) = chat();
    let a = nutzer(1);

    let gilde = chat
        .create_guild(a, "Die Kraehen", "", Some("leer"))
        .await
        .unwrap();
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
async fn umsortieren_setzt_stelle_und_kategorie_in_einem_zug() {
    let (chat, events) = chat();
    let a = nutzer(1);
    let gilde = chat
        .create_guild(a, "Die Kraehen", "", Some("leer"))
        .await
        .unwrap();
    let kategorie = chat
        .create_channel(gilde.id, a, ChannelKind::Category, &attrs("Dach", 0))
        .await
        .unwrap();
    let eins = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("allgemein", 1))
        .await
        .unwrap();
    let zwei = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("plaudern", 2))
        .await
        .unwrap();
    while events.next().is_some() {}

    // Tauschen und gleichzeitig in die Kategorie ziehen: fuer den Nutzer
    // eine Handlung, also eine Anfrage. In zwei Anfragen zerlegt stuende
    // zwischen ihnen ein Zustand, in dem beide dieselbe Stelle
    // beanspruchen.
    let liste = chat
        .reorder_channels(
            gilde.id,
            a,
            &[
                ChannelPosition {
                    id: zwei.id,
                    position: 1,
                    parent_id: Some(kategorie.id),
                },
                ChannelPosition {
                    id: eins.id,
                    position: 2,
                    parent_id: Some(kategorie.id),
                },
            ],
        )
        .await
        .unwrap();
    assert_eq!(
        liste
            .iter()
            .map(|c| (c.id, c.position, c.parent_id))
            .collect::<Vec<_>>(),
        vec![
            (kategorie.id, 0, None),
            (zwei.id, 1, Some(kategorie.id)),
            (eins.id, 2, Some(kategorie.id)),
        ],
        "die Antwort ist die ganze sichtbare Liste, aufsteigend nach Stelle",
    );

    // Ein `ChannelUpdate` je verschobenem Kanal und keines mehr: das
    // Ereignis traegt `position` und `parent_id` schon, also braucht eine
    // Umsortierung keine eigene Feldnummer.
    let mut gesehen = Vec::new();
    while let Some(e) = events.next() {
        assert_eq!(e.audience, Audience::Guild(gilde.id), "{e:?}");
        match e.event {
            Event::ChannelUpdate(c) => gesehen.push((c.id, c.position, c.parent_id)),
            other => panic!("unerwartet: {other:?}"),
        }
    }
    assert_eq!(
        gesehen,
        vec![
            (zwei.id, 1, Some(kategorie.id)),
            (eins.id, 2, Some(kategorie.id)),
        ],
    );

    // Und wieder heraus: `parent_id: None` heisst „in keiner Kategorie"
    // und nicht „unveraendert" -- ein Eintrag der Liste ist die
    // vollstaendige Aussage ueber einen Kanal.
    let liste = chat
        .reorder_channels(
            gilde.id,
            a,
            &[ChannelPosition {
                id: eins.id,
                position: 3,
                parent_id: None,
            }],
        )
        .await
        .unwrap();
    assert_eq!(
        liste.iter().find(|c| c.id == eins.id).unwrap().parent_id,
        None,
    );
}

#[tokio::test]
async fn umsortieren_weist_widerspruch_und_fremden_kanal_ab() {
    let (chat, _, channels, _, _) = chat_mit_speichern();
    let a = nutzer(1);
    let gilde = chat
        .create_guild(a, "Die Kraehen", "", Some("leer"))
        .await
        .unwrap();
    let andere = chat
        .create_guild(a, "Die Dohlen", "", Some("leer"))
        .await
        .unwrap();
    let kategorie = chat
        .create_channel(gilde.id, a, ChannelKind::Category, &attrs("Dach", 0))
        .await
        .unwrap();
    let text = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("allgemein", 1))
        .await
        .unwrap();
    let fremd = chat
        .create_channel(andere.id, a, ChannelKind::Text, &attrs("allgemein", 0))
        .await
        .unwrap();

    let stelle = |id, position, parent_id| ChannelPosition {
        id,
        position,
        parent_id,
    };

    // Derselbe Kanal zweimal: ein Widerspruch im Koerper, und der eine
    // Schreibvorgang darunter koennte beide Werte anwenden.
    let err = chat
        .reorder_channels(
            gilde.id,
            a,
            &[stelle(text.id, 1, None), stelle(text.id, 2, None)],
        )
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 400, "{err}");
    assert_eq!(err.to_problem().field.as_deref(), Some("id"), "{err}");

    // Zwei Kanaele auf derselben Stelle derselben Kategorie: der Aufrufer
    // sagt zweimal, was vorn steht.
    let err = chat
        .reorder_channels(
            gilde.id,
            a,
            &[stelle(text.id, 1, None), stelle(kategorie.id, 1, None)],
        )
        .await
        .unwrap_err();
    assert_eq!(err.to_problem().field.as_deref(), Some("position"), "{err}");

    // Dieselbe Stelle in **verschiedenen** Kategorien ist kein
    // Gleichstand: die Stelle gilt innerhalb ihrer Kategorie.
    assert!(chat
        .reorder_channels(
            gilde.id,
            a,
            &[
                stelle(text.id, 1, Some(kategorie.id)),
                stelle(kategorie.id, 1, None),
            ],
        )
        .await
        .is_ok());

    // Eine Kategorie in eine Kategorie: dieselbe Ablehnung wie beim
    // Anlegen, und sie steht nur in `pruefe_eltern`.
    let err = chat
        .reorder_channels(gilde.id, a, &[stelle(kategorie.id, 1, Some(kategorie.id))])
        .await
        .unwrap_err();
    assert_eq!(
        err.to_problem().field.as_deref(),
        Some("parent_id"),
        "{err}"
    );

    // Und Eltern, die keine Kategorie sind, auch nicht.
    let err = chat
        .reorder_channels(gilde.id, a, &[stelle(kategorie.id, 1, Some(text.id))])
        .await
        .unwrap_err();
    assert_eq!(
        err.to_problem().field.as_deref(),
        Some("parent_id"),
        "{err}"
    );

    // Ein Kanal eines anderen Servers: 404 auf den Kanal und nicht 400.
    // Wer eine Server-Route nennt, soll aus der Antwort nicht ablesen, ob
    // es den Kanal irgendwo gibt.
    let err = chat
        .reorder_channels(gilde.id, a, &[stelle(fremd.id, 1, None)])
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 404, "{err}");

    // Ein Kanal **ohne** Server genauso, und ohne dass der Dienst dazu
    // etwas Eigenes sagt: `gildenkanal` vergleicht `channel.guild_id`, und
    // `None` ist nie `Some(guild_id)`.
    let dmkanal = nutzer(50);
    channels.insert(dm(dmkanal, &[a, nutzer(2)])).await.unwrap();
    let err = chat
        .reorder_channels(gilde.id, a, &[stelle(dmkanal, 1, None)])
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 404, "{err}");

    // Nichts davon hat geschrieben: der eine abgewiesene Eintrag haette
    // sonst die Eintraege vor ihm mitgenommen.
    let liste = chat.channels(gilde.id, a).await.unwrap();
    assert_eq!(
        liste
            .iter()
            .map(|c| (c.id, c.position, c.parent_id))
            .collect::<Vec<_>>(),
        vec![(kategorie.id, 1, None), (text.id, 1, Some(kategorie.id)),],
        "es gilt der Stand der einen gelungenen Umsortierung",
    );
}

#[tokio::test]
async fn umsortieren_braucht_manage_channels_in_jedem_kanal() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let gilde = chat
        .create_guild(a, "Die Kraehen", "", Some("leer"))
        .await
        .unwrap();
    chat.join_guild(gilde.id, b, false).await.unwrap();
    let offen = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("allgemein", 0))
        .await
        .unwrap();
    let gesperrt = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("rat", 1))
        .await
        .unwrap();
    rolle_fuer(
        &chat,
        gilde.id,
        a,
        Some(b),
        "Baumeister",
        Permissions::MANAGE_CHANNELS,
        3,
    )
    .await;

    // Auf Serverebene darf b umsortieren.
    assert!(chat
        .reorder_channels(
            gilde.id,
            b,
            &[ChannelPosition {
                id: offen.id,
                position: 1,
                parent_id: None,
            }],
        )
        .await
        .is_ok());

    // Eine Ueberschreibung nimmt ihm das Recht in **einem** Kanal. Nur auf
    // Serverebene geprueft waere diese Sammelroute der Weg daran vorbei --
    // darum verlangt sie das Recht je Kanal.
    chat.set_overwrite(
        gesperrt.id,
        a,
        OverwriteKind::Role,
        gilde.id,
        Permissions::NONE,
        Permissions::MANAGE_CHANNELS,
    )
    .await
    .unwrap();
    let err = chat
        .reorder_channels(
            gilde.id,
            b,
            &[ChannelPosition {
                id: gesperrt.id,
                position: 0,
                parent_id: None,
            }],
        )
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");

    // Und wer die Gilde ueberhaupt nicht bewohnt, bekommt 404 -- auch bei
    // leerem Koerper, denn sonst antwortete die Route einem Fremden mit
    // einer leeren Kanalliste statt mit „gibt es nicht".
    let err = chat
        .reorder_channels(gilde.id, nutzer(9), &[])
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 404, "{err}");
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

// ── Serverlogo und Serverbanner ─────────────────────────────────────────

/// Ein kurzes, gueltiges PNG. Mehr braucht es nicht: `sniff` prueft die
/// Kennung und nicht, ob ein Dekoder daraus ein Bild macht — so steht es im
/// Kommentar dort und in `rookery-files/tests/files.rs`.
fn png() -> Vec<u8> {
    let mut b = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    b.extend_from_slice(b"IHDR");
    b
}

/// Ein PNG von `n` Bytes — gueltige Kennung, danach Fuellung.
fn png_mit_groesse(n: usize) -> Vec<u8> {
    let mut b = png();
    b.resize(n, 0);
    b
}

/// Nimmt das naechste Ereignis und verlangt, dass es ein `GuildUpdate` an
/// diese Gilde ist. Gibt die Gilde daraus zurueck.
fn naechstes_guild_update(events: &RecordedEvents, gilde_id: Snowflake) -> Guild {
    match events.next().expect("ein Ereignis erwartet") {
        Envelope {
            audience: Audience::Guild(id),
            event: Event::GuildUpdate(g),
        } => {
            assert_eq!(id, gilde_id, "das Ereignis geht an die falsche Gilde");
            g
        }
        anderes => panic!("GuildUpdate erwartet, bekommen: {anderes:?}"),
    }
}

#[tokio::test]
async fn ein_logo_setzen_gibt_den_schluessel_und_ein_guild_update() {
    let ((chat, events), _) = chat_mit_dateien();
    let a = nutzer(1);
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();
    assert!(gilde.icon.is_none(), "eine neue Gilde hat kein Logo");
    // Das GuildCreate des Anlegens abraeumen, damit danach genau ein
    // Ereignis uebrig ist.
    assert!(events.next().is_some());

    let mit_logo = chat.set_guild_icon(gilde.id, a, png()).await.unwrap();
    // Der Schluessel ist der Inhalt — nicht irgendeine neue ID.
    assert_eq!(mit_logo.icon, Some(FileKey::from_content(&png())));
    assert!(mit_logo.banner.is_none(), "das Banner bleibt unberuehrt");

    // Genau ein Ereignis, und es traegt das neue Logo. Kein eigenes
    // GuildBrandingUpdate: GuildUpdate traegt die ganze Gilde.
    let verteilt = naechstes_guild_update(&events, gilde.id);
    assert_eq!(verteilt.icon, mit_logo.icon);
    assert!(events.is_empty(), "genau ein Ereignis, nicht zwei");

    // Und es steht danach auch im Speicher und nicht nur in der Antwort.
    assert_eq!(chat.guild(gilde.id, a).await.unwrap(), mit_logo);
}

#[tokio::test]
async fn ein_logo_entfernen_setzt_es_auf_none() {
    let ((chat, events), _) = chat_mit_dateien();
    let a = nutzer(1);
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();
    chat.set_guild_icon(gilde.id, a, png()).await.unwrap();
    while events.next().is_some() {}

    let ohne = chat.clear_guild_icon(gilde.id, a).await.unwrap();
    assert!(ohne.icon.is_none());
    assert_eq!(naechstes_guild_update(&events, gilde.id).icon, None);
    assert_eq!(chat.guild(gilde.id, a).await.unwrap().icon, None);
}

#[tokio::test]
async fn ein_banner_laeuft_genauso_und_unabhaengig_vom_logo() {
    let ((chat, events), _) = chat_mit_dateien();
    let a = nutzer(1);
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();
    chat.set_guild_icon(gilde.id, a, png()).await.unwrap();
    while events.next().is_some() {}

    // Dieselben Bytes fuer beides: der Schluessel ist der Inhalt, also ist
    // es dieselbe Datei — und trotzdem zwei Verweise, die einzeln gesetzt
    // und einzeln entfernt werden. Genau dafuer gibt es zwei Methoden.
    let mit_banner = chat.set_guild_banner(gilde.id, a, png()).await.unwrap();
    assert_eq!(mit_banner.banner, Some(FileKey::from_content(&png())));
    assert_eq!(mit_banner.icon, mit_banner.banner);
    assert_eq!(
        naechstes_guild_update(&events, gilde.id).banner,
        mit_banner.banner
    );

    // Das Banner entfernen laesst das Logo stehen.
    let ohne_banner = chat.clear_guild_banner(gilde.id, a).await.unwrap();
    assert!(ohne_banner.banner.is_none());
    assert_eq!(ohne_banner.icon, mit_banner.icon);
}

#[tokio::test]
async fn mit_manage_guild_darf_auch_ein_mitglied_den_server_aendern() {
    // Die andere Haelfte der Pruefung, und der Grund, warum es das Recht
    // gibt: ohne diesen Test waere `MANAGE_GUILD` ein Schalter, von dem
    // niemand weiss, ob er etwas tut. Bis zu diesem Schritt kam hier nur
    // der Eigentuemer durch.
    let ((chat, _), _) = chat_mit_dateien();
    let a = nutzer(1);
    let b = nutzer(2);
    let gilde = chat
        .create_guild(a, "Die Kraehen", "", Some("leer"))
        .await
        .unwrap();
    chat.join_guild(gilde.id, b, false).await.unwrap();
    rolle_fuer(
        &chat,
        gilde.id,
        a,
        Some(b),
        "Verwaltung",
        Permissions::MANAGE_GUILD,
        1,
    )
    .await;

    let geaendert = chat
        .update_guild(gilde.id, b, "Die Dohlen", "mit Recht")
        .await
        .unwrap();
    assert_eq!(geaendert.name, "Die Dohlen");
    assert_eq!(geaendert.description, "mit Recht");

    let mit_logo = chat.set_guild_icon(gilde.id, b, png()).await.unwrap();
    assert!(mit_logo.icon.is_some());
    assert!(chat
        .clear_guild_icon(gilde.id, b)
        .await
        .unwrap()
        .icon
        .is_none());
}

#[tokio::test]
async fn ohne_manage_guild_gibt_es_403_und_keine_datei_entsteht() {
    // Der Kern der Reihenfolge in `set_guild_*`: zuerst wird geprueft, wer
    // fragt, danach wird die Datei angenommen. Umgekehrt koennte ein
    // Fremder die Tabelle `files` fuellen, obwohl er den Server nie
    // aendern darf — und aufgeraeumt wird heute nichts.
    let ((chat, _), dateien) = chat_mit_dateien();
    let a = nutzer(1);
    let mitglied = nutzer(2);
    let fremd = nutzer(3);
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();
    chat.join_guild(gilde.id, mitglied, false).await.unwrap();

    // Mitgliedschaft genuegt hier nicht, anders als beim Lesen: Logo und
    // Banner sind Servereinstellungen und brauchen `MANAGE_GUILD`.
    //
    // Die beiden Antworten unterscheiden sich, und das ist Absicht: das
    // Mitglied bekommt `403`, denn es kennt den Server ohnehin, und ein
    // `404` waere dort eine Luege, die beim Suchen des Fehlers kostet. Der
    // Fremde bekommt `404` -- er soll nicht erfahren, dass es den Server
    // gibt.
    for (wer, erwartet) in [(mitglied, 403), (fremd, 404)] {
        for status in [
            chat.set_guild_icon(gilde.id, wer, png())
                .await
                .unwrap_err()
                .status(),
            chat.set_guild_banner(gilde.id, wer, png())
                .await
                .unwrap_err()
                .status(),
            chat.clear_guild_icon(gilde.id, wer)
                .await
                .unwrap_err()
                .status(),
            chat.clear_guild_banner(gilde.id, wer)
                .await
                .unwrap_err()
                .status(),
        ] {
            assert_eq!(status.as_u16(), erwartet, "{wer}");
        }
    }

    // Und das ist der Punkt: keine der acht Anfragen hat etwas abgelegt.
    assert!(
        dateien
            .by_key(&FileKey::from_content(&png()))
            .await
            .unwrap()
            .is_none(),
        "eine abgewiesene Anfrage darf keine Datei hinterlassen",
    );

    // Der Server selbst ist unveraendert.
    let unberuehrt = chat.guild(gilde.id, a).await.unwrap();
    assert!(unberuehrt.icon.is_none() && unberuehrt.banner.is_none());
}

#[tokio::test]
async fn ein_zu_grosses_bild_gibt_413_und_etwas_anderes_als_bild_gibt_400() {
    let ((chat, _), dateien) = chat_mit_dateien();
    let a = nutzer(1);
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();

    let zu_gross = png_mit_groesse(FilePurpose::Banner.max_bytes() + 1);
    for err in [
        chat.set_guild_icon(gilde.id, a, zu_gross.clone())
            .await
            .unwrap_err(),
        chat.set_guild_banner(gilde.id, a, zu_gross.clone())
            .await
            .unwrap_err(),
    ] {
        assert_eq!(err.status().as_u16(), 413, "{err}");
    }

    // Kein erlaubtes Bildformat: das Feld heisst `file`, damit ein Client
    // weiss, worauf sich die Ablehnung bezieht.
    for err in [
        chat.set_guild_icon(gilde.id, a, b"<svg/>".to_vec())
            .await
            .unwrap_err(),
        chat.set_guild_banner(gilde.id, a, b"<svg/>".to_vec())
            .await
            .unwrap_err(),
    ] {
        assert_eq!(err.status().as_u16(), 400, "{err}");
        assert_eq!(err.to_problem().field.as_deref(), Some("file"), "{err}");
    }

    // Auch hier bleibt der Speicher leer — abgelehnt heisst nicht abgelegt.
    for roh in [zu_gross.as_slice(), &b"<svg/>"[..]] {
        assert!(dateien
            .by_key(&FileKey::from_content(roh))
            .await
            .unwrap()
            .is_none());
    }
}

#[tokio::test]
async fn ein_banner_darf_groesser_sein_als_ein_logo() {
    // Die Grenze haengt am Zweck und nicht an der Art: ein Banner ist
    // breiter als ein Logo und darf darum mehr wiegen. Eine Datei
    // zwischen den beiden Grenzen zeigt das am deutlichsten.
    let ((chat, _), _) = chat_mit_dateien();
    let a = nutzer(1);
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();

    let dazwischen = png_mit_groesse(FilePurpose::Icon.max_bytes() + 1);
    assert!(dazwischen.len() <= FilePurpose::Banner.max_bytes());

    let err = chat
        .set_guild_icon(gilde.id, a, dazwischen.clone())
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 413, "als Logo zu gross");

    let mit_banner = chat
        .set_guild_banner(gilde.id, a, dazwischen.clone())
        .await
        .unwrap();
    assert_eq!(
        mit_banner.banner,
        Some(FileKey::from_content(&dazwischen)),
        "als Banner geht dieselbe Datei durch"
    );
}

#[tokio::test]
async fn ein_kanal_ohne_server_verschwindet_nicht_ueber_die_server_routen() {
    // Die Server-Routen nennen eine Gilde, und `Chat::gildenkanal`
    // vergleicht sie mit `channel.guild_id`. Bei einem Kanal ohne Server
    // steht dort `None`, und `None` ist nie `Some(guild_id)` -- also 404,
    // und zwar auch fuer einen Teilnehmer, der den Kanal sonst sehen darf.
    //
    // Hier stand im Dienst eine eigene Ablehnung mit 400. Sie war nach dem
    // Zusammenfuehren mit den Rollen nicht mehr erreichbar und ist weg;
    // dieser Test haelt fest, was stattdessen gilt, damit niemand sie
    // vermisst und wieder einbaut.
    let (chat, _, channels, _, _) = chat_mit_speichern();
    let a = nutzer(1);
    let b = nutzer(2);
    let kanal = nutzer(50);
    channels.insert(dm(kanal, &[a, b])).await.unwrap();

    // Eine Gilde, die es wirklich gibt, und ein Teilnehmer, der sie bewohnt:
    // so prueft der Test die Verzweigung und nicht nur eine fehlende Gilde.
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();

    for status in [
        chat.delete_channel(kanal, gilde.id, a)
            .await
            .unwrap_err()
            .status(),
        chat.update_channel(kanal, gilde.id, a, &attrs("umbenannt", 0))
            .await
            .unwrap_err()
            .status(),
    ] {
        assert_eq!(status.as_u16(), 404);
    }

    // Und der Kanal steht noch da: die abgewiesene Anfrage hat nichts
    // angefasst.
    assert!(chat.channel_by_id(kanal, a).await.is_ok());
}

// ── Verwaltung: die Tuer und die Auszeit ─────────────────────────────────────

#[tokio::test]
async fn ein_gesperrter_kommt_nicht_herein_und_erfaehrt_nicht_warum() {
    // 404 und nicht 403, aus demselben Grund wie bei fehlender
    // Mitgliedschaft: ein 403 auf einen Server, den es gibt, verraet, dass
    // es ihn gibt — und hier zusaetzlich, dass dort jemand diesen Nutzer
    // gesperrt hat. Ein Gesperrter soll den Server nicht von einem
    // Tippfehler in der ID unterscheiden koennen.
    let (chat, events, _, bans) = chat_mit_verwaltung();
    let a = nutzer(1);
    let b = nutzer(2);
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();

    bans.insert(Ban {
        guild_id: gilde.id,
        user_id: b,
        banned_by: a,
        reason: "Spam".to_owned(),
        created_at_ms: 1,
    })
    .await
    .unwrap();

    let err = chat.join_guild(gilde.id, b, false).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 404, "{err}");
    assert_eq!(
        chat.join_guild(nutzer(99), b, false)
            .await
            .unwrap_err()
            .status()
            .as_u16(),
        404,
        "und es ist derselbe Fehler wie fuer einen Server, den es nicht gibt"
    );

    // Und er ist danach kein Mitglied: die abgewiesene Anfrage hat nichts
    // angelegt.
    assert_eq!(
        chat.guild(gilde.id, b).await.unwrap_err().status().as_u16(),
        404
    );

    // Kein Ereignis ueber einen Beitritt, der nicht stattgefunden hat. Nur
    // der `GuildCreate` an den Gruender steht noch im Puffer.
    assert_eq!(events.next().unwrap().event, Event::GuildCreate(gilde));
    assert!(
        events.is_empty(),
        "ein abgewiesener Beitritt verteilt nichts"
    );
}

#[tokio::test]
async fn mit_serverregeln_braucht_der_beitritt_eine_zustimmung() {
    let (chat, _, guilds, _) = chat_mit_verwaltung();
    let a = nutzer(1);
    let b = nutzer(2);
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();

    // Ohne Regeln ist die Zustimmung bedeutungslos — und ausdruecklich kein
    // Pflichtfeld: ein Haken auf einem Server ohne Regeln waere ein
    // Versprechen ohne Text dahinter.
    assert!(chat.join_guild(gilde.id, b, false).await.is_ok());

    let mit_regeln = guilds.set_rules(gilde.id, "Sei freundlich.").await.unwrap();
    assert_eq!(mit_regeln.rules, "Sei freundlich.");
    let c = nutzer(3);

    // 400 und nicht 404, und das ist hier richtig: der Server ist offen, der
    // Beitritt scheitert an einer fehlenden Angabe des Aufrufers. Ein 404
    // verschwiege ihm, dass es etwas zu tun gibt.
    let err = chat.join_guild(gilde.id, c, false).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 400, "{err}");
    assert_eq!(
        chat.guild(gilde.id, c).await.unwrap_err().status().as_u16(),
        404,
        "und er ist danach kein Mitglied"
    );

    assert!(chat.join_guild(gilde.id, c, true).await.is_ok());

    // Regeln wieder weg heisst: keine Zustimmung mehr verlangt.
    //
    // `""` und nicht `"   "`: der Speicher schreibt, was er bekommt, und
    // beschnitten wird an der Schreibroute durch `normalize_guild_rules` —
    // einmal und nicht zweimal. Eine zweite Beschneidung hier waere die
    // Sorte Absicherung, die verdeckt, wo die Entscheidung wirklich faellt.
    guilds.set_rules(gilde.id, "").await.unwrap();
    assert!(chat.join_guild(gilde.id, nutzer(4), false).await.is_ok());
}

#[tokio::test]
async fn eine_auszeit_wirkt_auf_dem_schreibpfad_und_nicht_nur_in_der_anzeige() {
    // Der Kern des ganzen Teilschritts: der Entzug steht in `effective`, und
    // `effective` liegt auf jedem Schreibpfad. Eine Auszeit, die nur die
    // Oberflaeche graut, ist keine.
    let (chat, _, guilds, _) = chat_mit_verwaltung();
    let a = nutzer(1);
    let b = nutzer(2);
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("allgemein", 0))
        .await
        .unwrap();
    chat.join_guild(gilde.id, b, false).await.unwrap();
    assert!(chat
        .send_message(kanal.id, b, "hallo", "", Vec::new())
        .await
        .is_ok());

    // Die Uhr des Dienstes ist die Systemuhr; damit die Auszeit laeuft,
    // reicht ein Zeitpunkt weit in der Zukunft. Gesetzt wird direkt im
    // Speicher, weil die Route dafuer erst mit dem naechsten Teilschritt
    // kommt — geprueft wird hier die Wirkung, nicht der Weg dorthin.
    let weit = u64::MAX / 2;
    guilds.set_timeout(gilde.id, b, Some(weit)).await.unwrap();

    let err = chat
        .send_message(kanal.id, b, "trotzdem", "", Vec::new())
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");

    // Lesen bleibt: eine Auszeit ist keine Verbannung, und wer nichts mehr
    // sehen darf, kann auch nicht nachlesen, worum es ging.
    assert!(chat.channels(gilde.id, b).await.is_ok());
    assert!(chat.messages(kanal.id, b, Page::newest(10)).await.is_ok());
    assert!(!chat
        .permissions(gilde.id, b)
        .await
        .unwrap()
        .contains(Permissions::SEND_MESSAGES));
    assert!(!chat
        .channel_permissions(kanal.id, b)
        .await
        .unwrap()
        .contains(Permissions::SEND_MESSAGES));

    // Und abgelaufen ist abgelaufen, ohne dass jemand aufraeumen muss: der
    // Zeitstempel bleibt stehen, die Wirkung endet von selbst. Das ist der
    // Grund, aus dem die Auszeit ein Zeitstempel ist und kein Zustand, den
    // ein Hintergrundlauf zuruecksetzen muesste.
    guilds.set_timeout(gilde.id, b, Some(1)).await.unwrap();
    assert!(chat
        .send_message(kanal.id, b, "wieder da", "", Vec::new())
        .await
        .is_ok());

    // Den Inhaber erreicht sie nicht — und das ist keine Luecke, sondern die
    // Entscheidung aus `ohne_timeout`: wer den Server verwaltet, moderiert
    // sich nicht selbst.
    guilds.set_timeout(gilde.id, a, Some(weit)).await.unwrap();
    assert!(chat
        .send_message(kanal.id, a, "als Inhaber", "", Vec::new())
        .await
        .is_ok());
}

#[tokio::test]
async fn wer_geht_wird_an_die_gilde_und_an_sich_selbst_verteilt() {
    // Zwei Umschlaege, und der zweite ist der, den man vergisst: ohne ihn
    // erfaehrt der Gegangene es nur ueber das Gilden-Subject, das er gleich
    // nicht mehr hoert, und sein Client zeigt weiter einen Server, in dem er
    // nichts mehr darf.
    let (chat, events) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();
    chat.join_guild(gilde.id, b, false).await.unwrap();
    while events.next().is_some() {}

    chat.leave_guild(gilde.id, b).await.unwrap();

    let erwartet = Event::MemberRemove {
        guild_id: gilde.id,
        user_id: b,
    };
    let an_gilde = events.next().unwrap();
    assert_eq!(an_gilde.audience, Audience::Guild(gilde.id));
    assert_eq!(an_gilde.event, erwartet);

    let an_nutzer = events.next().unwrap();
    assert_eq!(an_nutzer.audience, Audience::User(b));
    assert_eq!(an_nutzer.event, erwartet);

    assert!(events.is_empty());

    // Der Inhaber kann nicht gehen, und dann wird auch nichts verteilt: ein
    // Server ohne Inhaber haette niemanden, der Name, Logo oder Regeln
    // aendern darf.
    let err = chat.leave_guild(gilde.id, a).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 404, "{err}");
    assert!(events.is_empty());
}

// ── Anhaenge ─────────────────────────────────────────────────────────────

/// Ein Anhang mit diesem Namen und einem gueltigen PNG dahinter.
fn anhang(name: &str) -> NewAttachment {
    NewAttachment {
        filename: name.to_owned(),
        bytes: png(),
    }
}

/// Gilde, Kanal und ein zweiter Nutzer darin — der Aufbau, den jeder
/// Rechtetest der Anhaenge braucht.
async fn gilde_mit_zweitem(chat: &Chat, a: Snowflake, b: Snowflake) -> (Guild, Channel) {
    let gilde = chat
        .create_guild(a, "Die Kraehen", "", Some("leer"))
        .await
        .unwrap();
    chat.join_guild(gilde.id, b, false).await.unwrap();
    let kanal = chat
        .create_channel(gilde.id, a, ChannelKind::Text, &attrs("allgemein", 0))
        .await
        .unwrap();
    (gilde, kanal)
}

/// Gilde und Textkanal eines einzelnen Nutzers.
async fn eigener_kanal(chat: &Chat, a: Snowflake) -> Channel {
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();
    chat.create_channel(gilde.id, a, ChannelKind::Text, &attrs("allgemein", 0))
        .await
        .unwrap()
}

#[tokio::test]
async fn ein_anhang_traegt_schluessel_art_und_groesse() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let kanal = eigener_kanal(&chat, a).await;

    let m = chat
        .send_message(kanal.id, a, "seht mal", "", vec![anhang("  bild.png  ")])
        .await
        .unwrap();

    assert_eq!(m.attachments.len(), 1);
    let an = &m.attachments[0];
    assert_eq!(an.file_key, FileKey::from_content(&png()));
    assert_eq!(an.filename, "bild.png", "der Rand wird abgeschnitten");
    // Der Medientyp kommt aus der **Erkennung** und nicht aus einer
    // Behauptung: `NewAttachment` hat gar kein Feld dafuer, und das ist der
    // Grund, warum es keines hat.
    assert_eq!(an.content_type, "image/png");
    assert_eq!(an.size, png().len() as u64);
    // Eine eigene Snowflake und nicht die der Nachricht.
    assert_ne!(an.id, m.id);

    // Und wiedergelesen steht dasselbe da.
    let seite = chat.messages(kanal.id, a, Page::newest(10)).await.unwrap();
    assert_eq!(seite, vec![m]);
}

#[tokio::test]
async fn die_reihenfolge_der_anhaenge_bleibt() {
    // Sie ist eine Zusage und keine Nebenwirkung: der Client zeigt die
    // Bilder in dieser Folge, und wer zwei hochlaedt, meint oft das erste
    // als das wichtige.
    let (chat, _) = chat();
    let a = nutzer(1);
    let kanal = eigener_kanal(&chat, a).await;

    let namen = ["eins.png", "zwei.png", "drei.png"];
    let m = chat
        .send_message(
            kanal.id,
            a,
            "",
            "",
            namen.iter().map(|n| anhang(n)).collect(),
        )
        .await
        .unwrap();

    let gelesen: Vec<&str> = m.attachments.iter().map(|a| a.filename.as_str()).collect();
    assert_eq!(gelesen, namen);

    // Dreimal dieselben Bytes, dreimal derselbe Schluessel — und trotzdem
    // drei Anhaenge. Genau darum ist die ID eine eigene und nicht der
    // Schluessel.
    assert!(m
        .attachments
        .iter()
        .all(|an| an.file_key == FileKey::from_content(&png())));
}

#[tokio::test]
async fn ohne_attach_files_gibt_es_403_und_nur_fuer_anhaenge() {
    // Die Handlung, die `ATTACH_FILES` bewacht. Bis zu diesem Schritt war
    // das Bit definiert und wurde von niemandem geprueft.
    let (chat, _) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let (gilde, kanal) = gilde_mit_zweitem(&chat, a, b).await;

    chat.set_overwrite(
        kanal.id,
        a,
        OverwriteKind::Role,
        gilde.id,
        Permissions::NONE,
        Permissions::ATTACH_FILES,
    )
    .await
    .unwrap();

    let err = chat
        .send_message(kanal.id, b, "seht mal", "", vec![anhang("bild.png")])
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");
    assert!(err.to_string().contains("attach_files"), "{err}");

    // **Der Kern der Sache:** derselbe Nutzer schreibt weiter, solange er
    // nichts anhaengt. Stuende `ATTACH_FILES` immer in der verlangten
    // Menge, naehme dieses `deny` ihm das Schreiben ueberhaupt — und die
    // Fehlermeldung nannte dann ein Recht, das mit seiner Nachricht nichts
    // zu tun hat.
    assert!(chat
        .send_message(kanal.id, b, "nur Text", "", Vec::new())
        .await
        .is_ok());
}

#[tokio::test]
async fn ohne_view_channel_bleibt_es_404_auch_mit_anhang() {
    // Die Reihenfolge in `verlangt` entscheidet: wer den Kanal nicht sehen
    // darf, bekommt `404` und nicht `403` auf `attach_files`. Sonst saehe
    // er am Fehler, dass der Kanal existiert — genau die Auskunft, gegen
    // die die Regel „404 statt 403" gebaut ist.
    let (chat, _) = chat();
    let a = nutzer(1);
    let b = nutzer(2);
    let (gilde, kanal) = gilde_mit_zweitem(&chat, a, b).await;
    chat.set_overwrite(
        kanal.id,
        a,
        OverwriteKind::Role,
        gilde.id,
        Permissions::NONE,
        Permissions::VIEW_CHANNEL.union(Permissions::ATTACH_FILES),
    )
    .await
    .unwrap();

    let err = chat
        .send_message(kanal.id, b, "seht mal", "", vec![anhang("bild.png")])
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 404, "{err}");
}

#[tokio::test]
async fn eine_abgewiesene_anfrage_legt_keine_datei_ab() {
    // Erst pruefen, dann annehmen — dieselbe Reihenfolge wie beim
    // Serverlogo und aus demselben Grund: umgekehrt koennte ein Fremder die
    // Tabelle `files` fuellen, obwohl er in diesen Kanal nie schreiben
    // darf, und aufgeraeumt wird nichts.
    let ((chat, _), dateien) = chat_mit_dateien();
    let a = nutzer(1);
    let b = nutzer(2);
    let (gilde, kanal) = gilde_mit_zweitem(&chat, a, b).await;
    chat.set_overwrite(
        kanal.id,
        a,
        OverwriteKind::Role,
        gilde.id,
        Permissions::NONE,
        Permissions::ATTACH_FILES,
    )
    .await
    .unwrap();

    chat.send_message(kanal.id, b, "", "", vec![anhang("bild.png")])
        .await
        .unwrap_err();
    assert!(
        dateien
            .by_key(&FileKey::from_content(&png()))
            .await
            .unwrap()
            .is_none(),
        "die Bytes duerfen nicht liegen bleiben"
    );

    // Und auch nicht die ersten zehn, wenn die elfte die Anfrage ablehnt:
    // die Zahl wird vor dem Ablegen geprueft.
    let viele: Vec<NewAttachment> = (0..=ATTACHMENTS_MAX)
        .map(|i| NewAttachment {
            filename: format!("bild{i}.png"),
            bytes: png_mit_groesse(16 + i),
        })
        .collect();
    chat.send_message(kanal.id, a, "", "", viele.clone())
        .await
        .unwrap_err();
    for neu in &viele {
        assert!(
            dateien
                .by_key(&FileKey::from_content(&neu.bytes))
                .await
                .unwrap()
                .is_none(),
            "{}",
            neu.filename
        );
    }
}

#[tokio::test]
async fn leerer_text_braucht_einen_anhang() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let kanal = eigener_kanal(&chat, a).await;

    // Mit Anhang: erlaubt. Ein Bild ohne Begleittext ist eine gueltige
    // Nachricht, und bis zu diesem Schritt war sie es nicht — die Pruefung
    // stand in `normalize_content`, wo nur der Text bekannt ist.
    let m = chat
        .send_message(kanal.id, a, "   ", "", vec![anhang("bild.png")])
        .await
        .unwrap();
    assert_eq!(m.content, "");
    assert_eq!(m.attachments.len(), 1);

    // Ohne beides: 400, und das Feld ist `content`.
    for text in ["", "   ", "\n\t "] {
        let err = chat
            .send_message(kanal.id, a, text, "", Vec::new())
            .await
            .unwrap_err();
        assert_eq!(err.status().as_u16(), 400, "{text:?}");
        assert_eq!(
            err.to_problem().field.as_deref(),
            Some("content"),
            "{text:?}"
        );
    }
}

#[tokio::test]
async fn mehr_als_zehn_anhaenge_werden_abgelehnt() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let kanal = eigener_kanal(&chat, a).await;

    let bauen = |n: usize| -> Vec<NewAttachment> {
        (0..n)
            .map(|i| NewAttachment {
                filename: format!("bild{i}.png"),
                // Verschiedene Groessen, also verschiedene Schluessel: mit
                // identischen Bytes waeren es zehn Anhaenge auf einer Zeile
                // in `files`, und der Test saehe nicht, ob die Zahl der
                // Anhaenge oder die der Dateien begrenzt wird.
                bytes: png_mit_groesse(16 + i),
            })
            .collect()
    };

    // Genau an der Grenze geht es noch.
    let m = chat
        .send_message(kanal.id, a, "", "", bauen(ATTACHMENTS_MAX))
        .await
        .unwrap();
    assert_eq!(m.attachments.len(), ATTACHMENTS_MAX);

    let err = chat
        .send_message(kanal.id, a, "", "", bauen(ATTACHMENTS_MAX + 1))
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 400, "{err}");
    assert_eq!(err.to_problem().field.as_deref(), Some("attachments"));
}

#[tokio::test]
async fn ein_unbrauchbarer_dateiname_wird_abgelehnt() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let kanal = eigener_kanal(&chat, a).await;

    for name in [
        // Leer: ein Anhang ohne Namen bekommt **nicht** seinen
        // Dateischluessel als Beschriftung. Ein 64-Zeichen-Hexwort saehe
        // wie ein Name aus und waere keiner.
        "",
        "   ",
        // Ein Pfad ist kein Name. Der Client schreibt ihn in ein
        // `download`-Attribut, und daraus macht ein Browser einen Pfad auf
        // der Platte des Lesers.
        "../etc/passwd",
        "ordner\\bild.png",
        "..",
        // U+202E dreht die Anzeige um: damit sieht `gpj.exe` wie `exe.jpg`
        // aus.
        "harmlos\u{202E}gpj.exe",
    ] {
        let err = chat
            .send_message(
                kanal.id,
                a,
                "hallo",
                "",
                vec![NewAttachment {
                    filename: name.to_owned(),
                    bytes: png(),
                }],
            )
            .await
            .unwrap_err();
        assert_eq!(err.status().as_u16(), 400, "{name:?}");
        assert_eq!(
            err.to_problem().field.as_deref(),
            Some("filename"),
            "{name:?}"
        );
    }
}

#[tokio::test]
async fn eine_zu_grosse_datei_und_eine_zu_grosse_anfrage_sind_413() {
    let (chat, _) = chat();
    let a = nutzer(1);
    let kanal = eigener_kanal(&chat, a).await;

    // Je Datei: die Grenze des Zwecks.
    let grenze = FilePurpose::Attachment.max_bytes();
    let err = chat
        .send_message(
            kanal.id,
            a,
            "",
            "",
            vec![NewAttachment {
                filename: "riesig.png".to_owned(),
                bytes: png_mit_groesse(grenze + 1),
            }],
        )
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 413, "{err}");

    // Je Anfrage: die Summe. Drei Dateien, jede unter ihrer eigenen Grenze,
    // zusammen darueber — das ist der Fall, den die Grenze je Datei nicht
    // faengt. Geprueft wird sie **vor** dem Ablegen, also kostet dieser
    // Test keine drei Hashes ueber 20 MiB.
    let summe: Vec<NewAttachment> = (0..3)
        .map(|i| NewAttachment {
            filename: format!("gross{i}.png"),
            bytes: png_mit_groesse(20 * 1024 * 1024 + i),
        })
        .collect();
    assert!(
        summe.iter().all(|an| an.bytes.len() <= grenze),
        "jede einzelne bleibt unter der Grenze je Datei"
    );
    let err = chat
        .send_message(kanal.id, a, "", "", summe)
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 413, "{err}");
}

#[tokio::test]
async fn in_einer_direktnachricht_darf_jeder_teilnehmer_anhaengen() {
    // `Permissions::OHNE_SERVER` traegt `ATTACH_FILES`, und das ist eine
    // Entscheidung: ein Kanal ohne Server hat keine Rollen, an denen eine
    // Rechnung ansetzen koennte, also gibt es dort nichts, was einem
    // Teilnehmer das Anhaengen nehmen koennte. Wer zu zweit schreibt, darf
    // ein Bild schicken.
    assert!(Permissions::OHNE_SERVER.contains(Permissions::ATTACH_FILES));

    let (chat, _, kanaele, _, _) = chat_mit_speichern();
    let a = nutzer(1);
    let b = nutzer(2);
    let kanal = dm(nutzer(900), &[a, b]);
    kanaele.insert(kanal.clone()).await.unwrap();

    let m = chat
        .send_message(kanal.id, b, "", "", vec![anhang("bild.png")])
        .await
        .unwrap();
    assert_eq!(m.attachments.len(), 1);
    assert_eq!(m.guild_id, None);

    // Und beide Teilnehmer kommen an die Adresse. Dass das hier mitgeprueft
    // wird, hat einen Grund: `attachment_access` geht durch `kanalzugang`,
    // und der beantwortet fuer einen Kanal ohne Server eine **andere**
    // Frage als fuer einen Server-Kanal — Teilnahme statt Mitgliedschaft
    // samt Rollen.
    let key = &m.attachments[0].file_key;
    chat.attachment_access(kanal.id, key, a).await.unwrap();
    chat.attachment_access(kanal.id, key, b).await.unwrap();

    // Ein Dritter nicht, und zwar mit 404: dass es diesen Kanal gibt, ist
    // selbst die Auskunft, die zurueckgehalten wird.
    let fehler = chat
        .attachment_access(kanal.id, key, nutzer(3))
        .await
        .unwrap_err();
    assert_eq!(fehler.status().as_u16(), 404, "{fehler}");
}

#[tokio::test]
async fn eine_adresse_gibt_es_nur_fuer_einen_anhang_dieses_kanals() {
    // Die Pruefung, die verhindert, dass die Route zu jedem beliebigen
    // Dateischluessel eine Adresse ausstellt. Weil der Schluessel der
    // Inhalt ist, kann sich jeder den Schluessel eines Bildes bilden, das
    // er anderswo gesehen hat.
    let (chat, _) = chat();
    let inhaber = nutzer(1);
    let gilde = chat
        .create_guild(inhaber, "Die Kraehen", "", None)
        .await
        .unwrap();
    let kanal = chat
        .create_channel(gilde.id, inhaber, ChannelKind::Text, &attrs("allgemein", 0))
        .await
        .unwrap();
    let zweiter = chat
        .create_channel(gilde.id, inhaber, ChannelKind::Text, &attrs("bilder", 1))
        .await
        .unwrap();

    let m = chat
        .send_message(kanal.id, inhaber, "", "", vec![anhang("bild.png")])
        .await
        .unwrap();
    let key = &m.attachments[0].file_key;

    chat.attachment_access(kanal.id, key, inhaber)
        .await
        .unwrap();

    // Derselbe Schluessel, derselbe Nutzer, ein Kanal, den er sehen darf —
    // und trotzdem 404, weil der Anhang dort nicht haengt.
    let fehler = chat
        .attachment_access(zweiter.id, key, inhaber)
        .await
        .unwrap_err();
    assert_eq!(fehler.status().as_u16(), 404, "{fehler}");
}
