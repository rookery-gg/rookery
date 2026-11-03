//! Verhalten des Anmeldedienstes, gegen den Speicher im Arbeitsspeicher.

use std::sync::Arc;
use std::time::Duration;

use rookery_auth::clock::ManualClock;
use rookery_auth::password::Passwords;
use rookery_auth::store::{MemorySessionStore, MemoryUserStore, SessionStore as _};
use rookery_auth::{Auth, Register};

const START: u64 = 1_767_225_600_000;
const TTL: Duration = Duration::from_secs(600);
const WRONG: &str = "nicht angemeldet: Nutzername, E-Mail-Adresse oder Passwort falsch";

type Dienst = Auth<Arc<MemoryUserStore>, Arc<MemorySessionStore>, Arc<ManualClock>>;

struct Welt {
    auth: Dienst,
    clock: Arc<ManualClock>,
    sessions: Arc<MemorySessionStore>,
}

fn welt() -> Welt {
    let clock = Arc::new(ManualClock::new(START));
    let users = Arc::new(MemoryUserStore::new());
    let sessions = Arc::new(MemorySessionStore::new());
    let auth = Auth::new(
        Arc::clone(&users),
        Arc::clone(&sessions),
        Arc::clone(&clock),
        Passwords::weak_for_tests(),
        7,
        TTL,
    )
    .unwrap();
    Welt {
        auth,
        clock,
        sessions,
    }
}

fn anmeldung(username: &str, email: &str) -> Register {
    Register {
        username: username.to_owned(),
        display_name: String::new(),
        email: email.to_owned(),
        password: "korrekt pferd batterie".to_owned(),
    }
}

async fn mit_nutzer() -> Welt {
    let w = welt();
    w.auth
        .register(anmeldung("kraehe", "lk@example.com"))
        .await
        .unwrap();
    w
}

#[tokio::test]
async fn registrierung_normalisiert_die_angaben() {
    let w = welt();
    let u = w
        .auth
        .register(Register {
            username: "  Kraehe ".to_owned(),
            display_name: "  Leander  ".to_owned(),
            email: " LK@Example.COM ".to_owned(),
            password: "korrekt pferd batterie".to_owned(),
        })
        .await
        .unwrap();

    assert_eq!(u.username, "kraehe");
    assert_eq!(u.display_name, "Leander");
    assert_eq!(u.email, "lk@example.com");
    assert_eq!(u.id.node(), 7);
    // Der Zeitpunkt steht nur in der ID, nicht zusaetzlich in einem Feld.
    assert_eq!(u.created_at_ms(), u.id.timestamp_ms());
    assert!(u.password_hash.starts_with("$argon2id$"));
}

#[tokio::test]
async fn anzeigename_faellt_auf_den_nutzernamen_zurueck() {
    let w = mit_nutzer().await;
    let u = w
        .auth
        .register(anmeldung("dohle", "d@example.com"))
        .await
        .unwrap();
    assert_eq!(u.display_name, "dohle");
}

#[tokio::test]
async fn doppelter_nutzername_ist_ein_konflikt() {
    let w = mit_nutzer().await;
    let err = w
        .auth
        .register(anmeldung("kraehe", "andere@example.com"))
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 409);
    assert!(err.to_string().contains("kraehe"), "{err}");
}

#[tokio::test]
async fn gross_geschriebener_nutzername_kollidiert_auch() {
    let w = mit_nutzer().await;
    let err = w
        .auth
        .register(anmeldung("KRAEHE", "andere@example.com"))
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 409);
}

#[tokio::test]
async fn doppelte_adresse_ist_ein_konflikt() {
    let w = mit_nutzer().await;
    let err = w
        .auth
        .register(anmeldung("dohle", "LK@example.com"))
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 409);
    // Welcher Nutzer dahintersteckt, steht nicht in der Meldung.
    assert!(!err.to_string().contains("kraehe"), "{err}");
}

#[tokio::test]
async fn schwaches_passwort_wird_abgelehnt() {
    let w = welt();
    let mut req = anmeldung("kraehe", "lk@example.com");
    req.password = "kurz".to_owned();
    let err = w.auth.register(req).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 400);
    assert_eq!(err.to_proto().field, "password");
}

