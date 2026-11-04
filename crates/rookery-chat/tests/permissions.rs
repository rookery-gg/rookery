//! Das Rechte-Bitfeld und die Testmatrix seiner Auswertung.
//!
//! Zwei Teile. Zuerst, was [`Permissions`] selbst zusagt: die Bits, ihre
//! Namen und die Form in JSON. Danach, ab dem Trennstrich, **die
//! Testmatrix** — `@everyone` gegen Rolle gegen Kanal-Ueberschreibung gegen
//! Nutzer-Ueberschreibung, mit erlaubt/verboten/nicht gesetzt als drei
//! Zustaenden und nicht als zwei. Sie ist der eigentliche Grund, warum diese
//! Datei existiert: [`rookery_chat::effective`] ist die einzige Stelle, an
//! der ein Recht entsteht, und eine solche Stelle wird nicht durch Hinsehen
//! richtig.
//!
//! Die Matrix braucht keinen Speicher und kein `async`, weil die Auswertung
//! rein ist: wer sie aufruft, sammelt vorher ein, was sie braucht. Die
//! Pruefungen **im Dienst** — 404 ohne `VIEW_CHANNEL`, 403 ohne das
//! verlangte Recht, Hierarchie bei der Zuweisung — gehoeren nach
//! `tests/chat.rs` und stehen dort noch nicht: [`rookery_chat::Chat`] benutzt
//! die Auswertung noch nicht.

use rookery_chat::{
    effective, Overwrite, OverwriteKind, PermissionContext, Permissions, Rank, Role, Viewpoint,
};
use rookery_id::Snowflake;

#[test]
fn die_bits_sind_drahtkodierung_und_stehen_fest() {
    // Diese Zahlen aendern sich nie. Steht hier eine andere, hat jemand ein
    // Bit verschoben, und jede gespeicherte Rechtemenge bedeutet ab dann
    // etwas anderes.
    assert_eq!(Permissions::MANAGE_GUILD.bits(), 1);
    assert_eq!(Permissions::MANAGE_ROLES.bits(), 2);
    assert_eq!(Permissions::MANAGE_CHANNELS.bits(), 4);
    assert_eq!(Permissions::KICK_MEMBERS.bits(), 8);
    assert_eq!(Permissions::BAN_MEMBERS.bits(), 16);
    assert_eq!(Permissions::VIEW_CHANNEL.bits(), 32);
    assert_eq!(Permissions::SEND_MESSAGES.bits(), 64);
    assert_eq!(Permissions::MANAGE_MESSAGES.bits(), 128);
    assert_eq!(Permissions::ATTACH_FILES.bits(), 256);
    assert_eq!(Permissions::EMBED_LINKS.bits(), 512);
    assert_eq!(Permissions::ADD_REACTIONS.bits(), 1024);
    assert_eq!(Permissions::SPEAK.bits(), 2048);
    assert_eq!(Permissions::VIDEO.bits(), 4096);
    assert_eq!(Permissions::SCREENSHARE.bits(), 8192);
    assert_eq!(Permissions::MOVE_MEMBERS.bits(), 16384);
    assert_eq!(Permissions::MUTE_MEMBERS.bits(), 32768);
    assert_eq!(Permissions::PRIORITY_SPEAKER.bits(), 65536);
    assert_eq!(Permissions::ADMINISTRATOR.bits(), 131072);

    // 16224 steht genauso in migrations/0007_rollen.sql, weil SQL diesen Typ
    // nicht kennt. Laeuft das auseinander, bekommen bestehende und neue
    // Server verschiedene Vorgaben.
    assert_eq!(Permissions::EVERYONE_DEFAULT.bits(), 16224);
    assert_eq!(Permissions::ALL.bits(), (1 << 18) - 1);
    assert_eq!(Permissions::NONE.bits(), 0);
    assert_eq!(Permissions::default(), Permissions::NONE);
}

#[test]
fn all_ist_genau_die_bekannten_bits() {
    let aus_namen = Permissions::all_named()
        .iter()
        .fold(Permissions::NONE, |menge, (_, bit)| menge.union(*bit));
    assert_eq!(aus_namen, Permissions::ALL);
    assert_eq!(Permissions::all_named().len(), 18);

    // Jedes Bit genau einmal: zwei Namen auf demselben Bit waeren zwei
    // Schalter, die sich gegenseitig umlegen.
    for (i, (_, bit)) in Permissions::all_named().iter().enumerate() {
        assert_eq!(bit.bits(), 1 << i, "Bit {i} sitzt nicht an seiner Stelle");
    }
}

#[test]
fn unbekannte_bits_fallen_beim_lesen_weg() {
    // Bit 18 kennt diese Fassung nicht. Ein Recht, das sie nicht pruefen
    // kann, darf sie nicht weitergeben.
    let fremd = Permissions::from_bits_truncate((1 << 18) | Permissions::SPEAK.bits());
    assert_eq!(fremd, Permissions::SPEAK);
    assert_eq!(
        Permissions::from_bits_truncate(u64::MAX),
        Permissions::ALL,
        "auch alles auf einmal wird beschnitten"
    );
}

#[test]
fn die_mengenoperationen() {
    let a = Permissions::SEND_MESSAGES.union(Permissions::VIEW_CHANNEL);
    let b = Permissions::VIEW_CHANNEL.union(Permissions::BAN_MEMBERS);

    assert!(a.contains(Permissions::VIEW_CHANNEL));
    assert!(!a.contains(Permissions::BAN_MEMBERS));
    assert!(
        a.contains(Permissions::NONE),
        "die leere Menge ist in jeder enthalten"
    );
    assert!(
        !a.contains(a.union(Permissions::ADMINISTRATOR)),
        "contains prueft alle Bits, nicht irgendeines"
    );

    assert_eq!(a.intersection(b), Permissions::VIEW_CHANNEL);
    assert_eq!(a.difference(b), Permissions::SEND_MESSAGES);
    assert_eq!(a | b, a.union(b));
    assert_eq!(a & b, a.intersection(b));

    let mut c = a;
    c |= Permissions::ADMINISTRATOR;
    assert!(c.contains(Permissions::ADMINISTRATOR));
    c &= a;
    assert_eq!(c, a);

    assert!(Permissions::NONE.is_empty());
    assert!(!a.is_empty());

    // Die Negation bleibt innerhalb der bekannten Bits.
    assert_eq!(!Permissions::NONE, Permissions::ALL);
    assert_eq!(!Permissions::ALL, Permissions::NONE);
    assert_eq!((!a).union(a), Permissions::ALL);
}

