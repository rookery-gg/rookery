//! Die Serververwaltung: Eigentum, Regeln, Auszeit, Kick, Sperren,
//! Einladungen.
//!
//! Zwei Haelften in einer Datei, und das ist Absicht. Zuerst die Pruefungen
//! des Modells — sie halten die **Grenzen** fest, an denen sich eine Route
//! ausrichtet, und sie brauchen dafuer keinen Dienst. Danach der Dienst
//! selbst: welches Recht welche Handlung bewacht, wer wen anfassen darf, und
//! was dabei hinausgeht.
//!
//! Sie stehen hier und nicht in `chat.rs`, weil es ein Thema ist und `chat.rs`
//! schon die Kanaele, Nachrichten und Rollen traegt. Was dort geblieben ist,
//! ist die **Tuer**: dass ein Gesperrter nicht hereinkommt und dass Regeln
//! eine Zustimmung verlangen, gehoert zu `join_guild` und damit zu den Tests
//! des Beitritts.

use std::collections::HashSet;
use std::sync::Arc;

use rookery_chat::model::{
    check_invite_code, check_invite_limits, check_timeout, invite_code, normalize_ban_reason,
    normalize_guild_rules, Invite, Page, BAN_REASON_MAX, GUILD_RULES_MAX, INVITE_CODE_LEN,
    INVITE_CODE_MAX, INVITE_MAX_AGE_MAX_S, INVITE_MAX_USES_MAX, TIMEOUT_MAX_MS,
};
use rookery_chat::store::{
    InviteStore, MemoryBanStore, MemoryChannelStore, MemoryGuildStore, MemoryInviteStore,
    MemoryMessageStore, MemoryOverwriteStore, MemoryRelationshipStore, MemoryRoleStore,
};
use rookery_chat::{
    Audience, ChannelAttrs, ChannelKind, Chat, Event, EventSink, Guild, Permissions,
    RecordedEvents, Role, Stores,
};
use rookery_files::{FileStore, Files, MemoryFileStore};
use rookery_id::{Generator, Snowflake};

fn id(n: u16) -> Snowflake {
    Snowflake::from_parts(1_767_225_600_000, 1, n).unwrap()
}

#[test]
fn serverregeln_werden_beschnitten_und_begrenzt() {
    assert_eq!(
        normalize_guild_rules("  Sei freundlich.  ").unwrap(),
        "Sei freundlich."
    );
    // Leer ist erlaubt und heisst „keine Regeln" — daran haengt in
    // `join_guild`, ob ueberhaupt eine Zustimmung verlangt wird.
    assert_eq!(normalize_guild_rules("   ").unwrap(), "");

    // Genau an der Grenze geht es noch, eines darueber nicht. Und gezaehlt
    // werden **Zeichen**, nicht Bytes: ein Text aus Umlauten waere sonst bei
    // der Haelfte zu Ende, und das waere eine Grenze, die niemand erklaeren
    // kann.
    assert_eq!(
        normalize_guild_rules(&"ä".repeat(GUILD_RULES_MAX))
            .unwrap()
            .chars()
            .count(),
        GUILD_RULES_MAX
    );
    let e = normalize_guild_rules(&"x".repeat(GUILD_RULES_MAX + 1)).unwrap_err();
    assert_eq!(e.status().as_u16(), 400, "{e}");

    // Unsichtbares wird abgewiesen und nicht entfernt: Regeln, die anders
    // aussehen als eingegeben, sind keine Regeln mehr.
    let e = normalize_guild_rules("Sei \u{202e}freundlich").unwrap_err();
    assert_eq!(e.status().as_u16(), 400, "{e}");
}

#[test]
fn ein_sperrgrund_darf_fehlen_aber_nicht_ausufern() {
    assert_eq!(normalize_ban_reason("  Spam  ").unwrap(), "Spam");
    // Keiner angegeben ist eine gueltige Angabe. Einen Grund zur Pflicht zu
    // machen ergibt „asdf".
    assert_eq!(normalize_ban_reason("").unwrap(), "");

    assert_eq!(
        normalize_ban_reason(&"ä".repeat(BAN_REASON_MAX))
            .unwrap()
            .chars()
            .count(),
        BAN_REASON_MAX
    );
    for roh in ["x".repeat(BAN_REASON_MAX + 1), "Spam\u{200b}".to_owned()] {
        let e = normalize_ban_reason(&roh).unwrap_err();
        assert_eq!(e.status().as_u16(), 400, "{e}");
    }
}

