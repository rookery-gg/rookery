use rookery_auth::token::{self, SecretHash, PREFIX, SECRET_LEN};
use rookery_id::Snowflake;

fn id() -> Snowflake {
    Snowflake::from_parts(1_767_225_600_000 + 1_000, 7, 42).unwrap()
}

#[test]
fn praegen_und_zerlegen() {
    let (raw, hash) = token::mint(id());
    assert!(raw.expose().starts_with(PREFIX), "{}", raw.expose());

    let (sid, secret) = token::parse(raw.expose()).unwrap();
    assert_eq!(sid, id());
    assert_eq!(secret.len(), SECRET_LEN);
    assert!(token::verify(&secret, &hash));
}

#[test]
fn jedes_token_ist_neu() {
    let (a, ha) = token::mint(id());
    let (b, hb) = token::mint(id());
    assert_ne!(a.expose(), b.expose());
    assert_ne!(ha, hb);
}

#[test]
fn verfaelschtes_geheimnis_passt_nicht() {
    let (raw, hash) = token::mint(id());
    let (_, mut secret) = token::parse(raw.expose()).unwrap();
    secret[0] ^= 1;
    assert!(!token::verify(&secret, &hash));
}

#[test]
fn unbrauchbare_token_werden_abgelehnt() {
    let (gut, _) = token::mint(id());
    let echt = gut.expose();
    let (id_teil, secret_teil) = echt.strip_prefix(PREFIX).unwrap().split_once('.').unwrap();

    let faelle = vec![
        String::new(),
        "rky_".to_owned(),
        echt.strip_prefix(PREFIX).unwrap().to_owned(), // Praefix fehlt
        format!("{PREFIX}{id_teil}"),                  // kein Punkt
        format!("{PREFIX}{id_teil}.{}", &secret_teil[..10]), // Geheimnis zu kurz
        format!("{PREFIX}{id_teil}.{secret_teil}zz"),  // zu lang
        format!("{PREFIX}!!!.{secret_teil}"),          // ID nicht base64
        format!("{PREFIX}{id_teil}.!!!"),              // Geheimnis nicht base64
        format!("{PREFIX}AAAA.{secret_teil}"),         // ID keine 8 Bytes
    ];

    for fall in faelle {
        let err = token::parse(&fall).unwrap_err();
        assert_eq!(err.status().as_u16(), 401, "{fall:?}");
        // Die Meldung verraet nicht, woran es lag.
        assert_eq!(
            err.public_detail(),
            "nicht angemeldet: Token unbrauchbar",
            "{fall:?}"
        );
    }
}

#[test]
fn hash_ueberlebt_den_weg_durch_eine_textspalte() {
    let (raw, hash) = token::mint(id());
    let hex = hash.to_hex();
    assert_eq!(hex.len(), 64);
    assert!(hex
        .chars()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));

    let zurueck = SecretHash::from_hex(&hex).unwrap();
    assert_eq!(zurueck, hash);
    let (_, secret) = token::parse(raw.expose()).unwrap();
    assert!(token::verify(&secret, &zurueck));
}

#[test]
fn unbrauchbarer_hex_wird_abgelehnt() {
    for kaputt in ["", "ab", &"g".repeat(64), &"a".repeat(63), &"a".repeat(65)] {
        assert!(SecretHash::from_hex(kaputt).is_err(), "{kaputt:?}");
    }
}

#[test]
fn debug_zeigt_keine_geheimnisse() {
    // Ein Token darf nicht ueber ein beilaeufiges dbg! oder ein
    // Tracing-Feld im Protokoll landen.
    let (raw, hash) = token::mint(id());
    let ausgabe = format!("{raw:?} {hash:?}");
    assert_eq!(ausgabe, "Token(…) SecretHash(…)");
    assert!(!ausgabe.contains(raw.expose()));
}
