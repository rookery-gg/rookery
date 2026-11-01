//! Der PostgreSQL-Speicher gegen ein echtes PostgreSQL.
//!
//! Ohne `ROOKERY_TEST_DATABASE_URL` tun diese Tests nichts und melden das.
//! Auf einem Rechner ohne Datenbank sind sie damit kein Hindernis; in der CI
//! steht ein Dienstcontainer, und dort laufen sie wirklich.
//!
//! Jeder Test bekommt ein eigenes Schema und raeumt es hinterher weg. Das
//! kostet eine Migration je Test und erlaubt dafuer, dass sie parallel
//! laufen — der Weg ueber `TRUNCATE` in einer gemeinsamen Datenbank tut das
//! nicht.

use std::sync::Arc;
use std::time::Duration;

use rookery_auth::clock::ManualClock;
use rookery_auth::password::Passwords;
use rookery_auth::store::{SessionStore as _, UserStore as _};
use rookery_auth::token::{self, SecretHash};
use rookery_auth::{Auth, Register, Session, User};
use rookery_id::{Generator, Snowflake};
use rookery_store::{PgSessionStore, PgStore, PgUserStore};
use sqlx::postgres::{PgPool, PgPoolOptions};

const START: u64 = 1_767_225_600_000;

/// Ein eigenes Schema, migriert, mit Aufraeumen beim Fallenlassen.
struct Db {
    store: PgStore,
    schema: String,
    admin: PgPool,
}