#[test]
fn eine_auszeit_liegt_in_der_zukunft_und_nicht_zu_weit() {
    let jetzt = 1_767_225_600_000;

    assert_eq!(check_timeout(jetzt + 1, jetzt).unwrap(), jetzt + 1);
    assert_eq!(
        check_timeout(jetzt + TIMEOUT_MAX_MS, jetzt).unwrap(),
        jetzt + TIMEOUT_MAX_MS
    );

    // Die Vergangenheit und das Jetzt werden **abgewiesen** und nicht als
    // „Auszeit aufheben" gelesen. Zwei Bedeutungen fuer einen Aufruf waeren
    // die Gelegenheit, mit einer falsch gerechneten Dauer versehentlich zu
    // entsperren.
    for bis in [0, jetzt - 1, jetzt] {
        let e = check_timeout(bis, jetzt).unwrap_err();
        assert_eq!(e.status().as_u16(), 400, "{bis}: {e}");
    }
    let e = check_timeout(jetzt + TIMEOUT_MAX_MS + 1, jetzt).unwrap_err();
    assert_eq!(e.status().as_u16(), 400, "{e}");
}

#[test]
fn ein_einladungscode_ist_kurz_lesbar_und_nicht_erratbar() {
    let code = invite_code().unwrap();
    assert_eq!(code.chars().count(), INVITE_CODE_LEN);
    // Was die Erzeugung ausgibt, muss die Pruefung annehmen — sonst waere
    // eine Einladung erzeugbar und nicht einloesbar.
    check_invite_code(&code).unwrap();

    // Die verwechselbaren Zeichen fehlen, und zwar in jedem Code: `l` neben
    // `1`, `O` neben `0`. Ein Code wird vorgelesen und abgetippt.
    //
    // Hundert Codes und nicht einer: bei acht Zeichen aus 32 trifft ein
    // einzelner Code ein bestimmtes Zeichen nur mit rund 22 Prozent, und ein
    // Alphabet, in das jemand ein `l` zurueckschreibt, soll hier auffallen
    // und nicht beim Support.
    let mut gesehen = HashSet::new();
    let mut codes = HashSet::new();
    for _ in 0..100 {
        let code = invite_code().unwrap();
        for c in code.chars() {
            assert!(
                c.is_ascii_lowercase() || c.is_ascii_digit(),
                "nur Kleinbuchstaben und Ziffern: {code}"
            );
            assert!(!"l1o0i".contains(c) || c == 'i', "verwechselbar: {code}");
            gesehen.insert(c);
        }
        codes.insert(code);
    }
    assert!(!gesehen.contains(&'l'));
    assert!(!gesehen.contains(&'o'));
    assert!(!gesehen.contains(&'0'));
    assert!(!gesehen.contains(&'1'));
    // Und die Codes wiederholen sich nicht: ein Zaehler oder eine Uhr an
    // dieser Stelle faellt hier auf, denn beide ergaeben Nachbarn.
    assert_eq!(codes.len(), 100, "zwei gleiche Codes aus 100 Zuegen");
}

#[test]
fn ein_fremder_code_kommt_nicht_bis_zur_abfrage() {
    // Die Pruefung steht **vor** der Datenbank: `code` kommt aus einem
    // URL-Segment, und ein langes Segment soll nicht zum
    // Primaerschluesselvergleich einer Tabelle werden.
    for roh in [
        String::new(),
        "x".repeat(INVITE_CODE_MAX + 1),
        "ABCDEFGH".to_owned(),
        "abcd efg".to_owned(),
        "abcd-efg".to_owned(),
        "abcdefgö".to_owned(),
        // Genau die Zeichen, die das Alphabet weglaesst: sie sind kein
        // gueltiger Code, auch wenn sie wie einer aussehen.
        "abcdefgl".to_owned(),
        "abcdefg0".to_owned(),
    ] {
        let e = check_invite_code(&roh).unwrap_err();
        assert_eq!(e.status().as_u16(), 400, "{roh:?}: {e}");
    }

    // Kuerzer als die Erzeugung ist in Ordnung: die Grenze der Pruefung ist
    // nicht die Laenge der Erzeugung, damit ein Code aus einer frueheren
    // Laenge einloesbar bleibt.
    check_invite_code("abcd").unwrap();
}

#[test]
fn die_grenzen_einer_einladung_fangen_den_zahlendreher() {
    check_invite_limits(0, 0).unwrap();
    check_invite_limits(INVITE_MAX_USES_MAX, INVITE_MAX_AGE_MAX_S).unwrap();

    for (uses, age) in [(INVITE_MAX_USES_MAX + 1, 0), (0, INVITE_MAX_AGE_MAX_S + 1)] {
        let e = check_invite_limits(uses, age).unwrap_err();
        assert_eq!(e.status().as_u16(), 400, "{uses}/{age}: {e}");
    }
}