#[tokio::test]
async fn anmelden_mit_nutzername_und_mit_adresse() {
    let w = mit_nutzer().await;
    for ident in ["kraehe", "KRAEHE", "lk@example.com", " LK@Example.com "] {
        let (u, token) = w
            .auth
            .login(ident, "korrekt pferd batterie", "test")
            .await
            .unwrap();
        assert_eq!(u.username, "kraehe");
        let (geprueft, _) = w.auth.authenticate(token.expose()).await.unwrap();
        assert_eq!(geprueft.id, u.id, "{ident}");
    }
}

#[tokio::test]
async fn falsches_passwort_und_unbekannter_nutzer_sind_nicht_zu_unterscheiden() {
    let w = mit_nutzer().await;

    let a = w
        .auth
        .login("kraehe", "falsch falsch falsch", "t")
        .await
        .unwrap_err();
    let b = w
        .auth
        .login("niemand", "korrekt pferd batterie", "t")
        .await
        .unwrap_err();
    let c = w
        .auth
        .login("x@example.com", "korrekt pferd batterie", "t")
        .await
        .unwrap_err();
    // Eine Form, die die Regeln verletzt, ergibt denselben Fehler — nicht
    // 400, denn das wuerde verraten, dass es diesen Namen nicht geben kann.
    let d = w
        .auth
        .login("a..b", "korrekt pferd batterie", "t")
        .await
        .unwrap_err();

    for err in [&a, &b, &c, &d] {
        assert_eq!(err.status().as_u16(), 401);
        assert_eq!(err.public_detail(), WRONG);
    }
}

#[tokio::test]
async fn sitzung_haelt_das_client_kuerzel() {
    let w = mit_nutzer().await;
    let (_, token) = w
        .auth
        .login("kraehe", "korrekt pferd batterie", "Rookery/0.1 macOS")
        .await
        .unwrap();
    let (_, s) = w.auth.authenticate(token.expose()).await.unwrap();
    assert_eq!(s.client, "Rookery/0.1 macOS");
    assert_eq!(s.created_at_ms(), s.id.timestamp_ms());
    assert_eq!(s.expires_at_ms, START + 600_000);
}

#[tokio::test]
async fn ueberlanges_client_kuerzel_wird_gekappt() {
    let w = mit_nutzer().await;
    let (_, token) = w
        .auth
        .login("kraehe", "korrekt pferd batterie", &"x".repeat(9000))
        .await
        .unwrap();
    let (_, s) = w.auth.authenticate(token.expose()).await.unwrap();
    assert_eq!(s.client.chars().count(), 256);
}

#[tokio::test]
async fn jede_anmeldung_ergibt_eine_eigene_sitzung() {
    let w = mit_nutzer().await;
    let (_, a) = w
        .auth
        .login("kraehe", "korrekt pferd batterie", "a")
        .await
        .unwrap();
    let (_, b) = w
        .auth
        .login("kraehe", "korrekt pferd batterie", "b")
        .await
        .unwrap();

    assert_ne!(a.expose(), b.expose());
    // Eine Neuanmeldung macht die alte nicht ungueltig: zwei Geraete.
    assert!(w.auth.authenticate(a.expose()).await.is_ok());
    assert!(w.auth.authenticate(b.expose()).await.is_ok());
    assert_eq!(w.sessions.len(), 2);
}

#[tokio::test]
async fn abgelaufene_sitzung_wird_abgewiesen_und_entfernt() {
    let w = mit_nutzer().await;
    let (_, token) = w
        .auth
        .login("kraehe", "korrekt pferd batterie", "t")
        .await
        .unwrap();

    w.clock.advance(600_000 - 1);
    assert!(w.auth.authenticate(token.expose()).await.is_ok());

    w.clock.advance(600_001);
    let err = w.auth.authenticate(token.expose()).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 401);
    // Der Datensatz bleibt nicht liegen.
    assert!(w.sessions.is_empty());
}

