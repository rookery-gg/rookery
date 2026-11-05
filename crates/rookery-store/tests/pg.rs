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
use rookery_chat::model::Page;
use rookery_chat::store::{
    BanStore as _, ChannelStore as _, GuildStore as _, InviteStore as _, MessageStore as _,
    OverwriteStore as _, RelationshipStore as _, RoleStore as _,
};
use rookery_chat::{
    Attachment, Ban, Channel, ChannelAttrs, ChannelKind, ChannelPosition, Chat, Guild, Invite,
    Message, Overwrite, OverwriteKind, Permissions, RecordedEvents, RelationshipState, Role,
    Stores,
};
use rookery_files::model::{FileKey, FileKind, StoredFile};
use rookery_files::store::FileStore as _;
use rookery_files::{FilePurpose, Files};
use rookery_id::{Generator, Snowflake};
use rookery_store::{
    PgBanStore, PgChannelStore, PgFileStore, PgGuildStore, PgInviteStore, PgMessageStore,
    PgOverwriteStore, PgRelationshipStore, PgRoleStore, PgSessionStore, PgStore, PgUserStore,
};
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

    fn guilds(&self) -> PgGuildStore {
        self.store.guilds()
    }

    fn channels(&self) -> PgChannelStore {
        self.store.channels()
    }

    fn messages(&self) -> PgMessageStore {
        self.store.messages()
    }

    fn files(&self) -> PgFileStore {
        self.store.files()
    }

    fn roles(&self) -> PgRoleStore {
        self.store.roles()
    }

    fn overwrites(&self) -> PgOverwriteStore {
        self.store.overwrites()
    }

    fn relationships(&self) -> PgRelationshipStore {
        self.store.relationships()
    }

    fn bans(&self) -> PgBanStore {
        self.store.bans()
    }

    fn invites(&self) -> PgInviteStore {
        self.store.invites()
    }

    /// Ein Chat-Dienst auf diesem Schema.
    fn chat(&self) -> Chat {
        Chat::new(
            Stores {
                guilds: Arc::new(self.store.guilds()),
                channels: Arc::new(self.store.channels()),
                messages: Arc::new(self.store.messages()),
                roles: Arc::new(self.store.roles()),
                overwrites: Arc::new(self.store.overwrites()),
                relationships: Arc::new(self.store.relationships()),
                bans: Arc::new(self.store.bans()),
                invites: Arc::new(self.store.invites()),
            },
            Arc::new(ids()),
            Arc::new(RecordedEvents::new()),
            // Derselbe Dateispeicher wie der Rest des Schemas: Logo und
            // Banner liegen in derselben Datenbank wie ihre Verweise.
            Arc::new(Files::new(Arc::new(self.store.files()))),
        )
    }

    /// Legt einen Nutzer an und gibt dessen ID zurueck.
    ///
    /// Gilden, Kanaele und Nachrichten verweisen auf `users`; ohne eine
    /// Zeile dort scheitert jeder Fremdschluessel.
    async fn nutzer_anlegen(&self, g: &Generator, name: &str) -> Snowflake {
        let id = g.next_id();
        self.users()
            .insert(nutzer(id, name, &format!("{name}@example.com")))
            .await
            .unwrap();
        id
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

// ── Gilden, Kanaele, Nachrichten ─────────────────────────────────────────────

#[tokio::test]
async fn gilde_und_mitgliedschaft_ueberleben_die_datenbank() {
    let db = db!("gilde");
    let g = ids();
    let besitzer = db.nutzer_anlegen(&g, "kraehe").await;
    let zweiter = db.nutzer_anlegen(&g, "dohle").await;

    let guilds = db.guilds();
    let gilde = Guild {
        id: g.next_id(),
        name: "Die Kraehen".to_owned(),
        owner_id: besitzer,
        description: String::new(),
        icon: None,
        banner: None,
        rules: String::new(),
    };
    guilds.insert(gilde.clone()).await.unwrap();
    assert_eq!(guilds.by_id(gilde.id).await.unwrap(), Some(gilde.clone()));
    assert!(guilds.by_id(g.next_id()).await.unwrap().is_none());

    // Dieselbe ID zweimal ist ein Konflikt, kein Serverfehler.
    let err = guilds.insert(gilde.clone()).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 409, "{err}");

    // Beitreten ist idempotent, und der zweite Versuch darf den
    // Beitrittszeitpunkt nicht ueberschreiben.
    let erst = guilds.add_member(gilde.id, besitzer).await.unwrap();
    let nochmal = guilds.add_member(gilde.id, besitzer).await.unwrap();
    assert_eq!(erst, nochmal);
    assert!(erst.joined_at_ms > 0, "DEFAULT now() muss greifen");
    assert_eq!(erst.guild_id, gilde.id);
    assert_eq!(erst.user_id, besitzer);

    assert_eq!(
        guilds.member(gilde.id, besitzer).await.unwrap(),
        Some(erst.clone())
    );
    assert!(guilds.member(gilde.id, zweiter).await.unwrap().is_none());

    assert_eq!(guilds.for_user(besitzer).await.unwrap(), vec![gilde.id]);
    assert!(guilds.for_user(zweiter).await.unwrap().is_empty());

    db.aufraeumen().await;
}

#[tokio::test]
async fn die_gildenliste_eines_nutzers_ist_nach_id_sortiert() {
    // Das ist die Liste fuer READY, und eine stabile Ordnung erspart dem
    // Client, sie selbst zu sortieren.
    let db = db!("gildenliste");
    let g = ids();
    let nutzer_id = db.nutzer_anlegen(&g, "kraehe").await;
    let guilds = db.guilds();

    let mut erwartet = Vec::new();
    for i in 0..3 {
        let gilde = Guild {
            id: g.next_id(),
            name: format!("Gilde {i}"),
            owner_id: nutzer_id,
            description: String::new(),
            icon: None,
            banner: None,
            rules: String::new(),
        };
        guilds.insert(gilde.clone()).await.unwrap();
        guilds.add_member(gilde.id, nutzer_id).await.unwrap();
        erwartet.push(gilde.id);
    }
    erwartet.sort_unstable();
    assert_eq!(guilds.for_user(nutzer_id).await.unwrap(), erwartet);
    db.aufraeumen().await;
}

#[tokio::test]
async fn kanaele_kommen_in_der_ordnung_des_index() {
    let db = db!("kanaele");
    let g = ids();
    let besitzer = db.nutzer_anlegen(&g, "kraehe").await;
    let gilde_id = g.next_id();
    db.guilds()
        .insert(Guild {
            id: gilde_id,
            name: "Die Kraehen".to_owned(),
            owner_id: besitzer,
            description: String::new(),
            icon: None,
            banner: None,
            rules: String::new(),
        })
        .await
        .unwrap();

    let channels = db.channels();
    let spaet = Channel {
        id: g.next_id(),
        guild_id: Some(gilde_id),
        kind: ChannelKind::Text,
        name: "zuletzt".to_owned(),
        topic: String::new(),
        parent_id: None,
        position: 5,
        recipients: Vec::new(),
    };
    let frueh = Channel {
        id: g.next_id(),
        guild_id: Some(gilde_id),
        kind: ChannelKind::Text,
        name: "zuerst".to_owned(),
        topic: String::new(),
        parent_id: None,
        position: 0,
        recipients: Vec::new(),
    };
    let gleich = Channel {
        id: g.next_id(),
        guild_id: Some(gilde_id),
        kind: ChannelKind::Text,
        name: "auch zuerst".to_owned(),
        topic: String::new(),
        parent_id: None,
        position: 0,
        recipients: Vec::new(),
    };
    for c in [&spaet, &frueh, &gleich] {
        channels.insert(c.clone()).await.unwrap();
    }

    assert_eq!(channels.by_id(frueh.id).await.unwrap(), Some(frueh.clone()));
    assert_eq!(
        channels
            .for_guild(gilde_id)
            .await
            .unwrap()
            .iter()
            .map(|c| c.id)
            .collect::<Vec<_>>(),
        vec![frueh.id, gleich.id, spaet.id],
    );

    // Eine Gilde ohne Kanaele ist eine leere Liste, kein Fehler.
    assert!(db
        .channels()
        .for_guild(g.next_id())
        .await
        .unwrap()
        .is_empty());
    db.aufraeumen().await;
}

#[tokio::test]
async fn die_kanalart_uebersteht_die_smallint_spalte() {
    // 0, 2 und 4 sind die Zahlen aus dem Datenmodell und gleichzeitig die
    // Drahtkodierung. Eine Verschiebung waere nicht zu merken, ausser hier.
    let db = db!("kanalart");
    let g = ids();
    let besitzer = db.nutzer_anlegen(&g, "kraehe").await;
    let gilde_id = g.next_id();
    db.guilds()
        .insert(Guild {
            id: gilde_id,
            name: "Die Kraehen".to_owned(),
            owner_id: besitzer,
            description: String::new(),
            icon: None,
            banner: None,
            rules: String::new(),
        })
        .await
        .unwrap();

    for kind in [ChannelKind::Text, ChannelKind::Voice, ChannelKind::Category] {
        let kanal = Channel {
            id: g.next_id(),
            guild_id: Some(gilde_id),
            kind,
            name: kind.as_name().to_owned(),
            topic: String::new(),
            parent_id: None,
            position: 0,
            recipients: Vec::new(),
        };
        db.channels().insert(kanal.clone()).await.unwrap();
        assert_eq!(
            db.channels().by_id(kanal.id).await.unwrap().unwrap().kind,
            kind,
        );
    }

    // Und eine Zahl, die es nicht gibt, ist ein interner Fehler und kein
    // stiller Standardwert.
    let kaputt = g.next_id();
    sqlx::query(
        "INSERT INTO channels (id, guild_id, kind, name) VALUES ($1, $2, 99, 'aus der Zukunft')",
    )
    .bind(rookery_store::to_db(kaputt))
    .bind(rookery_store::to_db(gilde_id))
    .execute(db.store.pool())
    .await
    .unwrap();
    let err = db.channels().by_id(kaputt).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 500, "{err}");

    db.aufraeumen().await;
}

#[tokio::test]
async fn kanalstellen_setzen_nimmt_die_kategorie_mit() {
    // Hier geht es um die **eine** Anweisung: `unnest` ueber drei Felder,
    // mit NULL im Elternfeld fuer „in keiner Kategorie". Dass eine Schleife
    // dasselbe Ergebnis haette, ist nicht der Punkt — sie liesse einen
    // Zwischenzustand lesbar werden.
    let db = db!("kanalstellen");
    let g = ids();
    let (gilde_id, _) = mit_gilde(&db, &g, "kraehe").await;
    // Ein zweiter Server mit eigenem Inhaber: `users.username` ist
    // eindeutig, also braucht er einen anderen Namen.
    let (andere_id, _) = mit_gilde(&db, &g, "dohle").await;
    let channels = db.channels();

    let kategorie = kanal(g.next_id(), gilde_id, ChannelKind::Category, "Dach", 0);
    let a = kanal(g.next_id(), gilde_id, ChannelKind::Text, "a", 1);
    let b = kanal(g.next_id(), gilde_id, ChannelKind::Text, "b", 2);
    let fremd = kanal(g.next_id(), andere_id, ChannelKind::Text, "a", 7);
    for k in [&kategorie, &a, &b, &fremd] {
        channels.insert(k.clone()).await.unwrap();
    }

    let unbekannt = g.next_id();
    channels
        .set_positions(
            gilde_id,
            &[
                ChannelPosition {
                    id: b.id,
                    position: 1,
                    parent_id: Some(kategorie.id),
                },
                ChannelPosition {
                    id: a.id,
                    position: 2,
                    parent_id: Some(kategorie.id),
                },
                // Ein Kanal aus einem anderen Server und eine ID, die es
                // nicht gibt: `guild_id` in der Bedingung uebergeht beide.
                ChannelPosition {
                    id: fremd.id,
                    position: 99,
                    parent_id: None,
                },
                ChannelPosition {
                    id: unbekannt,
                    position: 99,
                    parent_id: None,
                },
            ],
        )
        .await
        .unwrap();

    assert_eq!(
        channels
            .for_guild(gilde_id)
            .await
            .unwrap()
            .iter()
            .map(|k| (k.id, k.position, k.parent_id))
            .collect::<Vec<_>>(),
        vec![
            (kategorie.id, 0, None),
            (b.id, 1, Some(kategorie.id)),
            (a.id, 2, Some(kategorie.id)),
        ],
    );
    assert_eq!(channels.by_id(fremd.id).await.unwrap().unwrap().position, 7);
    assert!(channels.by_id(unbekannt).await.unwrap().is_none());

    // Und wieder heraus. Das ist die Zeile, an der ein `Vec<Option<i64>>`
    // haengt: `None` muss als NULL in der Spalte landen und nicht als 0 —
    // eine 0 in `parent_id` saehe wie eine Kategorie aus, die es nicht
    // gibt.
    channels
        .set_positions(
            gilde_id,
            &[ChannelPosition {
                id: b.id,
                position: 3,
                parent_id: None,
            }],
        )
        .await
        .unwrap();
    assert_eq!(channels.by_id(b.id).await.unwrap().unwrap().parent_id, None);

    // Eine leere Liste ist kein Fehler und keine Anweisung.
    channels.set_positions(gilde_id, &[]).await.unwrap();

    db.aufraeumen().await;
}

