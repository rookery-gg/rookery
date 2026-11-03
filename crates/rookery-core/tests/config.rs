//! Die Konfiguration wird aus uebergebenen Variablen gelesen statt aus der
//! Prozessumgebung, damit diese Tests parallel laufen koennen.

use std::net::SocketAddr;
use std::time::Duration;

use rookery_core::config::{ConfigError, MAX_NODE_ID};
use rookery_core::Config;

fn cfg(pairs: &[(&str, &str)]) -> Result<Config, ConfigError> {
    Config::from_vars(pairs.iter().copied())
}

#[test]
fn leere_umgebung_ergibt_standardwerte() {
    assert_eq!(cfg(&[]).unwrap(), Config::default());
}

#[test]
fn werte_werden_uebernommen() {
    let c = cfg(&[
        ("ROOKERY_NODE_ID", "7"),
        ("ROOKERY_API_BIND", "127.0.0.1:9000"),
        ("ROOKERY_GATEWAY_BIND", "[::1]:9001"),
        ("ROOKERY_HEARTBEAT_INTERVAL_MS", "30000"),
        ("ROOKERY_RESUME_WINDOW_S", "90"),
        ("ROOKERY_RESUME_BUFFER", "250"),
        ("ROOKERY_REDIS_URL", "redis://cache.example.com:6379"),
        ("ROOKERY_SESSION_TTL_DAYS", "7"),
        ("ROOKERY_LOG", "rookery_gateway=debug,info"),
        ("ROOKERY_LOG_JSON", "1"),
    ])
    .unwrap();

    assert_eq!(c.node_id, 7);
    assert_eq!(c.api_bind, "127.0.0.1:9000".parse::<SocketAddr>().unwrap());
    assert_eq!(c.gateway_bind, "[::1]:9001".parse::<SocketAddr>().unwrap());
    assert_eq!(c.heartbeat_interval, Duration::from_secs(30));
    assert_eq!(c.resume_window, Duration::from_secs(90));
    assert_eq!(c.resume_buffer, 250);
    assert_eq!(
        c.redis_url.as_deref(),
        Some("redis://cache.example.com:6379")
    );
    assert_eq!(c.session_ttl, Duration::from_secs(7 * 86_400));
    assert_eq!(c.log_filter, "rookery_gateway=debug,info");
    assert!(c.log_json);
}

#[test]
fn fremde_variablen_werden_ignoriert() {
    // Eine echte Prozessumgebung ist voll von PATH, HOME und SHELL.
    let c = cfg(&[
        ("PATH", "/usr/bin"),
        ("NODE_ID", "9"),
        ("ROOKERY_NODE_ID", "3"),
    ])
    .unwrap();
    assert_eq!(c.node_id, 3);
}

#[test]
fn leere_werte_gelten_als_nicht_gesetzt() {
    // Compose setzt eine nicht aufgeloeste Variable als leere Zeichenkette.
    let c = cfg(&[("ROOKERY_NODE_ID", ""), ("ROOKERY_LOG", "   ")]).unwrap();
    assert_eq!(c, Config::default());
}

#[test]
fn werte_werden_beschnitten() {
    let c = cfg(&[("ROOKERY_NODE_ID", " 5 ")]).unwrap();
    assert_eq!(c.node_id, 5);
}

#[test]
fn unlesbarer_wert_nennt_schluessel_und_rohwert() {
    let err = cfg(&[("ROOKERY_NODE_ID", "sieben")]).unwrap_err();
    let ConfigError::Invalid { key, value, .. } = &err else {
        panic!("falsche Fehlerart: {err:?}");
    };
    assert_eq!(key, "NODE_ID");
    assert_eq!(value, "sieben");
    assert!(err.to_string().starts_with("ROOKERY_NODE_ID:"), "{err}");
}

#[test]
fn knoten_id_passt_in_zehn_bit() {
    assert!(cfg(&[("ROOKERY_NODE_ID", &MAX_NODE_ID.to_string())]).is_ok());
    let err = cfg(&[("ROOKERY_NODE_ID", "1024")]).unwrap_err();
    assert!(matches!(err, ConfigError::OutOfRange { .. }), "{err:?}");
}

#[test]
fn heartbeat_hat_grenzen() {
    for bad in ["999", "300001"] {
        let err = cfg(&[("ROOKERY_HEARTBEAT_INTERVAL_MS", bad)]).unwrap_err();
        assert!(
            matches!(err, ConfigError::OutOfRange { .. }),
            "{bad}: {err:?}"
        );
    }
    assert!(cfg(&[("ROOKERY_HEARTBEAT_INTERVAL_MS", "1000")]).is_ok());
}

#[test]
fn resume_fenster_muss_zwei_schlaege_ueberdauern() {
    // 41 s Schlag und 60 s Fenster: der Client bemerkt den Abbruch nach drei
    // verpassten Acks, also nach rund 123 s — da ist der Puffer schon weg.
    let err = cfg(&[("ROOKERY_RESUME_WINDOW_S", "60")]).unwrap_err();
    let ConfigError::OutOfRange { key, allowed, .. } = &err else {
        panic!("falsche Fehlerart: {err:?}");
    };
    assert_eq!(key, "RESUME_WINDOW_S");
    assert!(allowed.contains("82"), "{allowed}");

    assert!(cfg(&[
        ("ROOKERY_HEARTBEAT_INTERVAL_MS", "20000"),
        ("ROOKERY_RESUME_WINDOW_S", "60"),
    ])
    .is_ok());
}