#[test]
fn eine_einladung_gilt_bis_zur_grenze_und_nicht_darueber() {
    let jetzt = 1_767_225_600_000;
    let einladung = |max_uses: u32, uses: u32, expires_at_ms: Option<u64>| Invite {
        code: "abcdefgh".to_owned(),
        guild_id: id(3),
        inviter_id: id(7),
        max_uses,
        uses,
        expires_at_ms,
        created_at_ms: jetzt,
    };

    // `max_uses == 0` heisst unbegrenzt und nicht „null Mal". Das ist die
    // Lesart, die man falsch herum einbauen kann, und sie steht hier fest.
    assert!(einladung(0, 1_000_000, None).valid_at(jetzt));

    assert!(einladung(2, 1, None).valid_at(jetzt));
    assert!(!einladung(2, 2, None).valid_at(jetzt));

    // Der Ablauf ist der Augenblick, in dem sie **nicht** mehr gilt.
    assert!(einladung(0, 0, Some(jetzt + 1)).valid_at(jetzt));
    assert!(!einladung(0, 0, Some(jetzt)).valid_at(jetzt));
}

// ── Der Dienst: wer darf was, und was kommt dabei heraus ────────────────────

/// Ein Dienst mit frischem Speicher, dazu die Mitschrift seiner Ereignisse.
fn chat() -> (Chat, Arc<RecordedEvents>) {
    let (chat, events, _) = chat_mit_einladungen();
    (chat, events)
}

/// Derselbe Dienst, aber mit dem Einladungsspeicher in der Hand.
///
/// Den braucht genau eine Frage: was mit einer **abgelaufenen** Einladung
/// passiert. Es gibt keinen Weg, eine solche ueber den Dienst anzulegen —
/// [`Chat::create_invite`] rechnet den Ablauf aus der Systemuhr —, und 30
/// Tage zu warten ist keiner. Also wird die Zeile gelegt und der Lesepfad
/// geprueft; das ist dieselbe Entscheidung wie bei den Kanaelen ohne Server
/// in `chat.rs`.
fn chat_mit_einladungen() -> (Chat, Arc<RecordedEvents>, Arc<MemoryInviteStore>) {
    let events = Arc::new(RecordedEvents::new());
    let einladungen = Arc::new(MemoryInviteStore::new());
    let chat = Chat::new(
        Stores {
            guilds: Arc::new(MemoryGuildStore::new()),
            channels: Arc::new(MemoryChannelStore::new()),
            messages: Arc::new(MemoryMessageStore::new()),
            roles: Arc::new(MemoryRoleStore::new()),
            overwrites: Arc::new(MemoryOverwriteStore::new()),
            // Freundschaften spielen in dieser Datei keine Rolle; sie haben
            // ihre eigene, `freunde.rs`.
            relationships: Arc::new(MemoryRelationshipStore::new()),
            bans: Arc::new(MemoryBanStore::new()),
            invites: Arc::clone(&einladungen) as Arc<dyn InviteStore>,
        },
        Arc::new(Generator::new(5).unwrap()),
        Arc::clone(&events) as Arc<dyn EventSink>,
        Arc::new(Files::new(
            Arc::new(MemoryFileStore::new()) as Arc<dyn FileStore>
        )),
    );
    (chat, events, einladungen)
}

/// Legt eine Rolle an und gibt sie `wem` — immer vom Inhaber aus, der jedes
/// Recht hat und jede Position ueberragt. Tests ueber Rechte sollen nicht an
/// der Einrichtung scheitern.
async fn rolle_fuer(
    chat: &Chat,
    gilde: Snowflake,
    inhaber: Snowflake,
    wem: Snowflake,
    name: &str,
    rechte: Permissions,
    position: i32,
) -> Role {
    let rolle = chat
        .create_role(gilde, inhaber, name, 0, rechte, position)
        .await
        .unwrap();
    chat.assign_role(gilde, inhaber, wem, rolle.id)
        .await
        .unwrap();
    rolle
}

/// Ein Zeitpunkt, bis zu dem eine Auszeit laeuft: die Obergrenze, vom
/// jetzigen Augenblick an.
///
/// Die Systemuhr und nicht ein fester Wert, weil [`check_timeout`] gegen
/// genau sie prueft — `u64::MAX / 2` liegt zwar weit in der Zukunft, aber
/// eben auch weit hinter der Grenze. Die Obergrenze und nicht eine Minute,
/// damit der Test nicht an seiner eigenen Laufzeit haengt.
fn auszeit_bis() -> u64 {
    let jetzt = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    u64::try_from(jetzt).unwrap() + TIMEOUT_MAX_MS
}

/// Ein Textkanal, in dem geschrieben werden kann.
async fn kanal(chat: &Chat, gilde: Snowflake, inhaber: Snowflake) -> Snowflake {
    chat.create_channel(
        gilde,
        inhaber,
        ChannelKind::Text,
        &ChannelAttrs {
            name: "allgemein",
            topic: "",
            position: 0,
            parent_id: None,
        },
    )
    .await
    .unwrap()
    .id
}