#[tokio::test]
async fn nachricht_ueberlebt_den_weg_durch_die_datenbank() {
    let db = db!("nachricht");
    let g = ids();
    let autor = db.nutzer_anlegen(&g, "kraehe").await;
    let gilde_id = g.next_id();
    db.guilds()
        .insert(Guild {
            id: gilde_id,
            name: "Die Kraehen".to_owned(),
            owner_id: autor,
            description: String::new(),
            icon: None,
            banner: None,
            rules: String::new(),
        })
        .await
        .unwrap();
    let kanal_id = g.next_id();
    db.channels()
        .insert(Channel {
            id: kanal_id,
            guild_id: Some(gilde_id),
            kind: ChannelKind::Text,
            name: "allgemein".to_owned(),
            topic: String::new(),
            parent_id: None,
            position: 0,
            recipients: Vec::new(),
        })
        .await
        .unwrap();

    let messages = db.messages();
    let m = Message {
        id: g.next_id(),
        channel_id: kanal_id,
        guild_id: Some(gilde_id),
        author_id: autor,
        // Mehr als ASCII, damit auffaellt, wenn irgendwo nach Bytes
        // geschnitten wird.
        content: "Hallo \u{1f426}\u{200d}\u{2b1b} — Grüße aus Köln".to_owned(),
        nonce: "n-1".to_owned(),
        mentions: Vec::new(),
        pinned: false,
        attachments: Vec::new(),
    };
    assert_eq!(messages.insert(m.clone()).await.unwrap(), m);
    assert_eq!(messages.by_id(m.id).await.unwrap(), Some(m.clone()));
    assert_eq!(
        messages.page(kanal_id, Page::newest(10)).await.unwrap(),
        vec![m.clone()],
    );

    // Ohne Kennung bleibt die Spalte NULL und das Feld leer.
    let ohne = Message {
        id: g.next_id(),
        nonce: String::new(),
        ..m.clone()
    };
    assert_eq!(messages.insert(ohne.clone()).await.unwrap(), ohne);
    let (nulls,): (i64,) =
        sqlx::query_as("SELECT count(*) FROM messages WHERE nonce IS NULL AND id = $1")
            .bind(rookery_store::to_db(ohne.id))
            .fetch_one(db.store.pool())
            .await
            .unwrap();
    assert_eq!(nulls, 1, "leer im Modell heisst NULL in der Spalte");

    db.aufraeumen().await;
}

#[tokio::test]
async fn dieselbe_kennung_ergibt_in_postgres_keine_zweite_nachricht() {
    let db = db!("kennung");
    let g = ids();
    let autor = db.nutzer_anlegen(&g, "kraehe").await;
    let zweiter = db.nutzer_anlegen(&g, "dohle").await;
    let gilde_id = g.next_id();
    db.guilds()
        .insert(Guild {
            id: gilde_id,
            name: "Die Kraehen".to_owned(),
            owner_id: autor,
            description: String::new(),
            icon: None,
            banner: None,
            rules: String::new(),
        })
        .await
        .unwrap();
    let kanal_id = g.next_id();
    db.channels()
        .insert(Channel {
            id: kanal_id,
            guild_id: Some(gilde_id),
            kind: ChannelKind::Text,
            name: "allgemein".to_owned(),
            topic: String::new(),
            parent_id: None,
            position: 0,
            recipients: Vec::new(),
        })
        .await
        .unwrap();

    let messages = db.messages();
    let vorlage = Message {
        id: g.next_id(),
        channel_id: kanal_id,
        guild_id: Some(gilde_id),
        author_id: autor,
        content: "hallo".to_owned(),
        nonce: "n-1".to_owned(),
        mentions: Vec::new(),
        pinned: false,
        attachments: Vec::new(),
    };
    let erst = messages.insert(vorlage.clone()).await.unwrap();

    // Zweiter Versuch mit neuer ID, gleicher Kennung: die vorhandene
    // Nachricht kommt zurueck, nicht die neue ID.
    let nochmal = messages
        .insert(Message {
            id: g.next_id(),
            content: "hallo (nochmal geschickt)".to_owned(),
            ..vorlage.clone()
        })
        .await
        .unwrap();
    assert_eq!(nochmal, erst, "die vorhandene Nachricht gewinnt");

    // Dieselbe Kennung von einem anderen Autor ist eine andere Nachricht.
    let fremd = messages
        .insert(Message {
            id: g.next_id(),
            author_id: zweiter,
            ..vorlage.clone()
        })
        .await
        .unwrap();
    assert_ne!(fremd.id, erst.id);

    // Und der Teilindex ist die verbindliche Pruefung: direkt an den Speicher
    // vorbei geschrieben, schlaegt er zu.
    let err = sqlx::query(
        "INSERT INTO messages (id, channel_id, guild_id, author_id, content, nonce)
         VALUES ($1, $2, $3, $4, 'am Speicher vorbei', 'n-1')",
    )
    .bind(rookery_store::to_db(g.next_id()))
    .bind(rookery_store::to_db(kanal_id))
    .bind(rookery_store::to_db(gilde_id))
    .bind(rookery_store::to_db(autor))
    .execute(db.store.pool())
    .await
    .unwrap_err();
    let sqlx::Error::Database(ref dbe) = err else {
        panic!("kein Datenbankfehler: {err}");
    };
    assert_eq!(dbe.code().as_deref(), Some("23505"), "{err}");
    // Der Name steht als Konstante im Speicher; er ist die Unterscheidung
    // zwischen "war schon da" und einem echten Konflikt.
    assert_eq!(dbe.constraint(), Some("messages_nonce_idx"));

    // Ohne Kennung greift der Teilindex nicht: NULL darf beliebig oft
    // vorkommen.
    for _ in 0..3 {
        messages
            .insert(Message {
                id: g.next_id(),
                nonce: String::new(),
                ..vorlage.clone()
            })
            .await
            .unwrap();
    }

    db.aufraeumen().await;
}

#[tokio::test]
async fn blaettern_laeuft_ueber_den_index_in_beide_richtungen() {
    let db = db!("blaettern");
    let g = ids();
    let autor = db.nutzer_anlegen(&g, "kraehe").await;
    let gilde_id = g.next_id();
    db.guilds()
        .insert(Guild {
            id: gilde_id,
            name: "Die Kraehen".to_owned(),
            owner_id: autor,
            description: String::new(),
            icon: None,
            banner: None,
            rules: String::new(),
        })
        .await
        .unwrap();
    let kanal_id = g.next_id();
    let anderer_kanal = g.next_id();
    for id in [kanal_id, anderer_kanal] {
        db.channels()
            .insert(Channel {
                id,
                guild_id: Some(gilde_id),
                kind: ChannelKind::Text,
                name: "allgemein".to_owned(),
                topic: String::new(),
                parent_id: None,
                position: 0,
                recipients: Vec::new(),
            })
            .await
            .unwrap();
    }

    let messages = db.messages();
    let mut alle = Vec::new();
    for i in 0..10 {
        let m = Message {
            id: g.next_id(),
            channel_id: kanal_id,
            guild_id: Some(gilde_id),
            author_id: autor,
            content: format!("Nr. {i}"),
            nonce: String::new(),
            mentions: Vec::new(),
            pinned: false,
            attachments: Vec::new(),
        };
        messages.insert(m.clone()).await.unwrap();
        alle.push(m);
    }
    // Eine Nachricht im Nachbarkanal, die in keiner Seite auftauchen darf.
    messages
        .insert(Message {
            id: g.next_id(),
            channel_id: anderer_kanal,
            guild_id: Some(gilde_id),
            author_id: autor,
            content: "nicht hier".to_owned(),
            nonce: String::new(),
            mentions: Vec::new(),
            pinned: false,
            attachments: Vec::new(),
        })
        .await
        .unwrap();

    let ids_von = |seite: Vec<Message>| seite.into_iter().map(|m| m.id).collect::<Vec<_>>();

    // Die neuesten, ohne Angaben.
    assert_eq!(
        ids_von(messages.page(kanal_id, Page::newest(3)).await.unwrap()),
        vec![alle[9].id, alle[8].id, alle[7].id],
    );

    // Weiter nach hinten.
    assert_eq!(
        ids_von(
            messages
                .page(
                    kanal_id,
                    Page {
                        before: Some(alle[7].id),
                        after: None,
                        limit: 3,
                    },
                )
                .await
                .unwrap()
        ),
        vec![alle[6].id, alle[5].id, alle[4].id],
    );

    // Nachholen nach einem Abbruch: die aeltesten hinter einer ID, aber in
    // derselben Ordnung ausgeliefert.
    assert_eq!(
        ids_von(
            messages
                .page(
                    kanal_id,
                    Page {
                        before: None,
                        after: Some(alle[1].id),
                        limit: 3,
                    },
                )
                .await
                .unwrap()
        ),
        vec![alle[4].id, alle[3].id, alle[2].id],
    );

    // Hinter der neuesten ist nichts mehr — das ist der haeufigste Fall des
    // Nachholpfads und darf keine Zeile liefern.
    assert!(messages
        .page(
            kanal_id,
            Page {
                before: None,
                after: Some(alle[9].id),
                limit: 3,
            },
        )
        .await
        .unwrap()
        .is_empty());

    db.aufraeumen().await;
}

#[tokio::test]
async fn eine_geloeschte_gilde_nimmt_kanaele_und_nachrichten_mit() {
    let db = db!("kaskade");
    let g = ids();
    let autor = db.nutzer_anlegen(&g, "kraehe").await;
    let gilde_id = g.next_id();
    db.guilds()
        .insert(Guild {
            id: gilde_id,
            name: "Die Kraehen".to_owned(),
            owner_id: autor,
            description: String::new(),
            icon: None,
            banner: None,
            rules: String::new(),
        })
        .await
        .unwrap();
    let kanal_id = g.next_id();
    db.channels()
        .insert(Channel {
            id: kanal_id,
            guild_id: Some(gilde_id),
            kind: ChannelKind::Text,
            name: "allgemein".to_owned(),
            topic: String::new(),
            parent_id: None,
            position: 0,
            recipients: Vec::new(),
        })
        .await
        .unwrap();
    db.guilds().add_member(gilde_id, autor).await.unwrap();
    let m = db
        .messages()
        .insert(Message {
            id: g.next_id(),
            channel_id: kanal_id,
            guild_id: Some(gilde_id),
            author_id: autor,
            content: "hallo".to_owned(),
            nonce: String::new(),
            mentions: Vec::new(),
            pinned: false,
            attachments: Vec::new(),
        })
        .await
        .unwrap();

    sqlx::query("DELETE FROM guilds WHERE id = $1")
        .bind(rookery_store::to_db(gilde_id))
        .execute(db.store.pool())
        .await
        .expect("ON DELETE CASCADE muss die Kinder mitnehmen");

    assert!(db.channels().by_id(kanal_id).await.unwrap().is_none());
    assert!(db.messages().by_id(m.id).await.unwrap().is_none());
    assert!(db.guilds().member(gilde_id, autor).await.unwrap().is_none());
    db.aufraeumen().await;
}

#[tokio::test]
async fn der_ganze_weg_einer_nachricht_gegen_postgres() {
    // Das Abnahmekriterium dieser Stufe, soweit es die Datenbank betrifft:
    // zwei Nutzer, eine Gilde, ein Kanal, eine Nachricht hinein und wieder
    // heraus — durch denselben Dienst, der im Betrieb laeuft, nur mit
    // PostgreSQL dahinter statt dem Arbeitsspeicher.
    let db = db!("ganzer_weg");
    let g = ids();
    let a = db.nutzer_anlegen(&g, "kraehe").await;
    let b = db.nutzer_anlegen(&g, "dohle").await;

    let chat = db.chat();
    let gilde = chat.create_guild(a, "Die Kraehen", "", None).await.unwrap();
    let kanal = chat
        .create_channel(
            gilde.id,
            a,
            ChannelKind::Text,
            &ChannelAttrs {
                name: "allgemein",
                topic: "",
                position: 0,
                parent_id: None,
            },
        )
        .await
        .unwrap();

    // Wer nicht Mitglied ist, sieht den Kanal nicht einmal.
    assert_eq!(
        chat.send_message(kanal.id, b, "hallo", "", Vec::new())
            .await
            .unwrap_err()
            .status()
            .as_u16(),
        404,
    );

    chat.join_guild(gilde.id, b, false).await.unwrap();
    assert_eq!(chat.guilds_of(b).await.unwrap(), vec![gilde.id]);

    let von_a = chat
        .send_message(kanal.id, a, "hallo?", "a-1", Vec::new())
        .await
        .unwrap();
    let von_b = chat
        .send_message(kanal.id, b, "ja, da!", "b-1", Vec::new())
        .await
        .unwrap();

    // Beide sehen beide Nachrichten, neueste zuerst.
    for leser in [a, b] {
        let seite = chat
            .messages(kanal.id, leser, Page::newest(50))
            .await
            .unwrap();
        assert_eq!(
            seite.iter().map(|m| m.id).collect::<Vec<_>>(),
            vec![von_b.id, von_a.id],
        );
        assert_eq!(seite[1].content, "hallo?");
        assert_eq!(seite[1].author_id, a);
        assert_eq!(seite[0].content, "ja, da!");
        assert_eq!(seite[0].author_id, b);
        assert_eq!(seite[0].guild_id, Some(gilde.id));
    }

    // Und die Kanalliste steht fuer beide. Zwei Eintraege, nicht einer:
    // der erste kam beim Anlegen der Gilde mit, damit niemand in einer
    // leeren Gilde landet, der zweite ist der hier angelegte.
    for leser in [a, b] {
        let liste = chat.channels(gilde.id, leser).await.unwrap();
        assert_eq!(liste.len(), 2, "{leser}");
        assert_eq!(liste[1], kanal, "{leser}");
    }

    db.aufraeumen().await;
}

#[tokio::test]
async fn eine_datei_ueberlebt_den_weg_durch_die_bytea_spalte() {
    let db = db!("dateien");
    let store = db.files();

    // Bytes mit 0x00 und mit allem ueber 0x7F: eine `bytea`-Spalte muss
    // beides unveraendert zurueckgeben. Genau hier faellt eine Behandlung
    // als Text auf.
    let inhalt: Vec<u8> = (0u8..=255).chain(0u8..=255).collect();
    let datei = StoredFile {
        key: FileKey::from_content(&inhalt),
        kind: FileKind::Png,
        bytes: inhalt.clone(),
        public_delivery: true,
    };

    assert!(store.by_key(&datei.key).await.unwrap().is_none());
    store.put(datei.clone()).await.unwrap();

    let geholt = store.by_key(&datei.key).await.unwrap().expect("gefunden");
    assert_eq!(geholt, datei);
    // Die Art kommt aus content_type zurueck und nicht aus einer Zahl.
    assert_eq!(geholt.kind.as_mime(), "image/png");
    assert_eq!(geholt.bytes, inhalt);

    // Ein Schluessel, den niemand abgelegt hat.
    let unbekannt = FileKey::from_content(b"nie abgelegt");
    assert!(store.by_key(&unbekannt).await.unwrap().is_none());

    db.aufraeumen().await;
}

