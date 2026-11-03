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
use rookery_chat::store::{
    MemoryChannelStore, MemoryGuildStore, MemoryMessageStore, MemoryOverwriteStore, MemoryRoleStore,
};
use rookery_chat::{Chat, RecordedEvents, Stores};
use rookery_files::{FileKey, FilePurpose, Files, MemoryFileStore};
use serde_json::{json, Value};
use tower::ServiceExt as _;

fn app() -> Router {
    app_mit_dateien().0
}

/// Wie [`app`], gibt aber den Dateidienst mit heraus.
///
/// Wer nur das Ausliefern pruefen will, legt die Datei damit direkt durch
/// den Dienst ab und holt sie ueber HTTP — ohne den Weg ueber eine
/// Hochlade-Route und deren Rechtepruefung.
fn app_mit_dateien() -> (Router, Arc<Files>) {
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
    // Ein Dateidienst fuer beide: der Chat-Dienst legt Logo und Banner
    // darueber ab, die REST-API liefert sie darueber aus. Zwei waeren der
    // Fehler, den dieser Aufbau unmoeglich machen soll — die Routen wuerden
    // dann in einen Speicher schreiben und aus einem anderen lesen.
    let files = Arc::new(Files::new(Arc::new(MemoryFileStore::new())));
    let chat = Arc::new(Chat::new(
        Stores {
            guilds: Arc::new(MemoryGuildStore::new()),
            channels: Arc::new(MemoryChannelStore::new()),
            messages: Arc::new(MemoryMessageStore::new()),
            roles: Arc::new(MemoryRoleStore::new()),
            overwrites: Arc::new(MemoryOverwriteStore::new()),
        },
        auth.ids_shared(),
        Arc::new(RecordedEvents::new()),
        Arc::clone(&files),
    ));
    (
        rookery_api::router(AppState::new(auth, chat, Arc::clone(&files))),
        files,
    )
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

/// `POST` mit Token.
async fn post_mit_token(app: &Router, pfad: &str, token: &str, body: Value) -> (StatusCode, Value) {
    anfrage(
        app,
        Request::builder()
            .method("POST")
            .uri(pfad)
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from(body.to_string()))
            .unwrap(),
    )
    .await
}

/// Registriert und meldet einen beliebigen Nutzer an.
async fn zweiter_nutzer(app: &Router) -> String {
    post(
        app,
        "/api/v1/auth/register",
        json!({
            "username": "dohle",
            "email": "dohle@example.com",
            "password": "korrekt pferd batterie",
        }),
    )
    .await;
    let (_, body) = post(
        app,
        "/api/v1/auth/login",
        json!({"identifier": "dohle", "password": "korrekt pferd batterie"}),
    )
    .await;
    body["token"].as_str().unwrap().to_owned()
}