#[test]
fn namen_und_bits_sind_zueinander_invers() {
    let menge = Permissions::EVERYONE_DEFAULT;
    let namen = menge.names();
    assert_eq!(
        namen,
        vec![
            "view_channel",
            "send_messages",
            "attach_files",
            "embed_links",
            "add_reactions",
            "speak",
            "video",
            "screenshare",
        ],
        "in Bitreihenfolge, nicht in der Reihenfolge der Konstanten"
    );
    assert_eq!(Permissions::from_names(namen).unwrap(), menge);

    assert!(Permissions::NONE.names().is_empty());
    assert_eq!(
        Permissions::from_names(Vec::<String>::new()).unwrap(),
        Permissions::NONE
    );
    assert_eq!(
        Permissions::from_names(Permissions::ALL.names()).unwrap(),
        Permissions::ALL
    );

    // Doppelt genannt ist nicht doppelt gesetzt.
    assert_eq!(
        Permissions::from_names(["speak", "speak"]).unwrap(),
        Permissions::SPEAK
    );
}

#[test]
fn ein_unbekannter_name_ist_ein_fehler_und_kein_stilles_nichts() {
    let err = Permissions::from_names(["manage_role"]).unwrap_err();
    assert_eq!(err.status().as_u16(), 400, "{err}");
    assert!(
        err.to_string().contains("manage_role"),
        "die Meldung muss sagen, welcher Name nicht passt: {err}"
    );
}

#[test]
fn in_json_ein_dezimalstring_und_nie_eine_zahl() {
    let menge = Permissions::EVERYONE_DEFAULT;
    assert_eq!(serde_json::to_string(&menge).unwrap(), "\"16224\"");
    assert_eq!(menge.to_string(), "16224", "Display ist dieselbe Zahl");

    assert_eq!(
        serde_json::from_str::<Permissions>("\"16224\"").unwrap(),
        menge
    );

    // Eine Zahl wird abgelehnt. Ein Client, der eine schickt, hat die Regel
    // nicht gelesen, und ein 400 ist die ehrlichere Antwort als ein Wert,
    // der ab 2^53 falsch ist.
    let err = serde_json::from_str::<Permissions>("16224").unwrap_err();
    assert!(
        err.to_string().contains("invalid type"),
        "eine JSON-Zahl muss ein Typfehler sein: {err}"
    );

    // Was keine Zahl ist, ist auch keine Rechtemenge.
    assert!(serde_json::from_str::<Permissions>("\"viele\"").is_err());

    // Ein unbekanntes Bit ist dagegen kein Fehler, sondern faellt weg.
    assert_eq!(
        serde_json::from_str::<Permissions>("\"262144\"").unwrap(),
        Permissions::NONE
    );
}

#[test]
fn debug_zeigt_zahl_und_namen() {
    // Nicht Kosmetik: `Permissions(16224)` in einer fehlgeschlagenen
    // Behauptung sagt niemandem, welches Recht fehlte.
    let text = format!("{:?}", Permissions::MANAGE_ROLES.union(Permissions::SPEAK));
    assert_eq!(text, "Permissions(2050: manage_roles | speak)");
    assert_eq!(format!("{:?}", Permissions::NONE), "Permissions(0)");
}

// ────────────────────────────────────────────────────────────────────────────
//
// Die Testmatrix der Auswertung.
//
// Jeder Fall traegt einen Namen, der sagt, was er behauptet. Wo die
// Behauptung nicht offensichtlich ist, steht daneben, **warum** das Ergebnis
// so sein muss — die Matrix ist die Begruendung der Entscheidung und nicht
// ihr Protokoll.
//
// Zwei Dinge sind hier gar nicht pruefbar, und das ist Absicht des
// Zuschnitts: auf Gildenebene kann keine Ueberschreibung durchrutschen, weil
// `channel: None` ueberhaupt keine Liste traegt; und ein Recht, das diese
// Fassung nicht kennt, kann nicht erlaubt werden, weil `Permissions` es beim
// Lesen abschneidet.

/// Der Zeitpunkt, aus dem alle IDs dieser Datei gebaut sind.
///
/// Welche ID eine Rolle genau hat, ist fuer die Rechnung gleichgueltig —
/// ausser bei `@everyone`, und die ist ueber `id == guild_id` gebunden.
const EPOCHE_MS: u64 = 1_767_225_600_000;

/// Eine ID aus einer kleinen Zahl.
fn id(n: u16) -> Snowflake {
    Snowflake::from_parts(EPOCHE_MS, 1, n).unwrap()
}

/// Der Server, um den es geht.
fn gilde() -> Snowflake {
    id(1)
}

/// Sein Inhaber.
fn inhaber() -> Snowflake {
    id(2)
}

/// Ein Mitglied, das nicht der Inhaber ist.
fn mitglied() -> Snowflake {
    id(3)
}

/// Die Standardrolle mit genau diesen Rechten.
///
/// Gebaut aus [`Role::everyone`], damit `id == guild_id` gilt: daran, und
/// nicht am Namen, erkennt die Auswertung in Schritt 4, welche
/// Ueberschreibung die breiteste ist.
fn everyone(rechte: Permissions) -> Role {
    Role {
        permissions: rechte,
        ..Role::everyone(gilde())
    }
}

/// Eine gewoehnliche Rolle.
fn rolle(nr: u16, position: i32, rechte: Permissions) -> Role {
    Role {
        id: id(nr),
        guild_id: gilde(),
        name: format!("Rolle {nr}"),
        color: 0,
        position,
        permissions: rechte,
    }
}

/// Eine Ueberschreibung auf eine Rolle.
fn auf_rolle(ziel: &Role, allow: Permissions, deny: Permissions) -> Overwrite {
    Overwrite {
        channel_id: id(50),
        kind: OverwriteKind::Role,
        target_id: ziel.id,
        allow,
        deny,
    }
}

/// Eine Ueberschreibung auf ein einzelnes Mitglied.
fn auf_nutzer(ziel: Snowflake, allow: Permissions, deny: Permissions) -> Overwrite {
    Overwrite {
        channel_id: id(50),
        kind: OverwriteKind::Member,
        target_id: ziel,
        allow,
        deny,
    }
}