#[tokio::test]
async fn derselbe_inhalt_zweimal_ist_in_postgres_kein_konflikt() {
    // Das ist die Zusage von put: der Schluessel ist der Inhalt, also ist
    // ein zweites Hochladen dieselbe Datei und nicht 23505. Zwei Server
    // duerfen dasselbe Logo haben, und ein Client, dessen Antwort im Netz
    // verloren ging, wiederholt den Upload.
    let db = db!("dateien_idempotent");
    let store = db.files();

    let datei = StoredFile {
        key: FileKey::from_content(b"dieselben Bytes"),
        kind: FileKind::Webp,
        bytes: b"dieselben Bytes".to_vec(),
        public_delivery: true,
    };
    store.put(datei.clone()).await.unwrap();
    store.put(datei.clone()).await.unwrap();
    store.put(datei.clone()).await.unwrap();

    assert_eq!(store.by_key(&datei.key).await.unwrap(), Some(datei.clone()));
    let zeilen: i64 = sqlx::query_scalar("SELECT count(*) FROM files")
        .fetch_one(db.store.pool())
        .await
        .unwrap();
    assert_eq!(zeilen, 1, "drei Uploads, eine Zeile");

    // Und die Art der ersten Zeile steht noch: DO NOTHING schreibt nicht,
    // DO UPDATE haette content_type und created_at fortgeschrieben.
    let unveraendert: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM files WHERE content_type = 'image/webp' AND created_at <= now()",
    )
    .fetch_one(db.store.pool())
    .await
    .unwrap();
    assert_eq!(unveraendert, 1);

    db.aufraeumen().await;
}

#[tokio::test]
async fn die_auslieferungsregel_steht_in_der_zeile_und_gewinnt_nach_oeffentlich() {
    // Zwei Dinge auf einmal, weil sie dasselbe sind: `public_delivery`
    // kommt unveraendert aus der Spalte zurueck — ohne das koennte die
    // Auslieferungsroute nicht entscheiden, ob sie eine Signatur verlangt
    // —, und ein zweites Ablegen derselben Bytes verschiebt die Regel nur
    // nach oeffentlich.
    //
    // Die Richtung ist die Entscheidung: umgekehrt koennte jemand einem
    // Serverlogo die oeffentliche Auslieferung nehmen, indem er dieselben
    // Bytes als Anhang schickt, und jede Einladungsseite waere kaputt.
    let db = db!("dateien_auslieferung");
    let store = db.files();

    let inhalt = b"ein Anhang".to_vec();
    let privat = StoredFile {
        key: FileKey::from_content(&inhalt),
        kind: FileKind::Jpeg,
        bytes: inhalt,
        public_delivery: false,
    };
    let oeffentlich = StoredFile {
        public_delivery: true,
        ..privat.clone()
    };

    store.put(privat.clone()).await.unwrap();
    assert_eq!(
        store.by_key(&privat.key).await.unwrap(),
        Some(privat.clone()),
        "privat abgelegt, privat zurueck",
    );

    // Privat, dann oeffentlich: die Zeile wird oeffentlich.
    store.put(oeffentlich.clone()).await.unwrap();
    assert_eq!(
        store.by_key(&privat.key).await.unwrap(),
        Some(oeffentlich.clone()),
    );

    // Oeffentlich, dann privat: die Zeile bleibt oeffentlich.
    store.put(privat.clone()).await.unwrap();
    assert_eq!(store.by_key(&privat.key).await.unwrap(), Some(oeffentlich),);

    // Und es ist die ganze Zeit eine Zeile: ON CONFLICT, nicht INSERT.
    let zeilen: i64 = sqlx::query_scalar("SELECT count(*) FROM files")
        .fetch_one(db.store.pool())
        .await
        .unwrap();
    assert_eq!(zeilen, 1, "drei Uploads, eine Zeile");

    // Der Standardwert der Spalte ist fuer die Zeilen **vor** dieser
    // Migration da, und die waren alle Logos oder Banner. Ein Insert
    // ohne die Spalte muss darum oeffentlich ergeben; schriebe der Code
    // sie je nicht mehr, waere das Ergebnis "oeffentlich" und nicht
    // "privat", und das ist die harmlosere Richtung.
    sqlx::query("INSERT INTO files (key, content_type, bytes) VALUES ($1, $2, $3)")
        .bind(FileKey::from_content(b"vor der Migration").as_str())
        .bind("image/png")
        .bind(b"vor der Migration".to_vec())
        .execute(db.store.pool())
        .await
        .unwrap();
    let alt = store
        .by_key(&FileKey::from_content(b"vor der Migration"))
        .await
        .unwrap()
        .expect("gefunden");
    assert!(alt.public_delivery);

    db.aufraeumen().await;
}

#[tokio::test]
async fn loeschen_sagt_ob_es_die_datei_gab() {
    // `delete` benutzt heute kein Aufrufer — der Durchlauf, der
    // unreferenzierte Bytes aufraeumt, kommt mit den Anhaengen. Geprueft
    // wird es trotzdem: ein Speicher, aus dem nichts herausgeht, ist
    // unvollstaendig, und der erste Durchlauf ist die falsche Gelegenheit,
    // das zu merken.
    let db = db!("dateien_loeschen");
    let store = db.files();

    let datei = StoredFile {
        key: FileKey::from_content(b"zum Loeschen"),
        kind: FileKind::Gif,
        bytes: b"zum Loeschen".to_vec(),
        public_delivery: true,
    };
    assert!(!store.delete(&datei.key).await.unwrap(), "gab es nie");

    store.put(datei.clone()).await.unwrap();
    assert!(store.delete(&datei.key).await.unwrap(), "gab es");
    assert!(store.by_key(&datei.key).await.unwrap().is_none());
    assert!(!store.delete(&datei.key).await.unwrap(), "schon weg");

    db.aufraeumen().await;
}

#[tokio::test]
async fn logo_und_banner_ueberleben_die_datenbank() {
    let db = db!("gilde_branding");
    let g = ids();
    let besitzer = db.nutzer_anlegen(&g, "kraehe").await;

    let guilds = db.guilds();
    let gilde = Guild {
        id: g.next_id(),
        name: "Die Kraehen".to_owned(),
        owner_id: besitzer,
        description: String::new(),
        icon: None,
        banner: None,
        rules: String::new(),
    };
    guilds.insert(gilde.clone()).await.unwrap();

    let logo = FileKey::from_content(b"ein Logo");
    let banner = FileKey::from_content(b"ein Banner");

    // Setzen gibt die ganze Gilde zurueck, nicht nur den Schluessel: der
    // Aufrufer braucht sie fuer das GuildUpdate-Ereignis.
    let mit_logo = guilds.set_icon(gilde.id, Some(&logo)).await.unwrap();
    assert_eq!(mit_logo.icon, Some(logo.clone()));
    assert!(mit_logo.banner.is_none(), "das Banner bleibt unberuehrt");

    let mit_beidem = guilds.set_banner(gilde.id, Some(&banner)).await.unwrap();
    assert_eq!(mit_beidem.icon, Some(logo.clone()));
    assert_eq!(mit_beidem.banner, Some(banner.clone()));

    // Und sie kommen auch beim Lesen zurueck — guild_from_row liest beide
    // Spalten und schickt sie durch FileKey::parse.
    assert_eq!(guilds.by_id(gilde.id).await.unwrap(), Some(mit_beidem));

    // None loescht die Spalte. NULL und nicht Leerstring: in der Spalte
    // steht danach wirklich nichts.
    let ohne_logo = guilds.set_icon(gilde.id, None).await.unwrap();
    assert!(ohne_logo.icon.is_none());
    assert_eq!(ohne_logo.banner, Some(banner.clone()));

    let leere: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM guilds WHERE id = $1 AND icon_key IS NULL AND banner_key = $2",
    )
    .bind(rookery_store::to_db(gilde.id))
    .bind(banner.as_str())
    .fetch_one(db.store.pool())
    .await
    .unwrap();
    assert_eq!(leere, 1, "icon_key ist NULL, banner_key steht");

    let ohne_beides = guilds.set_banner(gilde.id, None).await.unwrap();
    assert!(ohne_beides.icon.is_none() && ohne_beides.banner.is_none());

    // Eine Gilde, die es nicht gibt, ist not_found und kein Serverfehler.
    let err = guilds.set_icon(g.next_id(), Some(&logo)).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 404, "{err}");

    db.aufraeumen().await;
}

#[tokio::test]
async fn eine_gilde_mit_logo_laesst_sich_einfuegen() {
    // insert traegt icon_key und banner_key mit. Ohne das waere `insert`
    // die eine Stelle, die ein gesetztes Feld des Modells stillschweigend
    // verliert — ein Import oder ein Test bekaeme die Gilde ohne Logo
    // zurueck, obwohl er sie mit angelegt hat.
    let db = db!("gilde_branding_insert");
    let g = ids();
    let besitzer = db.nutzer_anlegen(&g, "kraehe").await;

    let gilde = Guild {
        id: g.next_id(),
        name: "Die Kraehen".to_owned(),
        owner_id: besitzer,
        description: "mit Bild".to_owned(),
        icon: Some(FileKey::from_content(b"ein Logo")),
        banner: Some(FileKey::from_content(b"ein Banner")),
        // Nicht leer, denn das ist der Test, der jedes Feld einmal besetzt
        // sieht: eine Spalte, die nur mit `''` geprueft wird, laesst einen
        // vertauschten `SELECT` durchgehen.
        rules: "Sei freundlich.".to_owned(),
    };
    db.guilds().insert(gilde.clone()).await.unwrap();
    assert_eq!(db.guilds().by_id(gilde.id).await.unwrap(), Some(gilde));

    db.aufraeumen().await;
}

#[tokio::test]
async fn der_dienst_setzt_das_logo_durch_bis_in_die_datenbank() {
    // Derselbe Weg wie in rookery-chat/tests/chat.rs, aber ueber PgStore:
    // dort geht es um die Regeln, hier um die Abfragen — und darum, dass
    // der Dateidienst und der Gildenspeicher wirklich dieselbe Datenbank
    // sehen.
    let db = db!("gilde_branding_dienst");
    let g = ids();
    let besitzer = db.nutzer_anlegen(&g, "kraehe").await;
    let chat = db.chat();

    let gilde = chat
        .create_guild(besitzer, "Die Kraehen", "", None)
        .await
        .unwrap();

    let mut bytes = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
    bytes.extend_from_slice(b"IHDR");

    let mit_logo = chat
        .set_guild_icon(gilde.id, besitzer, bytes.clone())
        .await
        .unwrap();
    let schluessel = FileKey::from_content(&bytes);
    assert_eq!(mit_logo.icon, Some(schluessel.clone()));

    // Der Verweis steht in guilds, die Bytes in files.
    assert_eq!(
        db.guilds().by_id(gilde.id).await.unwrap().unwrap().icon,
        Some(schluessel.clone()),
    );
    assert!(db.files().by_key(&schluessel).await.unwrap().is_some());

    // Entfernen nimmt den Verweis und nicht die Bytes; der Grund steht im
    // Modulkommentar von rookery_files::store.
    let ohne = chat.clear_guild_icon(gilde.id, besitzer).await.unwrap();
    assert!(ohne.icon.is_none());
    assert!(
        db.files().by_key(&schluessel).await.unwrap().is_some(),
        "die Bytes bleiben liegen",
    );

    // Und ein Banner darf groesser sein als ein Logo — die Grenze haengt am
    // Zweck, und `Files::store` prueft sie auch ohne Router.
    let mut gross = bytes.clone();
    gross.resize(FilePurpose::Icon.max_bytes() + 1, 0);
    assert_eq!(
        chat.set_guild_icon(gilde.id, besitzer, gross.clone())
            .await
            .unwrap_err()
            .status()
            .as_u16(),
        413,
    );
    assert_eq!(
        chat.set_guild_banner(gilde.id, besitzer, gross.clone())
            .await
            .unwrap()
            .banner,
        Some(FileKey::from_content(&gross)),
    );
    db.aufraeumen().await;
}

