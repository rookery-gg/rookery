use rookery_auth::model::{
    normalize_display_name, normalize_email, normalize_username, DISPLAY_NAME_MAX, EMAIL_MAX,
    USERNAME_MAX,
};

#[test]
fn nutzername_wird_klein_geschrieben_statt_abgelehnt() {
    // Sonst scheitert die Anmeldung an der Umschalttaste.
    assert_eq!(normalize_username("Leander").unwrap(), "leander");
    assert_eq!(normalize_username("  KRAEHE  ").unwrap(), "kraehe");
}

#[test]
fn erlaubte_zeichen() {
    for gut in [
        "ab",
        "a1",
        "a.b",
        "a_b",
        "a-b",
        "x1_2.3-4y",
        &"a".repeat(USERNAME_MAX),
    ] {
        assert!(normalize_username(gut).is_ok(), "{gut}");
    }
}

#[test]
fn verbotene_zeichen_und_formen() {
    let faelle = [
        ("a", "zu kurz"),
        (&"a".repeat(USERNAME_MAX + 1), "zu lang"),
        ("a b", "Leerzeichen"),
        ("a@b", "at"),
        ("kräehe", "Umlaut"),
        ("a..b", "zwei Punkte"),
        (".ab", "fuehrender Punkt"),
        ("ab.", "abschliessender Punkt"),
        ("_ab", "fuehrender Unterstrich"),
        ("ab-", "abschliessender Bindestrich"),
        ("", "leer"),
    ];
    for (eingabe, warum) in faelle {
        let err = normalize_username(eingabe).unwrap_err();
        assert_eq!(err.to_proto().field, "username", "{warum}: {eingabe:?}");
    }
}

#[test]
fn anzeigename_faellt_auf_den_nutzernamen_zurueck() {
    assert_eq!(normalize_display_name("", "kraehe").unwrap(), "kraehe");
    assert_eq!(normalize_display_name("   ", "kraehe").unwrap(), "kraehe");
    assert_eq!(
        normalize_display_name(" Leander K. ", "kraehe").unwrap(),
        "Leander K."
    );
}

#[test]
fn anzeigename_ohne_steuerzeichen() {
    // Ein Zeilenumbruch oder eine Richtungsumkehr mitten im Namen zerlegt
    // jede Mitgliederliste.
    for kaputt in [
        "a\nb",
        "a\tb",
        "a\u{0}b",
        "a\u{202e}b", // Richtungsumkehr
        "a\u{200b}b", // Nullbreite
        "a\u{200e}b", // Richtungsmarke
        "a\u{2066}b", // isolierter Richtungswechsel
        "a\u{feff}b", // Byte-Order-Mark
    ] {
        let err = normalize_display_name(kaputt, "x").unwrap_err();
        assert_eq!(err.to_proto().field, "display_name", "{kaputt:?}");
    }
    assert!(normalize_display_name(&"a".repeat(DISPLAY_NAME_MAX + 1), "x").is_err());
}

#[test]
fn adresse_wird_normalisiert() {
    assert_eq!(
        normalize_email("  LK@Cratchmere.COM ").unwrap(),
        "lk@cratchmere.com"
    );
}

#[test]
fn unbrauchbare_adressen() {
    let faelle = [
        "",
        "ohne-at",
        "@example.com",
        "lk@",
        "lk@@example.com",
        "lk@example",
        "lk@.com",
        "lk@example.",
        "l k@example.com",
        "lk@exa mple.com",
        "lk\n@example.com",
    ];
    for fall in faelle {
        let err = normalize_email(fall).unwrap_err();
        assert_eq!(err.to_proto().field, "email", "{fall:?}");
    }
    assert!(normalize_email(&format!("{}@example.com", "a".repeat(EMAIL_MAX))).is_err());
}

#[test]
fn ungewoehnliche_aber_gueltige_adressen() {
    // Die Pruefung ist absichtlich grob. Wer sie verschaerft, sperrt echte
    // Adressen aus; ob eine existiert, zeigt nur eine zugestellte Mail.
    for gut in [
        "a+tag@example.com",
        "a.b.c@sub.example.co.uk",
        "x@example.museum",
        "'quoted'@example.com",
    ] {
        assert!(normalize_email(gut).is_ok(), "{gut}");
    }
}
