use rookery_auth::password::{Passwords, MAX_LEN, MIN_LEN};

#[test]
fn laenge_wird_in_zeichen_gezaehlt() {
    // Zehn Zeichen, dreizehn Bytes. Der Nutzer zaehlt Zeichen.
    assert!(Passwords::check("Pässwörter").is_ok());
    assert_eq!("Pässwörter".chars().count(), MIN_LEN);
    assert!("Pässwörter".len() > MIN_LEN);
}

#[test]
fn zu_kurz_nennt_feld_und_grenze() {
    let err = Passwords::check("kurz").unwrap_err();
    assert_eq!(err.to_proto().field, "password");
    assert!(err.to_string().contains("10"), "{err}");
    assert!(err.to_string().contains('4'), "{err}");
}

#[test]
fn zu_lang_wird_abgelehnt() {
    assert!(Passwords::check(&"a".repeat(MAX_LEN)).is_ok());
    assert!(Passwords::check(&"a".repeat(MAX_LEN + 1)).is_err());
}

#[test]
fn keine_regeln_zu_zeichenklassen() {
    // Lange Passphrasen sind erlaubt, "Passwort1!" ebenso. Laenge ist das
    // einzige Mass.
    assert!(Passwords::check("korrekt pferd batterie klammer").is_ok());
}

#[test]
fn hash_und_pruefung() {
    let pw = Passwords::weak_for_tests();
    let phc = pw.hash("korrekt pferd batterie").unwrap();

    assert!(phc.starts_with("$argon2id$"), "{phc}");
    assert!(pw.verify("korrekt pferd batterie", &phc));
    assert!(!pw.verify("korrekt pferd batteris", &phc));
    assert!(!pw.verify("", &phc));
}

#[test]
fn gleiches_passwort_ergibt_verschiedene_hashes() {
    let pw = Passwords::weak_for_tests();
    let a = pw.hash("korrekt pferd batterie").unwrap();
    let b = pw.hash("korrekt pferd batterie").unwrap();
    assert_ne!(a, b, "ohne Salz waeren zwei Hashes gleich");
    assert!(pw.verify("korrekt pferd batterie", &a));
    assert!(pw.verify("korrekt pferd batterie", &b));
}

#[test]
fn unbrauchbarer_hash_ergibt_falsch_statt_fehler() {
    // Ein beschaedigter Datensatz darf sich im Anmeldepfad nicht anders
    // verhalten als ein falsches Passwort.
    let pw = Passwords::weak_for_tests();
    for kaputt in ["", "nicht-phc", "$argon2id$v=19$abc", "$unknown$x"] {
        assert!(!pw.verify("egal", kaputt), "{kaputt}");
    }
}

#[test]
fn hash_prueft_die_regeln_mit() {
    assert!(Passwords::weak_for_tests().hash("kurz").is_err());
}

#[test]
fn betriebsparameter_sind_argon2id() {
    // Ein Durchlauf mit den echten Parametern, damit nicht nur die
    // abgeschwaechten getestet sind.
    let pw = Passwords::new();
    let phc = pw.hash("korrekt pferd batterie").unwrap();
    assert!(phc.starts_with("$argon2id$v=19$m=19456,t=2,p=1"), "{phc}");
    assert!(pw.verify("korrekt pferd batterie", &phc));
}