#[tokio::test]
async fn ablauf_wird_nicht_bei_jeder_anfrage_fortgeschrieben() {
    let w = mit_nutzer().await;
    let (_, token) = w
        .auth
        .login("kraehe", "korrekt pferd batterie", "t")
        .await
        .unwrap();
    let id = w.auth.authenticate(token.expose()).await.unwrap().1.id;

    // Kurz danach: kein Schreibvorgang.
    w.clock.advance(60_000);
    w.auth.authenticate(token.expose()).await.unwrap();
    let s = w.sessions.by_id(id).await.unwrap().unwrap();
    assert_eq!(
        s.last_seen_ms, START,
        "nach einer Minute darf nichts geschrieben werden"
    );
    assert_eq!(s.expires_at_ms, START + 600_000);

    // Nach einer Stunde schon — nur ist die Sitzung dann laengst abgelaufen,
    // also eine mit laengerer Laufzeit.
    let w2 = welt();
    w2.auth
        .register(anmeldung("dohle", "d@example.com"))
        .await
        .unwrap();
    let (_, t2) = w2
        .auth
        .login("dohle", "korrekt pferd batterie", "t")
        .await
        .unwrap();
    let id2 = w2.auth.authenticate(t2.expose()).await.unwrap().1.id;
    w2.clock.advance(3_600_000);
    // Erst verlaengern, dann pruefen: zu diesem Zeitpunkt ist die Sitzung
    // abgelaufen, der Aufruf schlaegt also fehl.
    assert!(w2.auth.authenticate(t2.expose()).await.is_err());
    assert!(w2.sessions.by_id(id2).await.unwrap().is_none());
}

#[tokio::test]
async fn fremdes_und_verfaelschtes_token_werden_abgewiesen() {
    let w = mit_nutzer().await;
    let (_, token) = w
        .auth
        .login("kraehe", "korrekt pferd batterie", "t")
        .await
        .unwrap();
    let echt = token.expose();

    // Richtige Sitzungs-ID, anderes Geheimnis.
    let (id_teil, _) = echt.strip_prefix("rky_").unwrap().split_once('.').unwrap();
    let gefaelscht = format!("rky_{id_teil}.{}", "A".repeat(43));
    assert_eq!(
        w.auth
            .authenticate(&gefaelscht)
            .await
            .unwrap_err()
            .status()
            .as_u16(),
        401
    );

    // Unbekannte Sitzungs-ID.
    let unbekannt = format!("rky_AAAAAAAAAAA.{}", echt.split('.').next_back().unwrap());
    assert_eq!(
        w.auth
            .authenticate(&unbekannt)
            .await
            .unwrap_err()
            .status()
            .as_u16(),
        401
    );

    assert!(w.auth.authenticate("").await.is_err());
    assert!(w.auth.authenticate("Bearer irgendwas").await.is_err());
}

#[tokio::test]
async fn abmelden_macht_das_token_ungueltig() {
    let w = mit_nutzer().await;
    let (_, token) = w
        .auth
        .login("kraehe", "korrekt pferd batterie", "t")
        .await
        .unwrap();
    let (_, s) = w.auth.authenticate(token.expose()).await.unwrap();

    w.auth.logout(s.id).await.unwrap();
    assert_eq!(
        w.auth
            .authenticate(token.expose())
            .await
            .unwrap_err()
            .status()
            .as_u16(),
        401
    );
    // Ein zweites Abmelden ist kein Fehler.
    w.auth.logout(s.id).await.unwrap();
}

#[tokio::test]
async fn von_allen_geraeten_abmelden() {
    let w = mit_nutzer().await;
    w.auth
        .register(anmeldung("dohle", "d@example.com"))
        .await
        .unwrap();

    let (nutzer, a) = w
        .auth
        .login("kraehe", "korrekt pferd batterie", "a")
        .await
        .unwrap();
    let (_, b) = w
        .auth
        .login("kraehe", "korrekt pferd batterie", "b")
        .await
        .unwrap();
    let (_, fremd) = w
        .auth
        .login("dohle", "korrekt pferd batterie", "c")
        .await
        .unwrap();

    assert_eq!(w.auth.logout_all(nutzer.id).await.unwrap(), 2);
    assert!(w.auth.authenticate(a.expose()).await.is_err());
    assert!(w.auth.authenticate(b.expose()).await.is_err());
    // Die Sitzung des anderen Nutzers bleibt.
    assert!(w.auth.authenticate(fremd.expose()).await.is_ok());
}

