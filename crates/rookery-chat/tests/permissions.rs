//! Das Rechte-Bitfeld.
//!
//! Hier steht heute nur, was [`Permissions`] selbst zusagt: die Bits, ihre
//! Namen und die Form in JSON. **Die Testmatrix der Auswertung fehlt noch**
//! — @everyone gegen Rolle gegen Kanal-Ueberschreibung gegen
//! Nutzer-Ueberschreibung, mit erlaubt/verboten/nicht gesetzt als drei
//! Zustaenden. Sie kommt mit `permissions::effective` in dieselbe Datei und
//! ist der eigentliche Grund, warum diese Datei existiert.

use rookery_chat::Permissions;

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
