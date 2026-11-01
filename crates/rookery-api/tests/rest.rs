//! Die REST-Pfade gegen den Speicher im Arbeitsspeicher.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt as _;
use rookery_api::AppState;
use rookery_auth::password::Passwords;
use rookery_auth::store::{MemorySessionStore, MemoryUserStore};
use rookery_auth::{Auth, SystemClock};
use serde_json::{json, Value};
use tower::ServiceExt as _;

fn app() -> Router {
    let auth = Arc::new(
        Auth::new(
            Arc::new(MemoryUserStore::new()),
            Arc::new(MemorySessionStore::new()),
            SystemClock,
            Passwords::weak_for_tests(),
            1,
            Duration::from_secs(3600),
        )
        .unwrap(),
    );
    rookery_api::router(AppState::new(auth))
}

async fn anfrage(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn post(app: &Router, pfad: &str, body: Value) -> (StatusCode, Value) {
    anfrage(
        app,
        Request::builder()
            .method("POST")
            .uri(pfad)
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
    )
    .await
}

async fn get_mit_token(app: &Router, pfad: &str, auth: &str) -> (StatusCode, Value) {
    anfrage(
        app,
        Request::builder()
            .uri(pfad)
            .header("authorization", auth)
            .body(Body::empty())
            .unwrap(),
    )
    .await
}

fn registrierung() -> Value {
    json!({
        "username": "kraehe",
        "display_name": "Leander",
        "email": "lk@example.com",
        "password": "korrekt pferd batterie",
    })
}

async fn mit_token(app: &Router) -> String {
    post(app, "/api/v1/auth/register", registrierung()).await;
    let (_, body) = post(
        app,
        "/api/v1/auth/login",
        json!({"identifier": "kraehe", "password": "korrekt pferd batterie"}),
    )
    .await;
    body["token"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn registrierung_gibt_201_und_den_nutzer() {
    let app = app();
    let (status, body) = post(&app, "/api/v1/auth/register", registrierung()).await;

    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["username"], "kraehe");
    assert_eq!(body["display_name"], "Leander");
    assert_eq!(body["email"], "lk@example.com");
    // Die ID ist ein Dezimalstring, keine Zahl: ab 2^53 verlieren
    // JSON-Zahlen an Genauigkeit.
    assert!(body["id"].is_string(), "{body}");
    assert!(body["id"].as_str().unwrap().parse::<u64>().is_ok());
    assert!(body["created_at_ms"].is_u64());
}

#[tokio::test]
async fn der_passwort_hash_verlaesst_den_server_nie() {
    // Der Speichertyp traegt ihn, die Antwortform nicht. Ein
    // derive(Serialize) auf dem Speichertyp waere der Fehler, den niemand im
    // Review sieht.
    let app = app();
    let (_, body) = post(&app, "/api/v1/auth/register", registrierung()).await;
    let roh = body.to_string();
    assert!(!roh.contains("password"), "{roh}");
    assert!(!roh.contains("argon2"), "{roh}");

    let token = mit_token(&app).await;
    let (_, me) = get_mit_token(&app, "/api/v1/users/@me", &format!("Bearer {token}")).await;
    assert!(!me.to_string().contains("argon2"), "{me}");
}

#[tokio::test]
async fn doppelte_registrierung_gibt_409_als_problem_json() {
    let app = app();
    post(&app, "/api/v1/auth/register", registrierung()).await;

    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/register")
                .header("content-type", "application/json")
                .body(Body::from(registrierung().to_string()))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::CONFLICT);
    assert_eq!(
        res.headers().get("content-type").unwrap(),
        "application/problem+json",
    );
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["type"], "urn:rookery:error:conflict");
    assert_eq!(body["status"], 409);
}

#[tokio::test]
async fn unbrauchbare_angaben_nennen_das_feld() {
    let app = app();
    for (feld, body) in [
        (
            "username",
            json!({"username": "a", "email": "a@b.de", "password": "korrekt pferd batterie"}),
        ),
        (
            "email",
            json!({"username": "kraehe", "email": "keine", "password": "korrekt pferd batterie"}),
        ),
        (
            "password",
            json!({"username": "kraehe", "email": "a@b.de", "password": "kurz"}),
        ),
    ] {
        let (status, antwort) = post(&app, "/api/v1/auth/register", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{feld}");
        assert_eq!(
            antwort["type"], "urn:rookery:error:invalid-argument",
            "{feld}"
        );
        assert_eq!(antwort["field"], feld);
    }
}

#[tokio::test]
async fn anmeldung_gibt_token_und_nutzer() {
    let app = app();
    post(&app, "/api/v1/auth/register", registrierung()).await;

    let (status, body) = post(
        &app,
        "/api/v1/auth/login",
        json!({"identifier": "lk@example.com", "password": "korrekt pferd batterie"}),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert!(body["token"].as_str().unwrap().starts_with("rky_"));
    assert_eq!(body["user"]["username"], "kraehe");
}

#[tokio::test]
async fn falsche_anmeldung_gibt_401() {
    let app = app();
    post(&app, "/api/v1/auth/register", registrierung()).await;

    for body in [
        json!({"identifier": "kraehe", "password": "falsch falsch falsch"}),
        json!({"identifier": "niemand", "password": "korrekt pferd batterie"}),
    ] {
        let (status, antwort) = post(&app, "/api/v1/auth/login", body).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(antwort["type"], "urn:rookery:error:unauthenticated");
    }
}

#[tokio::test]
async fn eigene_auskunft_braucht_ein_token() {
    let app = app();
    let token = mit_token(&app).await;

    let (status, body) = get_mit_token(&app, "/api/v1/users/@me", &format!("Bearer {token}")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["username"], "kraehe");
    assert_eq!(body["email"], "lk@example.com");
}

#[tokio::test]
async fn das_schema_bearer_ist_unabhaengig_von_gross_und_klein() {
    // So steht es in RFC 9110; ein Client, der "bearer" schreibt, hat recht.
    let app = app();
    let token = mit_token(&app).await;
    for schema in ["Bearer", "bearer", "BEARER", "BeArEr"] {
        let (status, _) =
            get_mit_token(&app, "/api/v1/users/@me", &format!("{schema} {token}")).await;
        assert_eq!(status, StatusCode::OK, "{schema}");
    }
}

#[tokio::test]
async fn fehlendes_oder_falsches_merkmal_gibt_401() {
    let app = app();
    let token = mit_token(&app).await;

    let (ohne, _) = anfrage(
        &app,
        Request::builder()
            .uri("/api/v1/users/@me")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(ohne, StatusCode::UNAUTHORIZED);

    for kopf in [
        token.clone(),               // ohne Schema
        format!("Basic {token}"),    // falsches Schema
        "Bearer".to_owned(),         // ohne Token
        "Bearer rky_x.y".to_owned(), // unbrauchbares Token
        String::new(),
    ] {
        let (status, _) = get_mit_token(&app, "/api/v1/users/@me", &kopf).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{kopf:?}");
    }
}

#[tokio::test]
async fn abmelden_gibt_204_und_entwertet_das_token() {
    let app = app();
    let token = mit_token(&app).await;

    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/auth/logout")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);

    let (status, _) = get_mit_token(&app, "/api/v1/users/@me", &format!("Bearer {token}")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn gesundheit_und_unbekannte_pfade() {
    let app = app();

    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    let res = app
        .oneshot(
            Request::builder()
                .uri("/api/v1/gibtesnicht")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}