#[tokio::test]
async fn ein_kanal_ohne_server_und_seine_teilnehmer() {
    // Was 0008_kanal_ohne_server.sql zusagt, gegen eine echte Datenbank:
    // guild_id darf NULL sein, und channel_recipients traegt die Teilnehmer.
    // Ohne Datenbank laesst sich das nicht pruefen -- NULL und eine 0 sind
    // im Arbeitsspeicher dasselbe `None`, in der Spalte nicht.
    let db = db!("kanal_ohne_server");
    let g = ids();
    let a = db.nutzer_anlegen(&g, "kraehe").await;
    let b = db.nutzer_anlegen(&g, "dohle").await;
    let fremd = db.nutzer_anlegen(&g, "elster").await;

    let channels = db.channels();
    let kanal_id = g.next_id();
    channels
        .insert(Channel {
            id: kanal_id,
            guild_id: None,
            kind: ChannelKind::Dm,
            // Ein 1:1-Kanal hat keinen Namen; die Beschriftung baut der
            // Client aus den Teilnehmern.
            name: String::new(),
            topic: String::new(),
            parent_id: None,
            position: 0,
            recipients: vec![a, b],
        })
        .await
        .unwrap();

    // Zurueckgelesen: kein Server, und die Teilnehmer stehen dabei. Dass
    // `insert` sie mitschreibt, ist die Zusage, auf der alles weitere
    // beruht -- ein Kanal ohne Server und ohne Teilnehmer waere fuer
    // niemanden zugaenglich.
    let gelesen = channels.by_id(kanal_id).await.unwrap().unwrap();
    assert_eq!(gelesen.guild_id, None);
    assert_eq!(gelesen.kind, ChannelKind::Dm);
    // Aufsteigend nach ID, und die Generatorfolge gibt a vor b.
    assert_eq!(gelesen.recipients, vec![a, b]);

    assert!(channels.is_recipient(kanal_id, a).await.unwrap());
    assert!(channels.is_recipient(kanal_id, b).await.unwrap());
    assert!(!channels.is_recipient(kanal_id, fremd).await.unwrap());

    // Idempotent: zweimal aufnehmen ist kein Fehler und keine zweite Zeile.
    channels.add_recipient(kanal_id, a).await.unwrap();
    assert_eq!(channels.recipients(kanal_id).await.unwrap(), vec![a, b]);

    // Meine Kanaele ohne Server.
    let meine = channels.dm_for_user(a).await.unwrap();
    assert_eq!(
        meine.iter().map(|c| c.id).collect::<Vec<_>>(),
        vec![kanal_id]
    );
    assert_eq!(meine[0].recipients, vec![a, b]);
    assert!(channels.dm_for_user(fremd).await.unwrap().is_empty());

    // Der 1:1-Kanal zwischen genau diesen zwei, in beiden Richtungen.
    assert_eq!(
        channels.find_dm(a, b).await.unwrap().map(|c| c.id),
        Some(kanal_id),
    );
    assert_eq!(
        channels.find_dm(b, a).await.unwrap().map(|c| c.id),
        Some(kanal_id),
    );
    assert!(channels.find_dm(a, fremd).await.unwrap().is_none());

    // Eine Nachricht ohne Server ueberlebt die Spalte: NULL herein, None
    // heraus, und keine 0 dazwischen.
    let m = db
        .messages()
        .insert(Message {
            id: g.next_id(),
            channel_id: kanal_id,
            guild_id: None,
            author_id: a,
            content: "hallo".to_owned(),
            nonce: String::new(),
            mentions: Vec::new(),
            pinned: false,
            attachments: Vec::new(),
        })
        .await
        .unwrap();
    assert_eq!(
        db.messages().by_id(m.id).await.unwrap().unwrap().guild_id,
        None,
    );

    // Verlassen: danach ist er nicht mehr dabei, und `find_dm` findet den
    // Kanal nicht mehr -- die Teilnehmermenge ist nicht mehr {a, b}.
    channels.remove_recipient(kanal_id, b).await.unwrap();
    assert!(!channels.is_recipient(kanal_id, b).await.unwrap());
    assert!(channels.dm_for_user(b).await.unwrap().is_empty());
    assert!(channels.find_dm(a, b).await.unwrap().is_none());

    db.aufraeumen().await;
}

#[tokio::test]
async fn die_kanalliste_eines_servers_laesst_kanaele_ohne_server_aus() {
    // `guild_id = $1` schliesst NULL in SQL von selbst aus. Dass es dabei
    // bleibt, haengt an einer Abfrage, die jemand umschreiben koennte --
    // darum steht es hier als Zusage und nicht als Fussnote im Quelltext.
    let db = db!("kanalliste_ohne_server");
    let g = ids();
    let a = db.nutzer_anlegen(&g, "kraehe").await;
    let b = db.nutzer_anlegen(&g, "dohle").await;
    let gilde_id = g.next_id();
    db.guilds()
        .insert(Guild {
            id: gilde_id,
            name: "Die Kraehen".to_owned(),
            owner_id: a,
            description: String::new(),
            icon: None,
            banner: None,
            rules: String::new(),
        })
        .await
        .unwrap();

    let channels = db.channels();
    let im_server = g.next_id();
    channels
        .insert(Channel {
            id: im_server,
            guild_id: Some(gilde_id),
            kind: ChannelKind::Text,
            name: "allgemein".to_owned(),
            topic: String::new(),
            parent_id: None,
            position: 0,
            recipients: Vec::new(),
        })
        .await
        .unwrap();
    channels
        .insert(Channel {
            id: g.next_id(),
            guild_id: None,
            kind: ChannelKind::Dm,
            name: String::new(),
            topic: String::new(),
            parent_id: None,
            position: 0,
            recipients: vec![a, b],
        })
        .await
        .unwrap();

    let liste = channels.for_guild(gilde_id).await.unwrap();
    assert_eq!(
        liste.iter().map(|c| c.id).collect::<Vec<_>>(),
        vec![im_server],
    );
    // Und die Teilnehmerliste eines Server-Kanals bleibt leer: er hat keine
    // eigenen Teilnehmer, er hat die Mitglieder seines Servers.
    assert!(liste[0].recipients.is_empty());

    db.aufraeumen().await;
}

#[tokio::test]
async fn ein_gruppenkanal_mit_zwei_leuten_ist_kein_einzelkanal() {
    // `find_dm` sucht die Art `Dm` **und** die Menge {a, b}. Ohne die Art
    // wuerde das Anlegen eines 1:1-Kanals eine bestehende Gruppe
    // zurueckgeben, aus der gerade alle ausser zwei gegangen sind.
    let db = db!("gruppe_ist_kein_einzelkanal");
    let g = ids();
    let a = db.nutzer_anlegen(&g, "kraehe").await;
    let b = db.nutzer_anlegen(&g, "dohle").await;

    let channels = db.channels();
    channels
        .insert(Channel {
            id: g.next_id(),
            guild_id: None,
            kind: ChannelKind::GroupDm,
            name: "Die Reste".to_owned(),
            topic: String::new(),
            parent_id: None,
            position: 0,
            recipients: vec![a, b],
        })
        .await
        .unwrap();

    assert!(channels.find_dm(a, b).await.unwrap().is_none());
    // Gefunden wird er trotzdem, nur eben als Kanal ohne Server und nicht
    // als 1:1-Kanal.
    assert_eq!(channels.dm_for_user(a).await.unwrap().len(), 1);

    db.aufraeumen().await;
}

#[tokio::test]
async fn find_dm_nimmt_nur_die_menge_aus_genau_zwei() {
    // Die zweite Haelfte der Zusage von `find_dm`, und die haengt an der
    // Abfrage und nicht an einer Regel im Dienst: `INTERSECT` allein findet
    // jeden Kanal, in dem beide **auch** dabei sind. Darum zaehlt die
    // Abfrage die Teilnehmer dazu. Ohne diese Zahl wuerde ein Gruppenkanal
    // mit drei Leuten als 1:1-Kanal zweier von ihnen durchgehen, und der
    // dritte saesse still in einem Gespraech, das er fuer eine Gruppe hielt.
    let db = db!("find_dm_genau_zwei");
    let g = ids();
    let a = db.nutzer_anlegen(&g, "kraehe").await;
    let b = db.nutzer_anlegen(&g, "dohle").await;
    let c = db.nutzer_anlegen(&g, "elster").await;

    let channels = db.channels();
    let dreier = g.next_id();
    channels
        .insert(Channel {
            id: dreier,
            guild_id: None,
            kind: ChannelKind::GroupDm,
            name: "Die Kraehen vom Dach".to_owned(),
            topic: String::new(),
            parent_id: None,
            position: 0,
            recipients: vec![a, b, c],
        })
        .await
        .unwrap();

    // Alle drei Paare sind in diesem Kanal dabei, und keines davon ist ein
    // 1:1-Kanal.
    for (x, y) in [(a, b), (b, c), (a, c)] {
        assert!(channels.find_dm(x, y).await.unwrap().is_none(), "{x}/{y}");
    }

    // Jetzt der echte 1:1-Kanal von a und b daneben. Gefunden wird er, und
    // zwar er und nicht die Gruppe.
    let einzel = g.next_id();
    channels
        .insert(Channel {
            id: einzel,
            guild_id: None,
            kind: ChannelKind::Dm,
            name: String::new(),
            topic: String::new(),
            parent_id: None,
            position: 0,
            recipients: vec![a, b],
        })
        .await
        .unwrap();
    assert_eq!(
        channels.find_dm(a, b).await.unwrap().map(|c| c.id),
        Some(einzel),
    );
    assert_eq!(
        channels.find_dm(b, a).await.unwrap().map(|c| c.id),
        Some(einzel),
    );

    // Und ein 1:1-Kanal, aus dem einer gegangen ist, ist keiner mehr: die
    // Menge ist nicht mehr {a, b}. Das ist der Grund, warum ein 1:1-Kanal
    // sich nicht verlassen laesst -- sonst waere er danach unauffindbar und
    // ein neuer waere ein zweiter mit halbem Verlauf.
    channels.remove_recipient(einzel, b).await.unwrap();
    assert!(channels.find_dm(a, b).await.unwrap().is_none());

    db.aufraeumen().await;
}

#[tokio::test]
async fn dm_for_user_zeigt_jedem_seine_kanaele_in_der_ordnung_des_index() {
    // `dm_for_user` ist die Abfrage hinter `GET /api/v1/users/@me/channels`.
    // Zwei Zusagen stehen darin, und beide haengen an SQL: nur Kanaele
    // **ohne** Server, und aufsteigend nach ID. Die Reihenfolge ist
    // ausdruecklich die nach ID und nicht die nach der letzten Nachricht --
    // dafuer braeuchte es einen Lesezustand, den es noch nicht gibt, und
    // eine Reihenfolge, die nur so aussieht, waere schlechter als die
    // ehrliche.
    let db = db!("dm_for_user_ordnung");
    let g = ids();
    let a = db.nutzer_anlegen(&g, "kraehe").await;
    let b = db.nutzer_anlegen(&g, "dohle").await;
    let c = db.nutzer_anlegen(&g, "elster").await;

    // Ein Server mit einem Kanal, in dem a Mitglied ist: er gehoert nicht
    // in diese Liste.
    let gilde_id = g.next_id();
    db.guilds()
        .insert(Guild {
            id: gilde_id,
            name: "Die Kraehen".to_owned(),
            owner_id: a,
            description: String::new(),
            icon: None,
            banner: None,
            rules: String::new(),
        })
        .await
        .unwrap();
    db.guilds().add_member(gilde_id, a).await.unwrap();

    let channels = db.channels();
    channels
        .insert(Channel {
            id: g.next_id(),
            guild_id: Some(gilde_id),
            kind: ChannelKind::Text,
            name: "allgemein".to_owned(),
            topic: String::new(),
            parent_id: None,
            position: 0,
            recipients: Vec::new(),
        })
        .await
        .unwrap();

    // Drei Kanaele ohne Server, absteigend angelegt waere schoener zum
    // Pruefen -- die IDs steigen mit dem Generator, also entsteht die
    // Reihenfolge hier von selbst. Geprueft wird darum zusaetzlich, dass
    // die Antwort sortiert ist und nicht bloss in Einfuegereihenfolge
    // herauskommt.
    let einzel_ab = g.next_id();
    let gruppe = g.next_id();
    let einzel_ac = g.next_id();
    for (id, kind, teilnehmer) in [
        (einzel_ab, ChannelKind::Dm, vec![a, b]),
        (gruppe, ChannelKind::GroupDm, vec![a, b, c]),
        (einzel_ac, ChannelKind::Dm, vec![a, c]),
    ] {
        channels
            .insert(Channel {
                id,
                guild_id: None,
                kind,
                name: String::new(),
                topic: String::new(),
                parent_id: None,
                position: 0,
                recipients: teilnehmer,
            })
            .await
            .unwrap();
    }

    let meine = channels.dm_for_user(a).await.unwrap();
    assert_eq!(
        meine.iter().map(|c| c.id).collect::<Vec<_>>(),
        vec![einzel_ab, gruppe, einzel_ac],
        "aufsteigend nach ID, und kein Server-Kanal dabei",
    );
    assert!(meine.iter().all(|c| c.guild_id.is_none()));
    // Jeder Kanal traegt seine Teilnehmer: ohne sie koennte der Client die
    // Beschriftung eines Kanals ohne Namen nicht bauen, und genau das tut
    // er bei einem 1:1-Kanal immer.
    assert_eq!(meine[1].recipients, vec![a, b, c]);

    // b sieht zwei, c sieht zwei, und beide sehen nicht denselben.
    assert_eq!(
        channels
            .dm_for_user(b)
            .await
            .unwrap()
            .iter()
            .map(|c| c.id)
            .collect::<Vec<_>>(),
        vec![einzel_ab, gruppe],
    );
    assert_eq!(
        channels
            .dm_for_user(c)
            .await
            .unwrap()
            .iter()
            .map(|c| c.id)
            .collect::<Vec<_>>(),
        vec![gruppe, einzel_ac],
    );

    db.aufraeumen().await;
}

#[tokio::test]
async fn eine_beziehung_sind_zwei_zeilen_und_bleibt_es_in_postgres() {
    // Was 0009_freundschaften.sql zusagt, gegen eine echte Datenbank: zwei
    // Zeilen je Beziehung, je mit **ihrer** Sicht, und created_at aus
    // `DEFAULT now()` — also aus derselben Transaktion wie die Zeile. Ohne
    // Datenbank laesst sich das Zweite nicht pruefen: im Arbeitsspeicher
    // setzt es eine Uhr dieses Prozesses.
    let db = db!("beziehungen");
    let g = ids();
    let a = db.nutzer_anlegen(&g, "kraehe").await;
    let b = db.nutzer_anlegen(&g, "dohle").await;

    let r = db.relationships();

    // Anfragen: zwei Zeilen, und beide tragen denselben Zeitpunkt, weil
    // `now()` je Transaktion feststeht.
    let meine = r.request(a, b).await.unwrap();
    assert_eq!(meine.user_id, a);
    assert_eq!(meine.other_id, b);
    assert_eq!(meine.state, RelationshipState::PendingOutgoing);
    assert!(meine.created_at_ms > 0, "{}", meine.created_at_ms);

    let seine = r.between(b, a).await.unwrap().unwrap();
    assert_eq!(seine.state, RelationshipState::PendingIncoming);
    assert_eq!(seine.created_at_ms, meine.created_at_ms);

    // Die Liste des einen zeigt nur dessen Zeilen.
    let liste = r.for_user(a).await.unwrap();
    assert_eq!(liste, vec![meine]);

    // Annehmen setzt beide Zeilen, und der Zeitpunkt bleibt der der
    // Anfrage: er ist der der Beziehung und nicht der des letzten
    // Uebergangs.
    let angenommen = r.accept(b, a).await.unwrap();
    assert_eq!(angenommen.user_id, b);
    assert_eq!(angenommen.state, RelationshipState::Friend);
    assert_eq!(angenommen.created_at_ms, meine.created_at_ms);
    assert_eq!(
        r.between(a, b).await.unwrap().unwrap().state,
        RelationshipState::Friend
    );
    assert!(!r.is_blocked_either_way(a, b).await.unwrap());

    // Loeschen nimmt beide Richtungen, mit einer Anweisung.
    r.remove(a, b).await.unwrap();
    assert!(r.between(a, b).await.unwrap().is_none());
    assert!(r.between(b, a).await.unwrap().is_none());
    // Und noch einmal ist kein Fehler.
    r.remove(a, b).await.unwrap();

    db.aufraeumen().await;
}

