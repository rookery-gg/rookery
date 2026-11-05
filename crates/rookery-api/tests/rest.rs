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
use rookery_chat::model::{ATTACHMENTS_MAX, ATTACHMENTS_REQUEST_MAX_BYTES};
use rookery_chat::store::{
    MemoryBanStore, MemoryChannelStore, MemoryGuildStore, MemoryInviteStore, MemoryMessageStore,
    MemoryOverwriteStore, MemoryRelationshipStore, MemoryRoleStore,
};
use rookery_chat::{Chat, Permissions, RecordedEvents, Stores};
use rookery_files::store::FileStore as _;
use rookery_files::{
    FileKey, FileKind, FilePurpose, Files, MemoryFileStore, StoredFile, UrlSigner,
};
use serde_json::{json, Value};
use tower::ServiceExt as _;

fn app() -> Router {
    app_mit_dateien().0
}

/// Das Geheimnis, mit dem die Tests signierte Adressen bauen.
///
/// Fest und im Test ausgeschrieben: die Adresse, die ein Test baut, muss
/// die sein, die der Server nachrechnet — mit einem gewuerfelten Wert
/// waere der Test genau dann gruen, wenn er nichts prueft.
const TEST_GEHEIMNIS: &[u8] = b"0123456789abcdef0123456789abcdef";

fn signer() -> Arc<UrlSigner> {
    Arc::new(UrlSigner::new(TEST_GEHEIMNIS).unwrap())
}

/// Wie [`app`], gibt aber den Dateidienst mit heraus.
///
/// Wer nur das Ausliefern pruefen will, legt die Datei damit direkt durch
/// den Dienst ab und holt sie ueber HTTP — ohne den Weg ueber eine
/// Hochlade-Route und deren Rechtepruefung.
fn app_mit_dateien() -> (Router, Arc<Files>) {
    let (app, files, _) = app_mit_dateispeicher();
    (app, files)
}