/// Die Sicht von [`mitglied`] auf einen Kanal mit diesen Ueberschreibungen.
fn im_kanal<'a>(
    standard: &'a Role,
    rollen: &'a [Role],
    ueberschreibungen: &'a [Overwrite],
) -> PermissionContext<'a> {
    PermissionContext {
        owner_id: inhaber(),
        everyone: standard,
        viewpoint: Viewpoint::Member {
            user_id: mitglied(),
            roles: rollen,
        },
        channel: Some(ueberschreibungen),
        // Kein Timeout: die beiden Grundsichten dieser Datei pruefen die
        // sieben Schritte der Rechnung, und der Timeout hat seinen eigenen
        // Abschnitt am Ende. Haette die Grundsicht ihn gesetzt, stuende in
        // jedem Test ein Entzug, um den es dort nicht geht.
        timed_out: false,
    }
}

/// Dieselbe Sicht auf Gildenebene — dort gibt es keinen Kanal.
fn in_der_gilde<'a>(standard: &'a Role, rollen: &'a [Role]) -> PermissionContext<'a> {
    PermissionContext {
        owner_id: inhaber(),
        everyone: standard,
        viewpoint: Viewpoint::Member {
            user_id: mitglied(),
            roles: rollen,
        },
        channel: None,
        timed_out: false,
    }
}

// ── Schritt 1: der Inhaber ──────────────────────────────────────────────────

#[test]
fn der_inhaber_umgeht_alles_auch_ein_deny_auf_kanal_und_auf_seinem_nutzer() {
    // Er umgeht die Auswertung **vollstaendig** und nicht nur die Rollen.
    // Sonst sperrt ihn ein falsch gesetztes `deny` aus seinem eigenen Server
    // aus, und es gibt niemanden, der ihn wieder hereinliesse: die Rechte,
    // die das reparieren wuerden, haengen an genau dem Kanal, den er dann
    // nicht mehr sieht.
    let standard = everyone(Permissions::NONE);
    let sperre = [
        auf_rolle(&standard, Permissions::NONE, Permissions::ALL),
        auf_nutzer(inhaber(), Permissions::NONE, Permissions::ALL),
    ];

    let ctx = PermissionContext {
        owner_id: inhaber(),
        everyone: &standard,
        viewpoint: Viewpoint::Member {
            user_id: inhaber(),
            roles: &[],
        },
        // Kein Timeout, und hier ist das keine Nebensache: der Inhaber ist
        // in Schritt 1 heraus, bevor der Entzug greifen koennte, und dieser
        // Test prueft genau diese Umgehung. Mit `true` stuende die
        // Immunitaet gegen den Timeout mit drin und verdeckte, was gemeint
        // ist — sie hat ihren eigenen Test.
        timed_out: false,
        channel: Some(&sperre),
    };
    assert_eq!(effective(&ctx), Permissions::ALL);

    // Und auf Gildenebene erst recht, auch ohne eine einzige Rolle.
    let ctx = PermissionContext {
        channel: None,
        ..ctx
    };
    assert_eq!(effective(&ctx), Permissions::ALL);
}

#[test]
fn ein_entzogenes_view_channel_trifft_den_inhaber_nicht() {
    // Die VIEW_CHANNEL-Sperre aus Schritt 7 ist der gefaehrlichste Weg, sich
    // auszusperren: sie macht nicht ein Recht weg, sondern alle.
    let standard = everyone(Permissions::ALL.difference(Permissions::VIEW_CHANNEL));
    let ctx = PermissionContext {
        owner_id: inhaber(),
        everyone: &standard,
        viewpoint: Viewpoint::Member {
            user_id: inhaber(),
            roles: &[],
        },
        channel: Some(&[]),
        timed_out: false,
    };
    assert_eq!(effective(&ctx), Permissions::ALL);
}

// ── Schritt 2: @everyone und die Rollen ─────────────────────────────────────

#[test]
fn everyone_allein_ist_die_untergrenze() {
    let standard = everyone(Permissions::EVERYONE_DEFAULT);
    assert_eq!(
        effective(&in_der_gilde(&standard, &[])),
        Permissions::EVERYONE_DEFAULT,
        "ein Mitglied ohne Rolle hat genau die Rechte der Standardrolle"
    );
}

#[test]
fn rollen_vereinigen_sich_mit_everyone() {
    let standard = everyone(Permissions::VIEW_CHANNEL.union(Permissions::SEND_MESSAGES));
    let rollen = [
        rolle(10, 1, Permissions::KICK_MEMBERS),
        rolle(11, 2, Permissions::BAN_MEMBERS),
    ];

    assert_eq!(
        effective(&in_der_gilde(&standard, &rollen)),
        Permissions::VIEW_CHANNEL
            .union(Permissions::SEND_MESSAGES)
            .union(Permissions::KICK_MEMBERS)
            .union(Permissions::BAN_MEMBERS),
        "vereinigt, nicht ersetzt: zwei Rollen geben zusammen mehr als jede einzeln"
    );
}

#[test]
fn die_position_entscheidet_bei_der_vereinigung_nicht() {
    // Der haeufigste Denkfehler an dieser Stelle: „hoehere Position
    // ueberschreibt" klingt, als koennte eine hoeher sitzende Rolle einer
    // niedrigeren ein Recht wieder **nehmen**. Kann sie nicht — ein Recht auf
    // einer Rolle ist eine Zusage, keine Einstellung. Genommen wird nur ueber
    // eine Kanal-Ueberschreibung.
    let standard = everyone(Permissions::VIEW_CHANNEL);
    let niedrig = rolle(10, 1, Permissions::BAN_MEMBERS);
    let hoch = rolle(11, 99, Permissions::KICK_MEMBERS);

    let erwartet = Permissions::VIEW_CHANNEL
        .union(Permissions::BAN_MEMBERS)
        .union(Permissions::KICK_MEMBERS);

    let aufsteigend = [niedrig.clone(), hoch.clone()];
    let absteigend = [hoch, niedrig];
    assert_eq!(effective(&in_der_gilde(&standard, &aufsteigend)), erwartet);
    assert_eq!(
        effective(&in_der_gilde(&standard, &absteigend)),
        erwartet,
        "fuer ein `|` ist die Reihenfolge gleichgueltig"
    );
}

// ── Schritt 3: ADMINISTRATOR ────────────────────────────────────────────────