/// Ein Server mit dem Inhaber `a` und dem Mitglied `b`, Puffer geleert.
async fn server_mit_zwei(chat: &Chat, events: &RecordedEvents) -> (Snowflake, Snowflake, Guild) {
    let a = id(1);
    let b = id(2);
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();
    chat.join_guild(gilde.id, b, false).await.unwrap();
    while events.next().is_some() {}
    (a, b, gilde)
}

#[tokio::test]
async fn den_server_uebergibt_nur_der_inhaber_und_nur_an_ein_mitglied() {
    let (chat, events) = chat();
    let (a, b, gilde) = server_mit_zwei(&chat, &events).await;

    // Ein Administrator reicht **nicht**: wer den Server verschenken darf,
    // kann jeden Verwalter aussperren, und darum gibt es dafuer kein Bit.
    rolle_fuer(
        &chat,
        gilde.id,
        a,
        b,
        "Admin",
        Permissions::ADMINISTRATOR,
        5,
    )
    .await;
    while events.next().is_some() {}
    let err = chat.transfer_ownership(gilde.id, b, b).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");

    // Ein Nichtmitglied bekommt 404 und nicht 403: aus der Antwort soll es
    // nicht ablesen koennen, dass es den Server gibt.
    let err = chat
        .transfer_ownership(gilde.id, id(9), b)
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 404, "{err}");

    // Ein Ziel, das nicht Mitglied ist, waere ein Server, den niemand mehr
    // verwalten kann: die Umgehung in `effective` greift fuer ihn, aber jeder
    // Lesepfad davor verlangt Mitgliedschaft.
    let err = chat
        .transfer_ownership(gilde.id, a, id(9))
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 404, "{err}");

    // Sich selbst nennen ist ein Zahlendreher und kein Leerlauf.
    let err = chat.transfer_ownership(gilde.id, a, a).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 400, "{err}");
    assert!(events.is_empty(), "nichts davon verteilt etwas");

    let neu = chat.transfer_ownership(gilde.id, a, b).await.unwrap();
    assert_eq!(neu.owner_id, b);

    // Der alte Inhaber bleibt **Mitglied** und verliert nur die Umgehung aus
    // Schritt 1 der Rechnung. Wer abgibt, bleibt oft da.
    assert!(chat.guild(gilde.id, a).await.is_ok());
    assert!(!chat
        .permissions(gilde.id, a)
        .await
        .unwrap()
        .contains(Permissions::MANAGE_GUILD));

    let umschlag = events.next().unwrap();
    assert_eq!(umschlag.audience, Audience::Guild(gilde.id));
    assert_eq!(umschlag.event, Event::GuildUpdate(neu));
    assert!(events.is_empty(), "kein eigenes Ereignis fuer den Inhaber");

    // Und jetzt kann er gehen: bis zur Uebergabe war er in seinem eigenen
    // Server gefangen.
    assert!(chat.leave_guild(gilde.id, a).await.is_ok());
}

#[tokio::test]
async fn serverregeln_setzt_wer_den_server_verwaltet() {
    let (chat, events) = chat();
    let (a, b, gilde) = server_mit_zwei(&chat, &events).await;

    let err = chat
        .set_guild_rules(gilde.id, b, "Sei freundlich.")
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");
    assert_eq!(
        chat.set_guild_rules(gilde.id, id(9), "x")
            .await
            .unwrap_err()
            .status()
            .as_u16(),
        404,
        "ein Nichtmitglied erfaehrt nicht, dass es den Server gibt"
    );

    let mit = chat
        .set_guild_rules(gilde.id, a, "  Sei freundlich.  ")
        .await
        .unwrap();
    assert_eq!(
        mit.rules, "Sei freundlich.",
        "beschnitten wird hier, einmal"
    );
    assert_eq!(
        events.next().unwrap().event,
        Event::GuildUpdate(mit.clone()),
        "die ganze Gilde und kein eigenes Regel-Ereignis"
    );

    // Gesetzte Regeln wirken auf den **Beitritt** und auf nichts sonst: von
    // `b`, der schon drin ist, verlangt sie niemand.
    assert!(chat.guild(gilde.id, b).await.is_ok());
    let err = chat.join_guild(gilde.id, id(3), false).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 400, "{err}");

    // `MANAGE_GUILD` reicht, ein Inhaber muss es nicht sein — und der
    // Leerstring schafft die Regeln wieder ab.
    rolle_fuer(
        &chat,
        gilde.id,
        a,
        b,
        "Verwaltung",
        Permissions::MANAGE_GUILD,
        5,
    )
    .await;
    let ohne = chat.set_guild_rules(gilde.id, b, "   ").await.unwrap();
    assert_eq!(ohne.rules, "");
    assert!(chat.join_guild(gilde.id, id(4), false).await.is_ok());
}

