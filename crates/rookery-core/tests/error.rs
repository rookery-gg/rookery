//! Der Fehlertyp hat zwei Darstellungen, und beide muessen dieselbe Aussage
//! machen. Der wichtigste Test ist der letzte: interne Meldungen gehen nicht
//! nach draussen.

use rookery_core::error::PROBLEM_JSON;
use rookery_core::Error;
use rookery_proto::v1::ErrorCode;

#[test]
fn status_und_code_passen_zusammen() {
    let faelle: Vec<(Error, u16, ErrorCode, &str)> = vec![
        (
            Error::Unauthenticated("Token abgelaufen".into()),
            401,
            ErrorCode::Unauthenticated,
            "unauthenticated",
        ),
        (
            Error::Forbidden("SEND_MESSAGES fehlt".into()),
            403,
            ErrorCode::Forbidden,
            "forbidden",
        ),
        (
            Error::not_found("Kanal"),
            404,
            ErrorCode::NotFound,
            "not-found",
        ),
        (
            Error::RateLimited {
                retry_after_ms: 1_200,
            },
            429,
            ErrorCode::RateLimited,
            "rate-limited",
        ),
        (
            Error::invalid("content", "darf nicht leer sein"),
            400,
            ErrorCode::InvalidArgument,
            "invalid-argument",
        ),
        (
            Error::Conflict("E-Mail-Adresse vergeben".into()),
            409,
            ErrorCode::Conflict,
            "conflict",
        ),
        (
            Error::PayloadTooLarge {
                size: 99,
                limit: 50,
            },
            413,
            ErrorCode::PayloadTooLarge,
            "payload-too-large",
        ),
        (
            Error::internal("pg: connection refused"),
            500,
            ErrorCode::Internal,
            "internal",
        ),
    ];

    for (err, status, code, slug) in faelle {
        assert_eq!(err.status().as_u16(), status, "{slug}");
        assert_eq!(err.code(), code, "{slug}");
        assert_eq!(err.slug(), slug);
        // Beide Transporte tragen dieselbe Zahl.
        assert_eq!(err.to_problem().code, err.to_proto().code, "{slug}");
        assert_eq!(err.to_problem().status, status, "{slug}");
    }
}

#[test]
fn problem_json_folgt_rfc_9457() {
    let p = Error::invalid("content", "darf nicht leer sein").to_problem();
    let json = serde_json::to_value(&p).unwrap();

    assert_eq!(json["type"], "urn:rookery:error:invalid-argument");
    assert_eq!(json["title"], "Ungueltige Angabe");
    assert_eq!(json["status"], 400);
    assert_eq!(json["detail"], "content: darf nicht leer sein");
    assert_eq!(json["code"], i64::from(ErrorCode::InvalidArgument as i32));
    assert_eq!(json["field"], "content");
    assert!(json.get("retry_after_ms").is_none(), "{json}");
    assert_eq!(PROBLEM_JSON, "application/problem+json");
}

#[test]
fn type_ist_keine_url() {
    // Eine https-Adresse im type-Feld waere das Versprechen, dass dort eine
    // Seite steht, und bindet das Fehlerformat an eine Domain.
    for err in [Error::not_found("Server"), Error::internal("x")] {
        let t = err.to_problem().type_;
        assert!(t.starts_with("urn:rookery:error:"), "{t}");
        assert!(!t.contains("://"), "{t}");
    }
}

#[test]
fn wartezeit_nur_beim_ratelimit() {
    let limited = Error::RateLimited {
        retry_after_ms: 1_200,
    };
    assert_eq!(limited.to_problem().retry_after_ms, Some(1_200));
    assert_eq!(limited.to_proto().retry_after_ms, 1_200);

    let other = Error::not_found("Kanal");
    assert_eq!(other.to_problem().retry_after_ms, None);
    assert_eq!(other.to_proto().retry_after_ms, 0);
}

#[test]
fn feld_nur_bei_ungueltiger_angabe() {
    assert_eq!(
        Error::invalid("user.email", "keine Adresse")
            .to_proto()
            .field,
        "user.email"
    );
    assert_eq!(Error::not_found("Kanal").to_proto().field, "");
    assert_eq!(Error::not_found("Kanal").to_problem().field, None);
}

#[test]
fn interne_meldungen_verlassen_den_server_nicht() {
    let leck = "pg://rookery:s3cr3t@10.0.0.4/rookery: relation \"users\" does not exist";
    let err = Error::internal(leck);

    // Fuer das Protokoll bleibt die Meldung vollstaendig.
    assert!(err.to_string().contains(leck));
    assert!(err.is_internal());

    // Nach draussen geht sie nicht.
    for sichtbar in [
        err.public_detail(),
        err.to_problem().detail,
        err.to_proto().message,
    ] {
        assert!(!sichtbar.contains(leck), "{sichtbar}");
        assert!(!sichtbar.contains("s3cr3t"), "{sichtbar}");
        assert!(!sichtbar.contains("users"), "{sichtbar}");
        assert_eq!(
            sichtbar,
            "Unerwarteter Fehler. Die Einzelheiten stehen im Protokoll des Servers."
        );
    }
}

#[test]
fn nicht_interne_meldungen_erreichen_den_client() {
    let err = Error::Forbidden("SEND_MESSAGES fehlt".into());
    assert!(!err.is_internal());
    assert_eq!(err.public_detail(), "nicht erlaubt: SEND_MESSAGES fehlt");
    assert_eq!(err.to_proto().message, err.public_detail());
}