impl Db {
    async fn neu(name: &str) -> Option<Self> {
        let url = std::env::var("ROOKERY_TEST_DATABASE_URL").ok()?;
        let schema = format!("test_{name}");

        let admin = PgPool::connect(&url).await.expect("Verbindung");
        // Erweiterungen sind datenbankweit und gehoeren zur Einrichtung,
        // nicht zum Test.
        //
        // IF NOT EXISTS ist dabei kein Schutz vor Nebenlaeufigkeit: pruefen
        // und anlegen sind zwei Schritte, und zwischen ihnen kann ein
        // anderer Test fertig werden. Dann kommt 23505 auf
        // pg_extension_name_index — und das heisst genau das, was wir
        // wollten. Im Betrieb stellt sich die Frage nicht: dort laeuft
        // CREATE EXTENSION in der Migration, und die haelt eine Advisory
        // Lock.
        match sqlx::query("CREATE EXTENSION IF NOT EXISTS citext WITH SCHEMA public")
            .execute(&admin)
            .await
        {
            Ok(_) => {}
            Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("23505") => {}
            Err(e) => panic!("citext: {e}"),
        }
        sqlx::query(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE"))
            .execute(&admin)
            .await
            .expect("altes Schema weg");
        sqlx::query(&format!("CREATE SCHEMA {schema}"))
            .execute(&admin)
            .await
            .expect("Schema anlegen");

        // public muss im Suchpfad bleiben: dort steht citext.
        let pfad = format!("SET search_path TO {schema}, public");
        let pool = PgPoolOptions::new()
            .max_connections(4)
            .after_connect(move |conn, _| {
                let pfad = pfad.clone();
                Box::pin(async move {
                    sqlx::query(&pfad).execute(&mut *conn).await?;
                    Ok(())
                })
            })
            .connect(&url)
            .await
            .expect("Pool");

        let store = PgStore::new(pool);
        rookery_store::migrate(store.pool())
            .await
            .expect("Migration");
        Some(Self {
            store,
            schema,
            admin,
        })
    }

    fn users(&self) -> PgUserStore {
        self.store.users()
    }

    fn sessions(&self) -> PgSessionStore {
        self.store.sessions()
    }

    async fn aufraeumen(self) {
        sqlx::query(&format!("DROP SCHEMA IF EXISTS {} CASCADE", self.schema))
            .execute(&self.admin)
            .await
            .expect("Schema weg");
    }
}

/// Ohne Datenbank: Hinweis und raus — es sei denn, es ist die CI.
///
/// `ROOKERY_REQUIRE_DB` macht aus dem Uebersprung einen Fehlschlag. Ohne das
/// waere eine CI, in der die Verbindungszeichenfolge fehlt, voellig gruen und
/// haette nichts geprueft.
macro_rules! db {
    ($name:literal) => {
        match Db::neu($name).await {
            Some(db) => db,
            None => {
                assert!(
                    std::env::var_os("ROOKERY_REQUIRE_DB").is_none(),
                    "ROOKERY_REQUIRE_DB ist gesetzt, aber ROOKERY_TEST_DATABASE_URL fehlt",
                );
                eprintln!("ohne ROOKERY_TEST_DATABASE_URL: {} ausgelassen", $name);
                return;
            }
        }
    };
}

fn nutzer(id: Snowflake, username: &str, email: &str) -> User {
    User {
        id,
        username: username.to_owned(),
        display_name: "Leander".to_owned(),
        email: email.to_owned(),
        password_hash: "$argon2id$v=19$m=16,t=1,p=1$c2FsdHNhbHQ$aaaaaaaaaaaaaaaaaaaaaa".to_owned(),
    }
}

fn ids() -> Generator {
    Generator::new(9).unwrap()
}

#[tokio::test]
async fn migration_laeuft_und_ist_wiederholbar() {
    let db = db!("migration");
    // Ein zweiter Lauf darf nichts tun und nicht scheitern — genau das
    // passiert bei jedem Neustart eines Dienstes.
    rookery_store::migrate(db.store.pool()).await.unwrap();
    db.aufraeumen().await;
}

#[tokio::test]
async fn nutzer_schreiben_und_auf_drei_wegen_finden() {
    let db = db!("nutzer_finden");
    let store = db.users();
    let id = ids().next_id();
    store
        .insert(nutzer(id, "kraehe", "lk@example.com"))
        .await
        .unwrap();

    for gefunden in [
        store.by_id(id).await.unwrap(),
        store.by_username("kraehe").await.unwrap(),
        store.by_email("lk@example.com").await.unwrap(),
    ] {
        let u = gefunden.expect("Nutzer gefunden");
        assert_eq!(u.id, id);
        assert_eq!(u.username, "kraehe");
        assert_eq!(u.display_name, "Leander");
        assert_eq!(u.email, "lk@example.com");
        assert!(u.password_hash.starts_with("$argon2id$"));
    }

    assert!(store.by_username("niemand").await.unwrap().is_none());
    assert!(store.by_id(ids().next_id()).await.unwrap().is_none());
    db.aufraeumen().await;
}

#[tokio::test]
async fn die_datenbank_ist_die_verbindliche_eindeutigkeitspruefung() {
    let db = db!("eindeutig");
    let store = db.users();
    let g = ids();
    store
        .insert(nutzer(g.next_id(), "kraehe", "lk@example.com"))
        .await
        .unwrap();

    // Gleicher Nutzername, andere Adresse.
    let err = store
        .insert(nutzer(g.next_id(), "kraehe", "andere@example.com"))
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 409, "{err}");

    // Gleiche Adresse, anderer Nutzername.
    let err = store
        .insert(nutzer(g.next_id(), "dohle", "lk@example.com"))
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 409, "{err}");

    db.aufraeumen().await;
}

#[tokio::test]
async fn citext_faengt_abweichende_schreibweisen() {
    // Die Anwendung schreibt schon klein. Die Spalte soll trotzdem nicht
    // davon abhaengen, dass jeder Schreibpfad daran denkt.
    let db = db!("citext");
    let store = db.users();
    let g = ids();
    store
        .insert(nutzer(g.next_id(), "kraehe", "lk@example.com"))
        .await
        .unwrap();

    let err = store
        .insert(nutzer(g.next_id(), "KRAEHE", "ANDERE@example.com"))
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 409, "{err}");

    // Und gefunden wird er auch so.
    assert!(store.by_username("KrAeHe").await.unwrap().is_some());
    assert!(store.by_email("LK@Example.COM").await.unwrap().is_some());
    db.aufraeumen().await;
}