#[tokio::test]
async fn ein_kick_braucht_das_recht_den_rang_und_ein_anderes_ziel() {
    let (chat, events) = chat();
    let (a, b, gilde) = server_mit_zwei(&chat, &events).await;
    let c = id(3);
    chat.join_guild(gilde.id, c, false).await.unwrap();
    while events.next().is_some() {}

    // Ohne Recht: 403. Er ist Mitglied und weiss, dass es den Server gibt —
    // ein 404 waere hier eine Luege, die beim Suchen des Fehlers kostet.
    let err = chat.kick_member(gilde.id, b, c).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");

    rolle_fuer(
        &chat,
        gilde.id,
        a,
        b,
        "Moderation",
        Permissions::KICK_MEMBERS,
        5,
    )
    .await;
    while events.next().is_some() {}

    // Gegen den Inhaber reicht niemand, auch kein Administrator — das faellt
    // mit `Rank::outranks` heraus und braucht keine zweite Pruefung.
    let err = chat.kick_member(gilde.id, b, a).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");

    // Sich selbst nicht: „verlassen" hat seinen eigenen Weg.
    let err = chat.kick_member(gilde.id, b, b).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 400, "{err}");

    // Ein Ziel, das nicht Mitglied ist: 404 auf das Mitglied. Ohne die
    // Pruefung gelaenge der Rangvergleich (ein Nichtmitglied hat keine
    // Rollen) und der Kick waere ein Erfolg ohne Wirkung.
    let err = chat.kick_member(gilde.id, b, id(9)).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 404, "{err}");
    assert!(events.is_empty(), "nichts davon verteilt etwas");

    chat.kick_member(gilde.id, b, c).await.unwrap();
    assert_eq!(
        chat.guild(gilde.id, c).await.unwrap_err().status().as_u16(),
        404
    );

    // Zwei Umschlaege: die Gilde fuer ihre Mitgliederliste, der Gekickte
    // fuer seine Serverliste — das Gilden-Subject hoert er gleich nicht mehr.
    let erwartet = Event::MemberRemove {
        guild_id: gilde.id,
        user_id: c,
    };
    let an_gilde = events.next().unwrap();
    assert_eq!(an_gilde.audience, Audience::Guild(gilde.id));
    assert_eq!(an_gilde.event, erwartet);
    let an_nutzer = events.next().unwrap();
    assert_eq!(an_nutzer.audience, Audience::User(c));
    assert_eq!(an_nutzer.event, erwartet);
    assert!(events.is_empty());

    // Ein Kick ist **keine** Sperre: der Gekickte kommt wieder herein. Wer
    // das nicht will, sperrt.
    assert!(chat.join_guild(gilde.id, c, false).await.is_ok());
}

#[tokio::test]
async fn ein_timeout_nimmt_das_schreiben_und_zwar_auf_dem_schreibpfad() {
    // Der Kern des ganzen Schritts: der Entzug steht in `effective`, und
    // `effective` liegt auf jedem Schreibpfad. Darum wird hier `send_message`
    // geprueft und nicht nur `permissions` — eine Pruefung, die bloss in der
    // Rechnung steht, ist noch kein Beweis, dass der Schreibpfad sie liest.
    let (chat, events) = chat();
    let (a, b, gilde) = server_mit_zwei(&chat, &events).await;
    let k = kanal(&chat, gilde.id, a).await;
    while events.next().is_some() {}
    assert!(chat
        .send_message(k, b, "hallo", "", Vec::new())
        .await
        .is_ok());

    let weit = auszeit_bis();
    let member = chat.timeout_member(gilde.id, a, b, weit).await.unwrap();
    assert_eq!(member.timeout_until_ms, Some(weit));
    while let Some(umschlag) = events.next() {
        if umschlag.event == Event::MemberUpdate(member.clone()) {
            assert_eq!(umschlag.audience, Audience::Guild(gilde.id));
            break;
        }
    }

    let err = chat
        .send_message(k, b, "trotzdem", "", Vec::new())
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");

    // Lesen bleibt: ein Timeout ist keine Verbannung, und wer nichts mehr
    // sehen darf, kann auch nicht nachlesen, worum es ging.
    assert!(chat.messages(k, b, Page::newest(10)).await.is_ok());
    assert!(chat
        .permissions(gilde.id, b)
        .await
        .unwrap()
        .contains(Permissions::VIEW_CHANNEL));

    // Aufheben ist ein eigener Weg und nicht ein Zeitpunkt in der
    // Vergangenheit — `check_timeout` weist den ab, damit eine falsch
    // gerechnete Dauer nicht versehentlich entsperrt.
    let err = chat.timeout_member(gilde.id, a, b, 1).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 400, "{err}");
    let frei = chat.clear_timeout(gilde.id, a, b).await.unwrap();
    assert_eq!(frei.timeout_until_ms, None);
    assert!(chat
        .send_message(k, b, "wieder da", "", Vec::new())
        .await
        .is_ok());

    // Und aufheben, wo keiner laeuft, ist kein Fehler.
    assert!(chat.clear_timeout(gilde.id, a, b).await.is_ok());
}