#[test]
fn administrator_aus_einer_rolle_schlaegt_jede_ueberschreibung() {
    // Der Abbruch steht vor den Ueberschreibungen, weil ADMINISTRATOR sonst
    // von einem `deny` auf einem einzelnen Kanal einschraenkbar waere — dann
    // waere es ein Recht wie jedes andere und nicht der Generalschluessel,
    // als der es in der Featureliste steht.
    let standard = everyone(Permissions::NONE);
    let admin = rolle(10, 1, Permissions::ADMINISTRATOR);
    let sperre = [
        auf_rolle(&standard, Permissions::NONE, Permissions::ALL),
        auf_rolle(&admin, Permissions::NONE, Permissions::ALL),
        auf_nutzer(mitglied(), Permissions::NONE, Permissions::ALL),
    ];
    let rollen = [admin];

    assert_eq!(
        effective(&im_kanal(&standard, &rollen, &sperre)),
        Permissions::ALL,
        "auch das entzogene VIEW_CHANNEL erreicht ihn nicht"
    );
    assert_eq!(
        effective(&in_der_gilde(&standard, &rollen)),
        Permissions::ALL
    );
}

#[test]
fn administrator_aus_everyone_gilt_fuer_jedes_mitglied() {
    // Eine fragwuerdige Einstellung, aber eine moegliche: steht
    // ADMINISTRATOR auf der Standardrolle, hat es jeder. Die Auswertung darf
    // das nicht heimlich anders rechnen als jedes andere Bit.
    let standard = everyone(Permissions::ADMINISTRATOR);
    assert_eq!(effective(&in_der_gilde(&standard, &[])), Permissions::ALL);
}

// ── Die drei Zustaende: erlaubt, verboten, nicht gesetzt ────────────────────

#[test]
fn nicht_gesetzt_laesst_auf_jeder_ebene_die_hoehere_stehen() {
    // Der Kern der drei Zustaende. Jede der drei Ebenen fasst **ein** Recht
    // an; alle anderen muss sie stehen lassen. Waere „nicht gesetzt"
    // dasselbe wie „verboten", koennte eine Ueberschreibung kein einzelnes
    // Recht aendern, ohne alle anderen mitzuentscheiden — und jede
    // Kanaleinstellung waere eine vollstaendige Rechtevergabe.
    let standard = everyone(
        Permissions::VIEW_CHANNEL
            .union(Permissions::SEND_MESSAGES)
            .union(Permissions::ADD_REACTIONS)
            .union(Permissions::ATTACH_FILES),
    );
    let r = rolle(10, 1, Permissions::NONE);
    let ueberschreibungen = [
        // @everyone: erlaubt EMBED_LINKS, verbietet SEND_MESSAGES, sagt zu
        // allem anderen nichts.
        auf_rolle(
            &standard,
            Permissions::EMBED_LINKS,
            Permissions::SEND_MESSAGES,
        ),
        // Die Rolle: verbietet ADD_REACTIONS, sagt zu allem anderen nichts.
        auf_rolle(&r, Permissions::NONE, Permissions::ADD_REACTIONS),
        // Der Nutzer: erlaubt MANAGE_MESSAGES, sagt zu allem anderen nichts.
        auf_nutzer(mitglied(), Permissions::MANAGE_MESSAGES, Permissions::NONE),
    ];
    let rollen = [r];

    let wirksam = effective(&im_kanal(&standard, &rollen, &ueberschreibungen));

    assert!(
        wirksam.contains(Permissions::VIEW_CHANNEL),
        "von keiner Ebene angefasst"
    );
    assert!(
        wirksam.contains(Permissions::ATTACH_FILES),
        "von keiner Ebene angefasst"
    );
    assert!(
        wirksam.contains(Permissions::EMBED_LINKS),
        "@everyone erlaubt es, obwohl es keine Rolle gibt"
    );
    assert!(
        !wirksam.contains(Permissions::SEND_MESSAGES),
        "@everyone verbietet es, und niemand erlaubt es wieder"
    );
    assert!(
        !wirksam.contains(Permissions::ADD_REACTIONS),
        "die Rolle verbietet es"
    );
    assert!(
        wirksam.contains(Permissions::MANAGE_MESSAGES),
        "der Nutzer bekommt es, ohne dass eine Rolle es traegt"
    );
}

// ── Schritt 4: die Ueberschreibung von @everyone ────────────────────────────

#[test]
fn die_everyone_ueberschreibung_trifft_auch_ein_mitglied_mit_rollen() {
    // Sie haengt an der Standardrolle und nicht am Fehlen von Rollen: wer
    // eine Rolle traegt, ist deswegen nicht aus @everyone heraus.
    let standard = everyone(Permissions::VIEW_CHANNEL.union(Permissions::SEND_MESSAGES));
    let rollen = [rolle(10, 1, Permissions::KICK_MEMBERS)];
    let ueberschreibungen = [auf_rolle(
        &standard,
        Permissions::NONE,
        Permissions::SEND_MESSAGES,
    )];

    let wirksam = effective(&im_kanal(&standard, &rollen, &ueberschreibungen));
    assert!(!wirksam.contains(Permissions::SEND_MESSAGES));
    assert!(wirksam.contains(Permissions::KICK_MEMBERS));
}

#[test]
fn eine_rollen_ueberschreibung_dreht_die_von_everyone() {
    // „In diesem Kanal darf niemand schreiben, ausser den Moderatoren" ist
    // der Normalfall einer Kanal-Einstellung, und er braucht genau diese
    // Reihenfolge: @everyone zuerst, die Rollen danach.
    let standard = everyone(Permissions::VIEW_CHANNEL.union(Permissions::SEND_MESSAGES));
    let moderator = rolle(10, 5, Permissions::NONE);
    let ueberschreibungen = [
        auf_rolle(&standard, Permissions::NONE, Permissions::SEND_MESSAGES),
        auf_rolle(&moderator, Permissions::SEND_MESSAGES, Permissions::NONE),
    ];

    assert!(
        !effective(&im_kanal(&standard, &[], &ueberschreibungen))
            .contains(Permissions::SEND_MESSAGES),
        "ohne die Rolle bleibt es verboten"
    );
    let rollen = [moderator];
    assert!(
        effective(&im_kanal(&standard, &rollen, &ueberschreibungen))
            .contains(Permissions::SEND_MESSAGES),
        "mit der Rolle wieder erlaubt"
    );
}

// ── Schritt 5: die gesammelte Form, und warum ───────────────────────────────