/// Gilde und Textkanal, angelegt von `token`.
async fn gilde_mit_kanal(app: &Router, token: &str) -> (String, String) {
    let (status, gilde) =
        post_mit_token(app, "/api/v1/guilds", token, json!({"name": "Die Kraehen"})).await;
    assert_eq!(status, StatusCode::CREATED, "{gilde}");
    let gilde_id = gilde["id"].as_str().unwrap().to_owned();

    let (status, kanal) = post_mit_token(
        app,
        &format!("/api/v1/guilds/{gilde_id}/channels"),
        token,
        json!({"name": "allgemein"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{kanal}");
    (gilde_id, kanal["id"].as_str().unwrap().to_owned())
}

/// Steht dieser Kanal in der Kanalliste?
///
/// Seit den Vorlagen hat jede neue Gilde einen Kanal, den der Test nicht
/// angelegt hat. Eine Pruefung auf die Laenge der Liste pruefte damit die
/// Vorlage mit; gemeint ist immer ein bestimmter Kanal.
fn enthaelt_kanal(liste: &Value, kanal_id: &str) -> bool {
    liste
        .as_array()
        .is_some_and(|k| k.iter().any(|e| e["id"] == serde_json::json!(kanal_id)))
}

/// Eine Anfrage mit beliebiger Methode, Token und optionalem Koerper.
///
/// Fuer die Rollenpfade: sie benutzen `PATCH`, `PUT` und `DELETE`, und je ein
/// eigener Helfer waere viermal dasselbe.
async fn mit_methode(
    app: &Router,
    methode: &str,
    pfad: &str,
    token: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(methode)
        .uri(pfad)
        .header("content-type", "application/json")
        .header("authorization", format!("Bearer {token}"));
    let req = match body {
        Some(b) => req.body(Body::from(b.to_string())).unwrap(),
        None => req.body(Body::empty()).unwrap(),
    };
    anfrage(app, req).await
}

/// Die ID eines angemeldeten Nutzers.
async fn eigene_id(app: &Router, token: &str) -> String {
    let (_, me) = get_mit_token(app, "/api/v1/users/@me", &format!("Bearer {token}")).await;
    me["id"].as_str().unwrap().to_owned()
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

// ── Gilden, Kanaele, Nachrichten ─────────────────────────────────────────────

#[tokio::test]
async fn gilde_anlegen_gibt_201_und_dezimalstrings() {
    let app = app();
    let token = mit_token(&app).await;

    let (status, body) = post_mit_token(
        &app,
        "/api/v1/guilds",
        &token,
        json!({"name": "Die Kraehen"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["name"], "Die Kraehen");
    for feld in ["id", "owner_id"] {
        assert!(
            body[feld].is_string(),
            "{feld} muss ein String sein: {body}"
        );
        assert!(body[feld].as_str().unwrap().parse::<u64>().is_ok());
    }
    assert!(body["created_at_ms"].is_u64());

    // Der Besitzer ist Mitglied und findet sie in seiner Liste wieder.
    let (status, meine) =
        get_mit_token(&app, "/api/v1/users/@me/guilds", &format!("Bearer {token}")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(meine.as_array().unwrap().len(), 1);
    assert_eq!(meine[0]["id"], body["id"]);
}

#[tokio::test]
async fn gilden_und_kanalpfade_brauchen_ein_token() {
    let app = app();
    let token = mit_token(&app).await;
    let (gilde_id, kanal_id) = gilde_mit_kanal(&app, &token).await;

    for (methode, pfad) in [
        ("POST", "/api/v1/guilds".to_owned()),
        ("GET", "/api/v1/users/@me/guilds".to_owned()),
        ("GET", format!("/api/v1/guilds/{gilde_id}")),
        ("POST", format!("/api/v1/guilds/{gilde_id}/members/@me")),
        ("GET", format!("/api/v1/guilds/{gilde_id}/channels")),
        ("POST", format!("/api/v1/guilds/{gilde_id}/channels")),
        ("GET", format!("/api/v1/channels/{kanal_id}/messages")),
        ("POST", format!("/api/v1/channels/{kanal_id}/messages")),
    ] {
        let (status, _) = anfrage(
            &app,
            Request::builder()
                .method(methode)
                .uri(&pfad)
                .header("content-type", "application/json")
                .body(Body::from(json!({"name": "x", "content": "x"}).to_string()))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{methode} {pfad}");
    }
}

#[tokio::test]
async fn kanal_anlegen_und_auflisten() {
    let app = app();
    let token = mit_token(&app).await;
    let (gilde_id, kanal_id) = gilde_mit_kanal(&app, &token).await;

    let (status, liste) = get_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/channels"),
        &format!("Bearer {token}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // Zwei, nicht einer: eine neue Gilde bekommt ihren ersten Kanal beim
    // Anlegen mitgeliefert, damit niemand in einer leeren Gilde landet.
    // Der zweite ist der, den dieser Test angelegt hat.
    assert_eq!(liste.as_array().unwrap().len(), 2);
    assert_eq!(liste[1]["id"], kanal_id);
    assert_eq!(liste[1]["name"], "allgemein");
    // Die Art ist ein Name und keine Zahl: "kind": 0 waere in einem
    // JSON-Koerper nicht lesbar.
    assert_eq!(liste[1]["kind"], "text");
    assert_eq!(liste[1]["guild_id"], gilde_id);
    assert_eq!(liste[1]["position"], 0);
}

#[tokio::test]
async fn eine_art_die_es_nicht_gibt_nennt_das_feld() {
    let app = app();
    let token = mit_token(&app).await;
    let (gilde_id, _) = gilde_mit_kanal(&app, &token).await;

    // "voice" steht aus demselben Grund in dieser Liste wie "lagerfeuer",
    // aber nicht aus demselben Anlass: die Art gibt es im Modell, die
    // Sprachuebertragung nicht. Solange sie fehlt, ist ein Sprachkanal
    // nicht anlegbar -- ein Eintrag, der nichts tut, waere schlechter als
    // keiner.
    for art in ["lagerfeuer", "voice"] {
        let (status, body) = post_mit_token(
            &app,
            &format!("/api/v1/guilds/{gilde_id}/channels"),
            &token,
            json!({"name": "irgendwas", "kind": art}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{art}");
        assert_eq!(body["type"], "urn:rookery:error:invalid-argument");
        assert_eq!(body["field"], "kind", "{art}");
    }

    // Kategorien dagegen gibt es: sie ordnen die Kanalliste und brauchen
    // dafuer nichts, was noch fehlt.
    let (status, kategorie) = post_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/channels"),
        &token,
        json!({"name": "Allgemeines", "kind": "category"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{kategorie}");
    assert_eq!(kategorie["kind"], "category");
}

#[tokio::test]
async fn zwei_nutzer_unterhalten_sich_ueber_rest() {
    let app = app();
    let a = mit_token(&app).await;
    let b = zweiter_nutzer(&app).await;
    let (gilde_id, kanal_id) = gilde_mit_kanal(&app, &a).await;

    // Solange b kein Mitglied ist, gibt es den Kanal fuer ihn nicht.
    let (status, body) = post_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal_id}/messages"),
        &b,
        json!({"content": "hallo"}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["type"], "urn:rookery:error:not-found");

    // Beitreten gibt 200 und nicht 201: es ist idempotent.
    let (status, member) = post_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/members/@me"),
        &b,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{member}");
    assert_eq!(member["guild_id"], gilde_id);
    assert!(member["joined_at_ms"].is_u64());

    let (status, erste) = post_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal_id}/messages"),
        &a,
        json!({"content": "hallo?", "nonce": "a-1"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{erste}");
    assert_eq!(erste["content"], "hallo?");
    assert_eq!(erste["nonce"], "a-1");
    assert_eq!(erste["channel_id"], kanal_id);

    let (status, zweite) = post_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal_id}/messages"),
        &b,
        json!({"content": "ja, da!"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{zweite}");
    // Ohne Kennung steht das Feld nicht im Koerper.
    assert!(zweite.get("nonce").is_none(), "{zweite}");

    // Beide lesen beide Nachrichten, neueste zuerst.
    for token in [&a, &b] {
        let (status, seite) = get_mit_token(
            &app,
            &format!("/api/v1/channels/{kanal_id}/messages"),
            &format!("Bearer {token}"),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let seite = seite.as_array().unwrap();
        assert_eq!(seite.len(), 2);
        assert_eq!(seite[0]["content"], "ja, da!");
        assert_eq!(seite[1]["content"], "hallo?");
    }
}

#[tokio::test]
async fn dieselbe_kennung_erzeugt_keine_zweite_nachricht() {
    let app = app();
    let token = mit_token(&app).await;
    let (_, kanal_id) = gilde_mit_kanal(&app, &token).await;
    let pfad = format!("/api/v1/channels/{kanal_id}/messages");

    let (_, erst) = post_mit_token(
        &app,
        &pfad,
        &token,
        json!({"content": "hallo", "nonce": "n-1"}),
    )
    .await;
    let (status, nochmal) = post_mit_token(
        &app,
        &pfad,
        &token,
        json!({"content": "hallo", "nonce": "n-1"}),
    )
    .await;
    // 201 auch beim zweiten Mal: aus Sicht des Clients ist die Nachricht
    // angelegt, und sie ist es auch — nur schon vorher.
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(nochmal["id"], erst["id"]);

    let (_, seite) = get_mit_token(&app, &pfad, &format!("Bearer {token}")).await;
    assert_eq!(seite.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn blaettern_ueber_die_abfrageparameter() {
    let app = app();
    let token = mit_token(&app).await;
    let (_, kanal_id) = gilde_mit_kanal(&app, &token).await;
    let pfad = format!("/api/v1/channels/{kanal_id}/messages");

    let mut ids = Vec::new();
    for i in 0..5 {
        let (_, m) =
            post_mit_token(&app, &pfad, &token, json!({"content": format!("Nr. {i}")})).await;
        ids.push(m["id"].as_str().unwrap().to_owned());
    }

    let (status, seite) =
        get_mit_token(&app, &format!("{pfad}?limit=2"), &format!("Bearer {token}")).await;
    assert_eq!(status, StatusCode::OK, "{seite}");
    assert_eq!(seite[0]["id"], ids[4]);
    assert_eq!(seite[1]["id"], ids[3]);

    // Die IDs in den Parametern sind Dezimalstrings, wie ueberall.
    let (status, seite) = get_mit_token(
        &app,
        &format!("{pfad}?before={}&limit=2", ids[3]),
        &format!("Bearer {token}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{seite}");
    assert_eq!(seite[0]["id"], ids[2]);
    assert_eq!(seite[1]["id"], ids[1]);

    let (status, seite) = get_mit_token(
        &app,
        &format!("{pfad}?after={}&limit=2", ids[1]),
        &format!("Bearer {token}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{seite}");
    assert_eq!(seite[0]["id"], ids[3], "auch hier neueste zuerst");
    assert_eq!(seite[1]["id"], ids[2]);

    // Zu grosses Limit und beide Grenzen zusammen sind Fehler mit Feldnamen.
    for (query, feld) in [
        ("limit=101", "limit"),
        (&format!("before={}&after={}", ids[3], ids[1]), "before"),
    ] {
        let (status, body) =
            get_mit_token(&app, &format!("{pfad}?{query}"), &format!("Bearer {token}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(body["field"], feld, "{query}");
    }
}

#[tokio::test]
async fn eine_fremde_gilde_gibt_404_und_nicht_403() {
    // 403 auf eine Gilde, die es gibt, verraet, dass es sie gibt.
    let app = app();
    let a = mit_token(&app).await;
    let b = zweiter_nutzer(&app).await;
    let (gilde_id, kanal_id) = gilde_mit_kanal(&app, &a).await;

    for pfad in [
        format!("/api/v1/guilds/{gilde_id}"),
        format!("/api/v1/guilds/{gilde_id}/channels"),
        format!("/api/v1/channels/{kanal_id}/messages"),
    ] {
        let (status, body) = get_mit_token(&app, &pfad, &format!("Bearer {b}")).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{pfad}");
        assert_eq!(body["type"], "urn:rookery:error:not-found");
    }

    // Und b sieht sie auch nicht in seiner eigenen Liste.
    let (_, meine) = get_mit_token(&app, "/api/v1/users/@me/guilds", &format!("Bearer {b}")).await;
    assert!(meine.as_array().unwrap().is_empty());
}

// ── Rollen und Rechte ────────────────────────────────────────────────────────

#[tokio::test]
async fn jeder_rollenpfad_braucht_ein_token() {
    let app = app();
    let token = mit_token(&app).await;
    let (gilde_id, kanal_id) = gilde_mit_kanal(&app, &token).await;

    // Die Koerper muessen zur Form passen: ein Typfehler wird vom
    // JSON-Extraktor abgelehnt, bevor die Anmeldung geprueft wird, und der
    // Test will die Anmeldung pruefen.
    let rollen_koerper = json!({"name": "x"});
    let regel_koerper = json!({"kind": "role"});
    let umsortieren = json!([]);
    for (methode, pfad, body) in [
        ("GET", format!("/api/v1/guilds/{gilde_id}/roles"), None),
        (
            "POST",
            format!("/api/v1/guilds/{gilde_id}/roles"),
            Some(&rollen_koerper),
        ),
        (
            "PATCH",
            format!("/api/v1/guilds/{gilde_id}/roles"),
            Some(&umsortieren),
        ),
        (
            "PATCH",
            format!("/api/v1/guilds/{gilde_id}/roles/{gilde_id}"),
            Some(&rollen_koerper),
        ),
        (
            "DELETE",
            format!("/api/v1/guilds/{gilde_id}/roles/{gilde_id}"),
            None,
        ),
        (
            "GET",
            format!("/api/v1/guilds/{gilde_id}/roles/{gilde_id}/view"),
            None,
        ),
        ("GET", format!("/api/v1/guilds/{gilde_id}/members"), None),
        (
            "PUT",
            format!("/api/v1/guilds/{gilde_id}/members/{gilde_id}/roles/{gilde_id}"),
            None,
        ),
        (
            "DELETE",
            format!("/api/v1/guilds/{gilde_id}/members/{gilde_id}/roles/{gilde_id}"),
            None,
        ),
        (
            "GET",
            format!("/api/v1/guilds/{gilde_id}/permissions/@me"),
            None,
        ),
        (
            "GET",
            format!("/api/v1/channels/{kanal_id}/permissions"),
            None,
        ),
        (
            "PUT",
            format!("/api/v1/channels/{kanal_id}/permissions/{gilde_id}"),
            Some(&regel_koerper),
        ),
        (
            "DELETE",
            format!("/api/v1/channels/{kanal_id}/permissions/{gilde_id}?kind=role"),
            None,
        ),
    ] {
        let req = Request::builder()
            .method(methode)
            .uri(&pfad)
            .header("content-type", "application/json");
        let req = match body {
            Some(b) => req.body(Body::from(b.to_string())).unwrap(),
            None => req.body(Body::empty()).unwrap(),
        };
        let (status, _) = anfrage(&app, req).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{methode} {pfad}");
    }
}

#[tokio::test]
async fn rollen_anlegen_aendern_umsortieren_loeschen() {
    let app = app();
    let token = mit_token(&app).await;
    let (gilde_id, _) = gilde_mit_kanal(&app, &token).await;
    let pfad = format!("/api/v1/guilds/{gilde_id}/roles");

    // Eine frische Gilde hat genau @everyone, und ihre ID ist die der Gilde.
    let (status, liste) = get_mit_token(&app, &pfad, &format!("Bearer {token}")).await;
    assert_eq!(status, StatusCode::OK, "{liste}");
    assert_eq!(liste.as_array().unwrap().len(), 1);
    assert_eq!(liste[0]["id"], gilde_id);
    assert_eq!(liste[0]["name"], "@everyone");
    assert_eq!(liste[0]["position"], 0);
    // Rechtemengen sind Dezimalstrings, wie die IDs: ein Bitfeld, das
    // waechst, verliert als JavaScript-Zahl ab 2^53 still Bits.
    assert_eq!(liste[0]["permissions"], "16224", "{liste}");
    assert!(liste[0]["color"].is_u64());

    let (status, rolle) = post_mit_token(
        &app,
        &pfad,
        &token,
        json!({"name": "Wache", "color": 16_711_680, "permissions": "2", "position": 3}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{rolle}");
    assert_eq!(rolle["name"], "Wache");
    assert_eq!(rolle["permissions"], "2");
    assert_eq!(rolle["color"], 16_711_680);
    assert_eq!(rolle["position"], 3);
    assert_eq!(rolle["guild_id"], gilde_id);
    assert!(rolle["id"].is_string(), "{rolle}");
    assert!(rolle["created_at_ms"].is_u64());
    let rolle_id = rolle["id"].as_str().unwrap().to_owned();

    // Ohne Angabe sitzt eine Rolle direkt ueber @everyone.
    let (_, zweite) = post_mit_token(&app, &pfad, &token, json!({"name": "Gast"})).await;
    assert_eq!(zweite["position"], 1);
    assert_eq!(zweite["permissions"], "0");

    // Einzelne Aenderung: was nicht mitkommt, bleibt stehen.
    let (status, geaendert) = mit_methode(
        &app,
        "PATCH",
        &format!("{pfad}/{rolle_id}"),
        &token,
        Some(json!({"name": "Rat"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{geaendert}");
    assert_eq!(geaendert["name"], "Rat");
    assert_eq!(geaendert["permissions"], "2", "unangetastet");

    // Eine Zahl statt eines Dezimalstrings wird abgelehnt und nicht
    // gelesen. 422 und nicht 400: die Ablehnung kommt aus dem
    // JSON-Extraktor von axum, bevor ein Handler laeuft — dasselbe gilt fuer
    // jeden Typfehler in jedem Koerper dieser API. Der Punkt des Tests ist,
    // dass der Wert **nicht** als Zahl durchgeht; ab 2^53 waere er falsch.
    let (status, _) = mit_methode(
        &app,
        "PATCH",
        &format!("{pfad}/{rolle_id}"),
        &token,
        Some(json!({"permissions": 2})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (_, unveraendert) = get_mit_token(&app, &pfad, &format!("Bearer {token}")).await;
    assert_eq!(unveraendert[2]["permissions"], "2");

    // Umsortieren ist ein PATCH auf die Sammlung.
    let (status, sortiert) = mit_methode(
        &app,
        "PATCH",
        &pfad,
        &token,
        Some(json!([{"id": rolle_id, "position": 7}])),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{sortiert}");
    let sortiert = sortiert.as_array().unwrap();
    assert_eq!(sortiert.len(), 3);
    assert_eq!(sortiert[2]["id"], rolle_id);
    assert_eq!(sortiert[2]["position"], 7);

    // @everyone bleibt, wo sie ist.
    for (status_erwartet, body) in [
        (StatusCode::BAD_REQUEST, json!({"name": "Alle"})),
        (StatusCode::BAD_REQUEST, json!({"position": 4})),
        (StatusCode::OK, json!({"permissions": "16224"})),
    ] {
        let (status, antwort) = mit_methode(
            &app,
            "PATCH",
            &format!("{pfad}/{gilde_id}"),
            &token,
            Some(body.clone()),
        )
        .await;
        assert_eq!(status, status_erwartet, "{body}: {antwort}");
    }
    let (status, _) =
        mit_methode(&app, "DELETE", &format!("{pfad}/{gilde_id}"), &token, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) =
        mit_methode(&app, "DELETE", &format!("{pfad}/{rolle_id}"), &token, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, liste) = get_mit_token(&app, &pfad, &format!("Bearer {token}")).await;
    assert_eq!(liste.as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn die_eigenen_rechte_kommen_als_zahlenstring_und_als_namen() {
    let app = app();
    let a = mit_token(&app).await;
    let b = zweiter_nutzer(&app).await;
    let (gilde_id, _) = gilde_mit_kanal(&app, &a).await;
    let pfad = format!("/api/v1/guilds/{gilde_id}/permissions/@me");

    // Der Inhaber hat alles — genau die 18 bekannten Bits.
    let (status, meine) = get_mit_token(&app, &pfad, &format!("Bearer {a}")).await;
    assert_eq!(status, StatusCode::OK, "{meine}");
    assert_eq!(meine["guild_id"], gilde_id);
    assert_eq!(meine["permissions"], "262143");
    assert_eq!(meine["names"].as_array().unwrap().len(), 18);
    assert!(meine["names"]
        .as_array()
        .unwrap()
        .contains(&Value::from("administrator")));

    // Ein Nichtmitglied bekommt 404 und nicht die Rechte von @everyone.
    let (status, _) = get_mit_token(&app, &pfad, &format!("Bearer {b}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    post_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/members/@me"),
        &b,
        json!({}),
    )
    .await;
    let (status, seine) = get_mit_token(&app, &pfad, &format!("Bearer {b}")).await;
    assert_eq!(status, StatusCode::OK, "{seine}");
    assert_eq!(seine["permissions"], "16224", "@everyone und sonst nichts");
    assert!(seine["names"]
        .as_array()
        .unwrap()
        .contains(&Value::from("send_messages")));
}

#[tokio::test]
async fn die_eigenen_rechte_in_einem_kanal_beruecksichtigen_die_ueberschreibung() {
    // Der Fall, fuer den diese Route da ist: auf Serverebene darf das
    // Mitglied senden, in **diesem** Kanal nicht. Ohne die Route muesste die
    // Oberflaeche das selbst rechnen — also eine zweite Auswertung bauen.
    let app = app();
    let a = mit_token(&app).await;
    let b = zweiter_nutzer(&app).await;
    let (gilde_id, kanal_id) = gilde_mit_kanal(&app, &a).await;
    let b_id = eigene_id(&app, &b).await;
    post_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/members/@me"),
        &b,
        json!({}),
    )
    .await;

    let pfad = format!("/api/v1/channels/{kanal_id}/permissions/@me");
    let (status, vorher) = get_mit_token(&app, &pfad, &format!("Bearer {b}")).await;
    assert_eq!(status, StatusCode::OK, "{vorher}");
    assert_eq!(vorher["channel_id"], kanal_id);
    assert!(vorher["names"]
        .as_array()
        .unwrap()
        .contains(&Value::from("send_messages")));

    // Dem Mitglied selbst das Senden nehmen — die engste Ebene.
    let (status, _) = mit_methode(
        &app,
        "PUT",
        &format!("/api/v1/channels/{kanal_id}/permissions/{b_id}"),
        &a,
        Some(json!({"kind": "member", "deny": "64"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, nachher) = get_mit_token(&app, &pfad, &format!("Bearer {b}")).await;
    assert_eq!(status, StatusCode::OK, "{nachher}");
    assert!(
        !nachher["names"]
            .as_array()
            .unwrap()
            .contains(&Value::from("send_messages")),
        "die Kanal-Ueberschreibung muss hier ankommen: {nachher}"
    );
    // Auf Serverebene ist das Recht unveraendert da. Genau diese Differenz
    // ist der Grund fuer die Route.
    let (_, server) = get_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/permissions/@me"),
        &format!("Bearer {b}"),
    )
    .await;
    assert!(server["names"]
        .as_array()
        .unwrap()
        .contains(&Value::from("send_messages")));

    // Und die Pruefung sagt dasselbe wie die Auskunft.
    let (status, _) = post_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal_id}/messages"),
        &b,
        json!({"content": "darf nicht"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Wird VIEW_CHANNEL genommen, ist die Menge leer — und das ist kein 404:
    // diese Route ist die Auskunft, nicht die Pruefung.
    let (status, _) = mit_methode(
        &app,
        "PUT",
        &format!("/api/v1/channels/{kanal_id}/permissions/{b_id}"),
        &a,
        Some(json!({"kind": "member", "deny": "32"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, leer) = get_mit_token(&app, &pfad, &format!("Bearer {b}")).await;
    assert_eq!(status, StatusCode::OK, "{leer}");
    assert_eq!(leer["permissions"], "0");
    assert!(leer["names"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn mitglieder_und_ihre_rollen_ueber_rest() {
    let app = app();
    let a = mit_token(&app).await;
    let b = zweiter_nutzer(&app).await;
    let (gilde_id, _) = gilde_mit_kanal(&app, &a).await;
    let b_id = eigene_id(&app, &b).await;

    let (status, beitritt) = post_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/members/@me"),
        &b,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{beitritt}");
    // @everyone steht nie in der Liste: jedes Mitglied hat sie.
    assert_eq!(
        beitritt["role_ids"].as_array().unwrap().len(),
        0,
        "{beitritt}"
    );

    let (_, rolle) = post_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/roles"),
        &a,
        json!({"name": "Wache", "permissions": "2", "position": 3}),
    )
    .await;
    let rolle_id = rolle["id"].as_str().unwrap().to_owned();
    let zuweisung = format!("/api/v1/guilds/{gilde_id}/members/{b_id}/roles/{rolle_id}");

    let (status, mitglied) = mit_methode(&app, "PUT", &zuweisung, &a, None).await;
    assert_eq!(status, StatusCode::OK, "{mitglied}");
    assert_eq!(mitglied["user_id"], b_id);
    assert_eq!(mitglied["guild_id"], gilde_id);
    assert!(mitglied["joined_at_ms"].is_u64());
    assert_eq!(mitglied["role_ids"], json!([rolle_id]));

    let (status, liste) = get_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/members"),
        &format!("Bearer {b}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{liste}");
    assert_eq!(liste.as_array().unwrap().len(), 2);
    let seine = liste
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["user_id"] == b_id)
        .unwrap();
    assert_eq!(seine["role_ids"], json!([rolle_id]));

    // Jetzt hat b MANAGE_ROLES — aber keine Rolle ueber der eigenen, also
    // darf er sie sich nicht selbst wieder wegnehmen: Gleichstand verliert.
    let (status, _) = mit_methode(&app, "DELETE", &zuweisung, &b, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, mitglied) = mit_methode(&app, "DELETE", &zuweisung, &a, None).await;
    assert_eq!(status, StatusCode::OK, "{mitglied}");
    assert_eq!(mitglied["role_ids"], json!([]));
}

#[tokio::test]
async fn kanalueberschreibungen_ueber_rest() {
    let app = app();
    let a = mit_token(&app).await;
    let b = zweiter_nutzer(&app).await;
    let (gilde_id, kanal_id) = gilde_mit_kanal(&app, &a).await;
    post_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/members/@me"),
        &b,
        json!({}),
    )
    .await;
    let pfad = format!("/api/v1/channels/{kanal_id}/permissions");

    let (status, leer) = get_mit_token(&app, &pfad, &format!("Bearer {a}")).await;
    assert_eq!(status, StatusCode::OK, "{leer}");
    assert!(leer.as_array().unwrap().is_empty());

    // 200 und nicht 201: ein PUT setzt den Zustand, und der Client
    // interessiert nicht, ob es ihn vorher gab.
    let (status, regel) = mit_methode(
        &app,
        "PUT",
        &format!("{pfad}/{gilde_id}"),
        &a,
        Some(json!({"kind": "role", "deny": "64"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{regel}");
    assert_eq!(regel["kind"], "role");
    assert_eq!(regel["target_id"], gilde_id);
    assert_eq!(regel["channel_id"], kanal_id);
    assert_eq!(regel["allow"], "0");
    assert_eq!(regel["deny"], "64");

    // Jetzt darf b lesen, aber nicht schreiben: 403 und nicht 404, denn den
    // Kanal sieht er.
    let (status, _) = post_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal_id}/messages"),
        &b,
        json!({"content": "hallo"}),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Eine Ueberschreibung, die ein Bit in beiden Mengen hat, wird
    // abgelehnt.
    let (status, antwort) = mit_methode(
        &app,
        "PUT",
        &format!("{pfad}/{gilde_id}"),
        &a,
        Some(json!({"kind": "role", "allow": "64", "deny": "64"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{antwort}");
    assert_eq!(antwort["field"], "allow");

    // Eine Art, die es nicht gibt, nennt ihr Feld.
    let (status, antwort) = mit_methode(
        &app,
        "PUT",
        &format!("{pfad}/{gilde_id}"),
        &a,
        Some(json!({"kind": "lagerfeuer"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{antwort}");

    // Die Art steht im Abfrageparameter, nicht im Koerper: ein DELETE mit
    // Koerper geht durch manche Vermittler nicht hindurch.
    let (status, _) = mit_methode(
        &app,
        "DELETE",
        &format!("{pfad}/{gilde_id}?kind=role"),
        &a,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, leer) = get_mit_token(&app, &pfad, &format!("Bearer {a}")).await;
    assert!(leer.as_array().unwrap().is_empty());

    // Ohne `kind` ist die Anfrage unvollstaendig.
    let (status, _) = mit_methode(&app, "DELETE", &format!("{pfad}/{gilde_id}"), &a, None).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn ein_verborgener_kanal_fehlt_in_der_liste_und_gibt_404() {
    let app = app();
    let a = mit_token(&app).await;
    let b = zweiter_nutzer(&app).await;
    let (gilde_id, kanal_id) = gilde_mit_kanal(&app, &a).await;
    post_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/members/@me"),
        &b,
        json!({}),
    )
    .await;

    mit_methode(
        &app,
        "PUT",
        &format!("/api/v1/channels/{kanal_id}/permissions/{gilde_id}"),
        &a,
        Some(json!({"kind": "role", "deny": "32"})),
    )
    .await;

    let (status, liste) = get_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/channels"),
        &format!("Bearer {b}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    // Nicht die Laenge: die Vorlage legt beim Anlegen einen Kanal
    // "allgemein" mit an, und der bleibt sichtbar. Gefragt ist, ob
    // **dieser** Kanal fehlt.
    assert!(
        !enthaelt_kanal(&liste, &kanal_id),
        "der verborgene Kanal steht in der Liste: {liste}"
    );

    for (methode, pfad) in [
        ("GET", format!("/api/v1/channels/{kanal_id}/messages")),
        ("GET", format!("/api/v1/channels/{kanal_id}/permissions")),
    ] {
        let (status, antwort) = mit_methode(&app, methode, &pfad, &b, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{methode} {pfad}");
        assert_eq!(antwort["type"], "urn:rookery:error:not-found");
    }

    // Der Inhaber sieht ihn weiter — er umgeht die Auswertung vollstaendig.
    let (_, liste) = get_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/channels"),
        &format!("Bearer {a}"),
    )
    .await;
    assert!(enthaelt_kanal(&liste, &kanal_id), "{liste}");
}

#[tokio::test]
async fn ohne_manage_roles_gibt_es_403_und_keine_vorschau() {
    let app = app();
    let a = mit_token(&app).await;
    let b = zweiter_nutzer(&app).await;
    let (gilde_id, kanal_id) = gilde_mit_kanal(&app, &a).await;
    post_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/members/@me"),
        &b,
        json!({}),
    )
    .await;

    // Lesen darf jedes Mitglied: Rollennamen stehen an jedem Mitglied und in
    // jeder Ueberschreibung.
    let (status, _) = get_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/roles"),
        &format!("Bearer {b}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    for (methode, pfad, body) in [
        (
            "POST",
            format!("/api/v1/guilds/{gilde_id}/roles"),
            Some(json!({"name": "Wache"})),
        ),
        (
            "PATCH",
            format!("/api/v1/guilds/{gilde_id}/roles"),
            Some(json!([])),
        ),
        (
            "PATCH",
            format!("/api/v1/guilds/{gilde_id}/roles/{gilde_id}"),
            Some(json!({"permissions": "0"})),
        ),
        (
            "DELETE",
            format!("/api/v1/guilds/{gilde_id}/roles/{gilde_id}"),
            None,
        ),
        (
            "GET",
            format!("/api/v1/guilds/{gilde_id}/roles/{gilde_id}/view"),
            None,
        ),
        (
            "PUT",
            format!("/api/v1/channels/{kanal_id}/permissions/{gilde_id}"),
            Some(json!({"kind": "role"})),
        ),
    ] {
        let (status, antwort) = mit_methode(&app, methode, &pfad, &b, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{methode} {pfad}: {antwort}");
        assert_eq!(antwort["type"], "urn:rookery:error:forbidden");
    }
}

#[tokio::test]
async fn die_vorschau_zeigt_die_rechte_der_rolle_je_kanal() {
    let app = app();
    let token = mit_token(&app).await;
    let (gilde_id, kanal_id) = gilde_mit_kanal(&app, &token).await;
    let (_, rolle) = post_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/roles"),
        &token,
        json!({"name": "Rat", "permissions": "128", "position": 3}),
    )
    .await;
    let rolle_id = rolle["id"].as_str().unwrap().to_owned();

    // Der Kanal ist fuer alle zu, fuer diese Rolle offen.
    mit_methode(
        &app,
        "PUT",
        &format!("/api/v1/channels/{kanal_id}/permissions/{gilde_id}"),
        &token,
        Some(json!({"kind": "role", "deny": "32"})),
    )
    .await;
    mit_methode(
        &app,
        "PUT",
        &format!("/api/v1/channels/{kanal_id}/permissions/{rolle_id}"),
        &token,
        Some(json!({"kind": "role", "allow": "32"})),
    )
    .await;

    let (status, ansicht) = get_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/roles/{rolle_id}/view"),
        &format!("Bearer {token}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ansicht}");
    assert_eq!(ansicht["role_id"], rolle_id);
    // @everyone (16224) plus MANAGE_MESSAGES (128) — und nicht die Rechte
    // dessen, der hinschaut.
    assert_eq!(ansicht["permissions"], "16352");
    // Der Kanal mit der Ueberschreibung, nicht der erste: die Vorlage legt
    // "allgemein" mit an, und dort gilt unveraendert die Serverebene.
    let kanaele = ansicht["channels"].as_array().unwrap();
    let dieser = kanaele
        .iter()
        .find(|k| k["channel_id"] == serde_json::json!(kanal_id))
        .unwrap_or_else(|| panic!("Kanal fehlt in der Vorschau: {ansicht}"));
    assert_eq!(dieser["permissions"], "16352");
}

#[tokio::test]
async fn eine_id_die_keine_ist_gibt_400() {
    let app = app();
    let token = mit_token(&app).await;
    let (status, _) = get_mit_token(
        &app,
        "/api/v1/guilds/keine-zahl/channels",
        &format!("Bearer {token}"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// `DELETE` mit Token.
async fn delete_mit_token(app: &Router, pfad: &str, token: &str) -> (StatusCode, Value) {
    anfrage(
        app,
        Request::builder()
            .method("DELETE")
            .uri(pfad)
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await
}

/// Legt einen zweiten Nutzer an und gibt sein Token zurueck.
async fn zweites_token(app: &Router) -> String {
    post(
        app,
        "/api/v1/auth/register",
        json!({
            "username": "dohle",
            "display_name": "Dohle",
            "email": "d@example.com",
            "password": "korrekt pferd batterie",
        }),
    )
    .await;
    let (_, body) = post(
        app,
        "/api/v1/auth/login",
        json!({"identifier": "dohle", "password": "korrekt pferd batterie"}),
    )
    .await;
    body["token"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn die_geraeteliste_zeigt_nur_die_eigenen_sitzungen() {
    let app = app();
    let eigenes = mit_token(&app).await;
    zweites_token(&app).await;

    let (status, liste) = get_mit_token(
        &app,
        "/api/v1/users/@me/sessions",
        &format!("Bearer {eigenes}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(liste.as_array().unwrap().len(), 1, "{liste}");
    assert_eq!(liste[0]["is_current"], true);
    // Die ID ist ein Dezimalstring wie jede Snowflake in JSON.
    assert!(liste[0]["id"].is_string(), "{liste}");
}

#[tokio::test]
async fn eine_fremde_sitzung_laesst_sich_nicht_beenden() {
    // Hier sass das Loch: die Route verglich session.user_id mit sich
    // selbst, also mit nichts. Wer eine fremde Sitzungs-ID kannte, konnte
    // sie abmelden.
    let app = app();
    let angreifer = mit_token(&app).await;
    let opfer = zweites_token(&app).await;

    let (_, liste) = get_mit_token(
        &app,
        "/api/v1/users/@me/sessions",
        &format!("Bearer {opfer}"),
    )
    .await;
    let fremde_id = liste[0]["id"].as_str().unwrap().to_owned();

    let (status, _) = delete_mit_token(
        &app,
        &format!("/api/v1/users/@me/sessions/{fremde_id}"),
        &angreifer,
    )
    .await;
    // 404, nicht 403: ein 403 verraet, dass die Sitzung existiert.
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Und das Token des Opfers gilt weiter.
    let (status, _) = get_mit_token(&app, "/api/v1/users/@me", &format!("Bearer {opfer}")).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn den_anzeigenamen_aendern() {
    let app = app();
    let token = mit_token(&app).await;

    let (status, body) = anfrage(
        &app,
        Request::builder()
            .method("PATCH")
            .uri("/api/v1/users/@me")
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from(
                json!({"display_name": "  Die Kraehe  "}).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["display_name"], "Die Kraehe");

    // Und er steht danach auch in der eigenen Auskunft.
    let (_, ich) = get_mit_token(&app, "/api/v1/users/@me", &format!("Bearer {token}")).await;
    assert_eq!(ich["display_name"], "Die Kraehe");
}

#[tokio::test]
async fn die_oeffentliche_auskunft_zeigt_keine_adresse() {
    let app = app();
    let token = mit_token(&app).await;
    let (_, ich) = get_mit_token(&app, "/api/v1/users/@me", &format!("Bearer {token}")).await;
    let id = ich["id"].as_str().unwrap().to_owned();

    let fremd = zweites_token(&app).await;
    let (status, body) = get_mit_token(
        &app,
        &format!("/api/v1/users/{id}"),
        &format!("Bearer {fremd}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["username"], "kraehe");
    // Die Adresse gehoert nicht in eine Auskunft an Dritte.
    assert!(body["email"].is_null(), "{body}");
}

// ── Dateien ──────────────────────────────────────────────────────────────

/// Ein kurzes, gueltiges PNG — nur die Kennung, mehr prueft der Server
/// nicht.
fn png() -> Vec<u8> {
    let mut b = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    b.extend_from_slice(b"IHDR");
    b
}

/// Holt einen Pfad ohne Token und gibt Status, Koepfe und Rumpf zurueck.
async fn get_roh(
    app: &Router,
    pfad: &str,
    if_none_match: Option<&str>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let mut req = Request::builder().method("GET").uri(pfad);
    if let Some(wert) = if_none_match {
        req = req.header("if-none-match", wert);
    }
    let res = app
        .clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = res.status();
    let koepfe = res.headers().clone();
    let bytes = res.into_body().collect().await.unwrap().to_bytes().to_vec();
    (status, koepfe, bytes)
}

#[tokio::test]
async fn eine_abgelegte_datei_kommt_mit_den_schutzkoepfen_zurueck() {
    let (app, files) = app_mit_dateien();
    let datei = files.store(FilePurpose::Icon, png()).await.unwrap();

    // Ohne Token: ein <img> schickt keinen Authorization-Kopf.
    let (status, koepfe, rumpf) =
        get_roh(&app, &format!("/api/v1/files/{}", datei.key), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(rumpf, png());

    let kopf = |name: &str| {
        koepfe
            .get(name)
            .unwrap_or_else(|| panic!("Kopf {name} fehlt"))
            .to_str()
            .unwrap()
            .to_owned()
    };
    // Der selbst erkannte Typ, nicht der behauptete.
    assert_eq!(kopf("content-type"), "image/png");
    assert_eq!(kopf("x-content-type-options"), "nosniff");
    assert_eq!(
        kopf("content-security-policy"),
        "default-src 'none'; sandbox"
    );
    assert_eq!(kopf("content-disposition"), "inline");
    assert_eq!(kopf("cache-control"), "public, max-age=31536000, immutable");
    // Der ETag ist der Schluessel, in Anfuehrungszeichen.
    assert_eq!(kopf("etag"), format!("\"{}\"", datei.key));
}

#[tokio::test]
async fn ein_unbrauchbarer_und_ein_unbekannter_schluessel_geben_404() {
    let (app, _) = app_mit_dateien();

    // Der Pfadversuch, gegen den FileKey::parse steht; dann 63 Zeichen,
    // Grossbuchstaben, und ein formal richtiger Schluessel, zu dem es
    // nichts gibt. Alles vier ist dieselbe Antwort: 404. Ein 400 fuer die
    // ersten drei wuerde verraten, welche Form die richtige ist.
    for pfad in [
        "/api/v1/files/..%2F..%2Fetc%2Fpasswd",
        &format!("/api/v1/files/{}", "a".repeat(63)),
        &format!("/api/v1/files/{}", "A".repeat(64)),
        &format!("/api/v1/files/{}", FileKey::from_content(b"nie abgelegt")),
    ] {
        let (status, koepfe, rumpf) = get_roh(&app, pfad, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{pfad}");
        assert_eq!(
            koepfe.get("content-type").unwrap(),
            "application/problem+json",
            "{pfad}",
        );
        let problem: Value = serde_json::from_slice(&rumpf).unwrap();
        assert_eq!(problem["type"], "urn:rookery:error:not-found", "{pfad}");
        assert_eq!(problem["status"], 404, "{pfad}");
    }
}

#[tokio::test]
async fn ein_passendes_if_none_match_ergibt_304_ohne_rumpf() {
    let (app, files) = app_mit_dateien();
    let datei = files.store(FilePurpose::Banner, png()).await.unwrap();
    let pfad = format!("/api/v1/files/{}", datei.key);
    let etag = format!("\"{}\"", datei.key);

    for kandidat in [
        etag.clone(),
        // Schwach verglichen, so steht es in RFC 9110.
        format!("W/{etag}"),
        // In einer Liste, wie ein Browser sie schickt.
        format!("\"etwas anderes\", {etag}"),
        "*".to_owned(),
    ] {
        let (status, koepfe, rumpf) = get_roh(&app, &pfad, Some(&kandidat)).await;
        assert_eq!(status, StatusCode::NOT_MODIFIED, "{kandidat}");
        assert!(rumpf.is_empty(), "{kandidat}: 304 traegt keinen Rumpf");
        // Cache-Control und ETag bleiben dabei, damit der Zwischenspeicher
        // seine Frist erneuert.
        assert_eq!(koepfe.get("etag").unwrap(), etag.as_str(), "{kandidat}");
        assert!(koepfe.get("cache-control").is_some(), "{kandidat}");
    }

    // Ein ETag, der nicht passt, liefert die Datei.
    let (status, _, rumpf) = get_roh(&app, &pfad, Some("\"etwas anderes\"")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(rumpf, png());
}

// ── Serverlogo, Serverbanner und die Vorlagen ────────────────────────────

/// `PUT` mit Token und rohem Rumpf.
///
/// Ohne `Content-Type`: die Route ignoriert ihn ohnehin, die Art kommt aus
/// den ersten Bytes. Dass das so ist, haelt dieser Helfer schon durch seine
/// Form fest.
async fn put_bytes_mit_token(
    app: &Router,
    pfad: &str,
    token: &str,
    bytes: Vec<u8>,
) -> (StatusCode, Value) {
    anfrage(
        app,
        Request::builder()
            .method("PUT")
            .uri(pfad)
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from(bytes))
            .unwrap(),
    )
    .await
}

#[tokio::test]
async fn logo_und_banner_setzen_und_entfernen() {
    let (app, _) = app_mit_dateien();
    let token = mit_token(&app).await;
    let (gilde_id, _) = gilde_mit_kanal(&app, &token).await;
    let schluessel = FileKey::from_content(&png()).to_string();

    for weg in ["icon", "banner"] {
        // Setzen: 200 und der ganze Server, nicht 204. Der Aufrufer braucht
        // den neuen Schluessel, sonst muesste er gleich wieder fragen.
        let (status, body) = put_bytes_mit_token(
            &app,
            &format!("/api/v1/guilds/{gilde_id}/{weg}"),
            &token,
            png(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{weg}: {body}");
        // Der Schluessel, keine fertige Adresse: der Client baut
        // /api/v1/files/{key} selbst.
        assert_eq!(body[weg], schluessel, "{weg}: {body}");
        assert!(
            !body[weg].as_str().unwrap().contains('/'),
            "{weg}: der Wert ist ein Schluessel und keine URL",
        );

        // Und die Datei liegt danach unter genau dieser Adresse.
        let (status, _, rumpf) = get_roh(&app, &format!("/api/v1/files/{schluessel}"), None).await;
        assert_eq!(status, StatusCode::OK, "{weg}");
        assert_eq!(rumpf, png(), "{weg}");

        // Auch die Auskunft ueber den Server zeigt ihn.
        let (_, gezeigt) = get_mit_token(
            &app,
            &format!("/api/v1/guilds/{gilde_id}"),
            &format!("Bearer {token}"),
        )
        .await;
        assert_eq!(gezeigt[weg], schluessel, "{weg}: {gezeigt}");

        // Entfernen: wieder 200 mit dem Server, und das Feld ist weg —
        // skip_serializing_if, also kein `null`.
        let (status, body) =
            delete_mit_token(&app, &format!("/api/v1/guilds/{gilde_id}/{weg}"), &token).await;
        assert_eq!(status, StatusCode::OK, "{weg}: {body}");
        assert!(body[weg].is_null(), "{weg}: {body}");
        assert!(!body.to_string().contains(weg), "{weg}: {body}");

        // Die Bytes bleiben liegen: entfernt wird nur der Verweis. Warum,
        // steht im Modulkommentar von rookery_files::store.
        let (status, _, _) = get_roh(&app, &format!("/api/v1/files/{schluessel}"), None).await;
        assert_eq!(status, StatusCode::OK, "{weg}");
    }
}

#[tokio::test]
async fn ein_nichtbesitzer_bekommt_404_auf_logo_und_banner() {
    let (app, _) = app_mit_dateien();
    let besitzer = mit_token(&app).await;
    let (gilde_id, _) = gilde_mit_kanal(&app, &besitzer).await;
    let fremd = zweites_token(&app).await;

    for weg in ["icon", "banner"] {
        let (status, problem) = put_bytes_mit_token(
            &app,
            &format!("/api/v1/guilds/{gilde_id}/{weg}"),
            &fremd,
            png(),
        )
        .await;
        // 404 und nicht 403: ein 403 auf einen Server, den es gibt,
        // verraet, dass es ihn gibt.
        assert_eq!(status, StatusCode::NOT_FOUND, "{weg}: {problem}");
        assert_eq!(problem["type"], "urn:rookery:error:not-found", "{weg}");

        let (status, _) =
            delete_mit_token(&app, &format!("/api/v1/guilds/{gilde_id}/{weg}"), &fremd).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{weg}");
    }

    // Und der Server hat danach weder Logo noch Banner.
    let (_, gezeigt) = get_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}"),
        &format!("Bearer {besitzer}"),
    )
    .await;
    assert!(gezeigt["icon"].is_null(), "{gezeigt}");
    assert!(gezeigt["banner"].is_null(), "{gezeigt}");
}

#[tokio::test]
async fn die_groessengrenze_haengt_an_der_route_und_nicht_an_der_ebene() {
    // Das ist der Punkt der Aufteilung: ein Banner darf 8 MiB wiegen, ein
    // Logo nur 2 MiB, und jeder andere Pfad behaelt axums Vorgabe von
    // 2 MiB. Eine Grenze an der /api/v1-Ebene haette alle drei auf 8 MiB
    // gehoben.
    let (app, _) = app_mit_dateien();
    let token = mit_token(&app).await;
    let (gilde_id, _) = gilde_mit_kanal(&app, &token).await;

    let mut dazwischen = png();
    dazwischen.resize(FilePurpose::Icon.max_bytes() + 1, 0);
    assert!(dazwischen.len() <= FilePurpose::Banner.max_bytes());

    // Als Logo lehnt schon der Router ab, bevor etwas gelesen wird. Dieser
    // 413 kommt damit von axum und nicht von ApiError, ist also kein
    // problem+json — eine bewusste Luecke, die der Kommentar an der Route
    // begruendet. Der Test haelt sie fest, damit sie niemand fuer ein
    // Versehen haelt und niemand sie still schliesst.
    let (status, rumpf) = put_bytes_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/icon"),
        &token,
        dazwischen.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(rumpf.is_null(), "noch kein problem+json: {rumpf}");

    // Als Banner geht dieselbe Datei durch.
    let (status, body) = put_bytes_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/banner"),
        &token,
        dazwischen.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["banner"],
        FileKey::from_content(&dazwischen).to_string()
    );
}

#[tokio::test]
async fn etwas_das_kein_bild_ist_wird_abgelehnt_und_nennt_das_feld() {
    let (app, _) = app_mit_dateien();
    let token = mit_token(&app).await;
    let (gilde_id, _) = gilde_mit_kanal(&app, &token).await;

    let (status, problem) = put_bytes_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/icon"),
        &token,
        br#"<svg xmlns="http://www.w3.org/2000/svg"/>"#.to_vec(),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{problem}");
    assert_eq!(problem["field"], "file", "{problem}");
}

#[tokio::test]
async fn der_content_type_der_anfrage_entscheidet_nichts() {
    // Die Art kommt aus den ersten Bytes. Ein Kopf, der etwas anderes
    // behauptet, aendert daran nichts — und ein Kopf, der ein PNG
    // verschweigt, auch nicht.
    let (app, _) = app_mit_dateien();
    let token = mit_token(&app).await;
    let (gilde_id, _) = gilde_mit_kanal(&app, &token).await;

    for behauptet in ["text/html", "application/json", "image/gif"] {
        let (status, body) = anfrage(
            &app,
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/guilds/{gilde_id}/icon"))
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", behauptet)
                .body(Body::from(png()))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{behauptet}: {body}");
        assert_eq!(body["icon"], FileKey::from_content(&png()).to_string());
    }

    // Ausgeliefert wird der selbst erkannte Typ und nicht der behauptete.
    let (_, koepfe, _) = get_roh(
        &app,
        &format!("/api/v1/files/{}", FileKey::from_content(&png())),
        None,
    )
    .await;
    assert_eq!(koepfe.get("content-type").unwrap(), "image/png");
}

#[tokio::test]
async fn die_vorlagenliste_kommt_ueber_rest() {
    let (app, _) = app_mit_dateien();
    let token = mit_token(&app).await;

    let (status, liste) =
        get_mit_token(&app, "/api/v1/guild-templates", &format!("Bearer {token}")).await;
    assert_eq!(status, StatusCode::OK, "{liste}");

    let namen: Vec<&str> = liste
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(namen, vec!["gaming", "schule", "freunde", "clubs", "leer"]);

    // Titel, Kanaele und Kategorien sind dabei — sonst muesste der Client
    // die Namen doppeln.
    assert_eq!(liste[0]["title"], "Gaming");
    assert_eq!(liste[0]["channels"][0], "allgemein");
    assert_eq!(liste[0]["categories"][0]["name"], "spiele");
    assert_eq!(liste[0]["categories"][0]["channels"][0], "spielsuche");

    // Und `leer` ist wirklich leer; genau das ist seine Aufgabe.
    assert_eq!(liste[4]["name"], "leer");
    assert!(liste[4]["channels"].as_array().unwrap().is_empty());
    assert!(liste[4]["categories"].as_array().unwrap().is_empty());

    // Ohne Anmeldung gibt es sie nicht.
    let (status, _, _) = get_roh(&app, "/api/v1/guild-templates", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