#[tokio::test]
async fn ein_stummgestellter_moderator_gibt_sich_nicht_selbst_frei() {
    // Die Pruefung „nicht gegen sich selbst" ist beim Timeout nicht bloss
    // sinnvoll, sondern noetig: `TIMEOUT_ENTZIEHT` enthaelt `KICK_MEMBERS`
    // nicht, also hat ein stummgestellter Moderator das Recht, mit dem er
    // sich befreien koennte, noch in der Hand.
    let (chat, events) = chat();
    let (a, b, gilde) = server_mit_zwei(&chat, &events).await;
    rolle_fuer(
        &chat,
        gilde.id,
        a,
        b,
        "Moderation",
        Permissions::KICK_MEMBERS,
        5,
    )
    .await;
    chat.timeout_member(gilde.id, a, b, auszeit_bis())
        .await
        .unwrap();

    let err = chat.clear_timeout(gilde.id, b, b).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 400, "{err}");
    assert_eq!(
        chat.timeout_member(gilde.id, b, b, auszeit_bis())
            .await
            .unwrap_err()
            .status()
            .as_u16(),
        400,
        "und sich selbst stummstellen genauso wenig"
    );

    // Den Inhaber erreicht ein Timeout gar nicht: `Rank` laesst niemanden an
    // ihn heran, und selbst gesetzt wuerde er in `effective` nicht wirken.
    let err = chat
        .timeout_member(gilde.id, b, a, auszeit_bis())
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");
}

#[tokio::test]
async fn eine_sperre_entfernt_das_mitglied_und_haelt_es_draussen() {
    let (chat, events) = chat();
    let (a, b, gilde) = server_mit_zwei(&chat, &events).await;

    // `BAN_MEMBERS` und nicht `KICK_MEMBERS`: zwei Rechte, weil es zwei
    // Zusagen sind — ein Kick ist umkehrbar, eine Sperre nur durch jemanden
    // mit demselben Recht.
    rolle_fuer(
        &chat,
        gilde.id,
        a,
        b,
        "Moderation",
        Permissions::KICK_MEMBERS,
        5,
    )
    .await;
    let c = id(3);
    chat.join_guild(gilde.id, c, false).await.unwrap();
    while events.next().is_some() {}
    let err = chat.ban_member(gilde.id, b, c, "Spam").await.unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");
    assert_eq!(
        chat.bans(gilde.id, b).await.unwrap_err().status().as_u16(),
        403,
        "und die Liste liest nur, wer sie auch setzen darf"
    );

    let ban = chat.ban_member(gilde.id, a, c, "  Spam  ").await.unwrap();
    assert_eq!(ban.reason, "Spam");
    assert_eq!(ban.banned_by, a, "der einzige Ort, der den Urheber behaelt");

    // Entfernt, verteilt — und draussen bleibt er: der Beitritt sagt 404 auf
    // den Server, nicht 403. Fuer einen Gesperrten gibt es ihn nicht.
    assert_eq!(
        chat.guild(gilde.id, c).await.unwrap_err().status().as_u16(),
        404
    );
    let erwartet = Event::MemberRemove {
        guild_id: gilde.id,
        user_id: c,
    };
    assert_eq!(events.next().unwrap().event, erwartet);
    assert_eq!(events.next().unwrap().audience, Audience::User(c));
    assert!(events.is_empty(), "kein Ereignis fuer die Sperre selbst");
    assert_eq!(
        chat.join_guild(gilde.id, c, false)
            .await
            .unwrap_err()
            .status()
            .as_u16(),
        404
    );

    assert_eq!(chat.bans(gilde.id, a).await.unwrap(), vec![ban]);

    // Entsperren ist idempotent: zweimal ist kein Fehler, und ein 404 waere
    // ein Orakel darueber, wer einmal gesperrt war.
    chat.unban_member(gilde.id, a, c).await.unwrap();
    chat.unban_member(gilde.id, a, c).await.unwrap();
    chat.unban_member(gilde.id, a, id(9)).await.unwrap();
    assert!(chat.bans(gilde.id, a).await.unwrap().is_empty());
    assert!(chat.join_guild(gilde.id, c, false).await.is_ok());

    // Sich selbst sperren ist die Tuer, die man hinter sich zuschlaegt.
    let err = chat.ban_member(gilde.id, a, a, "").await.unwrap_err();
    assert_eq!(err.status().as_u16(), 400, "{err}");
    // Und gegen den Inhaber reicht auch ein Administrator nicht.
    rolle_fuer(
        &chat,
        gilde.id,
        a,
        c,
        "Admin",
        Permissions::ADMINISTRATOR,
        9,
    )
    .await;
    let err = chat.ban_member(gilde.id, c, a, "").await.unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");
}