#[test]
fn rollen_allow_schlaegt_rollen_deny_unabhaengig_von_der_position() {
    // **Das ist die getroffene Entscheidung und kein Zufall.** Zwei Lesarten
    // standen gegeneinander:
    //
    //   (a) 10-featureliste.md, Abschnitt 3: „Rollen-Hierarchie, hoehere
    //       Position ueberschreibt" — die Rollen der Reihe nach anwenden, die
    //       hoechste entscheidet.
    //   (b) 02-datenmodell.md §2.4: „alle Rollen-Overwrites (deny gesammelt,
    //       dann allow gesammelt)" — jedes `allow` schlaegt jedes `deny`.
    //
    // Gewaehlt ist (b): §2.4 schreibt die Rechnung als Formel aus, Discord
    // rechnet so, und bei (a) scheitert ein ausdrueckliches „hier erlaubt"
    // daran, dass das Mitglied zufaellig noch eine andere, hoeher sitzende
    // Rolle mit einem `deny` traegt. Darum prueft dieser Test beide
    // Sitzordnungen und erwartet dasselbe Ergebnis. Wer ihn rot sieht, hat
    // auf (a) umgestellt — und das ist eine Entscheidung, die begruendet
    // gehoert, kein Versehen.
    let standard = everyone(Permissions::VIEW_CHANNEL);
    let fall = |verbieter_position: i32, erlauber_position: i32| {
        let verbieter = rolle(10, verbieter_position, Permissions::NONE);
        let erlauber = rolle(11, erlauber_position, Permissions::NONE);
        let ueberschreibungen = [
            auf_rolle(&verbieter, Permissions::NONE, Permissions::SEND_MESSAGES),
            auf_rolle(&erlauber, Permissions::SEND_MESSAGES, Permissions::NONE),
        ];
        let rollen = [verbieter, erlauber];
        effective(&im_kanal(&standard, &rollen, &ueberschreibungen))
            .contains(Permissions::SEND_MESSAGES)
    };

    assert!(fall(1, 2), "der Erlauber sitzt hoeher");
    assert!(
        fall(2, 1),
        "der Verbieter sitzt hoeher — und verliert trotzdem"
    );
}

#[test]
fn allow_schlaegt_deny_auch_innerhalb_einer_einzigen_ueberschreibung() {
    // Die Datenbank verbietet nicht, dass dasselbe Bit in `allow` und in
    // `deny` steht. Also muss die Auswertung entscheiden, und sie entscheidet
    // wie in Schritt 5: `deny` zuerst, `allow` danach.
    let standard = everyone(Permissions::VIEW_CHANNEL);
    let r = rolle(10, 1, Permissions::NONE);
    let ueberschreibungen = [auf_rolle(
        &r,
        Permissions::SEND_MESSAGES,
        Permissions::SEND_MESSAGES,
    )];
    let rollen = [r];

    assert!(effective(&im_kanal(&standard, &rollen, &ueberschreibungen))
        .contains(Permissions::SEND_MESSAGES));
}

#[test]
fn eine_ueberschreibung_auf_eine_fremde_rolle_zaehlt_nicht() {
    // Nur die Rollen des Sichtpunkts werden gelesen. Sonst waere jede
    // Kanal-Einstellung fuer irgendeine Rolle eine Einstellung fuer alle.
    let standard = everyone(Permissions::VIEW_CHANNEL.union(Permissions::SEND_MESSAGES));
    let meine = rolle(10, 1, Permissions::NONE);
    let fremde = rolle(11, 9, Permissions::NONE);
    let ueberschreibungen = [auf_rolle(&fremde, Permissions::NONE, Permissions::ALL)];
    let rollen = [meine];

    assert!(effective(&im_kanal(&standard, &rollen, &ueberschreibungen))
        .contains(Permissions::SEND_MESSAGES));
}

// ── Schritt 6: die Ueberschreibung auf den Nutzer ───────────────────────────

#[test]
fn die_nutzer_ueberschreibung_schlaegt_die_rollen_in_beide_richtungen() {
    // Die engste Ebene gewinnt: hier gibt oder nimmt man einem einzelnen
    // Mitglied etwas, ohne eine Rolle dafuer anzulegen.
    let standard = everyone(Permissions::VIEW_CHANNEL);
    let r = rolle(10, 1, Permissions::NONE);

    // Rolle erlaubt, Nutzer verbietet.
    let ueberschreibungen = [
        auf_rolle(&r, Permissions::MANAGE_MESSAGES, Permissions::NONE),
        auf_nutzer(mitglied(), Permissions::NONE, Permissions::MANAGE_MESSAGES),
    ];
    let rollen = [r.clone()];
    assert!(
        !effective(&im_kanal(&standard, &rollen, &ueberschreibungen))
            .contains(Permissions::MANAGE_MESSAGES)
    );

    // Rolle verbietet, Nutzer erlaubt.
    let ueberschreibungen = [
        auf_rolle(&r, Permissions::NONE, Permissions::MANAGE_MESSAGES),
        auf_nutzer(mitglied(), Permissions::MANAGE_MESSAGES, Permissions::NONE),
    ];
    assert!(effective(&im_kanal(&standard, &rollen, &ueberschreibungen))
        .contains(Permissions::MANAGE_MESSAGES));
}

#[test]
fn eine_ueberschreibung_auf_einen_anderen_nutzer_zaehlt_nicht() {
    let standard = everyone(Permissions::VIEW_CHANNEL.union(Permissions::SEND_MESSAGES));
    let ueberschreibungen = [auf_nutzer(inhaber(), Permissions::NONE, Permissions::ALL)];

    assert!(effective(&im_kanal(&standard, &[], &ueberschreibungen))
        .contains(Permissions::SEND_MESSAGES));
}

// ── Schritt 7: die VIEW_CHANNEL-Sperre ──────────────────────────────────────

#[test]
fn fehlendes_view_channel_macht_alle_anderen_rechte_im_kanal_wirkungslos() {
    // `NONE` und nicht „alles ausser VIEW_CHANNEL": ein SEND_MESSAGES in
    // einem Kanal, den man nicht sehen darf, ist kein Recht, sondern eine
    // Einladung, es irgendwo falsch zu pruefen.
    let standard = everyone(Permissions::ALL.difference(Permissions::ADMINISTRATOR));
    let ueberschreibungen = [auf_rolle(
        &standard,
        Permissions::NONE,
        Permissions::VIEW_CHANNEL,
    )];

    assert_eq!(
        effective(&im_kanal(&standard, &[], &ueberschreibungen)),
        Permissions::NONE
    );
}