#[tokio::test]
async fn ein_block_steht_in_einer_zeile_und_wirkt_in_beide_richtungen() {
    let db = db!("blocks");
    let g = ids();
    let a = db.nutzer_anlegen(&g, "kraehe").await;
    let b = db.nutzer_anlegen(&g, "dohle").await;

    let r = db.relationships();
    r.request(a, b).await.unwrap();
    r.accept(b, a).await.unwrap();

    let block = r.block(a, b).await.unwrap();
    assert_eq!(block.state, RelationshipState::Blocked);
    // Einseitig: die Gegenzeile ist weg, es gibt keinen Zustand
    // "blockiert von".
    assert!(r.between(b, a).await.unwrap().is_none());
    assert!(r.for_user(b).await.unwrap().is_empty());
    // Und trotzdem in beide Richtungen zu sehen — das ist der Lesepfad vor
    // jeder Anfrage, und er geht ueber relationships_other_idx.
    assert!(r.is_blocked_either_way(a, b).await.unwrap());
    assert!(r.is_blocked_either_way(b, a).await.unwrap());

    // Gegenseitig blockieren: der Block des anderen bleibt stehen. Ginge er
    // mit, koennte ein Blockierter den Block gegen sich loswerden, indem er
    // blockiert und gleich wieder entblockt.
    r.block(b, a).await.unwrap();
    assert_eq!(
        r.between(a, b).await.unwrap().unwrap().state,
        RelationshipState::Blocked
    );
    r.unblock(b, a).await.unwrap();
    assert!(r.between(b, a).await.unwrap().is_none());
    assert!(r.is_blocked_either_way(a, b).await.unwrap());

    // Ein Block, den es nicht gibt, laesst sich nicht aufheben — und die
    // Pruefung steht in der DELETE-Bedingung, nicht in einem SELECT davor.
    assert!(matches!(
        r.unblock(b, a).await.unwrap_err(),
        rookery_core::Error::NotFound(_)
    ));

    r.unblock(a, b).await.unwrap();
    assert!(!r.is_blocked_either_way(a, b).await.unwrap());

    db.aufraeumen().await;
}

#[tokio::test]
async fn die_datenbank_laesst_keine_beziehung_mit_sich_selbst_zu() {
    // Der CHECK aus 0009_freundschaften.sql. Er prueft nicht dasselbe wie
    // der Dienst noch einmal: eine Zeile mit user_id = other_id waere die
    // **eine** Zeile, die ihr eigenes Gegenstueck ist, und aus der kein
    // Uebergang mehr herausfuehrt — jeder fasst beide Richtungen an, also
    // zweimal sie selbst. Dass die Datenbank das lokal ausschliessen kann,
    // ist der Teil des Paar-Gedankens, den dieses Schema ausdruecken kann;
    // "zu jeder Zeile gehoert eine Gegenzeile" kann sie nicht halten.
    let db = db!("beziehung_mit_sich_selbst");
    let g = ids();
    let a = db.nutzer_anlegen(&g, "kraehe").await;

    let fehler =
        sqlx::query("INSERT INTO relationships (user_id, other_id, state) VALUES ($1, $1, 3)")
            .bind(rookery_store::to_db(a))
            .execute(db.store.pool())
            .await
            .expect_err("der CHECK muss greifen");
    // 23514 ist check_violation.
    let sqlx::Error::Database(ref e) = fehler else {
        panic!("kein Datenbankfehler: {fehler}");
    };
    assert_eq!(e.code().as_deref(), Some("23514"), "{fehler}");

    db.aufraeumen().await;
}

#[tokio::test]
async fn ein_geloeschter_nutzer_nimmt_seine_beziehungen_mit() {
    // ON DELETE CASCADE auf beiden Spalten. Ohne die zweite blieben die
    // Zeilen stehen, in denen der Geloeschte der `other_id` ist — also
    // genau die, die in den Listen der anderen auftauchen.
    let db = db!("beziehungen_cascade");
    let g = ids();
    let a = db.nutzer_anlegen(&g, "kraehe").await;
    let b = db.nutzer_anlegen(&g, "dohle").await;

    let r = db.relationships();
    r.request(a, b).await.unwrap();

    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(rookery_store::to_db(b))
        .execute(db.store.pool())
        .await
        .unwrap();

    assert!(r.for_user(a).await.unwrap().is_empty());
    assert!(r.for_user(b).await.unwrap().is_empty());

    db.aufraeumen().await;
}

#[tokio::test]
async fn erwaehnungen_und_der_pin_ueberleben_den_weg_durch_die_datenbank() {
    // Das ist der Test, auf den es bei Pins und Erwaehnungen in PostgreSQL
    // ankommt: die Erwaehnungen liegen in einer `bigint[]`-Spalte und der
    // Pin in einem `boolean`, und beides muss das Schreiben und
    // Wiederlesen ueberstehen — auf **allen** Lesepfaden, denn
    // `message_from_row` ist die eine Stelle, an der sie entstehen, und
    // `SELECT_MESSAGE` die eine Spaltenliste.
    let db = db!("erwaehnungen_pins");
    let g = ids();
    let autor = db.nutzer_anlegen(&g, "kraehe").await;
    let erwaehnt_a = db.nutzer_anlegen(&g, "dohle").await;
    let erwaehnt_b = db.nutzer_anlegen(&g, "elster").await;
    let gilde_id = g.next_id();
    db.guilds()
        .insert(Guild {
            id: gilde_id,
            name: "Die Kraehen".to_owned(),
            owner_id: autor,
            description: String::new(),
            icon: None,
            banner: None,
            rules: String::new(),
        })
        .await
        .unwrap();
    let kanal_id = g.next_id();
    db.channels()
        .insert(Channel {
            id: kanal_id,
            guild_id: Some(gilde_id),
            kind: ChannelKind::Text,
            name: "allgemein".to_owned(),
            topic: String::new(),
            parent_id: None,
            position: 0,
            recipients: Vec::new(),
        })
        .await
        .unwrap();

    let messages = db.messages();
    let m = Message {
        id: g.next_id(),
        channel_id: kanal_id,
        guild_id: Some(gilde_id),
        author_id: autor,
        content: format!("hallo <@{erwaehnt_a}> und <@{erwaehnt_b}>"),
        nonce: String::new(),
        // Die Reihenfolge ist die des Textes, und PostgreSQL gibt ein Array
        // so zurueck, wie es geschrieben wurde. Darauf beruht die Zusage von
        // `mentions_in`, und darum stehen hier zwei IDs in einer Ordnung,
        // die **nicht** die aufsteigende ist: wuerde irgendwo sortiert,
        // faellt es hier auf.
        mentions: vec![erwaehnt_b, erwaehnt_a],
        pinned: false,
        attachments: Vec::new(),
    };
    assert_eq!(messages.insert(m.clone()).await.unwrap(), m);
    assert_eq!(messages.by_id(m.id).await.unwrap(), Some(m.clone()));
    assert_eq!(
        messages.page(kanal_id, Page::newest(10)).await.unwrap(),
        vec![m.clone()],
        "die Erwaehnungen stehen auch auf dem Seitenpfad"
    );

    // Ohne Erwaehnung: die Spalte ist NOT NULL mit dem leeren Array als
    // Vorgabe, also kommt die leere Liste heraus und nicht NULL.
    let ohne = Message {
        id: g.next_id(),
        mentions: Vec::new(),
        ..m.clone()
    };
    let gelesen = messages.insert(ohne.clone()).await.unwrap();
    assert!(gelesen.mentions.is_empty());
    let (nulls,): (i64,) = sqlx::query_as("SELECT count(*) FROM messages WHERE mentions IS NULL")
        .fetch_one(db.store.pool())
        .await
        .unwrap();
    assert_eq!(nulls, 0, "leer heisst die leere Liste und nicht NULL");

    // ── Der Pin ──
    assert!(messages.pins(kanal_id).await.unwrap().is_empty());

    let gepinnt = messages.set_pinned(m.id, true).await.unwrap();
    assert!(gepinnt.pinned);
    assert_eq!(
        gepinnt.mentions, m.mentions,
        "das RETURNING traegt dieselben Spalten wie SELECT_MESSAGE"
    );
    assert_eq!(
        messages.pins(kanal_id).await.unwrap(),
        vec![gepinnt.clone()]
    );
    // Und derselbe Zustand auf jedem anderen Lesepfad: es gibt nur eine
    // Quelle dafuer.
    assert!(messages.by_id(m.id).await.unwrap().unwrap().pinned);
    assert!(
        !messages.by_id(ohne.id).await.unwrap().unwrap().pinned,
        "die andere Nachricht ist davon unberuehrt"
    );

    // Neueste zuerst, wie jede Seite — und das deckt sich mit der Ordnung
    // des Teilindexes messages_pinned_idx.
    messages.set_pinned(ohne.id, true).await.unwrap();
    assert_eq!(
        messages
            .pins(kanal_id)
            .await
            .unwrap()
            .iter()
            .map(|x| x.id)
            .collect::<Vec<_>>(),
        vec![ohne.id, m.id],
    );

    // Loesen nimmt das Bit weg, und die Liste zeigt es.
    assert!(!messages.set_pinned(m.id, false).await.unwrap().pinned);
    assert_eq!(
        messages
            .pins(kanal_id)
            .await
            .unwrap()
            .iter()
            .map(|x| x.id)
            .collect::<Vec<_>>(),
        vec![ohne.id],
    );

    // Eine Nachricht, die es nicht gibt: NotFound und nicht ein stiller
    // Erfolg ueber null geaenderte Zeilen.
    assert_eq!(
        messages
            .set_pinned(g.next_id(), true)
            .await
            .unwrap_err()
            .status()
            .as_u16(),
        404
    );

    db.aufraeumen().await;
}

#[tokio::test]
async fn kanaleinstellungen_ueberleben_die_datenbank_und_gehoeren_je_einem_nutzer() {
    // Zwei Nutzer, ein Server-Kanal und ein Kanal ohne Server: die
    // Einstellung gehoert dem Nutzer, nicht dem Kanal, und sie kennt den
    // Unterschied zwischen den beiden Kanalarten nicht.
    let db = db!("kanaleinstellungen");
    let g = ids();
    let a = db.nutzer_anlegen(&g, "kraehe").await;
    let b = db.nutzer_anlegen(&g, "dohle").await;
    let gilde_id = g.next_id();
    db.guilds()
        .insert(Guild {
            id: gilde_id,
            name: "Die Kraehen".to_owned(),
            owner_id: a,
            description: String::new(),
            icon: None,
            banner: None,
            rules: String::new(),
        })
        .await
        .unwrap();

    let channels = db.channels();
    let server_kanal = g.next_id();
    channels
        .insert(Channel {
            id: server_kanal,
            guild_id: Some(gilde_id),
            kind: ChannelKind::Text,
            name: "allgemein".to_owned(),
            topic: String::new(),
            parent_id: None,
            position: 0,
            recipients: Vec::new(),
        })
        .await
        .unwrap();
    let dm_kanal = g.next_id();
    channels
        .insert(Channel {
            id: dm_kanal,
            guild_id: None,
            kind: ChannelKind::Dm,
            name: String::new(),
            topic: String::new(),
            parent_id: None,
            position: 0,
            recipients: vec![a, b],
        })
        .await
        .unwrap();

    // Keine Zeile heisst "nicht stummgeschaltet" und nicht "unbekannt".
    let vorgabe = channels.settings(server_kanal, a).await.unwrap();
    assert!(!vorgabe.muted);
    assert_eq!(vorgabe.user_id, a);
    assert_eq!(vorgabe.channel_id, server_kanal);
    assert!(channels.muted_channels(a).await.unwrap().is_empty());

    // Setzen, und zwar beide Arten von Kanal.
    assert!(channels.set_muted(dm_kanal, a, true).await.unwrap().muted);
    assert!(
        channels
            .set_muted(server_kanal, a, true)
            .await
            .unwrap()
            .muted
    );
    let mut erwartet = vec![server_kanal, dm_kanal];
    erwartet.sort_unstable();
    assert_eq!(channels.muted_channels(a).await.unwrap(), erwartet);
    assert!(channels.settings(dm_kanal, a).await.unwrap().muted);

    // Und die Einstellung des einen gilt nicht fuer den anderen: der
    // Primaerschluessel ist das Paar.
    assert!(channels.muted_channels(b).await.unwrap().is_empty());
    assert!(!channels.settings(dm_kanal, b).await.unwrap().muted);

    // Idempotent: ON CONFLICT DO UPDATE statt eines zweiten INSERT, der
    // 23505 gaebe.
    assert!(channels.set_muted(dm_kanal, a, true).await.unwrap().muted);
    assert_eq!(channels.muted_channels(a).await.unwrap(), erwartet);
    let (zeilen,): (i64,) = sqlx::query_as("SELECT count(*) FROM channel_settings")
        .fetch_one(db.store.pool())
        .await
        .unwrap();
    assert_eq!(zeilen, 2, "zweimal setzen ergibt keine zweite Zeile");

    // Wieder laut: die Zeile bleibt stehen, aber sie faellt aus der Liste —
    // "muted = false" sagt dasselbe wie keine Zeile.
    assert!(!channels.set_muted(dm_kanal, a, false).await.unwrap().muted);
    assert_eq!(
        channels.muted_channels(a).await.unwrap(),
        vec![server_kanal]
    );

    // ON DELETE CASCADE: ein geloeschter Kanal nimmt die Einstellungen mit.
    // Ohne das zeigte "meine stummen Kanaele" einen Kanal weiter an, den es
    // nicht mehr gibt — und genau diese Richtung braucht den Index
    // channel_settings_channel_idx.
    channels.delete(server_kanal).await.unwrap();
    assert!(channels.muted_channels(a).await.unwrap().is_empty());

    // Und ein geloeschter Nutzer nimmt seine Einstellungen mit.
    channels.set_muted(dm_kanal, b, true).await.unwrap();
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(rookery_store::to_db(b))
        .execute(db.store.pool())
        .await
        .unwrap();
    assert!(channels.muted_channels(b).await.unwrap().is_empty());

    db.aufraeumen().await;
}