#[tokio::test]
async fn eine_vorsperre_braucht_kein_mitglied() {
    // Erlaubt, und zwar als der Fall, auf den eine Ban-Liste an der
    // Nutzer-ID ausgelegt ist: wer weiss, dass jemand kommen wird, soll ihn
    // eintragen koennen, statt auf seinen Beitritt zu warten. Dann gibt es
    // keinen Rang zu vergleichen und keine Zeile, die aus einer
    // Mitgliederliste verschwindet.
    let (chat, events) = chat();
    let a = id(1);
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();
    while events.next().is_some() {}

    let ban = chat
        .ban_member(gilde.id, a, id(7), "kommt mit Werbung")
        .await
        .unwrap();
    assert_eq!(ban.user_id, id(7));
    assert!(
        events.is_empty(),
        "kein MemberRemove fuer eine Mitgliedschaft, die es nie gab"
    );
    assert_eq!(chat.bans(gilde.id, a).await.unwrap(), vec![ban]);
    assert_eq!(
        chat.join_guild(gilde.id, id(7), false)
            .await
            .unwrap_err()
            .status()
            .as_u16(),
        404
    );
}

#[tokio::test]
async fn eine_einladung_fuehrt_hinein_und_zaehlt_genau_einmal() {
    let (chat, events) = chat();
    let (a, b, gilde) = server_mit_zwei(&chat, &events).await;

    // `MANAGE_GUILD`: wer einen Link ausgeben darf, entscheidet, wer
    // hereinkommt — dieselbe Gewalt, mit der man den Server umbenennt.
    let err = chat.create_invite(gilde.id, b, 0, 0).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");
    assert_eq!(
        chat.invites(gilde.id, b)
            .await
            .unwrap_err()
            .status()
            .as_u16(),
        403
    );

    let err = chat
        .create_invite(gilde.id, a, INVITE_MAX_USES_MAX + 1, 0)
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 400, "{err}");

    let einladung = chat.create_invite(gilde.id, a, 1, 0).await.unwrap();
    assert_eq!(einladung.uses, 0);
    assert_eq!(einladung.max_uses, 1);
    assert_eq!(
        einladung.expires_at_ms, None,
        "max_age_s == 0 heisst: laeuft nie ab"
    );
    check_invite_code(&einladung.code).unwrap();
    assert!(events.is_empty(), "eine Einladung verteilt nichts");

    let c = id(3);
    let (server, mitglied) = chat.redeem_invite(&einladung.code, c, false).await.unwrap();
    assert_eq!(server.id, gilde.id);
    assert_eq!(mitglied.user_id, c);
    assert_eq!(chat.invites(gilde.id, a).await.unwrap()[0].uses, 1);

    // Zwei Ereignisse, und sie sagen Verschiedenes: dem Beitretenden „hier
    // ist ein neuer Server", der Gilde „hier ist ein neues Mitglied".
    let an_nutzer = events.next().unwrap();
    assert_eq!(an_nutzer.audience, Audience::User(c));
    assert_eq!(an_nutzer.event, Event::GuildCreate(server));
    let an_gilde = events.next().unwrap();
    assert_eq!(an_gilde.audience, Audience::Guild(gilde.id));
    assert_eq!(an_gilde.event, Event::MemberAdd(mitglied));
    assert!(events.is_empty());

    // Der zweite Klick auf denselben Link verbraucht **nichts**: wer schon
    // drin ist, hat nichts getan. Und er bekommt auch keinen Fehler, obwohl
    // der Link mit dieser einen Verwendung jetzt aufgebraucht ist — darum
    // steht die Mitgliedschaftsfrage vor der Gueltigkeitspruefung.
    assert!(chat.redeem_invite(&einladung.code, c, false).await.is_ok());
    assert_eq!(chat.invites(gilde.id, a).await.unwrap()[0].uses, 1);
    assert!(events.is_empty());

    // Aufgebraucht ist aufgebraucht — und die Zeile bleibt stehen, damit ein
    // Verwalter sieht, dass sein Link benutzt wurde.
    let err = chat
        .redeem_invite(&einladung.code, id(4), false)
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 404, "{err}");
    assert_eq!(chat.invites(gilde.id, a).await.unwrap().len(), 1);
}