#[tokio::test]
async fn geloeschte_konten_gelten_als_nicht_vorhanden() {
    let db = db!("geloescht");
    let store = db.users();
    let id = ids().next_id();
    store
        .insert(nutzer(id, "kraehe", "lk@example.com"))
        .await
        .unwrap();

    sqlx::query("UPDATE users SET deleted_at = now() WHERE id = $1")
        .bind(rookery_store::to_db(id))
        .execute(db.store.pool())
        .await
        .unwrap();

    assert!(store.by_id(id).await.unwrap().is_none());
    assert!(store.by_username("kraehe").await.unwrap().is_none());
    assert!(store.by_email("lk@example.com").await.unwrap().is_none());
    db.aufraeumen().await;
}

#[tokio::test]
async fn konto_ohne_passwort_laesst_sich_nicht_anmelden() {
    // Vorgesehen fuer Passkey und SSO: password_hash ist NULL.
    let db = db!("ohne_passwort");
    let store = db.users();
    let id = ids().next_id();

    sqlx::query("INSERT INTO users (id, username, email) VALUES ($1, 'kraehe', 'lk@example.com')")
        .bind(rookery_store::to_db(id))
        .execute(db.store.pool())
        .await
        .unwrap();

    let u = store.by_id(id).await.unwrap().unwrap();
    assert_eq!(u.password_hash, "");
    assert!(!Passwords::weak_for_tests().verify("irgendwas", &u.password_hash));
    db.aufraeumen().await;
}

#[tokio::test]
async fn sitzung_ueberlebt_den_weg_durch_die_datenbank() {
    let db = db!("sitzung");
    let g = ids();
    let user_id = g.next_id();
    db.users()
        .insert(nutzer(user_id, "kraehe", "lk@example.com"))
        .await
        .unwrap();

    let sessions = db.sessions();
    let id = g.next_id();
    let (roh, hash) = token::mint(id);
    sessions
        .insert(Session {
            id,
            user_id,
            secret_hash: hash,
            last_seen_ms: START,
            expires_at_ms: START + 600_000,
            client: "Rookery/0.1 macOS".to_owned(),
        })
        .await
        .unwrap();

    let s = sessions.by_id(id).await.unwrap().expect("Sitzung gefunden");
    assert_eq!(s.id, id);
    assert_eq!(s.user_id, user_id);
    assert_eq!(s.client, "Rookery/0.1 macOS");
    // timestamptz hat Mikrosekunden, Millisekunden kommen also genau zurueck.
    assert_eq!(s.last_seen_ms, START);
    assert_eq!(s.expires_at_ms, START + 600_000);

    // Und das Geheimnis passt noch.
    let (_, secret) = token::parse(roh.expose()).unwrap();
    assert!(token::verify(&secret, &s.secret_hash));
    assert_eq!(
        s.secret_hash,
        SecretHash::from_bytes(&hash.to_bytes()).unwrap()
    );

    db.aufraeumen().await;
}

#[tokio::test]
async fn fortschreiben_und_widerrufen() {
    let db = db!("fortschreiben");
    let g = ids();
    let user_id = g.next_id();
    db.users()
        .insert(nutzer(user_id, "kraehe", "lk@example.com"))
        .await
        .unwrap();

    let sessions = db.sessions();
    let id = g.next_id();
    sessions
        .insert(Session {
            id,
            user_id,
            secret_hash: token::mint(id).1,
            last_seen_ms: START,
            expires_at_ms: START + 600_000,
            client: "a".to_owned(),
        })
        .await
        .unwrap();

    sessions
        .touch(id, START + 5_000, START + 700_000)
        .await
        .unwrap();
    let s = sessions.by_id(id).await.unwrap().unwrap();
    assert_eq!(s.last_seen_ms, START + 5_000);
    assert_eq!(s.expires_at_ms, START + 700_000);

    // Widerrufen statt geloescht: die Zeile bleibt, die Sitzung ist weg.
    sessions.delete(id).await.unwrap();
    assert!(sessions.by_id(id).await.unwrap().is_none());

    let (zeilen,): (i64,) = sqlx::query_as("SELECT count(*) FROM sessions WHERE id = $1")
        .bind(rookery_store::to_db(id))
        .fetch_one(db.store.pool())
        .await
        .unwrap();
    assert_eq!(zeilen, 1, "die Zeile soll fuer die Geraeteliste bleiben");

    // Ein zweiter Widerruf ist kein Fehler.
    sessions.delete(id).await.unwrap();
    db.aufraeumen().await;
}