/// Wie [`app_mit_dateien`], gibt aber auch den Speicher **unter** dem
/// Dienst heraus.
///
/// Dafuer gibt es einen Grund: ein Test des Auslieferns will eine private
/// Zeile, ohne den Weg ueber eine Hochlade-Route und deren Rechtepruefung
/// zu gehen. Seit den Anhaengen gaebe es dafuer auch einen Zweck
/// ([`FilePurpose::Attachment`] liefert nicht oeffentlich aus), aber eine
/// Zeile direkt im Speicher prueft genau das, was die Auslieferungsroute
/// entscheidet, und nicht zusaetzlich den halben Nachrichtenpfad.
fn app_mit_dateispeicher() -> (Router, Arc<Files>, Arc<MemoryFileStore>) {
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
    let dateispeicher = Arc::new(MemoryFileStore::new());
    let files = Arc::new(Files::new(
        Arc::clone(&dateispeicher) as Arc<dyn rookery_files::FileStore>
    ));
    let chat = Arc::new(Chat::new(
        Stores {
            guilds: Arc::new(MemoryGuildStore::new()),
            channels: Arc::new(MemoryChannelStore::new()),
            messages: Arc::new(MemoryMessageStore::new()),
            roles: Arc::new(MemoryRoleStore::new()),
            overwrites: Arc::new(MemoryOverwriteStore::new()),
            relationships: Arc::new(MemoryRelationshipStore::new()),
            bans: Arc::new(MemoryBanStore::new()),
            invites: Arc::new(MemoryInviteStore::new()),
        },
        auth.ids_shared(),
        Arc::new(RecordedEvents::new()),
        Arc::clone(&files),
    ));
    (
        rookery_api::router(AppState::new(auth, chat, Arc::clone(&files), signer())),
        files,
        dateispeicher,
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

/// Registriert und meldet einen Nutzer mit diesem Namen an.
///
/// Neben [`zweiter_nutzer`], das seinen Namen fest eingebaut hat: die
/// Verwaltung braucht bis zu vier Beteiligte — einen Inhaber, einen
/// Moderator, ein Ziel und einen Fremden —, und vier Helfer mit festen Namen
/// waeren viermal derselbe Rumpf. Der vorhandene bleibt, weil die Tests, die
/// ihn benutzen, ihren zweiten Nutzer beim Namen nennen.
async fn nutzer(app: &Router, name: &str) -> String {
    post(
        app,
        "/api/v1/auth/register",
        json!({
            "username": name,
            "email": format!("{name}@example.com"),
            "password": "korrekt pferd batterie",
        }),
    )
    .await;
    let (_, body) = post(
        app,
        "/api/v1/auth/login",
        json!({"identifier": name, "password": "korrekt pferd batterie"}),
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

/// Holt `beitreter` in die Gilde — ueber eine Einladung, denn das ist der
/// einzige Weg hinein.
///
/// Bis zu den Einladungen stand an den Aufrufstellen
/// `POST /api/v1/guilds/{id}/members/@me`. Die Tests, die ihn benutzten,
/// pruefen weiter dasselbe wie vorher: nicht den Beitritt, sondern was
/// **danach** gilt. Der Weg hinein steckt darum in diesem Helfer und nicht
/// sechsmal im Testkoerper — und wenn er sich noch einmal aendert, aendert
/// er sich an einer Stelle.
///
/// Gibt die `MemberBody`-Antwort heraus und prueft dabei die beiden
/// Statuscodes, auf die es ankommt: `201` beim Anlegen des Links (ein Code
/// entsteht), `200` beim Einloesen (angelegt wird eine Mitgliedschaft, und
/// ob sie gerade entstand, unterscheidet diese Antwort nicht).
async fn beitreten(app: &Router, gilde_id: &str, inhaber: &str, beitreter: &str) -> Value {
    let (status, einladung) = post_mit_token(
        app,
        &format!("/api/v1/guilds/{gilde_id}/invites"),
        inhaber,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{einladung}");
    let code = einladung["code"].as_str().unwrap();

    let (status, mitglied) = post_mit_token(
        app,
        &format!("/api/v1/invites/{code}"),
        beitreter,
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{mitglied}");
    mitglied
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
        // Der Beitritt stand hier als `POST .../members/@me`, bis die
        // Einladungen ihn ersetzten. Jetzt stehen die beiden Pfade da, die
        // es wirklich gibt: der Link, mit dem man einlaedt, und der Weg
        // hinaus.
        ("POST", format!("/api/v1/guilds/{gilde_id}/invites")),
        ("DELETE", format!("/api/v1/guilds/{gilde_id}/members/@me")),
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
async fn die_kanalliste_wird_in_einem_zug_umsortiert() {
    let app = app();
    let token = mit_token(&app).await;
    let (gilde_id, kanal_id) = gilde_mit_kanal(&app, &token).await;
    let pfad = format!("/api/v1/guilds/{gilde_id}/channels");

    let (_, kategorie) = post_mit_token(
        &app,
        &pfad,
        &token,
        json!({"name": "Dach", "kind": "category", "position": 2}),
    )
    .await;
    let kategorie_id = kategorie["id"].as_str().unwrap().to_owned();

    // Ohne Token gar nichts, und zwar bevor der Koerper etwas bewirkt.
    let (status, _) = anfrage(
        &app,
        Request::builder()
            .method("PATCH")
            .uri(&pfad)
            .header("content-type", "application/json")
            .body(Body::from(json!([]).to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // `parent_id` ist Pflicht und keine Vorgabe: ein Eintrag dieser Liste
    // ist die vollstaendige Aussage ueber einen Kanal, und ein
    // weggelassenes Feld duerfte nicht stillschweigend „keine Kategorie"
    // heissen. Der JSON-Extraktor lehnt den Koerper ab, bevor der Dienst
    // ihn sieht -- darum 422 und kein `problem+json`.
    let (status, _) = patch_mit_token(
        &app,
        &pfad,
        &token,
        json!([{"id": kanal_id, "position": 1}]),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // Verschieben und in die Kategorie ziehen, in einer Anfrage: zwei
    // Anfragen haetten dazwischen einen Zustand, in dem zwei Kanaele
    // dieselbe Stelle beanspruchen.
    let (status, liste) = patch_mit_token(
        &app,
        &pfad,
        &token,
        json!([{"id": kanal_id, "position": 3, "parent_id": kategorie_id}]),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{liste}");
    let verschoben = liste
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == kanal_id.as_str())
        .unwrap();
    assert_eq!(verschoben["position"], 3);
    // Die ID steht als Dezimalstring in der Antwort, wie ueberall in dieser
    // API: ab 2^53 rundet JavaScript eine Zahl still.
    assert_eq!(verschoben["parent_id"], kategorie_id.as_str());
    // Und die Antwort ist die ganze Liste, aufsteigend nach Stelle -- nicht
    // nur der verschobene Kanal.
    assert_eq!(
        liste
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["position"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        vec![0, 2, 3],
    );

    // Und wieder heraus: `null` heisst „in keiner Kategorie".
    let (status, liste) = patch_mit_token(
        &app,
        &pfad,
        &token,
        json!([{"id": kanal_id, "position": 1, "parent_id": null}]),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{liste}");
    let verschoben = liste
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == kanal_id.as_str())
        .unwrap();
    // Das Feld **fehlt**, statt `null` zu tragen: dieselbe Entscheidung wie
    // bei `guild_id` eines Kanals ohne Server, und mit derselben Wirkung —
    // TypeScript muss den Fall unterscheiden.
    assert!(verschoben.get("parent_id").is_none(), "{verschoben}");

    // Wer nicht verwalten darf, bekommt 403 und nicht etwa eine stille
    // Ablehnung: dass es den Server gibt, weiss ein Mitglied schon.
    let b = zweiter_nutzer(&app).await;
    beitreten(&app, &gilde_id, &token, &b).await;
    let (status, body) = patch_mit_token(
        &app,
        &pfad,
        &b,
        json!([{"id": kanal_id, "position": 0, "parent_id": null}]),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["type"], "urn:rookery:error:forbidden");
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

    // Hinein kommt man nur ueber eine Einladung; die Antwort ist 200 und
    // nicht 201, weil angelegt eine Mitgliedschaft wird und diese Antwort
    // nicht unterscheidet, ob sie gerade entstand. Beides prueft
    // [`beitreten`].
    let member = beitreten(&app, &gilde_id, &a, &b).await;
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

    beitreten(&app, &gilde_id, &a, &b).await;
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
    beitreten(&app, &gilde_id, &a, &b).await;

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

    let beitritt = beitreten(&app, &gilde_id, &a, &b).await;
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
    beitreten(&app, &gilde_id, &a, &b).await;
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
    beitreten(&app, &gilde_id, &a, &b).await;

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
    beitreten(&app, &gilde_id, &a, &b).await;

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

// ── Signierte Adressen fuer private Dateien ──────────────────────────────

/// Jetzt, in Millisekunden seit der Unix-Epoche.
///
/// Die Route prueft gegen die Systemuhr und nicht gegen die eingesteckte
/// `Clock` des Anmeldedienstes; der Grund steht am Handler. Ein Test, der
/// signierte Adressen baut, muss darum dieselbe Uhr benutzen.
///
/// Seit den Timeouts hat er einen zweiten Benutzerkreis, und zwar aus
/// demselben Grund: `rookery_chat::store::now_ms` liest dieselbe Systemuhr,
/// und `check_timeout` lehnt jeden Zeitpunkt in der Vergangenheit ab — eine
/// feste Zahl im Test waere nach dem ersten Lauf Vergangenheit. Er steht
/// trotzdem hier und nicht oben bei den uebrigen Helfern, damit der Diff
/// dieses Schrittes keine Zeile verschiebt, die mit ihm nichts zu tun hat.
fn jetzt_ms() -> u64 {
    u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

/// Legt eine Datei ab, die **nicht** oeffentlich ausgeliefert werden darf.
///
/// Direkt in den Speicher und nicht durch den Dienst: einen privaten Zweck
/// gibt es noch nicht, siehe [`app_mit_dateispeicher`].
async fn private_datei(speicher: &MemoryFileStore) -> FileKey {
    let bytes = png();
    let datei = StoredFile {
        key: FileKey::from_content(&bytes),
        kind: FileKind::Png,
        bytes,
        public_delivery: false,
    };
    let key = datei.key.clone();
    speicher.put(datei).await.unwrap();
    key
}

#[tokio::test]
async fn ein_logo_kommt_weiter_ohne_signatur_heraus() {
    // Der Test, der die signierte Auslieferung von einem Rueckschritt
    // trennt. Ein Logo, das nur noch mit kurzlebiger Signatur laedt,
    // bricht jede Einladungsseite und jeden Zwischenspeicher — und das
    // faellt ohne diesen Test erst jemandem auf, der eine Einladung
    // oeffnet.
    let (app, files) = app_mit_dateien();
    for zweck in FilePurpose::ALL.iter().copied() {
        let datei = files.store(zweck, png()).await.unwrap();
        let (status, _, rumpf) = get_roh(&app, &format!("/api/v1/files/{}", datei.key), None).await;
        assert_eq!(status, StatusCode::OK, "{zweck:?}");
        assert_eq!(rumpf, png(), "{zweck:?}");

        // Und eine unbrauchbare Signatur an einer oeffentlichen Datei
        // aendert daran nichts: geprueft wird sie dort gar nicht. Ein 400
        // aus der Extraktion waere hier der Fehler — `exp` ist darum eine
        // Zeichenkette und keine Zahl.
        let (status, _, rumpf) = get_roh(
            &app,
            &format!("/api/v1/files/{}?exp=uebermorgen&sig=", datei.key),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{zweck:?}");
        assert_eq!(rumpf, png(), "{zweck:?}");
    }
}

#[tokio::test]
async fn eine_private_datei_ohne_gueltige_signatur_ist_nicht_von_einer_fehlenden_zu_unterscheiden()
{
    let (app, _, speicher) = app_mit_dateispeicher();
    let key = private_datei(&speicher).await;
    let signer = signer();

    // Die Antwort auf einen Schluessel, den niemand abgelegt hat. Alles
    // Folgende muss **genau** so aussehen: wer einen Schluessel bilden
    // kann, hat die Bytes, und ein unterscheidbarer Fehler sagt ihm, dass
    // sie in dieser Rookery liegen. Genau diese Frage soll
    // unbeantwortbar sein.
    let unbekannt = FileKey::from_content(b"nie abgelegt");
    let (status, koepfe, rumpf) = get_roh(&app, &format!("/api/v1/files/{unbekannt}"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let vorbild: Value = serde_json::from_slice(&rumpf).unwrap();
    let vorbild_typ = koepfe.get("content-type").unwrap().clone();

    let abgelaufen = jetzt_ms() - 1;
    let gueltig_bis = jetzt_ms() + 60_000;
    let echte = signer.sign(&key, gueltig_bis);
    for anhang in [
        // Gar keine Signatur.
        String::new(),
        // Nur der Ablauf, nur die Signatur.
        format!("?exp={gueltig_bis}"),
        format!("?sig={echte}"),
        // Abgelaufen, aber echt signiert.
        format!("?exp={abgelaufen}&sig={}", signer.sign(&key, abgelaufen)),
        // Echte Signatur, umgeschriebener Ablauf.
        format!("?exp={}&sig={echte}", gueltig_bis + 1),
        // Signatur eines fremden Geheimnisses.
        format!(
            "?exp={gueltig_bis}&sig={}",
            UrlSigner::new(b"ffffffffffffffffffffffffffffffff")
                .unwrap()
                .sign(&key, gueltig_bis)
        ),
        // Unbrauchbarer Ablauf, unbrauchbare Signatur.
        format!("?exp=bald&sig={echte}"),
        format!("?exp={gueltig_bis}&sig=keine"),
    ] {
        let (status, koepfe, rumpf) =
            get_roh(&app, &format!("/api/v1/files/{key}{anhang}"), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{anhang:?}");
        assert_eq!(
            koepfe.get("content-type").unwrap(),
            &vorbild_typ,
            "{anhang:?}"
        );
        let problem: Value = serde_json::from_slice(&rumpf).unwrap();
        assert_eq!(problem, vorbild, "{anhang:?}");
        // Und kein ETag: er ist der Schluessel, also waere er die
        // Bestaetigung, nach der niemand fragen soll.
        assert!(koepfe.get("etag").is_none(), "{anhang:?}");
    }
}

#[tokio::test]
async fn eine_private_datei_mit_signatur_kommt_mit_denselben_koepfen_heraus() {
    let (app, _, speicher) = app_mit_dateispeicher();
    let key = private_datei(&speicher).await;

    let exp = jetzt_ms() + 60_000;
    let sig = signer().sign(&key, exp);
    let (status, koepfe, rumpf) = get_roh(
        &app,
        &format!("/api/v1/files/{key}?exp={exp}&sig={sig}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(rumpf, png());

    let kopf = |name: &str| koepfe.get(name).unwrap().to_str().unwrap().to_owned();
    assert_eq!(kopf("content-type"), "image/png");
    assert_eq!(kopf("x-content-type-options"), "nosniff");
    // Die CSP traegt das, was die eigene Auslieferungsdomaene tragen
    // wuerde, solange es sie nicht gibt.
    assert_eq!(
        kopf("content-security-policy"),
        "default-src 'none'; sandbox"
    );
    assert_eq!(kopf("content-disposition"), "inline");
    // `immutable` bleibt richtig: der Inhalt unter diesem Schluessel kann
    // sich nicht aendern. Dass die Adresse sich mit `exp` aendert und ein
    // Zwischenspeicher darum je Zeitfenster eine Kopie haelt, ist der
    // Preis und steht am Handler.
    assert_eq!(kopf("cache-control"), "public, max-age=31536000, immutable");
    assert_eq!(kopf("etag"), format!("\"{key}\""));
}

#[tokio::test]
async fn etag_und_304_gelten_auch_hinter_einer_signatur() {
    let (app, _, speicher) = app_mit_dateispeicher();
    let key = private_datei(&speicher).await;
    let etag = format!("\"{key}\"");

    let exp = jetzt_ms() + 60_000;
    let sig = signer().sign(&key, exp);
    let pfad = format!("/api/v1/files/{key}?exp={exp}&sig={sig}");

    let (status, koepfe, rumpf) = get_roh(&app, &pfad, Some(&etag)).await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert!(rumpf.is_empty());
    assert_eq!(koepfe.get("etag").unwrap(), etag.as_str());

    // Und ohne Signatur gibt derselbe `If-None-Match` **kein** 304: ein
    // 304 ist die Auskunft "die Datei gibt es und sie ist unveraendert",
    // und die steht hinter der Signatur. Darum prueft der Handler sie vor
    // dem ETag.
    let (status, _, _) = get_roh(&app, &format!("/api/v1/files/{key}"), Some(&etag)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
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

/// `PUT` mit Token. Die Beziehungspfade sind die ersten, die es brauchen:
/// annehmen und blockieren sind idempotent, und darum `PUT` und nicht `POST`.
async fn put_mit_token(app: &Router, pfad: &str, token: &str) -> (StatusCode, Value) {
    anfrage(
        app,
        Request::builder()
            .method("PUT")
            .uri(pfad)
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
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

#[tokio::test]
async fn eine_freundschaft_ueber_die_rest_pfade() {
    // Der ganze Weg: anfragen an einen **exakten** Namen, annehmen,
    // entfernen. Die IDs stehen als Dezimalstrings in der Antwort, wie
    // ueberall in dieser API.
    let app = app();
    let a = mit_token(&app).await;
    let b = zweites_token(&app).await;
    let a_id = eigene_id(&app, &a).await;
    let b_id = eigene_id(&app, &b).await;

    let (status, body) = post_mit_token(
        &app,
        "/api/v1/users/@me/relationships",
        &a,
        json!({"username": "dohle"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["user_id"], a_id);
    assert_eq!(body["other_id"], b_id);
    assert_eq!(body["state"], "pending_outgoing");
    assert!(body["created_at_ms"].as_u64().unwrap() > 0, "{body}");

    // Die Gegenseite sieht ihre eigene Sicht derselben Beziehung.
    let (status, liste) = get_mit_token(
        &app,
        "/api/v1/users/@me/relationships",
        &format!("Bearer {b}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{liste}");
    assert_eq!(liste.as_array().unwrap().len(), 1);
    assert_eq!(liste[0]["user_id"], b_id);
    assert_eq!(liste[0]["state"], "pending_incoming");
    // Der Anzeigename des anderen steht hier nicht: dafuer gibt es
    // GET /api/v1/users/{id}, und zwei Quellen fuer denselben Namen waeren
    // eine zu viel.
    assert!(liste[0].get("display_name").is_none(), "{liste}");

    let (status, body) =
        put_mit_token(&app, &format!("/api/v1/users/@me/relationships/{a_id}"), &b).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "friend");

    // Entfernen: dieselbe Route wie Ablehnen und Zuruecknehmen.
    let (status, _) =
        delete_mit_token(&app, &format!("/api/v1/users/@me/relationships/{b_id}"), &a).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, liste) = get_mit_token(
        &app,
        "/api/v1/users/@me/relationships",
        &format!("Bearer {a}"),
    )
    .await;
    assert_eq!(liste.as_array().unwrap().len(), 0, "{liste}");
}

#[tokio::test]
async fn ein_unbekannter_name_und_ein_block_geben_dieselbe_antwort() {
    // Der Punkt, auf den es ankommt: wer blockiert wurde, soll es nicht an
    // einer anderen Antwort merken als jemand, der einen Namen raet, den es
    // nicht gibt. Darum werden die beiden Antworten hier **verglichen** und
    // nicht nur je einzeln geprueft.
    let app = app();
    let a = mit_token(&app).await;
    let b = zweites_token(&app).await;
    let a_id = eigene_id(&app, &a).await;

    let (status_unbekannt, unbekannt) = post_mit_token(
        &app,
        "/api/v1/users/@me/relationships",
        &a,
        json!({"username": "gibtsnicht"}),
    )
    .await;
    assert_eq!(status_unbekannt, StatusCode::NOT_FOUND, "{unbekannt}");

    // b blockiert a; a fragt b an.
    let (status, body) = put_mit_token(&app, &format!("/api/v1/users/@me/blocks/{a_id}"), &b).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["state"], "blocked");

    let (status_blockiert, blockiert) = post_mit_token(
        &app,
        "/api/v1/users/@me/relationships",
        &a,
        json!({"username": "dohle"}),
    )
    .await;
    assert_eq!(status_blockiert, status_unbekannt);
    // Gleiche Form, gleicher Code, gleicher Text — nur die Instanz-URL
    // darf sich unterscheiden, und die tut es hier nicht einmal.
    assert_eq!(blockiert, unbekannt, "unterscheidbare Antworten");

    // a sieht in seiner Liste nichts davon.
    let (_, liste) = get_mit_token(
        &app,
        "/api/v1/users/@me/relationships",
        &format!("Bearer {a}"),
    )
    .await;
    assert_eq!(liste.as_array().unwrap().len(), 0, "{liste}");

    // Und nach dem Entblocken geht es wieder.
    let (status, _) = delete_mit_token(&app, &format!("/api/v1/users/@me/blocks/{a_id}"), &b).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (status, body) = post_mit_token(
        &app,
        "/api/v1/users/@me/relationships",
        &a,
        json!({"username": "dohle"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

#[tokio::test]
async fn der_name_wird_exakt_genommen_und_nicht_gesucht() {
    // Gross- und Kleinschreibung spielt keine Rolle — `username` ist
    // ohnehin unabhaengig davon eindeutig. Ein **Teil** des Namens findet
    // dagegen niemanden: es gibt keine Suche, und das ist Absicht.
    let app = app();
    let a = mit_token(&app).await;
    zweites_token(&app).await;

    for name in ["doh", "dohle2", "ohle", "*"] {
        let (status, body) = post_mit_token(
            &app,
            "/api/v1/users/@me/relationships",
            &a,
            json!({"username": name}),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{name}: {body}");
    }

    let (status, body) = post_mit_token(
        &app,
        "/api/v1/users/@me/relationships",
        &a,
        json!({"username": "DoHlE"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

#[tokio::test]
async fn eine_anfrage_an_sich_selbst_gibt_400_und_nennt_das_feld() {
    // 400 und nicht 404: dass es den Nutzer gibt, weiss der Aufrufer — er
    // ist es selbst.
    let app = app();
    let a = mit_token(&app).await;

    let (status, body) = post_mit_token(
        &app,
        "/api/v1/users/@me/relationships",
        &a,
        json!({"username": "kraehe"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["field"], "user_id", "{body}");
}

#[tokio::test]
async fn die_beziehungspfade_brauchen_ein_token() {
    let app = app();
    let id = "123";
    for (methode, pfad) in [
        ("GET", "/api/v1/users/@me/relationships".to_owned()),
        ("POST", "/api/v1/users/@me/relationships".to_owned()),
        ("PUT", format!("/api/v1/users/@me/relationships/{id}")),
        ("DELETE", format!("/api/v1/users/@me/relationships/{id}")),
        ("PUT", format!("/api/v1/users/@me/blocks/{id}")),
        ("DELETE", format!("/api/v1/users/@me/blocks/{id}")),
    ] {
        let (status, body) = anfrage(
            &app,
            Request::builder()
                .method(methode)
                .uri(&pfad)
                .header("content-type", "application/json")
                .body(Body::from(json!({"username": "dohle"}).to_string()))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{methode} {pfad}: {body}");
    }
}

// ── Direktnachrichten ───────────────────────────────────────────────────

/// `PATCH` mit Token und Koerper.
async fn patch_mit_token(
    app: &Router,
    pfad: &str,
    token: &str,
    body: Value,
) -> (StatusCode, Value) {
    anfrage(
        app,
        Request::builder()
            .method("PATCH")
            .uri(pfad)
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from(body.to_string()))
            .unwrap(),
    )
    .await
}

/// Legt einen weiteren Nutzer an und gibt sein Token zurueck.
///
/// `zweites_token` legt „dohle" fest; fuer einen Gruppenkanal braucht es
/// einen dritten und vierten, und ein Name als Parameter ist weniger als
/// drei fast gleiche Funktionen.
async fn token_fuer(app: &Router, username: &str) -> String {
    post(
        app,
        "/api/v1/auth/register",
        json!({
            "username": username,
            "email": format!("{username}@example.com"),
            "password": "korrekt pferd batterie",
        }),
    )
    .await;
    let (_, body) = post(
        app,
        "/api/v1/auth/login",
        json!({"identifier": username, "password": "korrekt pferd batterie"}),
    )
    .await;
    body["token"].as_str().unwrap().to_owned()
}

/// Macht zwei Nutzer ueber die REST-Pfade zu Freunden.
///
/// Ueber die Pfade und nicht am Speicher vorbei: eine Direktnachricht setzt
/// eine Freundschaft voraus, und wenn die hier anders entstuende als im
/// Betrieb, prueften diese Tests eine Voraussetzung, die es so nicht gibt.
async fn befreunden(app: &Router, a: &str, b: &str, b_name: &str) {
    let (status, body) = post_mit_token(
        app,
        "/api/v1/users/@me/relationships",
        a,
        json!({"username": b_name}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let a_id = eigene_id(app, a).await;
    let (status, body) =
        put_mit_token(app, &format!("/api/v1/users/@me/relationships/{a_id}"), b).await;
    assert_eq!(status, StatusCode::OK, "{b_name}: {body}");
}

#[tokio::test]
async fn ein_einzelkanal_ueber_die_rest_pfade() {
    // Der ganze Weg: anlegen, auflisten, und die beiden Routen, die ein
    // Kanal ohne Server **nicht** nimmt. `guild_id` fehlt in der Antwort,
    // statt als "0" dazustehen -- eine ID, die wie eine gueltige aussieht,
    // waere der Weg, auf dem ein Kanal unter dem Schluessel "0" in einer
    // Kanalliste landet.
    let app = app();
    let a = mit_token(&app).await;
    let b = zweites_token(&app).await;
    befreunden(&app, &a, &b, "dohle").await;
    let a_id = eigene_id(&app, &a).await;
    let b_id = eigene_id(&app, &b).await;

    let (status, kanal) = post_mit_token(
        &app,
        "/api/v1/users/@me/channels",
        &a,
        json!({"recipient_id": b_id}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{kanal}");
    assert!(kanal.get("guild_id").is_none(), "{kanal}");
    assert_eq!(kanal["kind"], "dm");
    assert_eq!(kanal["name"], "");
    // Snowflakes als Dezimalstrings, auch in der Teilnehmerliste.
    let teilnehmer: Vec<&str> = kanal["recipient_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(teilnehmer.contains(&a_id.as_str()), "{kanal}");
    assert!(teilnehmer.contains(&b_id.as_str()), "{kanal}");
    let kanal_id = kanal["id"].as_str().unwrap().to_owned();

    // Idempotent, und auch von der anderen Seite aus: derselbe Kanal.
    let (status, noch_mal) = post_mit_token(
        &app,
        "/api/v1/users/@me/channels",
        &b,
        json!({"recipient_id": a_id}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{noch_mal}");
    assert_eq!(noch_mal["id"], kanal_id);

    // Beide finden ihn in ihrer Liste.
    for token in [&a, &b] {
        let (status, liste) = get_mit_token(
            &app,
            "/api/v1/users/@me/channels",
            &format!("Bearer {token}"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{liste}");
        assert_eq!(liste.as_array().unwrap().len(), 1, "{liste}");
        assert_eq!(liste[0]["id"], kanal_id);
    }

    // Umbenennen geht nicht: ein 1:1-Kanal hat keinen Namen.
    let (status, body) = patch_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal_id}"),
        &a,
        json!({"name": "mein Liebling"}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["field"], "channel_id", "{body}");

    // Und geloescht wird er auch nicht -- die Meldung sagt, was stattdessen
    // gilt. 400 und nicht 500: der Client nimmt den falschen Weg, er macht
    // technisch nichts falsch.
    let (status, body) = delete_mit_token(&app, &format!("/api/v1/channels/{kanal_id}"), &a).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["field"], "channel_id", "{body}");
    assert!(
        body["detail"].as_str().unwrap().contains("recipients/@me"),
        "{body}",
    );
}

#[tokio::test]
async fn ein_gruppenkanal_ueber_die_rest_pfade() {
    // Dieselbe Route mit einer Liste statt einer ID, dazu Aufnehmen,
    // Umbenennen und Verlassen.
    let app = app();
    let a = mit_token(&app).await;
    let b = zweites_token(&app).await;
    let c = token_fuer(&app, "elster").await;
    let d = token_fuer(&app, "rabe").await;
    befreunden(&app, &a, &b, "dohle").await;
    befreunden(&app, &a, &c, "elster").await;
    befreunden(&app, &a, &d, "rabe").await;
    let b_id = eigene_id(&app, &b).await;
    let c_id = eigene_id(&app, &c).await;
    let d_id = eigene_id(&app, &d).await;

    let (status, kanal) = post_mit_token(
        &app,
        "/api/v1/users/@me/channels",
        &a,
        json!({"recipient_ids": [b_id, c_id], "name": "Die Kraehen vom Dach"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{kanal}");
    assert_eq!(kanal["kind"], "group_dm");
    assert_eq!(kanal["name"], "Die Kraehen vom Dach");
    assert!(kanal.get("guild_id").is_none(), "{kanal}");
    assert_eq!(kanal["recipient_ids"].as_array().unwrap().len(), 3);
    let kanal_id = kanal["id"].as_str().unwrap().to_owned();

    // Aufnehmen darf jeder Teilnehmer, und nur einen eigenen Freund: `d`
    // ist ein Freund von `a` und nicht von `b`, also nimmt `a` ihn auf.
    let (status, erweitert) = put_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal_id}/recipients/{d_id}"),
        &a,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{erweitert}");
    assert_eq!(erweitert["recipient_ids"].as_array().unwrap().len(), 4);

    // Ein zweites Mal ist kein Fehler, auch von einem anderen Teilnehmer
    // aus: `PUT` ist idempotent.
    let (status, noch_mal) = put_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal_id}/recipients/{d_id}"),
        &b,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{noch_mal}");
    assert_eq!(noch_mal["recipient_ids"].as_array().unwrap().len(), 4);

    // Der Gruppenname aendert sich auf demselben Pfad wie der eines
    // Server-Kanals, hinter der Verzweigung an `guild_id`.
    let (status, umbenannt) = patch_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal_id}"),
        &c,
        json!({"name": "Die Kraehen"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{umbenannt}");
    assert_eq!(umbenannt["name"], "Die Kraehen");

    // Verlassen: danach ist der Kanal fuer `c` nicht mehr da, und jeder
    // weitere Versuch gibt 404 -- wie fuer jeden anderen Fremden auch.
    let (status, _) = delete_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal_id}/recipients/@me"),
        &c,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, liste) =
        get_mit_token(&app, "/api/v1/users/@me/channels", &format!("Bearer {c}")).await;
    assert_eq!(liste.as_array().unwrap().len(), 0, "{liste}");
    let (status, body) = patch_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal_id}"),
        &c,
        json!({"name": "trotzdem"}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[tokio::test]
async fn der_koerper_muss_genau_eines_der_beiden_felder_tragen() {
    // Ein DTO mit zwei `Option`-Feldern, und der Handler verzweigt. Keines
    // gesetzt ist keine Absicht, beide sind zwei -- in beiden Faellen 400
    // mit dem Feldnamen, damit der Client weiss, welches er meinte.
    let app = app();
    let a = mit_token(&app).await;
    let b = zweites_token(&app).await;
    befreunden(&app, &a, &b, "dohle").await;
    let b_id = eigene_id(&app, &b).await;

    for koerper in [
        json!({}),
        json!({"name": "ohne Teilnehmer"}),
        json!({"recipient_id": b_id, "recipient_ids": [b_id]}),
    ] {
        let (status, body) =
            post_mit_token(&app, "/api/v1/users/@me/channels", &a, koerper.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{koerper}: {body}");
        assert_eq!(body["field"], "recipient_id", "{koerper}: {body}");
    }
}

#[tokio::test]
async fn ohne_freundschaft_gibt_der_rest_pfad_404() {
    // Dieselbe Antwort wie bei einem unbekannten Nutzer, und mit demselben
    // Text: wer blockiert wurde, soll es nicht an einer anderen Antwort
    // merken, und dazu muessen beide Faelle ununterscheidbar sein.
    let app = app();
    let a = mit_token(&app).await;
    let b = zweites_token(&app).await;
    let b_id = eigene_id(&app, &b).await;

    let (status, body) = post_mit_token(
        &app,
        "/api/v1/users/@me/channels",
        &a,
        json!({"recipient_id": b_id}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let text_ohne_freundschaft = body["detail"].as_str().unwrap().to_owned();

    // Und ein Nutzer, den es gar nicht gibt, gibt genau dasselbe.
    let (status, body) = post_mit_token(
        &app,
        "/api/v1/users/@me/channels",
        &a,
        json!({"recipient_id": "123456789"}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["detail"].as_str().unwrap(), text_ohne_freundschaft);
}

#[tokio::test]
async fn die_dm_pfade_brauchen_ein_token() {
    let app = app();
    let id = "123";
    for (methode, pfad) in [
        ("GET", "/api/v1/users/@me/channels".to_owned()),
        ("POST", "/api/v1/users/@me/channels".to_owned()),
        ("PUT", format!("/api/v1/channels/{id}/recipients/{id}")),
        ("DELETE", format!("/api/v1/channels/{id}/recipients/@me")),
    ] {
        let (status, body) = anfrage(
            &app,
            Request::builder()
                .method(methode)
                .uri(&pfad)
                .header("content-type", "application/json")
                .body(Body::from(json!({"recipient_id": id}).to_string()))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{methode} {pfad}: {body}");
    }
}

// ── Pins, Erwaehnungen und Stummschalten ────────────────────────────────

/// `PUT` mit Token **und** Koerper.
///
/// `put_mit_token` schickt keinen, und die Einstellungen eines Kanals
/// brauchen einen. Zwei Hilfsfunktionen und nicht eine mit
/// `Option<Value>`: ein `None` am Aufruf laese sich schlechter als der
/// andere Name.
async fn put_mit_token_und_koerper(
    app: &Router,
    pfad: &str,
    token: &str,
    body: Value,
) -> (StatusCode, Value) {
    anfrage(
        app,
        Request::builder()
            .method("PUT")
            .uri(pfad)
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from(body.to_string()))
            .unwrap(),
    )
    .await
}

#[tokio::test]
async fn eine_nachricht_zeigt_erwaehnungen_als_dezimalstrings_und_pinned_immer() {
    let app = app();
    let token = mit_token(&app).await;
    let ich = eigene_id(&app, &token).await;
    let (_, kanal) = gilde_mit_kanal(&app, &token).await;

    // Ohne Erwaehnung: eine **leere Liste** und nicht `null`, und `pinned`
    // steht da, obwohl es `false` ist. Beides ist die Entscheidung an
    // `MessageBody`, und sie ist hier geprueft: ein weggelassenes Feld
    // waere im erzeugten TypeScript-Typ `undefined`.
    let (status, m) = post_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal}/messages"),
        &token,
        json!({"content": "hallo"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{m}");
    assert_eq!(m["mentions"], json!([]), "{m}");
    assert_eq!(m["pinned"], json!(false), "{m}");

    // Mit Erwaehnung: Dezimalstrings, wie jede ID in dieser API.
    let (status, m) = post_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal}/messages"),
        &token,
        json!({"content": format!("hallo <@{ich}>")}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{m}");
    assert_eq!(m["mentions"], json!([ich]), "{m}");
    assert!(m["mentions"][0].is_string(), "{m}");
    assert!(m["mentions"][0].as_str().unwrap().parse::<u64>().is_ok());
}

#[tokio::test]
async fn pins_ueber_die_rest_pfade() {
    let app = app();
    let token = mit_token(&app).await;
    let (_, kanal) = gilde_mit_kanal(&app, &token).await;

    let (_, m) = post_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal}/messages"),
        &token,
        json!({"content": "hallo"}),
    )
    .await;
    let nachricht = m["id"].as_str().unwrap().to_owned();

    // Am Anfang leer.
    let (status, liste) = get_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal}/pins"),
        &format!("Bearer {token}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{liste}");
    assert_eq!(liste, json!([]), "{liste}");

    // Anpinnen gibt die Nachricht mit gesetztem Feld.
    let (status, gepinnt) = put_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal}/pins/{nachricht}"),
        &token,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{gepinnt}");
    assert_eq!(gepinnt["pinned"], json!(true), "{gepinnt}");
    assert_eq!(gepinnt["id"], json!(nachricht));

    let (_, liste) = get_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal}/pins"),
        &format!("Bearer {token}"),
    )
    .await;
    assert_eq!(liste.as_array().unwrap().len(), 1, "{liste}");
    assert_eq!(liste[0]["id"], json!(nachricht));

    // Und der Verlauf zeigt denselben Zustand: eine Quelle.
    let (_, verlauf) = get_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal}/messages"),
        &format!("Bearer {token}"),
    )
    .await;
    assert_eq!(verlauf[0]["pinned"], json!(true), "{verlauf}");

    // Loesen gibt 204 und nicht die Nachricht: der Client hat sie.
    let (status, _) = delete_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal}/pins/{nachricht}"),
        &token,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, liste) = get_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal}/pins"),
        &format!("Bearer {token}"),
    )
    .await;
    assert_eq!(liste, json!([]), "{liste}");
}

#[tokio::test]
async fn eine_nachricht_aus_einem_fremden_kanal_gibt_auf_dem_pin_pfad_404() {
    // Derselbe Fall wie im Dienst, hier noch einmal ueber die Route: der
    // Kanal im Pfad ist keine Zierde. 404 und nicht 400 — dass die
    // Nachricht woanders liegt, waere die Auskunft, dass es sie gibt.
    let app = app();
    let token = mit_token(&app).await;
    let (gilde, mein) = gilde_mit_kanal(&app, &token).await;

    let (status, anderer) = post_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde}/channels"),
        &token,
        json!({"name": "woanders"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{anderer}");
    let anderer = anderer["id"].as_str().unwrap().to_owned();

    let (_, m) = post_mit_token(
        &app,
        &format!("/api/v1/channels/{anderer}/messages"),
        &token,
        json!({"content": "woanders"}),
    )
    .await;
    let nachricht = m["id"].as_str().unwrap().to_owned();

    let (status, fehler) = put_mit_token(
        &app,
        &format!("/api/v1/channels/{mein}/pins/{nachricht}"),
        &token,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{fehler}");

    // Und nichts ist gepinnt, in keinem der beiden Kanaele.
    for k in [&mein, &anderer] {
        let (_, liste) = get_mit_token(
            &app,
            &format!("/api/v1/channels/{k}/pins"),
            &format!("Bearer {token}"),
        )
        .await;
        assert_eq!(liste, json!([]), "{liste}");
    }
}

#[tokio::test]
async fn ein_fremder_kommt_ueber_die_pin_pfade_nicht_an_den_kanal() {
    // 404 und nicht 403, wie ueberall: ein 403 auf einen Kanal, den es
    // gibt, verraet, dass es ihn gibt.
    let app = app();
    let token = mit_token(&app).await;
    let fremd = zweiter_nutzer(&app).await;
    let (_, kanal) = gilde_mit_kanal(&app, &token).await;
    let (_, m) = post_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal}/messages"),
        &token,
        json!({"content": "hallo"}),
    )
    .await;
    let nachricht = m["id"].as_str().unwrap().to_owned();

    let (status, _) = get_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal}/pins"),
        &format!("Bearer {fremd}"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = put_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal}/pins/{nachricht}"),
        &fremd,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn kanaleinstellungen_ueber_die_rest_pfade() {
    let app = app();
    let token = mit_token(&app).await;
    let (_, kanal) = gilde_mit_kanal(&app, &token).await;

    // Am Anfang ist nichts stumm. Die Liste ist eine Liste von IDs und
    // nicht von Objekten — die Begruendung steht am Handler.
    let (status, liste) = get_mit_token(
        &app,
        "/api/v1/users/@me/channel-settings",
        &format!("Bearer {token}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{liste}");
    assert_eq!(liste, json!([]), "{liste}");

    // Stummschalten gibt zurueck, was danach gilt — ohne die eigene ID,
    // denn das ist der Anfragende.
    let (status, gesetzt) = put_mit_token_und_koerper(
        &app,
        &format!("/api/v1/channels/{kanal}/settings"),
        &token,
        json!({"muted": true}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{gesetzt}");
    assert_eq!(gesetzt["muted"], json!(true), "{gesetzt}");
    assert_eq!(gesetzt["channel_id"], json!(kanal), "{gesetzt}");
    assert!(gesetzt["user_id"].is_null(), "{gesetzt}");

    let (_, liste) = get_mit_token(
        &app,
        "/api/v1/users/@me/channel-settings",
        &format!("Bearer {token}"),
    )
    .await;
    assert_eq!(liste, json!([kanal]), "{liste}");
    assert!(liste[0].is_string(), "IDs sind Dezimalstrings: {liste}");

    // Idempotent, und wieder laut nimmt die ID aus der Liste.
    put_mit_token_und_koerper(
        &app,
        &format!("/api/v1/channels/{kanal}/settings"),
        &token,
        json!({"muted": true}),
    )
    .await;
    let (_, laut) = put_mit_token_und_koerper(
        &app,
        &format!("/api/v1/channels/{kanal}/settings"),
        &token,
        json!({"muted": false}),
    )
    .await;
    assert_eq!(laut["muted"], json!(false), "{laut}");
    let (_, liste) = get_mit_token(
        &app,
        "/api/v1/users/@me/channel-settings",
        &format!("Bearer {token}"),
    )
    .await;
    assert_eq!(liste, json!([]), "{liste}");
}

#[tokio::test]
async fn ein_fremder_kann_einen_kanal_nicht_stummschalten() {
    // Sonst waere "stummgeschaltet, ja/nein" eine Auskunft darueber, ob der
    // Kanal ueberhaupt existiert.
    let app = app();
    let token = mit_token(&app).await;
    let fremd = zweiter_nutzer(&app).await;
    let (_, kanal) = gilde_mit_kanal(&app, &token).await;

    let (status, fehler) = put_mit_token_und_koerper(
        &app,
        &format!("/api/v1/channels/{kanal}/settings"),
        &fremd,
        json!({"muted": true}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{fehler}");

    let (_, liste) = get_mit_token(
        &app,
        "/api/v1/users/@me/channel-settings",
        &format!("Bearer {fremd}"),
    )
    .await;
    assert_eq!(liste, json!([]), "{liste}");
}

#[tokio::test]
async fn die_pin_und_einstellungspfade_brauchen_ein_token() {
    let app = app();
    let token = mit_token(&app).await;
    let (_, kanal) = gilde_mit_kanal(&app, &token).await;
    let (_, m) = post_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal}/messages"),
        &token,
        json!({"content": "hallo"}),
    )
    .await;
    let nachricht = m["id"].as_str().unwrap().to_owned();

    for pfad in [
        format!("/api/v1/channels/{kanal}/pins"),
        "/api/v1/users/@me/channel-settings".to_owned(),
    ] {
        let (status, _) = anfrage(
            &app,
            Request::builder().uri(&pfad).body(Body::empty()).unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{pfad}");
    }

    for (methode, pfad) in [
        ("PUT", format!("/api/v1/channels/{kanal}/pins/{nachricht}")),
        (
            "DELETE",
            format!("/api/v1/channels/{kanal}/pins/{nachricht}"),
        ),
        ("PUT", format!("/api/v1/channels/{kanal}/settings")),
    ] {
        let (status, _) = anfrage(
            &app,
            Request::builder()
                .method(methode)
                .uri(&pfad)
                .header("content-type", "application/json")
                .body(Body::from(json!({"muted": true}).to_string()))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{methode} {pfad}");
    }
}

// ── Serververwaltung ────────────────────────────────────────────────────
//
// Je ein Durchlauf pro Route, und bei den Massnahmen zusaetzlich die
// Absage: ein Test, der nur den erlaubten Weg geht, belegt nicht, dass es
// einen verbotenen gibt. Die Statuscodes stehen hier und nicht nur im
// Dienst, weil sie die oeffentliche Zusage sind — ein 403, aus dem ein 404
// wird, ist eine Aenderung an der API.

/// Legt eine Rolle mit diesen Rechten an und gibt sie `ziel_id`.
///
/// Die Position ist ein Parameter und kein Standard: wer wen anfassen darf,
/// entscheidet der Rang, und ein Test, der die Position nicht nennt, pruefte
/// die Hierarchie aus Versehen mit.
async fn rolle_fuer(
    app: &Router,
    gilde_id: &str,
    inhaber: &str,
    ziel_id: &str,
    rechte: &str,
    position: i32,
) {
    let (status, rolle) = post_mit_token(
        app,
        &format!("/api/v1/guilds/{gilde_id}/roles"),
        inhaber,
        json!({"name": "Wache", "permissions": rechte, "position": position}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{rolle}");
    let rolle_id = rolle["id"].as_str().unwrap().to_owned();
    let (status, zuweisung) = mit_methode(
        app,
        "PUT",
        &format!("/api/v1/guilds/{gilde_id}/members/{ziel_id}/roles/{rolle_id}"),
        inhaber,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{zuweisung}");
}

#[tokio::test]
async fn eigentum_uebergeben_darf_nur_der_inhaber() {
    let app = app();
    let a = mit_token(&app).await;
    let b = nutzer(&app, "dohle").await;
    let fremd = nutzer(&app, "elster").await;
    let (gilde_id, _) = gilde_mit_kanal(&app, &a).await;
    let a_id = eigene_id(&app, &a).await;
    let b_id = eigene_id(&app, &b).await;
    let fremd_id = eigene_id(&app, &fremd).await;
    beitreten(&app, &gilde_id, &a, &b).await;
    let pfad = format!("/api/v1/guilds/{gilde_id}/owner");

    // Sich selbst zu nennen ist ein Zahlendreher und kein Leerlauf: 400 mit
    // dem Feld, damit der Dialog sagen kann, welche Angabe falsch war.
    let (status, problem) =
        mit_methode(&app, "PUT", &pfad, &a, Some(json!({"user_id": a_id}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{problem}");
    assert_eq!(problem["field"], "user_id");

    // Ein Nichtmitglied als Ziel gibt 404: ein Server, dessen Inhaber nicht
    // drin ist, waere einer, den niemand mehr verwalten kann.
    let (status, problem) =
        mit_methode(&app, "PUT", &pfad, &a, Some(json!({"user_id": fremd_id}))).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{problem}");

    // Ein gewoehnliches Mitglied bekommt 403 und nicht 404: es ist Mitglied
    // und weiss, dass es den Server gibt.
    let (status, problem) =
        mit_methode(&app, "PUT", &pfad, &b, Some(json!({"user_id": b_id}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{problem}");
    assert_eq!(problem["type"], "urn:rookery:error:forbidden");

    // Der Inhaber darf, und die Antwort traegt den ganzen Server — der
    // Aufrufer braucht die neue owner_id.
    let (status, gilde) = mit_methode(&app, "PUT", &pfad, &a, Some(json!({"user_id": b_id}))).await;
    assert_eq!(status, StatusCode::OK, "{gilde}");
    assert_eq!(gilde["owner_id"], b_id);
    assert_eq!(gilde["id"], gilde_id);

    // Der alte Inhaber bleibt Mitglied: die Uebergabe ist eine Handlung und
    // nicht zwei.
    let (status, _) = get_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}"),
        &format!("Bearer {a}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Und er darf jetzt nicht mehr: ein zweiter, gleicher Aufruf gibt 403.
    // Das ist der ehrliche Rand dieses PUT — es verspricht denselben
    // Zustand und nicht denselben Statuscode.
    let (status, _) = mit_methode(&app, "PUT", &pfad, &a, Some(json!({"user_id": b_id}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn serverregeln_setzen_und_wieder_abschaffen() {
    let app = app();
    let a = mit_token(&app).await;
    let b = nutzer(&app, "dohle").await;
    let (gilde_id, _) = gilde_mit_kanal(&app, &a).await;
    beitreten(&app, &gilde_id, &a, &b).await;
    let pfad = format!("/api/v1/guilds/{gilde_id}/rules");

    // Ohne Regeln steht das Feld **trotzdem** da, als Leerstring. Kein
    // skip_serializing_if: ein fehlendes Feld waere eine zweite
    // Schreibweise fuer denselben Leerstring.
    let (_, frisch) = get_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}"),
        &format!("Bearer {a}"),
    )
    .await;
    assert_eq!(frisch.get("rules"), Some(&Value::from("")), "{frisch}");

    let (status, gilde) = mit_methode(
        &app,
        "PUT",
        &pfad,
        &a,
        Some(json!({"rules": "Sei freundlich."})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{gilde}");
    assert_eq!(gilde["rules"], "Sei freundlich.");

    // Und sie kommen aus derselben Form wieder heraus, aus der jeder Client
    // den Server liest.
    let (_, gelesen) = get_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}"),
        &format!("Bearer {b}"),
    )
    .await;
    assert_eq!(gelesen["rules"], "Sei freundlich.");

    // Setzen braucht MANAGE_GUILD; ein gewoehnliches Mitglied bekommt 403.
    let (status, problem) =
        mit_methode(&app, "PUT", &pfad, &b, Some(json!({"rules": "Nein."}))).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{problem}");

    // Der Leerstring schafft sie ab — dieselbe Aussage wie „keine Regeln",
    // nur ausgesprochen.
    let (status, gilde) = mit_methode(&app, "PUT", &pfad, &a, Some(json!({"rules": ""}))).await;
    assert_eq!(status, StatusCode::OK, "{gilde}");
    assert_eq!(gilde["rules"], "");
}

#[tokio::test]
async fn kick_ueber_den_mitgliedspfad() {
    let app = app();
    let a = mit_token(&app).await;
    let b = nutzer(&app, "dohle").await;
    let c = nutzer(&app, "elster").await;
    let (gilde_id, _) = gilde_mit_kanal(&app, &a).await;
    let b_id = eigene_id(&app, &b).await;
    let c_id = eigene_id(&app, &c).await;
    beitreten(&app, &gilde_id, &a, &b).await;
    beitreten(&app, &gilde_id, &a, &c).await;

    // c hat kein Recht und kommt an b nicht heran: 403 und nicht 404, denn
    // b steht in derselben Mitgliederliste, die c lesen darf.
    let (status, problem) = mit_methode(
        &app,
        "DELETE",
        &format!("/api/v1/guilds/{gilde_id}/members/{b_id}"),
        &c,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{problem}");
    assert_eq!(problem["type"], "urn:rookery:error:forbidden");

    // b bekommt KICK_MEMBERS (Bit 3) und damit eine Rolle ueber c.
    rolle_fuer(&app, &gilde_id, &a, &b_id, "8", 3).await;
    let (status, leer) = mit_methode(
        &app,
        "DELETE",
        &format!("/api/v1/guilds/{gilde_id}/members/{c_id}"),
        &b,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{leer}");

    // Danach gibt es den Server fuer c nicht mehr — und er steht nicht mehr
    // in der Mitgliederliste.
    let (status, _) = get_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}"),
        &format!("Bearer {c}"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (_, liste) = get_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/members"),
        &format!("Bearer {a}"),
    )
    .await;
    assert!(
        !liste
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["user_id"] == c_id.as_str()),
        "{liste}"
    );

    // Ein Gekickter kommt mit einer gueltigen Einladung sofort wieder
    // herein. Das ist der ganze Unterschied zur Sperre, und er ist gewollt.
    beitreten(&app, &gilde_id, &a, &c).await;
}

#[tokio::test]
async fn timeout_setzen_und_aufheben_zeigt_das_feld_oder_laesst_es_weg() {
    let app = app();
    let a = mit_token(&app).await;
    let b = nutzer(&app, "dohle").await;
    let (gilde_id, _) = gilde_mit_kanal(&app, &a).await;
    let b_id = eigene_id(&app, &b).await;
    beitreten(&app, &gilde_id, &a, &b).await;
    let pfad = format!("/api/v1/guilds/{gilde_id}/members/{b_id}/timeout");
    let bis = jetzt_ms() + 60_000;

    // Ohne Timeout fehlt das Feld. Ein `null` oder eine 0 waeren zwei
    // weitere Schreibweisen fuer „keiner"; die 0 saehe in JSON ausserdem
    // wie ein Zeitstempel aus — 1970.
    let (_, vorher) = get_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/members"),
        &format!("Bearer {a}"),
    )
    .await;
    let seins = vorher
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["user_id"] == b_id.as_str())
        .unwrap();
    assert!(seins.get("timeout_until_ms").is_none(), "{seins}");

    // Ein Zeitpunkt in der Vergangenheit ist „aufheben" und hat seinen
    // eigenen Weg: 400 mit dem Feld.
    let (status, problem) = mit_methode(
        &app,
        "PUT",
        &pfad,
        &a,
        Some(json!({"until_ms": jetzt_ms() - 1_000})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{problem}");
    assert_eq!(problem["field"], "until_ms");

    let (status, mitglied) =
        mit_methode(&app, "PUT", &pfad, &a, Some(json!({"until_ms": bis}))).await;
    assert_eq!(status, StatusCode::OK, "{mitglied}");
    assert_eq!(mitglied["user_id"], b_id);
    assert_eq!(mitglied["guild_id"], gilde_id);
    assert_eq!(mitglied["timeout_until_ms"], bis);
    // Die Rollen stehen mit in der Antwort, und der Beitrittszeitpunkt auch:
    // ein Timeout ist ein Zeitstempel an der Mitgliedschaft und kein
    // Loeschen und Wiederanlegen.
    assert_eq!(mitglied["role_ids"], json!([]));
    assert!(mitglied["joined_at_ms"].is_u64());

    // Ein gewoehnliches Mitglied darf niemanden stummstellen und auch
    // niemanden freigeben.
    let (status, _) = mit_methode(&app, "DELETE", &pfad, &b, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Aufheben antwortet mit derselben Form, und das Fehlen des Feldes ist
    // die Aussage.
    let (status, mitglied) = mit_methode(&app, "DELETE", &pfad, &a, None).await;
    assert_eq!(status, StatusCode::OK, "{mitglied}");
    assert!(mitglied.get("timeout_until_ms").is_none(), "{mitglied}");

    // Zweimal aufheben ist kein Fehler.
    let (status, _) = mit_methode(&app, "DELETE", &pfad, &a, None).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn ein_timeout_haelt_den_schreibpfad_an() {
    // **Der wichtigste Test dieses Schrittes.** Ein Timeout, den nur die
    // Oberflaeche beachtet, ist keiner: durchgesetzt wird er in
    // `rookery_chat::permissions::effective` und damit auf jedem
    // Schreibpfad. Geprueft wird er darum hier ueber die Nachrichtenroute
    // und nicht ueber die Timeout-Route.
    let app = app();
    let a = mit_token(&app).await;
    let b = nutzer(&app, "dohle").await;
    let (gilde_id, kanal_id) = gilde_mit_kanal(&app, &a).await;
    let b_id = eigene_id(&app, &b).await;
    beitreten(&app, &gilde_id, &a, &b).await;
    let nachrichten = format!("/api/v1/channels/{kanal_id}/messages");
    let timeout = format!("/api/v1/guilds/{gilde_id}/members/{b_id}/timeout");

    let (status, _) = post_mit_token(&app, &nachrichten, &b, json!({"content": "hallo"})).await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, _) = mit_methode(
        &app,
        "PUT",
        &timeout,
        &a,
        Some(json!({"until_ms": jetzt_ms() + 60_000})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // 403 und nicht 404: ein Timeout entzieht das Schreiben und laesst
    // VIEW_CHANNEL stehen — wer nichts mehr sehen darf, kann auch nicht
    // lesen, worum es ging.
    let (status, problem) =
        post_mit_token(&app, &nachrichten, &b, json!({"content": "und jetzt?"})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{problem}");
    assert_eq!(problem["type"], "urn:rookery:error:forbidden");

    // Lesen geht weiter.
    let (status, _) = get_mit_token(&app, &nachrichten, &format!("Bearer {b}")).await;
    assert_eq!(status, StatusCode::OK);

    let (status, _) = mit_methode(&app, "DELETE", &timeout, &a, None).await;
    assert_eq!(status, StatusCode::OK);

    let (status, _) = post_mit_token(&app, &nachrichten, &b, json!({"content": "wieder da"})).await;
    assert_eq!(status, StatusCode::CREATED);
}

#[tokio::test]
async fn sperrliste_setzen_lesen_und_entsperren() {
    let app = app();
    let a = mit_token(&app).await;
    let b = nutzer(&app, "dohle").await;
    let c = nutzer(&app, "elster").await;
    let (gilde_id, _) = gilde_mit_kanal(&app, &a).await;
    let a_id = eigene_id(&app, &a).await;
    let b_id = eigene_id(&app, &b).await;
    beitreten(&app, &gilde_id, &a, &b).await;
    beitreten(&app, &gilde_id, &a, &c).await;
    let liste = format!("/api/v1/guilds/{gilde_id}/bans");

    // Lesen braucht BAN_MEMBERS: in dieser Liste steht neben jedem Namen
    // ein Grund, den jemand im Vertrauen auf diese Grenze geschrieben hat.
    let (status, _) = get_mit_token(&app, &liste, &format!("Bearer {c}")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, ban) = mit_methode(
        &app,
        "PUT",
        &format!("{liste}/{b_id}"),
        &a,
        Some(json!({"reason": "Dauerhaftes Gekraechze"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ban}");
    assert_eq!(ban["guild_id"], gilde_id);
    assert_eq!(ban["user_id"], b_id);
    assert_eq!(ban["banned_by"], a_id);
    assert_eq!(ban["reason"], "Dauerhaftes Gekraechze");
    assert!(ban["created_at_ms"].is_u64(), "{ban}");

    let (status, sperren) = get_mit_token(&app, &liste, &format!("Bearer {a}")).await;
    assert_eq!(status, StatusCode::OK, "{sperren}");
    assert_eq!(sperren.as_array().unwrap().len(), 1);
    assert_eq!(sperren[0]["user_id"], b_id);

    // Die Mitgliedschaft ist mit der Sperre weg.
    let (status, _) = get_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}"),
        &format!("Bearer {b}"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Und er kommt auch mit einer gueltigen Einladung nicht herein: **404
    // und nicht 403**. Fuer einen Gesperrten existiert dieser Server nicht,
    // und ein 403 verriete ihm, dass er noch da ist.
    let (_, einladung) = post_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/invites"),
        &a,
        json!({}),
    )
    .await;
    let code = einladung["code"].as_str().unwrap().to_owned();
    let (status, problem) =
        post_mit_token(&app, &format!("/api/v1/invites/{code}"), &b, json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{problem}");
    assert_eq!(problem["type"], "urn:rookery:error:not-found");
    // Und die Vorschau sagt ihm dasselbe.
    let (status, _) = get_mit_token(
        &app,
        &format!("/api/v1/invites/{code}"),
        &format!("Bearer {b}"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Entsperren ist idempotent und macht ihn **nicht** wieder zum
    // Mitglied — er darf nur wieder herein.
    let (status, leer) = mit_methode(&app, "DELETE", &format!("{liste}/{b_id}"), &a, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{leer}");
    let (status, _) = mit_methode(&app, "DELETE", &format!("{liste}/{b_id}"), &a, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, sperren) = get_mit_token(&app, &liste, &format!("Bearer {a}")).await;
    assert!(sperren.as_array().unwrap().is_empty(), "{sperren}");

    let (status, mitglied) =
        post_mit_token(&app, &format!("/api/v1/invites/{code}"), &b, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{mitglied}");
    assert_eq!(mitglied["user_id"], b_id);
}

#[tokio::test]
async fn einladung_anlegen_auflisten_vorschauen_einloesen_widerrufen() {
    let app = app();
    let a = mit_token(&app).await;
    let fremd = nutzer(&app, "elster").await;
    let (gilde_id, _) = gilde_mit_kanal(&app, &a).await;
    let a_id = eigene_id(&app, &a).await;
    let fremd_id = eigene_id(&app, &fremd).await;
    let pfad = format!("/api/v1/guilds/{gilde_id}/invites");

    // 201, denn hier entsteht wirklich etwas Neues: ein Code, den der
    // Aufrufer nicht nennen kann und nicht erraten koennen soll.
    let (status, einladung) = post_mit_token(&app, &pfad, &a, json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{einladung}");
    let code = einladung["code"].as_str().unwrap().to_owned();
    assert_eq!(code.len(), 8, "{einladung}");
    assert_eq!(einladung["guild_id"], gilde_id);
    assert_eq!(einladung["inviter_id"], a_id);
    assert_eq!(einladung["max_uses"], 0, "0 heisst unbegrenzt");
    assert_eq!(einladung["uses"], 0);
    // `null` und **kein fehlendes Feld**: das null ist die Aussage „laeuft
    // nie ab", und ein weggelassenes Feld waere die zweite Schreibweise
    // dafuer.
    assert_eq!(
        einladung.get("expires_at_ms"),
        Some(&Value::Null),
        "{einladung}"
    );
    assert!(einladung["created_at_ms"].is_u64());

    // Mit Dauer: der Server rechnet den Zeitpunkt aus der Dauer.
    let (status, befristet) = post_mit_token(&app, &pfad, &a, json!({"max_age_s": 3600})).await;
    assert_eq!(status, StatusCode::CREATED, "{befristet}");
    assert!(
        befristet["expires_at_ms"].as_u64().unwrap() > jetzt_ms(),
        "{befristet}"
    );

    // Die Grenzen prueft der Dienst und nennt das Feld.
    let (status, problem) = post_mit_token(&app, &pfad, &a, json!({"max_uses": 100_000})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{problem}");
    assert_eq!(problem["field"], "max_uses");

    // Auflisten darf nur ein Verwalter — einem Fremden fehlt schon die
    // Mitgliedschaft, und er bekommt 404 und nicht 403.
    let (status, _) = get_mit_token(&app, &pfad, &format!("Bearer {fremd}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, liste) = get_mit_token(&app, &pfad, &format!("Bearer {a}")).await;
    assert_eq!(status, StatusCode::OK, "{liste}");
    assert_eq!(liste.as_array().unwrap().len(), 2);

    // Die Vorschau sieht jeder Angemeldete — und sie traegt **nicht** die
    // volle GuildBody: owner_id und banner gehoeren dem, der drin ist.
    let (status, vorschau) = get_mit_token(
        &app,
        &format!("/api/v1/invites/{code}"),
        &format!("Bearer {fremd}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{vorschau}");
    assert_eq!(vorschau["code"], code);
    assert_eq!(vorschau["guild"]["id"], gilde_id);
    assert_eq!(vorschau["guild"]["name"], "Die Kraehen");
    assert_eq!(vorschau["guild"]["rules"], "");
    assert_eq!(vorschau["uses"], 0);
    assert_eq!(vorschau["max_uses"], 0);
    assert_eq!(vorschau.get("expires_at_ms"), Some(&Value::Null));
    // Nicht nur am Auszug, sondern **nirgends** in der Antwort: ein
    // verschachtelter Auszug ist die Gelegenheit, dieselbe Angabe eine
    // Ebene hoeher zu wiederholen.
    let roh = vorschau.to_string();
    assert!(!roh.contains("owner_id"), "{roh}");
    assert!(!roh.contains("banner"), "{roh}");

    // Einloesen: 200 und die Mitgliedschaft.
    let (status, mitglied) =
        post_mit_token(&app, &format!("/api/v1/invites/{code}"), &fremd, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{mitglied}");
    assert_eq!(mitglied["user_id"], fremd_id);
    assert_eq!(mitglied["guild_id"], gilde_id);
    assert_eq!(mitglied["role_ids"], json!([]));

    // Die Verwendung ist gezaehlt, der Link aber nicht verschwunden: so
    // sieht ein Verwalter, dass sein Link benutzt wurde.
    let (_, liste) = get_mit_token(&app, &pfad, &format!("Bearer {a}")).await;
    let gezaehlt = liste
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["code"] == code.as_str())
        .unwrap();
    assert_eq!(gezaehlt["uses"], 1, "{liste}");

    // Widerrufen gibt 204; danach fuehrt der Code nirgendwohin — 404 auf
    // allen drei Wegen, auch auf dem Widerruf selbst.
    let (status, leer) =
        mit_methode(&app, "DELETE", &format!("/api/v1/invites/{code}"), &a, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{leer}");
    let (status, _) =
        mit_methode(&app, "DELETE", &format!("/api/v1/invites/{code}"), &a, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = get_mit_token(
        &app,
        &format!("/api/v1/invites/{code}"),
        &format!("Bearer {a}"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = post_mit_token(&app, &format!("/api/v1/invites/{code}"), &a, json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Ein Code, den es nie gab, und einer, der nicht einmal die Form hat:
    // 404 fuer den ersten, 400 mit dem Feld fuer den zweiten. Die Pruefung
    // dafuer steht im Dienst **vor** der Abfrage, damit ein langes
    // Pfadsegment nicht zum Primaerschluesselvergleich wird — und darum ist
    // sie hier nicht gedoppelt.
    let (status, _) = get_mit_token(&app, "/api/v1/invites/abcdefgh", &format!("Bearer {a}")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, problem) =
        get_mit_token(&app, "/api/v1/invites/GROSS1l0", &format!("Bearer {a}")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{problem}");
    assert_eq!(problem["field"], "code");
}

#[tokio::test]
async fn eine_einladung_mit_einer_verwendung_laesst_den_zweiten_nicht_herein() {
    let app = app();
    let a = mit_token(&app).await;
    let erster = nutzer(&app, "elster").await;
    let zweiter = nutzer(&app, "specht").await;
    let (gilde_id, _) = gilde_mit_kanal(&app, &a).await;
    let erster_id = eigene_id(&app, &erster).await;

    let (status, einladung) = post_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/invites"),
        &a,
        json!({"max_uses": 1}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{einladung}");
    let code = einladung["code"].as_str().unwrap().to_owned();
    let weg = format!("/api/v1/invites/{code}");

    let (status, _) = post_mit_token(&app, &weg, &erster, json!({})).await;
    assert_eq!(status, StatusCode::OK);

    // Der zweite Fremde kommt nicht herein, und zwar mit 404: aufgebraucht,
    // abgelaufen und „gab es nie" geben dieselbe Antwort — eine
    // Unterscheidung waere ein Orakel darueber, welche Codes es einmal gab.
    let (status, problem) = post_mit_token(&app, &weg, &zweiter, json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{problem}");

    // Wer schon drin ist, kommt ohne Fehler durch und verbraucht **keine**
    // zweite Verwendung: ein zweiter Klick auf denselben Link darf den
    // Zaehler nicht aufbrauchen.
    let (status, mitglied) = post_mit_token(&app, &weg, &erster, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{mitglied}");
    assert_eq!(mitglied["user_id"], erster_id);
    let (_, liste) = get_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/invites"),
        &format!("Bearer {a}"),
    )
    .await;
    assert_eq!(liste[0]["uses"], 1, "{liste}");
}

#[tokio::test]
async fn ohne_regelannahme_kein_beitritt() {
    let app = app();
    let a = mit_token(&app).await;
    let fremd = nutzer(&app, "elster").await;
    let (gilde_id, _) = gilde_mit_kanal(&app, &a).await;

    let (status, _) = mit_methode(
        &app,
        "PUT",
        &format!("/api/v1/guilds/{gilde_id}/rules"),
        &a,
        Some(json!({"rules": "Sei freundlich."})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (_, einladung) = post_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}/invites"),
        &a,
        json!({}),
    )
    .await;
    let code = einladung["code"].as_str().unwrap().to_owned();
    let weg = format!("/api/v1/invites/{code}");

    // Die Regeln stehen in der Vorschau und nicht erst hinter dem Beitritt:
    // eine Zustimmung zu einem Text, den man nicht lesen kann, ist keine.
    let (_, vorschau) = get_mit_token(&app, &weg, &format!("Bearer {fremd}")).await;
    assert_eq!(vorschau["guild"]["rules"], "Sei freundlich.");

    // Ein fehlender Haken ist kein angenommener Haken: 400 mit dem Feld,
    // damit ein Client die Regeln zeigen und erneut fragen kann.
    let (status, problem) = post_mit_token(&app, &weg, &fremd, json!({})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{problem}");
    assert_eq!(problem["field"], "rules_accepted");

    let (status, problem) =
        post_mit_token(&app, &weg, &fremd, json!({"rules_accepted": false})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{problem}");

    let (status, mitglied) =
        post_mit_token(&app, &weg, &fremd, json!({"rules_accepted": true})).await;
    assert_eq!(status, StatusCode::OK, "{mitglied}");
    assert_eq!(mitglied["guild_id"], gilde_id);
}

#[tokio::test]
async fn der_beitritt_ueber_die_server_id_ist_weg_und_me_schlaegt_weiter_die_id() {
    // Zwei Zusagen in einem Test, weil sie an derselben Stelle haengen: dem
    // Nebeneinander von `members/@me` und `members/{user_id}`.
    let app = app();
    let a = mit_token(&app).await;
    let b = nutzer(&app, "dohle").await;
    let (gilde_id, _) = gilde_mit_kanal(&app, &a).await;
    let b_id = eigene_id(&app, &b).await;
    beitreten(&app, &gilde_id, &a, &b).await;
    let me = format!("/api/v1/guilds/{gilde_id}/members/@me");

    // **Der Beitritt ueber die Server-ID ist weg.** Den Pfad gibt es noch,
    // aber nur mit DELETE — axum 0.8 antwortet darum mit 405 und nicht mit
    // 404: es ist der Pfad, der bleibt, und die Methode, die fehlt. Dass
    // der Platzhalter daneben auch kein POST hat, aendert daran nichts; die
    // Sortierung faellt vor der Methode.
    let (status, _) = post_mit_token(&app, &me, &b, json!({})).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);

    // `DELETE` auf `{user_id}` ist der Kick und erreicht darum b, der kein
    // KICK_MEMBERS hat, mit 403 — auch wenn er sich selbst nennt. Das
    // belegt, dass der Platzhalter wirklich am Kick-Handler haengt.
    let (status, problem) = mit_methode(
        &app,
        "DELETE",
        &format!("/api/v1/guilds/{gilde_id}/members/{b_id}"),
        &b,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{problem}");

    // `DELETE` auf `@me` ist das Verlassen und kommt ohne Recht aus: 204.
    // Das feste Stueck schlaegt in axum 0.8 den Platzhalter — ginge die
    // Anfrage an den Kick-Handler, waere sie an derselben Rechtepruefung
    // gescheitert wie die Zeile darueber.
    let (status, leer) = mit_methode(&app, "DELETE", &me, &b, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{leer}");
    let (status, _) = get_mit_token(
        &app,
        &format!("/api/v1/guilds/{gilde_id}"),
        &format!("Bearer {b}"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

// ── Anhaenge an Nachrichten ──────────────────────────────────────────────

/// Die Begrenzung, mit der die Tests ihre multipart-Koerper bauen.
///
/// Fest und nicht gewuerfelt: ein Koerper, den man im Fehlerfall nicht
/// nachlesen kann, hilft niemandem. Sie enthaelt kein Zeichen, das in den
/// Nutzlasten dieser Tests vorkommt.
const GRENZE: &str = "rookerygrenze";

/// Ein Teil eines multipart-Koerpers.
enum Teil {
    /// Ein Feld: Name und Text.
    Feld(&'static str, String),
    /// Eine Datei: Feldname, Dateiname, Bytes.
    ///
    /// Der `Content-Type` des Teils fehlt mit Absicht. Der Server liest ihn
    /// nicht — die Art kommt aus den magischen Bytes —, und dass er ihn
    /// nicht braucht, haelt diese Form schon fest.
    Datei(&'static str, &'static str, Vec<u8>),
}

/// Baut einen `multipart/form-data`-Koerper von Hand.
///
/// Von Hand und nicht mit einer Bibliothek: der Koerper ist die
/// Schnittstelle, und ein Test, der ihn selbst schreibt, prueft genau das,
/// was ein Browser schickt. Eine Bibliothek, die ihn baut, und eine, die ihn
/// liest, koennten sich auf eine Auslegung einigen, die kein Browser teilt.
fn multipart(teile: Vec<Teil>) -> Vec<u8> {
    let mut koerper = Vec::new();
    for teil in teile {
        koerper.extend_from_slice(format!("--{GRENZE}\r\n").as_bytes());
        match teil {
            Teil::Feld(name, wert) => {
                koerper.extend_from_slice(
                    format!("content-disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
                );
                koerper.extend_from_slice(wert.as_bytes());
            }
            Teil::Datei(name, dateiname, bytes) => {
                koerper.extend_from_slice(
                    format!(
                        "content-disposition: form-data; name=\"{name}\"; filename=\"{dateiname}\"\r\n\r\n"
                    )
                    .as_bytes(),
                );
                koerper.extend_from_slice(&bytes);
            }
        }
        koerper.extend_from_slice(b"\r\n");
    }
    koerper.extend_from_slice(format!("--{GRENZE}--\r\n").as_bytes());
    koerper
}

/// `POST` mit Token und einem multipart-Koerper.
async fn post_multipart(
    app: &Router,
    pfad: &str,
    token: &str,
    teile: Vec<Teil>,
) -> (StatusCode, Value) {
    anfrage(
        app,
        Request::builder()
            .method("POST")
            .uri(pfad)
            .header(
                "content-type",
                format!("multipart/form-data; boundary={GRENZE}"),
            )
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from(multipart(teile)))
            .unwrap(),
    )
    .await
}

#[tokio::test]
async fn eine_nachricht_mit_anhang_kommt_als_multipart() {
    let (app, files) = app_mit_dateien();
    let token = mit_token(&app).await;
    let (_, kanal_id) = gilde_mit_kanal(&app, &token).await;

    let (status, body) = post_multipart(
        &app,
        &format!("/api/v1/channels/{kanal_id}/messages"),
        &token,
        vec![
            Teil::Feld("content", "seht mal".to_owned()),
            Teil::Feld("nonce", "a-1".to_owned()),
            Teil::Datei("files", "bild.png", png()),
            // Ein Feld, das der Server nicht kennt. Es wird still
            // uebergangen und laesst die Anfrage nicht scheitern: ein
            // Browser-`FormData` traegt gern eines mehr mit.
            Teil::Feld("tts", "false".to_owned()),
        ],
    )
    .await;

    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["content"], "seht mal");
    assert_eq!(body["nonce"], "a-1");
    let anhaenge = body["attachments"].as_array().unwrap();
    assert_eq!(anhaenge.len(), 1, "{body}");
    let an = &anhaenge[0];
    assert_eq!(an["filename"], "bild.png");
    assert_eq!(an["content_type"], "image/png");
    assert_eq!(an["size"], png().len());
    assert_eq!(an["file_key"], FileKey::from_content(&png()).to_string());
    // **Keine Adresse im Koerper.** Sie ist kurzlebig signiert, und der
    // Client baut sie aus dem Schluessel. Ein Feld `url` hier waere eine
    // Zusage, die abgelaufen ist, sobald der Client die Nachricht aus
    // seinem Zwischenspeicher wieder anzeigt.
    assert!(an.get("url").is_none(), "{an}");

    // Die Bytes liegen im Dateispeicher, und zwar **privat**: ein Anhang
    // geht nur mit Signatur heraus.
    let abgelegt = files
        .fetch(&FileKey::from_content(&png()))
        .await
        .unwrap()
        .unwrap();
    assert!(!abgelegt.public_delivery);

    // Und ohne Signatur gibt die Auslieferungsroute 404 — denselben Fehler
    // wie fuer einen Schluessel, den niemand abgelegt hat.
    let (status, _, _) = get_roh(&app, &format!("/api/v1/files/{}", abgelegt.key), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Der JSON-Pfad bleibt, wie er war, und traegt die leere Liste.
    let (status, ohne) = post_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal_id}/messages"),
        &token,
        json!({"content": "nur Text"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{ohne}");
    assert_eq!(ohne["attachments"], json!([]));
}

#[tokio::test]
async fn eine_nachricht_aus_lauter_anhang_und_ohne_text_geht() {
    let app = app();
    let token = mit_token(&app).await;
    let (_, kanal_id) = gilde_mit_kanal(&app, &token).await;
    let pfad = format!("/api/v1/channels/{kanal_id}/messages");

    // Kein `content`-Teil ueberhaupt: ein Bild ohne Begleittext.
    let (status, body) = post_multipart(
        &app,
        &pfad,
        &token,
        vec![Teil::Datei("files", "bild.png", png())],
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["content"], "");
    assert_eq!(body["attachments"].as_array().unwrap().len(), 1);

    // Und ohne beides: 400 mit `content` als Feld.
    let (status, problem) = post_multipart(
        &app,
        &pfad,
        &token,
        vec![Teil::Feld("content", String::new())],
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{problem}");
    assert_eq!(problem["field"], "content");
}

#[tokio::test]
async fn eine_html_datei_mit_endung_png_wird_abgelehnt() {
    // Der Kern der Annahmepruefung: geprueft wird der **Inhalt**, nie die
    // Endung und nie der `Content-Type`. Wer eine HTML-Datei `bild.png`
    // nennt, hat damit keine PNG-Datei gemacht — und eine ausgelieferte
    // HTML-Datei unter unserer Adresse waere fremder Quelltext in unserem
    // Ursprung.
    let (app, files) = app_mit_dateien();
    let token = mit_token(&app).await;
    let (_, kanal_id) = gilde_mit_kanal(&app, &token).await;

    let dokument = b"<!doctype html><script>alert(1)</script>".to_vec();
    let (status, problem) = post_multipart(
        &app,
        &format!("/api/v1/channels/{kanal_id}/messages"),
        &token,
        vec![
            Teil::Feld("content", "harmlos".to_owned()),
            Teil::Datei("files", "bild.png", dokument.clone()),
        ],
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{problem}");
    assert_eq!(problem["field"], "file", "der Fehler kommt aus `sniff`");

    // Und die Bytes liegen nicht da: abgelehnt heisst nicht gespeichert.
    assert!(files
        .fetch(&FileKey::from_content(&dokument))
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn ein_zu_grosser_anhang_gibt_413_als_problem_json() {
    // Die Grenze gilt zweimal: `DefaultBodyLimit` der Route faengt den
    // Koerper ueber 50 MiB, bevor eine Zeile gelesen wird, und
    // `Files::store` prueft die Grenze des Zwecks noch einmal gegen die
    // wirkliche Laenge. Dieser Test geht durch die **zweite**: eine Datei
    // ueber 25 MiB, aber ein Koerper unter 50 MiB — also einer, der die
    // Schicht passiert und im Dienst scheitert.
    //
    // Darum ist das hier ein `problem+json` und nicht der nackte 413 von
    // axum. Der steht als benannte Luecke an den Logo-Routen; diese Route
    // kommt an ihm vorbei, solange der Koerper die Routengrenze haelt.
    let app = app();
    let token = mit_token(&app).await;
    let (_, kanal_id) = gilde_mit_kanal(&app, &token).await;

    let grenze = FilePurpose::Attachment.max_bytes();
    let mut zu_gross = png();
    zu_gross.resize(grenze + 1, 0);
    assert!(zu_gross.len() < ATTACHMENTS_REQUEST_MAX_BYTES);

    let (status, problem) = post_multipart(
        &app,
        &format!("/api/v1/channels/{kanal_id}/messages"),
        &token,
        vec![Teil::Datei("files", "riesig.png", zu_gross)],
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{problem}");
    assert_eq!(problem["type"], "urn:rookery:error:payload-too-large");
    assert!(
        problem["detail"]
            .as_str()
            .unwrap()
            .contains(&grenze.to_string()),
        "{problem}"
    );
}

#[tokio::test]
async fn mehr_als_zehn_anhaenge_gibt_400_bevor_die_bytes_gelesen_sind() {
    let (app, files) = app_mit_dateien();
    let token = mit_token(&app).await;
    let (_, kanal_id) = gilde_mit_kanal(&app, &token).await;

    // Elf Teile mit Dateinamen. Die Route zaehlt mit und bricht beim
    // elften ab, bevor seine Bytes gelesen werden; verbindlich ist die
    // Pruefung im Dienst, weil ein Aufrufer ohne Router an der Route
    // vorbeikommt.
    let teile: Vec<Teil> = (0..=ATTACHMENTS_MAX)
        .map(|i| {
            let mut bytes = png();
            bytes.resize(16 + i, 0);
            Teil::Datei("files", "bild.png", bytes)
        })
        .collect();

    let (status, problem) = post_multipart(
        &app,
        &format!("/api/v1/channels/{kanal_id}/messages"),
        &token,
        teile,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{problem}");
    assert_eq!(problem["field"], "attachments");

    // Keine der elf liegt im Speicher: gezaehlt wird vor dem Ablegen.
    for i in 0..=ATTACHMENTS_MAX {
        let mut bytes = png();
        bytes.resize(16 + i, 0);
        assert!(
            files
                .fetch(&FileKey::from_content(&bytes))
                .await
                .unwrap()
                .is_none(),
            "Anhang {i}"
        );
    }
}

#[tokio::test]
async fn ohne_attach_files_gibt_es_403_und_das_schreiben_bleibt() {
    let app = app();
    let a = mit_token(&app).await;
    let b = zweiter_nutzer(&app).await;
    let (gilde_id, kanal_id) = gilde_mit_kanal(&app, &a).await;
    beitreten(&app, &gilde_id, &a, &b).await;

    // `@everyone` ist die Rolle mit der ID der Gilde; ihr Recht
    // `attach_files` wird im Kanal entzogen.
    let (status, _) = put_mit_token_und_koerper(
        &app,
        &format!("/api/v1/channels/{kanal_id}/permissions/{gilde_id}"),
        &a,
        json!({"kind": "role", "allow": "0", "deny": Permissions::ATTACH_FILES.bits().to_string()}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let pfad = format!("/api/v1/channels/{kanal_id}/messages");
    let (status, problem) = post_multipart(
        &app,
        &pfad,
        &b,
        vec![Teil::Datei("files", "bild.png", png())],
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{problem}");
    assert!(problem["detail"].as_str().unwrap().contains("attach_files"));

    // Schreiben darf er weiter. Dass ein `deny` auf `attach_files`
    // niemandem das Schreiben nimmt, ist der Grund, warum das Recht nur
    // verlangt wird, wenn die Anfrage Anhaenge traegt.
    let (status, body) = post_mit_token(&app, &pfad, &b, json!({"content": "nur Text"})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// Der ganze Weg eines Anhangs: hochladen, Adresse holen, Bytes lesen.
///
/// Der Test steht so lang da, weil er die einzige Stelle ist, an der die
/// drei Teile zusammenkommen — ohne ihn kann jeder einzeln gruen sein und
/// ein Bild trotzdem nicht laden.
#[tokio::test]
async fn ein_anhang_wird_unter_einer_signierten_adresse_ausgeliefert() {
    let app = app();
    let token = mit_token(&app).await;
    let (_, kanal_id) = gilde_mit_kanal(&app, &token).await;

    let (status, nachricht) = post_multipart(
        &app,
        &format!("/api/v1/channels/{kanal_id}/messages"),
        &token,
        vec![Teil::Datei("files", "bild.png", png())],
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{nachricht}");
    let key = nachricht["attachments"][0]["file_key"]
        .as_str()
        .unwrap()
        .to_owned();

    let (status, adresse) = get_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal_id}/attachments/{key}"),
        &format!("Bearer {token}"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{adresse}");

    // Die Adresse ist **relativ**: der Server kennt seinen von aussen
    // sichtbaren Namen nicht verlaesslich.
    let url = adresse["url"].as_str().unwrap();
    assert!(url.starts_with(&format!("/files/{key}?")), "{url}");
    assert!(url.contains("exp="), "{url}");
    assert!(url.contains("sig="), "{url}");
    // Der Ablauf liegt in der Zukunft und steht als Zahl im Koerper, damit
    // der Client ihn nicht aus der Adresse zerlegen muss.
    let exp = adresse["expires_at_ms"].as_u64().unwrap();
    assert!(exp > rookery_auth::clock::Clock::now_ms(&rookery_auth::SystemClock));

    // Und mit dieser Adresse kommen die Bytes heraus — ohne Token, denn
    // ein `<img src>` schickt keinen.
    let (status, _, bytes) = get_roh(&app, &format!("/api/v1{url}"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, png());
}

/// Wer den Kanal nicht sehen darf, bekommt keine Adresse — und zwar `404`.
///
/// Die zweite Haelfte des Tests ist die wichtigere: derselbe Schluessel in
/// einem Kanal, den der Fragende sehen darf, gibt trotzdem `404`, wenn der
/// Anhang dort nicht haengt. Ohne diese Pruefung waere die Route ein
/// Dienst, der zu jedem Dateischluessel eine Adresse ausstellt.
#[tokio::test]
async fn eine_adresse_gibt_es_nur_fuer_einen_anhang_dieses_kanals() {
    let app = app();
    let a = mit_token(&app).await;
    let b = zweiter_nutzer(&app).await;
    let (_, kanal_id) = gilde_mit_kanal(&app, &a).await;

    let (status, nachricht) = post_multipart(
        &app,
        &format!("/api/v1/channels/{kanal_id}/messages"),
        &a,
        vec![Teil::Datei("files", "bild.png", png())],
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{nachricht}");
    let key = nachricht["attachments"][0]["file_key"]
        .as_str()
        .unwrap()
        .to_owned();

    // `b` ist nicht im Server. Kein `403`: ein unterscheidbarer Fehler
    // saete die Auskunft, dass es den Kanal gibt.
    let (status, problem) = get_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal_id}/attachments/{key}"),
        &format!("Bearer {b}"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{problem}");

    // `b` hat einen eigenen Server mit einem eigenen Kanal. Der Schluessel
    // ist derselbe — er koennte dasselbe Bild haben —, der Anhang haengt
    // dort aber nicht.
    let (status, gilde) =
        post_mit_token(&app, "/api/v1/guilds", &b, json!({"name": "Dohlen"})).await;
    assert_eq!(status, StatusCode::CREATED, "{gilde}");
    let fremde_gilde = gilde["id"].as_str().unwrap().to_owned();
    let (status, kanal) = post_mit_token(
        &app,
        &format!("/api/v1/guilds/{fremde_gilde}/channels"),
        &b,
        json!({"name": "allgemein"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{kanal}");
    let fremder_kanal = kanal["id"].as_str().unwrap().to_owned();

    let (status, problem) = get_mit_token(
        &app,
        &format!("/api/v1/channels/{fremder_kanal}/attachments/{key}"),
        &format!("Bearer {b}"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{problem}");
}

/// Ein unbrauchbarer Schluessel gibt `404` und nicht `400`.
///
/// Dieselbe Entscheidung wie an der Auslieferungsroute: ein `400` saete
/// die Auskunft, dass die Zeichenkette die richtige Form hatte.
#[tokio::test]
async fn ein_unbrauchbarer_schluessel_gibt_404_und_nicht_400() {
    let app = app();
    let token = mit_token(&app).await;
    let (_, kanal_id) = gilde_mit_kanal(&app, &token).await;

    let (status, problem) = get_mit_token(
        &app,
        &format!("/api/v1/channels/{kanal_id}/attachments/keinschluessel"),
        &format!("Bearer {token}"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{problem}");
}