#[test]
fn die_nutzer_ueberschreibung_kann_view_channel_zurueckgeben() {
    // Die Sperre ist der **letzte** Schritt und nicht ein Abbruch in der
    // Mitte: ein `allow` auf dem Nutzer muss ein `deny` von @everyone noch
    // drehen koennen, sonst waere ein verborgener Kanal fuer einzelne
    // Mitglieder nicht oeffenbar.
    let standard = everyone(Permissions::VIEW_CHANNEL.union(Permissions::SEND_MESSAGES));
    let ueberschreibungen = [
        auf_rolle(&standard, Permissions::NONE, Permissions::VIEW_CHANNEL),
        auf_nutzer(mitglied(), Permissions::VIEW_CHANNEL, Permissions::NONE),
    ];

    let wirksam = effective(&im_kanal(&standard, &[], &ueberschreibungen));
    assert!(wirksam.contains(Permissions::VIEW_CHANNEL));
    assert!(wirksam.contains(Permissions::SEND_MESSAGES));
}

#[test]
fn auf_gildenebene_gibt_es_kein_view_channel_zu_pruefen() {
    // Dort gibt es keinen Kanal, dessen Sichtbarkeit zaehlen koennte. Wer
    // VIEW_CHANNEL auf Gildenebene nicht hat, hat trotzdem MANAGE_GUILD — ein
    // Server, in dem kein Kanal sichtbar ist, ist kein Server ohne Rechte.
    let standard = everyone(Permissions::MANAGE_GUILD);
    assert_eq!(
        effective(&in_der_gilde(&standard, &[])),
        Permissions::MANAGE_GUILD
    );
}

#[test]
fn ein_kanal_ohne_ueberschreibungen_ist_nicht_die_gildenebene() {
    // Darum traegt `PermissionContext::channel` ein `Option` und nicht nur
    // eine Liste, deren Laenge man liest: beides waere `&[]`, und die Sperre
    // aus Schritt 7 wuerde ausgerechnet dort ausfallen, wo jemand alle
    // Ueberschreibungen eines verborgenen Kanals geloescht hat.
    let standard = everyone(Permissions::MANAGE_GUILD);

    assert_eq!(
        effective(&im_kanal(&standard, &[], &[])),
        Permissions::NONE,
        "ein Kanal ohne Ueberschreibungen, aber ohne VIEW_CHANNEL: nichts"
    );
    assert_eq!(
        effective(&in_der_gilde(&standard, &[])),
        Permissions::MANAGE_GUILD,
        "dieselbe leere Liste auf Gildenebene: die Gildenrechte"
    );
}

// ── Die vollstaendige Reihenfolge ───────────────────────────────────────────

#[test]
fn alle_vier_ebenen_fassen_dasselbe_recht_an_und_jede_dreht_die_vorige() {
    // Der Fall, der die Reihenfolge als Ganzes festhaelt. Ein einzelnes Recht
    // wird vier Mal umgelegt; jede Zwischenstufe steht hier, damit ein Fehler
    // sagt, **welcher** Schritt verrutscht ist, und nicht nur, dass das
    // Ergebnis anders ist.
    let standard = everyone(Permissions::VIEW_CHANNEL.union(Permissions::SEND_MESSAGES));
    let r = rolle(10, 7, Permissions::NONE);
    let rollen = [r.clone()];

    let von_everyone = auf_rolle(&standard, Permissions::NONE, Permissions::SEND_MESSAGES);
    let von_der_rolle = auf_rolle(&r, Permissions::SEND_MESSAGES, Permissions::NONE);
    let vom_nutzer = auf_nutzer(mitglied(), Permissions::NONE, Permissions::SEND_MESSAGES);

    let darf = |ueberschreibungen: &[Overwrite]| {
        effective(&im_kanal(&standard, &rollen, ueberschreibungen))
            .contains(Permissions::SEND_MESSAGES)
    };

    assert!(darf(&[]), "Ebene 1 und 2: @everyone gibt es");
    assert!(
        !darf(std::slice::from_ref(&von_everyone)),
        "Ebene 3: die Ueberschreibung von @everyone nimmt es"
    );
    assert!(
        darf(&[von_everyone.clone(), von_der_rolle.clone()]),
        "Ebene 4: die Rolle gibt es zurueck"
    );
    assert!(
        !darf(&[von_everyone, von_der_rolle, vom_nutzer]),
        "Ebene 5: der Nutzer nimmt es wieder"
    );
}

// ── Die Rollenvorschau „Als Rolle anzeigen" ─────────────────────────────────

#[test]
fn eine_rollensicht_kennt_keine_inhaber_umgehung() {
    // Die Vorschau zeigt die Rechte der **Rolle**. Erbte sie die Umgehung des
    // Betrachters, zeigte sie dem Inhaber fuer jede Rolle „alles" — also
    // genau nichts.
    let standard = everyone(Permissions::VIEW_CHANNEL);
    let r = rolle(10, 1, Permissions::KICK_MEMBERS);
    let ctx = PermissionContext {
        owner_id: inhaber(),
        everyone: &standard,
        viewpoint: Viewpoint::Role(&r),
        channel: None,
        // Eine Rollenvorschau hat kein Mitglied, dessen Timeout zaehlen
        // koennte — und der des Betrachters waere eine Luege ueber die
        // Rolle, genau wie seine Nutzer-Ueberschreibung. `false` ist hier
        // also nicht „kein Timeout gesetzt", sondern „auf diese Sicht nicht
        // anwendbar".
        timed_out: false,
    };

    assert_eq!(
        effective(&ctx),
        Permissions::VIEW_CHANNEL.union(Permissions::KICK_MEMBERS)
    );
}

#[test]
fn eine_rollensicht_kennt_keine_nutzer_ueberschreibung() {
    // Es gibt keinen Nutzer, dessen Ausnahme zaehlen koennte — und die des
    // Betrachters waere eine Luege ueber die Rolle.
    let standard = everyone(Permissions::VIEW_CHANNEL.union(Permissions::SEND_MESSAGES));
    let r = rolle(10, 1, Permissions::NONE);
    let ueberschreibungen = [
        auf_nutzer(mitglied(), Permissions::NONE, Permissions::SEND_MESSAGES),
        auf_nutzer(inhaber(), Permissions::NONE, Permissions::SEND_MESSAGES),
    ];
    let ctx = PermissionContext {
        owner_id: inhaber(),
        everyone: &standard,
        viewpoint: Viewpoint::Role(&r),
        channel: Some(&ueberschreibungen),
        timed_out: false,
    };

    assert!(effective(&ctx).contains(Permissions::SEND_MESSAGES));
}