// ── Rollen und Ueberschreibungen ─────────────────────────────────────────────

/// Nutzer, Gilde, Mitgliedschaft und die Standardrolle: der Boden, auf dem
/// jeder Rollentest steht.
///
/// `@everyone` legt hier der Test an und nicht der Speicher. Sie entsteht im
/// Dienst, wenn eine Gilde angelegt wird, und fuer die Gilden, die es schon
/// gab, im Nachtrag von `0007_rollen.sql`. Ein Speicher, der sie selbst
/// einfuegte, haette eine Meinung darueber, was eine Gilde ist.
async fn mit_gilde(db: &Db, g: &Generator, nutzername: &str) -> (Snowflake, Snowflake) {
    let besitzer = db.nutzer_anlegen(g, nutzername).await;
    let gilde_id = g.next_id();
    db.guilds()
        .insert(Guild {
            id: gilde_id,
            name: "Die Kraehen".to_owned(),
            owner_id: besitzer,
            description: String::new(),
            icon: None,
            banner: None,
            rules: String::new(),
        })
        .await
        .unwrap();
    db.guilds().add_member(gilde_id, besitzer).await.unwrap();
    db.roles().insert(Role::everyone(gilde_id)).await.unwrap();
    (gilde_id, besitzer)
}

/// Ein Server-Kanal mit allem, was die Liste eines Servers braucht.
fn kanal(
    id: Snowflake,
    guild_id: Snowflake,
    kind: ChannelKind,
    name: &str,
    position: i32,
) -> Channel {
    Channel {
        id,
        guild_id: Some(guild_id),
        kind,
        name: name.to_owned(),
        topic: String::new(),
        parent_id: None,
        position,
        recipients: Vec::new(),
    }
}

/// Eine Rolle mit allem, was die Spalten hergeben.
fn rolle(id: Snowflake, guild_id: Snowflake, name: &str, position: i32) -> Role {
    Role {
        id,
        guild_id,
        name: name.to_owned(),
        color: 0x00FF_8800,
        position,
        permissions: Permissions::MANAGE_ROLES.union(Permissions::VIEW_CHANNEL),
    }
}

#[tokio::test]
async fn rolle_schreiben_lesen_aendern_loeschen() {
    let db = db!("rolle");
    let g = ids();
    let (gilde_id, _) = mit_gilde(&db, &g, "kraehe").await;
    let roles = db.roles();

    // @everyone ist eine Zeile wie jede andere; erkennbar ist sie an
    // id == guild_id und nicht am Namen.
    let everyone = roles
        .by_id(gilde_id, gilde_id)
        .await
        .unwrap()
        .expect("@everyone");
    assert!(everyone.is_everyone());
    assert_eq!(everyone.name, "@everyone");
    assert_eq!(everyone.permissions, Permissions::EVERYONE_DEFAULT);
    assert_eq!(everyone.position, 0);
    assert_eq!(everyone.color, 0);

    let mut r = rolle(g.next_id(), gilde_id, "Hueter", 3);
    roles.insert(r.clone()).await.unwrap();
    assert_eq!(
        roles.by_id(gilde_id, r.id).await.unwrap(),
        Some(r.clone()),
        "Farbe und Rechte muessen die int- und bigint-Spalte ueberstehen"
    );
    assert!(!roles
        .by_id(gilde_id, r.id)
        .await
        .unwrap()
        .unwrap()
        .is_everyone());

    // Dieselbe ID zweimal ist ein Konflikt, kein Serverfehler.
    let err = roles.insert(r.clone()).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 409, "{err}");

    // Eine Rollen-ID aus einem anderen Server darf hier nicht treffen.
    assert!(roles.by_id(g.next_id(), r.id).await.unwrap().is_none());

    r.name = "Waechter".to_owned();
    r.color = 0;
    r.position = 7;
    r.permissions = Permissions::ALL;
    roles.update(r.clone()).await.unwrap();
    assert_eq!(roles.by_id(gilde_id, r.id).await.unwrap(), Some(r.clone()));

    // Eine Rolle, die es nicht gibt, zu aendern ist 404 und nicht ein
    // stilles Nichts — sonst meldet der Dienst Erfolg fuer eine Aenderung,
    // die niemand sieht.
    let err = roles
        .update(Role {
            id: g.next_id(),
            ..r.clone()
        })
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 404, "{err}");

    assert!(roles.delete(gilde_id, r.id).await.unwrap());
    assert!(
        !roles.delete(gilde_id, r.id).await.unwrap(),
        "das zweite Loeschen sagt, dass es sie nicht mehr gab"
    );
    assert!(roles.by_id(gilde_id, r.id).await.unwrap().is_none());

    db.aufraeumen().await;
}

#[tokio::test]
async fn rollen_kommen_in_der_ordnung_des_index() {
    let db = db!("rollenliste");
    let g = ids();
    let (gilde_id, _) = mit_gilde(&db, &g, "kraehe").await;
    let roles = db.roles();

    let oben = rolle(g.next_id(), gilde_id, "oben", 5);
    let mitte = rolle(g.next_id(), gilde_id, "mitte", 1);
    let auch_mitte = rolle(g.next_id(), gilde_id, "auch mitte", 1);
    for r in [&oben, &mitte, &auch_mitte] {
        roles.insert(r.clone()).await.unwrap();
    }

    // Aufsteigend nach position, bei Gleichstand nach id — dieselbe Ordnung
    // wie roles_guild_idx. @everyone sitzt auf 0 und steht darum vorn.
    assert_eq!(
        roles
            .for_guild(gilde_id)
            .await
            .unwrap()
            .iter()
            .map(|r| r.id)
            .collect::<Vec<_>>(),
        vec![gilde_id, mitte.id, auch_mitte.id, oben.id],
    );

    // Eine Gilde ohne Rollen ist eine leere Liste, kein Fehler. Dass es sie
    // in Wirklichkeit nicht ohne @everyone gibt, ist eine Zusage des
    // Dienstes und nicht dieses Speichers.
    assert!(roles.for_guild(g.next_id()).await.unwrap().is_empty());

    db.aufraeumen().await;
}

#[tokio::test]
async fn set_positions_setzt_alles_in_einem_zug() {
    let db = db!("positionen");
    let g = ids();
    let (gilde_id, _) = mit_gilde(&db, &g, "kraehe").await;
    let roles = db.roles();

    let a = rolle(g.next_id(), gilde_id, "a", 1);
    let b = rolle(g.next_id(), gilde_id, "b", 2);
    let c = rolle(g.next_id(), gilde_id, "c", 3);
    for r in [&a, &b, &c] {
        roles.insert(r.clone()).await.unwrap();
    }

    // Umgedreht. Einzeln verschoben liefe das durch Zustaende, in denen zwei
    // Rollen dieselbe Position haben.
    let fremde = g.next_id();
    roles
        .set_positions(gilde_id, &[(a.id, 3), (b.id, 2), (c.id, 1), (fremde, 99)])
        .await
        .unwrap();

    assert_eq!(
        roles
            .for_guild(gilde_id)
            .await
            .unwrap()
            .iter()
            .map(|r| (r.id, r.position))
            .collect::<Vec<_>>(),
        vec![(gilde_id, 0), (c.id, 1), (b.id, 2), (a.id, 3)],
    );

    // Eine ID, die es nicht gibt, wird uebergangen und reisst den Aufruf
    // nicht mit: die Pruefung, dass es die Rolle gibt, macht der Dienst, der
    // dafuer ohnehin jede Position gegen den Rang des Handelnden haelt.
    assert!(roles.by_id(gilde_id, fremde).await.unwrap().is_none());

    // Eine leere Liste ist kein Fehler und keine Anweisung.
    roles.set_positions(gilde_id, &[]).await.unwrap();

    db.aufraeumen().await;
}

#[tokio::test]
async fn zuweisung_ist_idempotent_und_sagt_beim_abnehmen_bescheid() {
    let db = db!("zuweisung");
    let g = ids();
    let (gilde_id, besitzer) = mit_gilde(&db, &g, "kraehe").await;
    let roles = db.roles();

    let hoch = rolle(g.next_id(), gilde_id, "hoch", 5);
    let tief = rolle(g.next_id(), gilde_id, "tief", 1);
    for r in [&hoch, &tief] {
        roles.insert(r.clone()).await.unwrap();
    }

    roles.assign(gilde_id, besitzer, hoch.id).await.unwrap();
    roles
        .assign(gilde_id, besitzer, hoch.id)
        .await
        .expect("zweimal zuweisen ist dasselbe wie einmal");
    roles.assign(gilde_id, besitzer, tief.id).await.unwrap();

    // Aufsteigend nach position, und **ohne** @everyone: die Standardrolle
    // hat keine Zuweisung, weil jedes Mitglied sie hat.
    assert_eq!(
        roles
            .of_member(gilde_id, besitzer)
            .await
            .unwrap()
            .iter()
            .map(|r| r.id)
            .collect::<Vec<_>>(),
        vec![tief.id, hoch.id],
    );

    // Die ganze Gilde in einer Abfrage, fuer die Mitgliederliste.
    let mut erwartet = vec![(besitzer, hoch.id), (besitzer, tief.id)];
    erwartet.sort_unstable();
    assert_eq!(roles.assignments(gilde_id).await.unwrap(), erwartet);

    assert!(roles.unassign(gilde_id, besitzer, hoch.id).await.unwrap());
    assert!(
        !roles.unassign(gilde_id, besitzer, hoch.id).await.unwrap(),
        "das zweite Abnehmen sagt, dass sie nicht dran war"
    );
    assert_eq!(
        roles
            .of_member(gilde_id, besitzer)
            .await
            .unwrap()
            .iter()
            .map(|r| r.id)
            .collect::<Vec<_>>(),
        vec![tief.id],
    );

    // Wer nicht Mitglied ist, kann keine Rolle tragen. Das traegt der
    // zusammengesetzte Fremdschluessel auf guild_members, und er schlaegt
    // hier als Serverfehler durch: der Dienst prueft die Mitgliedschaft
    // vorher, und wenn sie zwischen Pruefung und Schreiben verschwindet, ist
    // das ein Wettlauf und keine Eingabe, die sich beheben laesst.
    let fremder = db.nutzer_anlegen(&g, "dohle").await;
    let err = roles.assign(gilde_id, fremder, tief.id).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 500, "{err}");
    assert!(roles.of_member(gilde_id, fremder).await.unwrap().is_empty());

    db.aufraeumen().await;
}

#[tokio::test]
async fn eine_geloeschte_rolle_nimmt_ihre_zuweisungen_mit() {
    // Das traegt ON DELETE CASCADE am Fremdschluessel von member_roles und
    // nicht der Speicher. Bliebe die Zeile stehen, truege das Mitglied eine
    // Rolle, die es nicht gibt — und `of_member` liesse sie still weg,
    // sodass es niemandem auffiele.
    let db = db!("rollenkaskade");
    let g = ids();
    let (gilde_id, besitzer) = mit_gilde(&db, &g, "kraehe").await;
    let roles = db.roles();

    let r = rolle(g.next_id(), gilde_id, "Hueter", 2);
    roles.insert(r.clone()).await.unwrap();
    roles.assign(gilde_id, besitzer, r.id).await.unwrap();
    assert_eq!(roles.assignments(gilde_id).await.unwrap().len(), 1);

    assert!(roles.delete(gilde_id, r.id).await.unwrap());
    assert!(roles.assignments(gilde_id).await.unwrap().is_empty());
    assert!(roles
        .of_member(gilde_id, besitzer)
        .await
        .unwrap()
        .is_empty());

    // Und eine geloeschte Gilde nimmt ihre Rollen mit.
    sqlx::query("DELETE FROM guilds WHERE id = $1")
        .bind(rookery_store::to_db(gilde_id))
        .execute(db.store.pool())
        .await
        .expect("ON DELETE CASCADE muss die Rollen mitnehmen");
    assert!(roles.for_guild(gilde_id).await.unwrap().is_empty());

    db.aufraeumen().await;
}