#[tokio::test]
async fn sitzung_ohne_nutzer_wird_verworfen() {
    // Kann nur bei inkonsistentem Speicher passieren, darf aber nicht in
    // einer gueltigen Anmeldung enden.
    let w = mit_nutzer().await;
    let (nutzer, token) = w
        .auth
        .login("kraehe", "korrekt pferd batterie", "t")
        .await
        .unwrap();
    let (_, s) = w.auth.authenticate(token.expose()).await.unwrap();

    w.sessions
        .insert(rookery_auth::Session {
            user_id: rookery_id::Snowflake::from_raw(999),
            ..s
        })
        .await
        .unwrap();

    let err = w.auth.authenticate(token.expose()).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 401);
    assert_ne!(nutzer.id.raw(), 999);
    assert!(w.sessions.is_empty());
}

#[tokio::test]
async fn eine_fremde_sitzung_laesst_sich_nicht_beenden() {
    // Der Test, der gefehlt hat. In der Route stand ein Vergleich von
    // session.user_id mit sich selbst -- immer wahr, also keine Pruefung:
    // wer eine fremde Sitzungs-ID kannte, konnte sie abmelden.
    let w = mit_nutzer().await;
    w.auth
        .register(anmeldung("dohle", "d@example.com"))
        .await
        .unwrap();

    let (angreifer, eigenes) = w
        .auth
        .login("kraehe", "korrekt pferd batterie", "a")
        .await
        .unwrap();
    let (_, fremdes) = w
        .auth
        .login("dohle", "korrekt pferd batterie", "b")
        .await
        .unwrap();
    let (_, fremde_sitzung) = w.auth.authenticate(fremdes.expose()).await.unwrap();

    // 404 und nicht 403: ein 403 auf eine Sitzung, die es gibt, verraet,
    // dass es sie gibt.
    let err = w
        .auth
        .end_session(angreifer.id, fremde_sitzung.id)
        .await
        .unwrap_err();
    assert_eq!(err.status().as_u16(), 404);

    // Und sie gilt weiter.
    assert!(w.auth.authenticate(fremdes.expose()).await.is_ok());
    assert!(w.auth.authenticate(eigenes.expose()).await.is_ok());
}

#[tokio::test]
async fn eine_sitzung_die_es_nicht_gibt_ist_auch_ein_404() {
    let w = mit_nutzer().await;
    let (nutzer, _) = w
        .auth
        .login("kraehe", "korrekt pferd batterie", "a")
        .await
        .unwrap();
    let erfunden = w.auth.ids().next_id();
    let err = w.auth.end_session(nutzer.id, erfunden).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 404);
}

#[tokio::test]
async fn die_eigene_sitzung_laesst_sich_beenden() {
    // "Dieses Geraet abmelden": erlaubt, auch wenn das Token damit
    // mitten in der eigenen Anfrage ungueltig wird.
    let w = mit_nutzer().await;
    let (nutzer, token) = w
        .auth
        .login("kraehe", "korrekt pferd batterie", "a")
        .await
        .unwrap();
    let (_, sitzung) = w.auth.authenticate(token.expose()).await.unwrap();

    w.auth.end_session(nutzer.id, sitzung.id).await.unwrap();
    assert!(w.auth.authenticate(token.expose()).await.is_err());
}

#[tokio::test]
async fn andere_geraete_abmelden_laesst_das_eigene() {
    let w = mit_nutzer().await;
    let (nutzer, hier) = w
        .auth
        .login("kraehe", "korrekt pferd batterie", "hier")
        .await
        .unwrap();
    let (_, dort) = w
        .auth
        .login("kraehe", "korrekt pferd batterie", "dort")
        .await
        .unwrap();
    let (_, drittens) = w
        .auth
        .login("kraehe", "korrekt pferd batterie", "drittens")
        .await
        .unwrap();
    let (_, diese) = w.auth.authenticate(hier.expose()).await.unwrap();

    assert_eq!(
        w.auth
            .end_other_sessions(nutzer.id, diese.id)
            .await
            .unwrap(),
        2
    );
    assert!(w.auth.authenticate(hier.expose()).await.is_ok());
    assert!(w.auth.authenticate(dort.expose()).await.is_err());
    assert!(w.auth.authenticate(drittens.expose()).await.is_err());
}