#[test]
fn eine_rollensicht_sieht_die_ueberschreibungen_von_everyone_und_der_rolle() {
    let standard = everyone(Permissions::VIEW_CHANNEL.union(Permissions::SEND_MESSAGES));
    let r = rolle(10, 1, Permissions::NONE);
    let ueberschreibungen = [
        auf_rolle(&standard, Permissions::NONE, Permissions::SEND_MESSAGES),
        auf_rolle(&r, Permissions::MANAGE_MESSAGES, Permissions::NONE),
    ];
    let ctx = PermissionContext {
        owner_id: inhaber(),
        everyone: &standard,
        viewpoint: Viewpoint::Role(&r),
        channel: Some(&ueberschreibungen),
        timed_out: false,
    };

    let wirksam = effective(&ctx);
    assert!(
        !wirksam.contains(Permissions::SEND_MESSAGES),
        "von @everyone genommen"
    );
    assert!(
        wirksam.contains(Permissions::MANAGE_MESSAGES),
        "von der Rolle gegeben"
    );
}

#[test]
fn eine_rollensicht_auf_everyone_rechnet_wie_ein_mitglied_ohne_rolle() {
    // `@everyone` ist eine Rolle wie jede andere und darf auch vorgeschaut
    // werden. Ihre Ueberschreibung darf dabei nicht zweimal zaehlen — darum
    // laesst Schritt 5 sie aus.
    let standard = everyone(Permissions::VIEW_CHANNEL.union(Permissions::SEND_MESSAGES));
    let ueberschreibungen = [auf_rolle(
        &standard,
        Permissions::EMBED_LINKS,
        Permissions::SEND_MESSAGES,
    )];
    let ctx = PermissionContext {
        owner_id: inhaber(),
        everyone: &standard,
        viewpoint: Viewpoint::Role(&standard),
        channel: Some(&ueberschreibungen),
        // Muss `false` sein, damit der Vergleich mit `im_kanal` etwas
        // aussagt: dort steht derselbe Wert, und mit zwei verschiedenen
        // waere die Gleichheit beider Ergebnisse kein Beweis mehr.
        timed_out: false,
    };

    assert_eq!(
        effective(&ctx),
        effective(&im_kanal(&standard, &[], &ueberschreibungen))
    );
    assert_eq!(
        effective(&ctx),
        Permissions::VIEW_CHANNEL.union(Permissions::EMBED_LINKS)
    );
}

// ── Rank: die Hierarchie, und nur sie ───────────────────────────────────────

#[test]
fn der_rang_ist_strikt_hoeher_und_gleichstand_verliert() {
    // Mit `>=` waere jedes Mitglied mit MANAGE_ROLES seiner eigenen Rolle
    // gegenueber allmaechtig — und damit allen, die auf derselben Hoehe
    // sitzen. Zwei Mitglieder mit derselben hoechsten Rolle sollen sich nicht
    // gegenseitig die Rollen wegnehmen koennen.
    let standard = everyone(Permissions::NONE);
    let rang = |position: i32| {
        let r = [rolle(10, position, Permissions::NONE)];
        Rank::of(&in_der_gilde(&standard, &r))
    };

    let oben = rang(5);
    let gleich = rang(5);
    let unten = rang(4);

    assert!(oben.outranks(unten));
    assert!(!unten.outranks(oben));
    assert!(!oben.outranks(gleich), "Gleichstand verliert");

    assert!(oben.outranks_position(4));
    assert!(!oben.outranks_position(5), "die eigene Rolle nicht");
    assert!(!oben.outranks_position(6));
}

#[test]
fn der_inhaber_ueberragt_jeden_und_niemand_ihn() {
    let standard = everyone(Permissions::NONE);
    let hoechste = [rolle(10, i32::MAX, Permissions::ADMINISTRATOR)];

    let herr = Rank::of(&PermissionContext {
        owner_id: inhaber(),
        everyone: &standard,
        viewpoint: Viewpoint::Member {
            user_id: inhaber(),
            roles: &[],
        },
        channel: None,
        // [`Rank`] liest das Feld nicht, und das ist richtig: ein Timeout
        // nimmt Rechte, nicht die Hoehe. Wer ausgezeitet ist, ueberragt
        // weiter dieselben — er darf bloss weniger. `false` ist hier darum
        // ohne Wirkung und steht nur, weil die Struktur es verlangt.
        timed_out: false,
    });
    let admin = Rank::of(&in_der_gilde(&standard, &hoechste));

    assert!(herr.owner, "ohne eine einzige Rolle");
    assert!(herr.outranks(admin));
    assert!(
        herr.outranks_position(i32::MAX),
        "es gibt keine Position ueber ihm"
    );
    assert!(
        !admin.outranks(herr),
        "auch ein Administrator auf der hoechsten Rolle nicht"
    );
}

#[test]
fn ohne_eigene_rolle_ist_der_rang_die_position_von_everyone() {
    // Also 0, die Untergrenze — und nicht `i32::MIN`: ein Mitglied ohne Rolle
    // und die Standardrolle haben denselben Rang, und keiner von beiden
    // ueberragt den anderen. Darum kann ein Mitglied ohne eigene Rolle
    // `@everyone` nicht anfassen.
    let standard = everyone(Permissions::NONE);
    let rang = Rank::of(&in_der_gilde(&standard, &[]));

    assert_eq!(
        rang,
        Rank {
            owner: false,
            top_position: 0
        }
    );
    assert!(!rang.outranks_position(standard.position));
}

#[test]
fn der_rang_nimmt_die_hoechste_rolle_und_nicht_die_letzte() {
    // Der Speicher liefert die Rollen aufsteigend; darauf verlaesst sich die
    // Hierarchie ausdruecklich **nicht**, weil ein Aufrufer, der sie anders
    // sortiert, sonst eine stille Rechteerhoehung bekaeme.
    let standard = everyone(Permissions::NONE);
    let unsortiert = [
        rolle(10, 9, Permissions::NONE),
        rolle(11, 3, Permissions::NONE),
    ];

    assert_eq!(
        Rank::of(&in_der_gilde(&standard, &unsortiert)).top_position,
        9
    );
}