#[tokio::test]
async fn von_allen_geraeten_abmelden_zaehlt_nur_die_aktiven() {
    let db = db!("alle_abmelden");
    let g = ids();
    let a = g.next_id();
    let b = g.next_id();
    db.users()
        .insert(nutzer(a, "kraehe", "a@example.com"))
        .await
        .unwrap();
    db.users()
        .insert(nutzer(b, "dohle", "b@example.com"))
        .await
        .unwrap();

    let sessions = db.sessions();
    let mut eigene = Vec::new();
    for _ in 0..3 {
        let id = g.next_id();
        eigene.push(id);
        sessions
            .insert(Session {
                id,
                user_id: a,
                secret_hash: token::mint(id).1,
                last_seen_ms: START,
                expires_at_ms: START + 600_000,
                client: String::new(),
            })
            .await
            .unwrap();
    }
    let fremd = g.next_id();
    sessions
        .insert(Session {
            id: fremd,
            user_id: b,
            secret_hash: token::mint(fremd).1,
            last_seen_ms: START,
            expires_at_ms: START + 600_000,
            client: String::new(),
        })
        .await
        .unwrap();

    // Eine ist schon widerrufen und darf nicht mitgezaehlt werden.
    sessions.delete(eigene[0]).await.unwrap();
    assert_eq!(sessions.delete_for_user(a).await.unwrap(), 2);
    assert_eq!(sessions.delete_for_user(a).await.unwrap(), 0);

    // Die Sitzung des anderen bleibt.
    assert!(sessions.by_id(fremd).await.unwrap().is_some());
    db.aufraeumen().await;
}

#[tokio::test]
async fn der_ganze_anmeldeweg_gegen_postgres() {
    // Derselbe Ablauf wie in crates/rookery-auth/tests/auth.rs, nur mit dem
    // echten Speicher. Dass das ohne eine Zeile Aenderung an `Auth` geht,
    // war der Zweck der Interfaces.
    let db = db!("anmeldeweg");
    let clock = Arc::new(ManualClock::new(START));
    let auth = Auth::new(
        db.users(),
        db.sessions(),
        Arc::clone(&clock),
        Passwords::weak_for_tests(),
        9,
        Duration::from_secs(600),
    )
    .unwrap();

    let angelegt = auth
        .register(Register {
            username: "  Kraehe ".to_owned(),
            display_name: String::new(),
            email: " LK@Example.COM ".to_owned(),
            password: "korrekt pferd batterie".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(angelegt.username, "kraehe");
    assert_eq!(angelegt.display_name, "kraehe");

    // Zweimal dasselbe geht nicht.
    assert_eq!(
        auth.register(Register {
            username: "kraehe".to_owned(),
            display_name: String::new(),
            email: "andere@example.com".to_owned(),
            password: "korrekt pferd batterie".to_owned(),
        })
        .await
        .unwrap_err()
        .status()
        .as_u16(),
        409,
    );

    let (nutzer, token) = auth
        .login("lk@example.com", "korrekt pferd batterie", "test")
        .await
        .unwrap();
    assert_eq!(nutzer.id, angelegt.id);

    let (geprueft, sitzung) = auth.authenticate(token.expose()).await.unwrap();
    assert_eq!(geprueft.id, angelegt.id);
    assert_eq!(sitzung.client, "test");

    // Falsches Passwort bleibt falsch.
    assert!(auth
        .login("kraehe", "falsch falsch falsch", "t")
        .await
        .is_err());

    // Ablauf: die Sitzung wird abgewiesen und widerrufen.
    clock.advance(600_001);
    assert!(auth.authenticate(token.expose()).await.is_err());

    // Neu anmelden, dann von allen Geraeten abmelden.
    let (_, t2) = auth
        .login("kraehe", "korrekt pferd batterie", "t")
        .await
        .unwrap();
    assert!(auth.authenticate(t2.expose()).await.is_ok());
    assert_eq!(auth.logout_all(angelegt.id).await.unwrap(), 1);
    assert!(auth.authenticate(t2.expose()).await.is_err());

    db.aufraeumen().await;
}