#[tokio::test]
async fn ueberschreibung_setzen_ersetzen_loeschen() {
    let db = db!("ueberschreibung");
    let g = ids();
    let (gilde_id, besitzer) = mit_gilde(&db, &g, "kraehe").await;
    let kanal_id = g.next_id();
    db.channels()
        .insert(Channel {
            id: kanal_id,
            guild_id: Some(gilde_id),
            kind: ChannelKind::Text,
            name: "allgemein".to_owned(),
            topic: String::new(),
            parent_id: None,
            position: 0,
            recipients: Vec::new(),
        })
        .await
        .unwrap();
    let overwrites = db.overwrites();

    // Die Standardrolle ist ein Ziel wie jedes andere — das ist der Grund,
    // warum @everyone eine echte Zeile in roles ist.
    let fuer_everyone = Overwrite {
        channel_id: kanal_id,
        kind: OverwriteKind::Role,
        target_id: gilde_id,
        allow: Permissions::NONE,
        deny: Permissions::VIEW_CHANNEL,
    };
    let fuer_mitglied = Overwrite {
        channel_id: kanal_id,
        kind: OverwriteKind::Member,
        target_id: besitzer,
        allow: Permissions::VIEW_CHANNEL.union(Permissions::SEND_MESSAGES),
        deny: Permissions::ADD_REACTIONS,
    };
    overwrites.put(fuer_everyone.clone()).await.unwrap();
    overwrites.put(fuer_mitglied.clone()).await.unwrap();

    // Nach Art und Ziel geordnet: Rolle (1) vor Mitglied (2).
    assert_eq!(
        overwrites.for_channel(kanal_id).await.unwrap(),
        vec![fuer_everyone.clone(), fuer_mitglied.clone()],
    );

    // Dasselbe Ziel noch einmal ersetzt und legt nicht dazu. Eine
    // Ueberschreibung ist ein Zustand, keine Folge von Aenderungen.
    let ersetzt = Overwrite {
        allow: Permissions::VIEW_CHANNEL,
        deny: Permissions::NONE,
        ..fuer_everyone.clone()
    };
    overwrites.put(ersetzt.clone()).await.unwrap();
    assert_eq!(
        overwrites.for_channel(kanal_id).await.unwrap(),
        vec![ersetzt.clone(), fuer_mitglied.clone()],
    );

    // Art und Ziel zusammen bilden den Schluessel: dieselbe ID als Rolle und
    // als Mitglied sind zwei Ueberschreibungen.
    assert!(!overwrites
        .delete(kanal_id, OverwriteKind::Member, gilde_id)
        .await
        .unwrap());
    assert!(overwrites
        .delete(kanal_id, OverwriteKind::Role, gilde_id)
        .await
        .unwrap());
    assert!(
        !overwrites
            .delete(kanal_id, OverwriteKind::Role, gilde_id)
            .await
            .unwrap(),
        "das zweite Loeschen sagt, dass es sie nicht mehr gab"
    );
    assert_eq!(
        overwrites.for_channel(kanal_id).await.unwrap(),
        vec![fuer_mitglied.clone()],
    );

    // Ein Kanal ohne Ueberschreibungen ist eine leere Liste, kein Fehler.
    assert!(overwrites
        .for_channel(g.next_id())
        .await
        .unwrap()
        .is_empty());

    db.aufraeumen().await;
}

#[tokio::test]
async fn delete_for_target_raeumt_eine_ganze_gilde_auf() {
    // Der Weg, auf dem eine verschwundene Rolle ihre Ueberschreibungen
    // verliert: channel_overwrites.target_id kann keinen Fremdschluessel
    // haben, weil das Ziel je nach Art in zwei verschiedenen Tabellen steht.
    let db = db!("ziel_aufraeumen");
    let g = ids();
    let (gilde_id, _) = mit_gilde(&db, &g, "kraehe").await;
    let (andere_gilde, _) = mit_gilde(&db, &g, "dohle").await;

    let ziel = g.next_id();
    let mut kanaele = Vec::new();
    for (gilde, name) in [
        (gilde_id, "allgemein"),
        (gilde_id, "zweiter"),
        (andere_gilde, "fremd"),
    ] {
        let kanal_id = g.next_id();
        db.channels()
            .insert(Channel {
                id: kanal_id,
                guild_id: Some(gilde),
                kind: ChannelKind::Text,
                name: name.to_owned(),
                topic: String::new(),
                parent_id: None,
                position: 0,
                recipients: Vec::new(),
            })
            .await
            .unwrap();
        db.overwrites()
            .put(Overwrite {
                channel_id: kanal_id,
                kind: OverwriteKind::Role,
                target_id: ziel,
                allow: Permissions::VIEW_CHANNEL,
                deny: Permissions::NONE,
            })
            .await
            .unwrap();
        kanaele.push(kanal_id);
    }

    // Beide Kanaele dieser Gilde, und nur die: die Zeilen werden ueber
    // channels.guild_id gefunden.
    assert_eq!(
        db.overwrites()
            .delete_for_target(gilde_id, OverwriteKind::Role, ziel)
            .await
            .unwrap(),
        2,
    );
    for kanal_id in &kanaele[..2] {
        assert!(db
            .overwrites()
            .for_channel(*kanal_id)
            .await
            .unwrap()
            .is_empty());
    }
    assert_eq!(
        db.overwrites().for_channel(kanaele[2]).await.unwrap().len(),
        1,
        "die fremde Gilde bleibt unberuehrt"
    );

    // Nichts zu tun ist kein Fehler.
    assert_eq!(
        db.overwrites()
            .delete_for_target(gilde_id, OverwriteKind::Role, ziel)
            .await
            .unwrap(),
        0,
    );

    db.aufraeumen().await;
}

#[tokio::test]
async fn die_mitgliederliste_ist_nach_user_id_sortiert() {
    // Die Liste, die die Oberflaeche zeigt. Eine stabile Ordnung erspart dem
    // Client, sie selbst zu sortieren — und macht einen Vergleich im Test
    // ueberhaupt moeglich.
    let db = db!("mitgliederliste");
    let g = ids();
    let (gilde_id, besitzer) = mit_gilde(&db, &g, "kraehe").await;
    let guilds = db.guilds();

    let mut erwartet = vec![besitzer];
    for name in ["dohle", "elster", "rabe"] {
        let id = db.nutzer_anlegen(&g, name).await;
        guilds.add_member(gilde_id, id).await.unwrap();
        erwartet.push(id);
    }
    erwartet.sort_unstable();

    assert_eq!(
        guilds
            .members(gilde_id)
            .await
            .unwrap()
            .iter()
            .map(|m| m.user_id)
            .collect::<Vec<_>>(),
        erwartet,
    );
    assert!(guilds
        .members(gilde_id)
        .await
        .unwrap()
        .iter()
        .all(|m| m.guild_id == gilde_id && m.joined_at_ms > 0));

    // Eine Gilde ohne Mitglieder ist eine leere Liste, kein Fehler.
    assert!(guilds.members(g.next_id()).await.unwrap().is_empty());

    db.aufraeumen().await;
}

// ── Verwaltung: Inhaber, Regeln, Auszeit, Sperren, Einladungen ───────────────

#[tokio::test]
async fn inhaber_und_regeln_in_postgres() {
    let db = db!("inhaber_und_regeln");
    let g = ids();
    let alt = db.nutzer_anlegen(&g, "kraehe").await;
    let neu = db.nutzer_anlegen(&g, "dohle").await;
    let guilds = db.guilds();

    let gilde_id = g.next_id();
    guilds
        .insert(Guild {
            id: gilde_id,
            name: "Die Kraehen".to_owned(),
            owner_id: alt,
            description: String::new(),
            icon: None,
            banner: None,
            rules: String::new(),
        })
        .await
        .unwrap();

    assert_eq!(guilds.set_owner(gilde_id, neu).await.unwrap().owner_id, neu);
    assert_eq!(guilds.by_id(gilde_id).await.unwrap().unwrap().owner_id, neu);

    assert_eq!(
        guilds
            .set_rules(gilde_id, "Sei freundlich.")
            .await
            .unwrap()
            .rules,
        "Sei freundlich."
    );
    assert!(guilds
        .set_rules(gilde_id, "")
        .await
        .unwrap()
        .rules
        .is_empty());

    // Auf eine Gilde, die es nicht gibt: 404 statt 500. Das trennt die
    // fehlende Zeile vom echten Speicherfehler, und nur so kann die Route
    // darueber „gibt es nicht" sagen.
    for e in [
        guilds.set_owner(g.next_id(), neu).await.unwrap_err(),
        guilds.set_rules(g.next_id(), "x").await.unwrap_err(),
    ] {
        assert_eq!(e.status().as_u16(), 404, "{e}");
    }

    // Ein Inhaber, den es als Nutzer nicht gibt, ist ein Fremdschluessel und
    // kein 404 auf die Gilde: die Gilde gibt es ja. 500 ist hier die
    // ehrliche Antwort — die Route prueft den neuen Inhaber vorher.
    let e = guilds.set_owner(gilde_id, g.next_id()).await.unwrap_err();
    assert_eq!(e.status().as_u16(), 500, "{e}");

    db.aufraeumen().await;
}

#[tokio::test]
async fn eine_auszeit_in_postgres() {
    let db = db!("auszeit");
    let g = ids();
    let besitzer = db.nutzer_anlegen(&g, "kraehe").await;
    let fremder = db.nutzer_anlegen(&g, "dohle").await;
    let guilds = db.guilds();

    let gilde_id = g.next_id();
    guilds
        .insert(Guild {
            id: gilde_id,
            name: "Die Kraehen".to_owned(),
            owner_id: besitzer,
            description: String::new(),
            icon: None,
            banner: None,
            rules: String::new(),
        })
        .await
        .unwrap();
    let vorher = guilds.add_member(gilde_id, besitzer).await.unwrap();
    assert_eq!(vorher.timeout_until_ms, None);

    // Die Spalte ist ein `timestamptz`, die Schnittstelle sind
    // Millisekunden. Diese Umrechnung ist die Stelle, an der still eine
    // Sekunde oder eine Zeitzone verloren geht — darum ein Wert, der auf
    // keine Sekunde fiele, wenn gerundet wuerde.
    let bis = START + 1_234;
    let member = guilds
        .set_timeout(gilde_id, besitzer, Some(bis))
        .await
        .unwrap();
    assert_eq!(member.timeout_until_ms, Some(bis));
    assert_eq!(
        guilds.member(gilde_id, besitzer).await.unwrap(),
        Some(member.clone())
    );
    // Und der Beitrittszeitpunkt ist derselbe wie vorher: eine Auszeit ist
    // keine neue Mitgliedschaft.
    assert_eq!(member.joined_at_ms, vorher.joined_at_ms);
    // Auch in der Liste, denn die liest ihre Zeilen mit einer anderen
    // Abfrage — genau dort faellt ein vergessenes Feld auf.
    assert_eq!(
        guilds
            .members(gilde_id)
            .await
            .unwrap()
            .first()
            .and_then(|m| m.timeout_until_ms),
        Some(bis)
    );

    let frei = guilds.set_timeout(gilde_id, besitzer, None).await.unwrap();
    assert_eq!(frei.timeout_until_ms, None);

    // Eine Mitgliedschaft, die es nicht gibt, wird nicht angelegt: eine
    // Auszeit durch die Hintertuer waere ein Beitritt ohne Beitritt.
    let e = guilds
        .set_timeout(gilde_id, fremder, Some(bis))
        .await
        .unwrap_err();
    assert_eq!(e.status().as_u16(), 404, "{e}");
    assert!(guilds.member(gilde_id, fremder).await.unwrap().is_none());

    db.aufraeumen().await;
}

#[tokio::test]
async fn sperren_in_postgres() {
    let db = db!("sperren");
    let g = ids();
    let besitzer = db.nutzer_anlegen(&g, "kraehe").await;
    let erster = db.nutzer_anlegen(&g, "dohle").await;
    let zweiter = db.nutzer_anlegen(&g, "elster").await;
    let guilds = db.guilds();
    let bans = db.bans();

    let gilde_id = g.next_id();
    guilds
        .insert(Guild {
            id: gilde_id,
            name: "Die Kraehen".to_owned(),
            owner_id: besitzer,
            description: String::new(),
            icon: None,
            banner: None,
            rules: String::new(),
        })
        .await
        .unwrap();

    let ban = |user_id: Snowflake, grund: &str| Ban {
        guild_id: gilde_id,
        user_id,
        banned_by: besitzer,
        reason: grund.to_owned(),
        created_at_ms: 0,
    };

    bans.insert(ban(erster, "Spam")).await.unwrap();
    // `created_at_ms` setzt die Datenbank, nicht der Aufrufer: die Uhr des
    // Servers ist die eine, die alle Knoten teilen.
    let gelesen = bans.by_id(gilde_id, erster).await.unwrap().unwrap();
    assert_eq!(gelesen.user_id, erster);
    assert_eq!(gelesen.banned_by, besitzer);
    assert_eq!(gelesen.reason, "Spam");
    assert!(gelesen.created_at_ms > 0);

    assert!(bans.by_id(gilde_id, zweiter).await.unwrap().is_none());
    // Eine Sperre gilt je Server — dieselbe Nutzer-ID in einer anderen
    // Gilde ist eine andere Zeile.
    assert!(bans.by_id(g.next_id(), erster).await.unwrap().is_none());

    // Zweimal sperren ist ein Ersetzen und kein 409: der Aufrufer kennt den
    // Unterschied nicht und soll ihn nicht kennen muessen.
    bans.insert(ban(erster, "weiter Spam")).await.unwrap();
    assert_eq!(
        bans.by_id(gilde_id, erster).await.unwrap().unwrap().reason,
        "weiter Spam"
    );
    assert_eq!(bans.for_guild(gilde_id).await.unwrap().len(), 1);

    bans.insert(ban(zweiter, "")).await.unwrap();
    // Neueste zuerst: das ist die Reihenfolge, die die Liste zusagt, und sie
    // steht im `ORDER BY` und nicht in der Hoffnung.
    assert_eq!(
        bans.for_guild(gilde_id)
            .await
            .unwrap()
            .first()
            .map(|b| b.user_id),
        Some(zweiter)
    );

    assert!(bans.delete(gilde_id, erster).await.unwrap());
    assert!(!bans.delete(gilde_id, erster).await.unwrap());
    assert!(bans.by_id(gilde_id, erster).await.unwrap().is_none());

    // Ein Nutzer, den es nicht gibt, ist ein Fremdschluessel: 500, nicht
    // stillschweigend eine Sperre auf eine ID ohne Zeile.
    let e = bans.insert(ban(g.next_id(), "")).await.unwrap_err();
    assert_eq!(e.status().as_u16(), 500, "{e}");

    db.aufraeumen().await;
}