#[test]
fn der_rang_einer_rollensicht_ist_die_rolle_selbst_und_nie_der_inhaber() {
    // Die Vorschau ist lesend. Ein Rang, der aus ihr ein Schreibrecht machte,
    // waere eine Erlaubnis — und zwar eine, die jeder mit MANAGE_ROLES sich
    // selbst ausstellen koennte.
    let standard = everyone(Permissions::NONE);
    let r = rolle(10, 4, Permissions::ADMINISTRATOR);
    let rang = Rank::of(&PermissionContext {
        owner_id: inhaber(),
        everyone: &standard,
        viewpoint: Viewpoint::Role(&r),
        channel: None,
        timed_out: false,
    });

    assert_eq!(
        rang,
        Rank {
            owner: false,
            top_position: 4
        }
    );
}

// ── Der Timeout: Schritt 6, die Haelfte davon, die es gibt ──────────────────

#[test]
fn ein_timeout_nimmt_das_schreiben_und_laesst_das_lesen() {
    let standard = everyone(Permissions::EVERYONE_DEFAULT);

    let frei = effective(&im_kanal(&standard, &[], &[]));
    let ausgezeitet = effective(&PermissionContext {
        timed_out: true,
        ..im_kanal(&standard, &[], &[])
    });

    assert!(frei.contains(Permissions::SEND_MESSAGES));
    assert!(!ausgezeitet.contains(Permissions::SEND_MESSAGES));
    assert!(!ausgezeitet.contains(Permissions::ADD_REACTIONS));
    assert!(!ausgezeitet.contains(Permissions::ATTACH_FILES));
    assert!(!ausgezeitet.contains(Permissions::EMBED_LINKS));

    // Lesen bleibt, und daran haengt mehr als die Hoeflichkeit: ohne
    // VIEW_CHANNEL waere das Ergebnis `NONE` (Schritt 7), der Kanal
    // verschwaende, und der Ausgezeitete koennte nicht einmal nachlesen,
    // worum es ging.
    assert!(ausgezeitet.contains(Permissions::VIEW_CHANNEL));
    assert_eq!(ausgezeitet, frei.difference(Permissions::TIMEOUT_ENTZIEHT));
}

#[test]
fn ein_timeout_gilt_auch_auf_gildenebene() {
    // Der Zweig, der in der Vorlage fehlte: `effective` hat zwei Ausgaenge,
    // und was ein Client als „meine Rechte in diesem Server" liest, kommt
    // aus dem **ohne** Kanal. Ein Timeout, der dort nicht sichtbar waere,
    // ergaebe einen Schreibkasten, den der Server danach ablehnt — die
    // Oberflaeche verspraeche etwas, das die Schreibpruefung nicht haelt.
    let standard = everyone(Permissions::EVERYONE_DEFAULT);

    let frei = effective(&in_der_gilde(&standard, &[]));
    let ausgezeitet = effective(&PermissionContext {
        timed_out: true,
        ..in_der_gilde(&standard, &[])
    });

    assert!(frei.contains(Permissions::SEND_MESSAGES));
    assert!(!ausgezeitet.contains(Permissions::SEND_MESSAGES));
    assert!(ausgezeitet.contains(Permissions::VIEW_CHANNEL));
}

#[test]
fn eine_kanal_erlaubnis_hebt_einen_timeout_nicht_auf() {
    // Die Reihenfolge, auf die es ankommt: der Entzug steht **hinter**
    // Schritt 6 und nicht vor Schritt 4. Stuende er davor, waere ein Kanal
    // mit `allow: SEND_MESSAGES` auf `@everyone` oder auf dem Mitglied selbst
    // der Weg an jedem Timeout vorbei — und zwar ein unauffaelliger, weil er
    // wie eine gewoehnliche Kanaleinstellung aussieht.
    let standard = everyone(Permissions::VIEW_CHANNEL);
    let r = rolle(10, 1, Permissions::NONE);
    let rollen = [r.clone()];

    for ueberschreibungen in [
        vec![auf_rolle(
            &standard,
            Permissions::SEND_MESSAGES,
            Permissions::NONE,
        )],
        vec![auf_rolle(&r, Permissions::SEND_MESSAGES, Permissions::NONE)],
        vec![auf_nutzer(
            mitglied(),
            Permissions::SEND_MESSAGES,
            Permissions::NONE,
        )],
    ] {
        let ctx = PermissionContext {
            timed_out: true,
            ..im_kanal(&standard, &rollen, &ueberschreibungen)
        };
        assert!(
            !effective(&ctx).contains(Permissions::SEND_MESSAGES),
            "eine Erlaubnis auf dem Kanal darf den Timeout nicht drehen"
        );
    }
}

#[test]
fn ein_timeout_erreicht_den_inhaber_und_einen_administrator_nicht() {
    // Beide sind vor dem Entzug heraus — der Inhaber in Schritt 1, der
    // Administrator in Schritt 3 —, und das ist Absicht: ein Timeout ist eine
    // Moderationsmassnahme, und wer den Server verwaltet, moderiert sich
    // nicht selbst. Haette er sie, waere die naechste Frage, wer den
    // Inhaber eines Servers wieder freigibt, und die Antwort waere: niemand.
    let standard = everyone(Permissions::EVERYONE_DEFAULT);

    let inhaber_ctx = PermissionContext {
        owner_id: inhaber(),
        everyone: &standard,
        viewpoint: Viewpoint::Member {
            user_id: inhaber(),
            roles: &[],
        },
        channel: Some(&[]),
        timed_out: true,
    };
    assert_eq!(effective(&inhaber_ctx), Permissions::ALL);

    let admin = [rolle(10, 1, Permissions::ADMINISTRATOR)];
    let admin_ctx = PermissionContext {
        timed_out: true,
        ..im_kanal(&standard, &admin, &[])
    };
    assert_eq!(effective(&admin_ctx), Permissions::ALL);
}

#[test]
fn ein_timeout_aendert_die_hierarchie_nicht() {
    // Ein Ausgezeiteter darf weniger, steht aber nicht tiefer: `Rank` liest
    // das Feld nicht. Waere es anders, koennte ein Moderator sich durch eine
    // Auszeit gegen einen Hoeherstehenden Zugriff auf dessen Rollen
    // verschaffen, sobald der ausgezeitet ist — eine Rechteerhoehung ueber
    // eine Moderationsmassnahme.
    let standard = everyone(Permissions::NONE);
    let rollen = [rolle(10, 5, Permissions::NONE)];

    let frei = Rank::of(&in_der_gilde(&standard, &rollen));
    let ausgezeitet = Rank::of(&PermissionContext {
        timed_out: true,
        ..in_der_gilde(&standard, &rollen)
    });

    assert_eq!(frei, ausgezeitet);
}