#[tokio::test]
async fn die_geraeteliste_nennt_jede_anmeldung_einmal() {
    let w = mit_nutzer().await;
    let (nutzer, _) = w
        .auth
        .login("kraehe", "korrekt pferd batterie", "Firefox")
        .await
        .unwrap();
    w.auth
        .login("kraehe", "korrekt pferd batterie", "Handy")
        .await
        .unwrap();

    let liste = w.auth.sessions_of(nutzer.id).await.unwrap();
    assert_eq!(liste.len(), 2);
    let kuerzel: Vec<&str> = liste.iter().map(|s| s.client.as_str()).collect();
    assert!(kuerzel.contains(&"Firefox"), "{kuerzel:?}");
    assert!(kuerzel.contains(&"Handy"), "{kuerzel:?}");
    // Jeder Eintrag gehoert dem Nutzer -- die Liste ist das, was in den
    // Einstellungen steht, und darf keine fremde Sitzung zeigen.
    assert!(liste.iter().all(|s| s.user_id == nutzer.id));
}

#[tokio::test]
async fn anzeigename_setzen_und_leeren() {
    let w = mit_nutzer().await;
    let (nutzer, _) = w
        .auth
        .login("kraehe", "korrekt pferd batterie", "a")
        .await
        .unwrap();

    let geaendert = w
        .auth
        .set_display_name(nutzer.id, "  Die Kraehe  ")
        .await
        .unwrap();
    assert_eq!(
        geaendert.display_name, "Die Kraehe",
        "Rand wird abgeschnitten"
    );
    assert_eq!(
        w.auth.user(nutzer.id).await.unwrap().display_name,
        "Die Kraehe"
    );

    // Leer heisst nicht leer, sondern: zeige den Nutzernamen. Ein leerer
    // Anzeigename waere in der Oberflaeche eine Luecke ohne Namen.
    let zurueck = w.auth.set_display_name(nutzer.id, "   ").await.unwrap();
    assert_eq!(zurueck.display_name, "kraehe");
}

#[tokio::test]
async fn ein_nutzer_den_es_nicht_gibt_ist_ein_404() {
    let w = welt();
    let erfunden = w.auth.ids().next_id();
    let err = w.auth.user(erfunden).await.unwrap_err();
    assert_eq!(err.status().as_u16(), 404);
}

#[tokio::test]
async fn der_exakte_name_wird_gefunden_und_sonst_nichts() {
    // Fuer die Freundschaftsanfrage: ein **exakter** Name, keine Suche.
    let w = welt();
    let nutzer = w
        .auth
        .register(anmeldung("kraehe", "lk@example.com"))
        .await
        .unwrap();

    // Gross- und Kleinschreibung spielt keine Rolle, Rand auch nicht:
    // `username` ist ohnehin unabhaengig davon eindeutig.
    for geschrieben in ["kraehe", "KRAEHE", "  Kraehe  "] {
        assert_eq!(
            w.auth.user_by_username(geschrieben).await.unwrap().id,
            nutzer.id,
            "{geschrieben}",
        );
    }

    // Ein Teil des Namens findet niemanden. Das ist Absicht und keine
    // fehlende Funktion: eine Suche macht jeden Nutzer auffindbar.
    for daneben in ["kraeh", "kraehen", "raehe"] {
        let err = w.auth.user_by_username(daneben).await.unwrap_err();
        assert_eq!(err.status().as_u16(), 404, "{daneben}");
    }

    // Und ein Name, der schon die Formregeln verletzt, ist **auch** ein
    // 404 und kein 400. Ein InvalidArgument wuerde dem Fragenden sagen,
    // dass es diesen Namen so gar nicht geben kann — also die Regeln
    // ausplaudern, nach denen Namen gebildet sind.
    for unmoeglich in ["", "a", "mit leerzeichen", "*", &"x".repeat(200)] {
        let err = w.auth.user_by_username(unmoeglich).await.unwrap_err();
        assert_eq!(err.status().as_u16(), 404, "{unmoeglich:?}");
    }
}