#[tokio::test]
async fn einladungen_in_postgres() {
    let db = db!("einladungen");
    let g = ids();
    let besitzer = db.nutzer_anlegen(&g, "kraehe").await;
    let guilds = db.guilds();
    let invites = db.invites();

    let gilde_id = g.next_id();
    guilds
        .insert(Guild {
            id: gilde_id,
            name: "Die Kraehen".to_owned(),
            owner_id: besitzer,
            description: String::new(),
            icon: None,
            banner: None,
            rules: String::new(),
        })
        .await
        .unwrap();

    let einladung = |code: &str, max_uses: u32, expires_at_ms: Option<u64>| Invite {
        code: code.to_owned(),
        guild_id: gilde_id,
        inviter_id: besitzer,
        max_uses,
        uses: 0,
        expires_at_ms,
        created_at_ms: 0,
    };

    invites.insert(einladung("zweimal", 2, None)).await.unwrap();
    invites.insert(einladung("endlos", 0, None)).await.unwrap();
    invites
        .insert(einladung("abgelaufen", 0, Some(START)))
        .await
        .unwrap();

    let gelesen = invites.by_code("zweimal").await.unwrap().unwrap();
    assert_eq!(gelesen.guild_id, gilde_id);
    assert_eq!(gelesen.inviter_id, besitzer);
    assert_eq!(gelesen.max_uses, 2);
    assert_eq!(gelesen.uses, 0);
    assert_eq!(gelesen.expires_at_ms, None);
    assert!(gelesen.created_at_ms > 0);
    assert_eq!(
        invites
            .by_code("abgelaufen")
            .await
            .unwrap()
            .unwrap()
            .expires_at_ms,
        Some(START)
    );
    assert!(invites.by_code("gibtsnicht").await.unwrap().is_none());

    // Derselbe Code zweimal ist ein Konflikt und kein Ersetzen: eine
    // Einladung auf einen fremden Server unter einem Code, den jemand schon
    // verteilt hat, waere eine Entfuehrung.
    let e = invites
        .insert(einladung("zweimal", 5, None))
        .await
        .unwrap_err();
    assert_eq!(e.status().as_u16(), 409, "{e}");

    // Der eigentliche Punkt: `consume` prueft und zaehlt in **einem**
    // Zug. Zwei gleichzeitige Beitritte duerfen aus einer Einladung mit
    // zwei Verwendungen nicht drei machen, und darum steht die Bedingung im
    // `UPDATE … WHERE` und nicht in einem `SELECT` davor.
    assert_eq!(
        invites
            .consume("zweimal", START)
            .await
            .unwrap()
            .map(|i| i.uses),
        Some(1)
    );
    assert_eq!(
        invites
            .consume("zweimal", START)
            .await
            .unwrap()
            .map(|i| i.uses),
        Some(2)
    );
    assert!(invites.consume("zweimal", START).await.unwrap().is_none());
    // Und die Zeile bleibt stehen, verbraucht: wer den Code eintippt, soll
    // „aufgebraucht" lesen koennen und nicht „gibt es nicht".
    assert_eq!(
        invites.by_code("zweimal").await.unwrap().map(|i| i.uses),
        Some(2)
    );

    // `max_uses == 0` ist unbegrenzt und nicht „null Mal".
    for erwartet in 1..=3 {
        assert_eq!(
            invites
                .consume("endlos", START)
                .await
                .unwrap()
                .map(|i| i.uses),
            Some(erwartet)
        );
    }

    // Die Grenze des Ablaufs, genau an der Millisekunde — hier geht sie
    // durch die Umrechnung nach `timestamptz` und zurueck, und genau dort
    // waere ein `>=` statt `>` oder eine verlorene Sekunde zu sehen.
    assert_eq!(
        invites
            .consume("abgelaufen", START - 1)
            .await
            .unwrap()
            .map(|i| i.uses),
        Some(1)
    );
    assert!(invites
        .consume("abgelaufen", START)
        .await
        .unwrap()
        .is_none());
    assert!(invites
        .consume("gibtsnicht", START)
        .await
        .unwrap()
        .is_none());

    assert_eq!(invites.for_guild(gilde_id).await.unwrap().len(), 3);

    assert!(invites.delete("endlos").await.unwrap());
    assert!(!invites.delete("endlos").await.unwrap());
    assert!(invites.by_code("endlos").await.unwrap().is_none());

    // Und mit der Gilde gehen sie mit: eine Einladung auf einen Server, den
    // es nicht mehr gibt, waere ein Code, der ins Leere fuehrt.
    guilds.delete(gilde_id).await.unwrap();
    assert!(invites.for_guild(gilde_id).await.unwrap().is_empty());

    db.aufraeumen().await;
}

#[tokio::test]
async fn anhaenge_gehen_mit_der_nachricht_und_bleiben_in_ihrer_reihenfolge() {
    let db = db!("anhaenge");
    let g = ids();
    let autor = db.nutzer_anlegen(&g, "kraehe").await;
    let gilde_id = g.next_id();
    db.guilds()
        .insert(Guild {
            id: gilde_id,
            name: "Die Kraehen".to_owned(),
            owner_id: autor,
            description: String::new(),
            icon: None,
            banner: None,
            rules: String::new(),
        })
        .await
        .unwrap();
    let kanal_id = g.next_id();
    db.channels()
        .insert(Channel {
            id: kanal_id,
            guild_id: Some(gilde_id),
            kind: ChannelKind::Text,
            name: "allgemein".to_owned(),
            topic: String::new(),
            parent_id: None,
            position: 0,
            recipients: Vec::new(),
        })
        .await
        .unwrap();

    // Die Bytes zuerst: `message_attachments.file_key` verweist auf
    // `files(key)`, und ohne die Zeile dort scheitert der Fremdschluessel.
    // Das ist die Richtung des Verweises, und dieser Test haelt sie fest.
    let dateien = db.files();
    let mut schluessel = Vec::new();
    for i in 0..3_u8 {
        let bytes = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, i];
        let key = FileKey::from_content(&bytes);
        dateien
            .put(StoredFile {
                key: key.clone(),
                kind: FileKind::Png,
                bytes,
                public_delivery: false,
            })
            .await
            .unwrap();
        schluessel.push(key);
    }

    let messages = db.messages();
    let anhaenge: Vec<Attachment> = schluessel
        .iter()
        .enumerate()
        .map(|(i, key)| Attachment {
            id: g.next_id(),
            file_key: key.clone(),
            // Verschiedene Namen auf verschiedenen Dateien — und weiter
            // unten derselbe Name auf derselben Datei zweimal, weil genau
            // das der Grund ist, warum `filename` hier und nicht in `files`
            // steht.
            filename: format!("bild{i}.png"),
            content_type: "image/png".to_owned(),
            size: 9,
        })
        .collect();

    let m = Message {
        id: g.next_id(),
        channel_id: kanal_id,
        guild_id: Some(gilde_id),
        author_id: autor,
        // Leer, und das ist der Fall, den es ohne Anhaenge nicht gab: eine
        // Nachricht ohne Text ist gueltig, wenn ein Anhang dabei ist.
        content: String::new(),
        nonce: "n-1".to_owned(),
        mentions: Vec::new(),
        pinned: false,
        attachments: anhaenge.clone(),
    };
    assert_eq!(messages.insert(m.clone()).await.unwrap(), m);

    // Jeder Lesepfad traegt sie, und zwar vollstaendig: `by_id`, die Seite
    // und — weiter unten — die Pin-Liste und das `RETURNING` des Pinnens.
    assert_eq!(messages.by_id(m.id).await.unwrap(), Some(m.clone()));
    assert_eq!(
        messages.page(kanal_id, Page::newest(10)).await.unwrap(),
        vec![m.clone()],
    );
    let gepinnt = messages.set_pinned(m.id, true).await.unwrap();
    assert_eq!(gepinnt.attachments, anhaenge, "auch nach dem RETURNING");
    assert_eq!(
        messages.pins(kanal_id).await.unwrap()[0].attachments,
        anhaenge,
    );

    // Die Spalte `position` traegt die Reihenfolge, und zwar von 0 an.
    let positionen: Vec<(i64, i16)> = sqlx::query_as(
        "SELECT id, position FROM message_attachments
         WHERE message_id = $1 ORDER BY position",
    )
    .bind(rookery_store::to_db(m.id))
    .fetch_all(db.store.pool())
    .await
    .unwrap();
    assert_eq!(
        positionen.iter().map(|(_, p)| *p).collect::<Vec<_>>(),
        vec![0, 1, 2],
    );

    // Und jetzt der eigentliche Punkt: die Reihenfolge kommt aus
    // `position` und **nicht** daraus, in welcher Folge die Zeilen
    // geschrieben wurden. Umgedreht in der Spalte, muss sie umgedreht
    // herauskommen — ohne das `ORDER BY` waere der Test hier gruen, weil
    // PostgreSQL die Zeilen meist in Schreibfolge liefert, und die Zusage
    // von `Message::attachments` haette keine Deckung.
    for (i, (id, _)) in positionen.iter().enumerate() {
        sqlx::query("UPDATE message_attachments SET position = $2 WHERE id = $1")
            .bind(id)
            .bind(2_i16 - i as i16)
            .execute(db.store.pool())
            .await
            .unwrap();
    }
    let gedreht = messages.by_id(m.id).await.unwrap().unwrap();
    let namen: Vec<&str> = gedreht
        .attachments
        .iter()
        .map(|a| a.filename.as_str())
        .collect();
    assert_eq!(namen, vec!["bild2.png", "bild1.png", "bild0.png"]);

    // Dieselbe Datei zweimal an derselben Nachricht, unter zwei Namen: eine
    // Zeile in `files`, zwei hier. Genau darum traegt `message_attachments`
    // den Namen und `files` nicht, und genau darum ist die ID des Anhangs
    // eine eigene Snowflake und nicht der Dateischluessel.
    let doppelt = Message {
        id: g.next_id(),
        nonce: String::new(),
        attachments: vec![
            Attachment {
                id: g.next_id(),
                file_key: schluessel[0].clone(),
                filename: "urlaub.png".to_owned(),
                content_type: "image/png".to_owned(),
                size: 9,
            },
            Attachment {
                id: g.next_id(),
                file_key: schluessel[0].clone(),
                filename: "dasselbe-bild.png".to_owned(),
                content_type: "image/png".to_owned(),
                size: 9,
            },
        ],
        ..m.clone()
    };
    let gelesen = messages.insert(doppelt.clone()).await.unwrap();
    assert_eq!(gelesen, doppelt);
    assert_eq!(
        messages.by_id(doppelt.id).await.unwrap(),
        Some(doppelt.clone())
    );

    // Eine Nachricht **ohne** Anhang bekommt die leere Liste und nicht
    // irgendetwas: die Abfrage findet fuer sie keine Zeile.
    let ohne = Message {
        id: g.next_id(),
        nonce: String::new(),
        content: "nur Text".to_owned(),
        attachments: Vec::new(),
        ..m.clone()
    };
    messages.insert(ohne.clone()).await.unwrap();
    assert!(messages
        .by_id(ohne.id)
        .await
        .unwrap()
        .unwrap()
        .attachments
        .is_empty());

    // Die Frage, die vor dem Ausstellen einer signierten Adresse steht:
    // haengt diese Datei in diesem Kanal? Hier und nicht nur im
    // Speicher-Attrappentest, weil der Verbund ueber `messages` geht und
    // ein falsch geschriebener JOIN ohne Datenbank gruen bliebe.
    let zweiter_kanal = g.next_id();
    db.channels()
        .insert(Channel {
            id: zweiter_kanal,
            guild_id: Some(gilde_id),
            kind: ChannelKind::Text,
            name: "bilder".to_owned(),
            topic: String::new(),
            parent_id: None,
            position: 1,
            recipients: Vec::new(),
        })
        .await
        .unwrap();
    assert!(messages
        .attachment_in_channel(kanal_id, &schluessel[0])
        .await
        .unwrap());
    // Derselbe Schluessel, ein anderer Kanal: nein. Das ist die Pruefung,
    // ohne die die Route zu jedem Dateischluessel eine Adresse ausstellte.
    assert!(!messages
        .attachment_in_channel(zweiter_kanal, &schluessel[0])
        .await
        .unwrap());
    // Eine Datei, die niemand angehaengt hat: ebenfalls nein, und zwar
    // ohne dass es die Zeile in `files` braucht.
    let fremd = FileKey::from_content(b"kein Anhang");
    assert!(!messages
        .attachment_in_channel(kanal_id, &fremd)
        .await
        .unwrap());

    // ── CASCADE ──
    //
    // Geht die Nachricht, gehen ihre Anhaenge. Die Zeile in `files`
    // **bleibt** liegen, und das ist kein Versehen: weil der Schluessel der
    // Inhalt ist, koennen dieselben Bytes in einer anderen Nachricht
    // haengen — sie hier mitzuloeschen waere die Gelegenheit, einem Fremden
    // sein Bild wegzunehmen. Aufgeraeumt wird darum nichts, und dieser Test
    // ist die Stelle, an der das benannt steht.
    let geloescht = messages.delete_for_channel(kanal_id).await.unwrap();
    assert_eq!(geloescht, 3);
    let (reste,): (i64,) = sqlx::query_as("SELECT count(*) FROM message_attachments")
        .fetch_one(db.store.pool())
        .await
        .unwrap();
    assert_eq!(reste, 0, "ON DELETE CASCADE raeumt die Verweise");
    let (bytes_da,): (i64,) = sqlx::query_as("SELECT count(*) FROM files")
        .fetch_one(db.store.pool())
        .await
        .unwrap();
    assert_eq!(
        bytes_da, 3,
        "die Bytes bleiben liegen — es gibt kein Aufraeumen"
    );

    db.aufraeumen().await;
}