#[tokio::test]
async fn ohne_regelannahme_verbrennt_keine_verwendung() {
    // Die Reihenfolge, die den Unterschied macht: `join_guild` **vor**
    // `consume`. Umgekehrt verlore eine abgelehnte Regelannahme eine
    // Verwendung, und ein Link mit genau einer brennte durch, ohne dass
    // jemand beigetreten ist.
    let (chat, events) = chat();
    let (a, _, gilde) = server_mit_zwei(&chat, &events).await;
    chat.set_guild_rules(gilde.id, a, "Sei freundlich.")
        .await
        .unwrap();
    let einladung = chat.create_invite(gilde.id, a, 1, 0).await.unwrap();
    while events.next().is_some() {}
    let c = id(3);

    let err = chat
        .redeem_invite(&einladung.code, c, false)
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 400, "{err}");
    assert_eq!(
        chat.invites(gilde.id, a).await.unwrap()[0].uses,
        0,
        "der Link ist unberuehrt"
    );
    assert!(events.is_empty());

    assert!(chat.redeem_invite(&einladung.code, c, true).await.is_ok());
    assert_eq!(chat.invites(gilde.id, a).await.unwrap()[0].uses, 1);
}

#[tokio::test]
async fn die_vorschau_zeigt_nur_was_ein_fremder_sehen_darf() {
    let (chat, events, einladungen) = chat_mit_einladungen();
    let a = id(1);
    let gilde = chat
        .create_guild(a, "Die Kraehen", "Ein Nest", None)
        .await
        .unwrap();
    chat.set_guild_rules(gilde.id, a, "Sei freundlich.")
        .await
        .unwrap();
    let einladung = chat.create_invite(gilde.id, a, 0, 0).await.unwrap();
    while events.next().is_some() {}
    let b = id(2);

    let vorschau = chat.invite_preview(&einladung.code, b).await.unwrap();
    assert_eq!(vorschau.guild_id, gilde.id);
    assert_eq!(vorschau.name, "Die Kraehen");
    assert_eq!(vorschau.description, "Ein Nest");
    assert_eq!(vorschau.icon, None);
    // Die Regeln gehoeren in die Vorschau und nicht hinter den Beitritt:
    // eine Zustimmung zu einem Text, den man nicht lesen kann, ist keine.
    assert_eq!(vorschau.rules, "Sei freundlich.");
    assert_eq!(vorschau.invite, einladung);

    // Ein Code, der kein Code sein kann, kommt nicht bis zur Abfrage.
    for roh in ["ABCDEFGH", "abcd efgh", ""] {
        let err = chat.invite_preview(roh, b).await.unwrap_err();
        assert_eq!(err.status().as_u16(), 400, "{roh:?}: {err}");
    }
    // Und einen, den es nicht gibt, von einem, den es gab, soll niemand
    // unterscheiden koennen.
    let err = chat.invite_preview("abcdefgh", b).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 404, "{err}");

    // Eine abgelaufene Einladung ist so gut wie keine — 404 auf beiden
    // Wegen, Vorschau wie Beitritt.
    einladungen
        .insert(Invite {
            code: "abcdefgh".to_owned(),
            guild_id: gilde.id,
            inviter_id: a,
            max_uses: 0,
            uses: 0,
            expires_at_ms: Some(1),
            created_at_ms: 1,
        })
        .await
        .unwrap();
    assert_eq!(
        chat.invite_preview("abcdefgh", b)
            .await
            .unwrap_err()
            .status()
            .as_u16(),
        404
    );
    assert_eq!(
        chat.redeem_invite("abcdefgh", b, true)
            .await
            .unwrap_err()
            .status()
            .as_u16(),
        404
    );

    // Ein Gesperrter bekommt 404 auf die **Einladung**: fuer ihn gibt es
    // diesen Server nicht, und das muss auf beiden Wegen so sein — eine
    // Vorschau mit Name und Regeln haette die Entscheidung in `join_guild`
    // umsonst gemacht.
    chat.ban_member(gilde.id, a, b, "Spam").await.unwrap();
    let err = chat.invite_preview(&einladung.code, b).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 404, "{err}");
}

#[tokio::test]
async fn eine_widerrufene_einladung_fuehrt_nirgendwohin() {
    let (chat, events) = chat();
    let (a, b, gilde) = server_mit_zwei(&chat, &events).await;
    let einladung = chat.create_invite(gilde.id, a, 0, 0).await.unwrap();
    while events.next().is_some() {}

    // Ein Mitglied ohne das Recht bekommt 403 — es kennt den Server ohnehin.
    let err = chat.revoke_invite(&einladung.code, b).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 403, "{err}");

    // Ein Fremder bekommt 404 auf die **Einladung** und nicht auf den
    // Server: aus der Antwort soll er nicht ablesen, wohin der Code fuehrt.
    let err = chat
        .revoke_invite(&einladung.code, id(9))
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 404, "{err}");

    chat.revoke_invite(&einladung.code, a).await.unwrap();
    assert!(chat.invites(gilde.id, a).await.unwrap().is_empty());
    assert_eq!(
        chat.redeem_invite(&einladung.code, id(3), false)
            .await
            .unwrap_err()
            .status()
            .as_u16(),
        404,
        "widerrufen heisst geloescht, anders als aufgebraucht"
    );
    assert!(events.is_empty(), "ein Widerruf verteilt nichts");
}