#[test]
fn ein_puffer_der_laenge_null_wird_abgelehnt() {
    // Laenge 0 wuerde jedes Resume scheitern lassen, und zwar erst zur
    // Laufzeit — besser hier, wo der Schluessel im Fehler steht.
    let err = cfg(&[("ROOKERY_RESUME_BUFFER", "0")]).unwrap_err();
    let ConfigError::OutOfRange { key, .. } = &err else {
        panic!("falsche Fehlerart: {err:?}");
    };
    assert_eq!(key, "RESUME_BUFFER");

    let err = cfg(&[("ROOKERY_RESUME_BUFFER", "10001")]).unwrap_err();
    assert!(matches!(err, ConfigError::OutOfRange { .. }), "{err:?}");
    assert!(cfg(&[("ROOKERY_RESUME_BUFFER", "10000")]).is_ok());
}

#[test]
fn sitzungsdauer_unter_einem_tag_wird_abgelehnt() {
    let err = cfg(&[("ROOKERY_SESSION_TTL_DAYS", "0")]).unwrap_err();
    assert!(matches!(err, ConfigError::OutOfRange { .. }), "{err:?}");
}

#[test]
fn wahrheitswerte_in_den_ueblichen_schreibweisen() {
    for yes in ["1", "true", "TRUE", "yes", "on"] {
        assert!(cfg(&[("ROOKERY_LOG_JSON", yes)]).unwrap().log_json, "{yes}");
    }
    for no in ["0", "false", "No", "off"] {
        assert!(!cfg(&[("ROOKERY_LOG_JSON", no)]).unwrap().log_json, "{no}");
    }
    let err = cfg(&[("ROOKERY_LOG_JSON", "vielleicht")]).unwrap_err();
    assert!(matches!(err, ConfigError::Invalid { .. }), "{err:?}");
}

#[test]
fn datenbank_ist_freiwillig() {
    assert_eq!(cfg(&[]).unwrap().database_url, None);
    assert!(!cfg(&[]).unwrap().is_persistent());

    let c = cfg(&[("ROOKERY_DATABASE_URL", "postgres://a:b@host:5432/rookery")]).unwrap();
    assert_eq!(
        c.database_url.as_deref(),
        Some("postgres://a:b@host:5432/rookery")
    );
    assert!(c.is_persistent());
    assert_eq!(c.database_max_connections, 10);
}

#[test]
fn pool_grenze_hat_grenzen() {
    assert_eq!(
        cfg(&[("ROOKERY_DATABASE_MAX_CONNECTIONS", "50")])
            .unwrap()
            .database_max_connections,
        50,
    );
    for bad in ["0", "1001"] {
        let err = cfg(&[("ROOKERY_DATABASE_MAX_CONNECTIONS", bad)]).unwrap_err();
        assert!(
            matches!(err, ConfigError::OutOfRange { .. }),
            "{bad}: {err:?}"
        );
    }
}

#[test]
fn standard_knoten_id_ist_erkennbar() {
    assert!(cfg(&[]).unwrap().node_id_is_default());
    assert!(!cfg(&[("ROOKERY_NODE_ID", "1")])
        .unwrap()
        .node_id_is_default());
}

#[test]
fn das_signaturgeheimnis_wird_gelesen_und_nicht_erfunden() {
    // Kein Standardwert: ein eingebautes Geheimnis ist keines, und ein je
    // Prozess erzeugtes laesst zwei Knoten einander die signierten
    // Datei-Adressen nicht glauben. Dass der Wert fehlt, ist darum hier
    // kein Fehler -- abbrechen muss der Dienst, der ihn braucht.
    assert_eq!(cfg(&[]).unwrap().file_url_secret, None);
    // Eine leere Zuweisung ist dasselbe wie keine; `from_vars` wirft leere
    // Werte weg, und eine Compose-Datei schreibt schnell eine.
    assert_eq!(
        cfg(&[("ROOKERY_FILE_URL_SECRET", "")])
            .unwrap()
            .file_url_secret,
        None
    );

    let geheim = "0".repeat(64);
    assert_eq!(
        cfg(&[("ROOKERY_FILE_URL_SECRET", geheim.as_str())])
            .unwrap()
            .file_url_secret
            .as_deref(),
        Some(geheim.as_str()),
    );

    // Die Mindestlaenge prueft `rookery_files::UrlSigner::new` und nicht
    // diese Struktur: zwei Stellen mit derselben Regel laufen auseinander.
    // Ein zu kurzer Wert kommt hier also durch.
    assert_eq!(
        cfg(&[("ROOKERY_FILE_URL_SECRET", "kurz")])
            .unwrap()
            .file_url_secret
            .as_deref(),
        Some("kurz"),
    );
}
