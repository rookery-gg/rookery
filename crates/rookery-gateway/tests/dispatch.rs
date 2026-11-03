//! Das Abnahmekriterium dieser Stufe: **zwei angemeldete Clients unterhalten
//! sich ueber das Gateway.**
//!
//! Geschrieben wird ueber die REST-API, gelesen ueber echte WebSockets auf
//! einem echten Port — denn genau dort sitzen die Fehler, die ein Test gegen
//! den Router allein nicht findet.
//!
//! Dazu das Fortsetzen einer unterbrochenen Verbindung, das an derselben
//! Sequenzzaehlung haengt und dieselbe Testwelt braucht.
//!
//! Der Bus ist hier `LocalBus` und damit ein Prozess. Dass das trotzdem
//! etwas prueft, liegt daran, dass er seine Abonnements wirklich fuehrt:
//! vergaesse das Gateway, seine Gilden anzumelden, kaeme auch hier nichts
//! an. Ueber mehr als einen Knoten laeuft die Pruefung in
//! `rookery-bus/tests/nats.rs`, gegen ein echtes NATS.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use futures_util::{SinkExt as _, StreamExt as _};
use http_body_util::BodyExt as _;
use prost::Message as _;
use rookery_auth::password::Passwords;
use rookery_auth::store::{MemorySessionStore, MemoryUserStore};
use rookery_auth::{Auth, SystemClock};
use rookery_bus::{EventBus, LocalBus, Publisher};
use rookery_chat::store::{
    MemoryBanStore, MemoryChannelStore, MemoryGuildStore, MemoryInviteStore, MemoryMessageStore,
    MemoryOverwriteStore, MemoryRelationshipStore, MemoryRoleStore,
};
use rookery_chat::{Chat, Permissions, Stores};
use rookery_gateway::resume::{Replay, ResumeBuffer as _};
use rookery_gateway::{GatewayState, MemoryResumeBuffer};
use rookery_id::Snowflake;
use rookery_proto::v1;
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tower::ServiceExt as _;

/// Kurz, aber nicht so kurz, dass ein langsamer Lauf die Frist reisst.
const BEAT: Duration = Duration::from_secs(5);

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Welt {
    api: Router,
    ws_base: String,
    /// Derselbe Puffer, den das Gateway benutzt.
    ///
    /// Die Nachklang-Tests brauchen ihn: ohne ihn waeren sie ein
    /// Zeitrennen zwischen "der Nachklang hat abgelegt" und "der Client
    /// setzt fort" — und das Fortsetzen loest den Nachklang ab, also
    /// pruefte ein verlorenes Rennen nichts, ohne rot zu werden.
    puffer: Arc<MemoryResumeBuffer>,
}

async fn welt() -> Welt {
    welt_mit(1000, Duration::from_secs(120)).await
}

/// Wie [`welt`], aber mit einer bestimmten Pufferlaenge.
async fn welt_mit_puffer(laenge: usize) -> Welt {
    welt_mit(laenge, Duration::from_secs(120)).await
}

/// Wie [`welt`], aber mit eigener Pufferlaenge und eigenem Resume-Fenster.
///
/// Eigener Einstieg, weil nur die Resume-Tests sich dafuer interessieren:
/// einer braucht den Puffer kurz, um die Luecke ueberhaupt zu erreichen,
/// ein anderer das Fenster kurz, um sein Ende abzuwarten.
async fn welt_mit(laenge: usize, fenster: Duration) -> Welt {
    let auth = Arc::new(
        Auth::new(
            Arc::new(MemoryUserStore::new()),
            Arc::new(MemorySessionStore::new()),
            SystemClock,
            Passwords::weak_for_tests(),
            4,
            Duration::from_secs(3600),
        )
        .unwrap(),
    );

    // Ein Speicher fuer alles und derselbe Bus fuer Schreibpfad und Sockets.
    // Mit NATS koennten das zwei Prozesse sein; hier ist es einer, weil der
    // Test den Puffer mitlesen will.
    let bus = Arc::new(LocalBus::new()) as Arc<dyn EventBus>;
    // Der Dateidienst gehoert nicht zu diesem Test, aber zum Chat-Dienst
    // und zum Zustand der REST-API; ein Speicher im Arbeitsspeicher
    // genuegt. Beide bekommen denselben, so wie im Server.
    let dateien = Arc::new(rookery_files::Files::new(Arc::new(
        rookery_files::MemoryFileStore::new(),
    )));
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
        Arc::new(Publisher::new(Arc::clone(&bus))),
        Arc::clone(&dateien),
    ));

    let puffer = Arc::new(MemoryResumeBuffer::new(fenster, laenge));
    // Dieselbe lesende Haelfte, die der Dienst benutzt. Dass der Test sie vom
    // Dienst nimmt und nicht selbst baut, ist der Punkt: der feine Filter des
    // Gateways rechnet damit nach derselben Rechnung wie `Chat::channels`,
    // und ein Test, der zwei Fassungen gegeneinander stellte, pruefte nicht
    // das, was im Server laeuft.
    let visibility = chat.visibility();
    // Das Signaturgeheimnis gehoert zum Zustand der REST-API und nicht zu
    // diesem Test: hier wird keine Datei ausgeliefert. Ein fester Wert
    // statt eines `Option`-Feldes, weil eine Auslieferung, die manchmal
    // pruefen kann, keine ist.
    let api = rookery_api::router(rookery_api::AppState::new(
        Arc::clone(&auth),
        chat,
        dateien,
        Arc::new(rookery_files::UrlSigner::new(b"0123456789abcdef0123456789abcdef").unwrap()),
    ));
    let gateway = rookery_gateway::router(GatewayState::new(
        auth,
        visibility,
        bus,
        Arc::clone(&puffer) as _,
        BEAT,
        fenster,
        "test-knoten".to_owned(),
    ));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, gateway).await.unwrap();
    });

    Welt {
        api,
        ws_base: format!("ws://{addr}/"),
        puffer,
    }
}

impl Welt {
    async fn anfrage(&self, req: Request<Body>) -> (StatusCode, Value) {
        let res = self.api.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn post(&self, pfad: &str, token: Option<&str>, body: Value) -> (StatusCode, Value) {
        self.mit("POST", pfad, token, body).await
    }

    /// Dieselbe Anfrage mit einem anderen Verb.
    ///
    /// Die Rechtepfade brauchen `PUT` (eine Ueberschreibung setzen) und
    /// `PATCH` (die Rechte einer Rolle aendern); den Rest macht `post`
    /// weiter, damit die vorhandenen Tests unberuehrt bleiben.
    async fn mit(
        &self,
        verb: &str,
        pfad: &str,
        token: Option<&str>,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut req = Request::builder()
            .method(verb)
            .uri(pfad)
            .header("content-type", "application/json");
        if let Some(t) = token {
            req = req.header("authorization", format!("Bearer {t}"));
        }
        self.anfrage(req.body(Body::from(body.to_string())).unwrap())
            .await
    }

    /// `PUT` mit Token und ohne Koerper.
    ///
    /// Die Beziehungspfade brauchen es: annehmen ist idempotent und darum
    /// `PUT`.
    async fn put(&self, pfad: &str, token: &str) -> (StatusCode, Value) {
        self.anfrage(
            Request::builder()
                .method("PUT")
                .uri(pfad)
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
    }

    /// `GET` mit Token.
    async fn get(&self, pfad: &str, token: &str) -> (StatusCode, Value) {
        self.anfrage(
            Request::builder()
                .uri(pfad)
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
    }

    /// Die eigene ID zu einem Token.
    async fn eigene_id(&self, token: &str) -> String {
        let (_, ich) = self.get("/api/v1/users/@me", token).await;
        ich["id"].as_str().unwrap().to_owned()
    }

    /// Registriert einen Nutzer und meldet ihn an; gibt das Token zurueck.
    async fn nutzer(&self, name: &str) -> String {
        let (status, body) = self
            .post(
                "/api/v1/auth/register",
                None,
                json!({
                    "username": name,
                    "email": format!("{name}@example.com"),
                    "password": "korrekt pferd batterie",
                }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");

        let (status, body) = self
            .post(
                "/api/v1/auth/login",
                None,
                json!({"identifier": name, "password": "korrekt pferd batterie"}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["token"].as_str().unwrap().to_owned()
    }

    /// Verbindet sich, identifiziert sich und gibt Socket samt `READY`
    /// zurueck.
    ///
    /// Erst nach `READY` steht das Abonnement der Verbindung — vorher
    /// geschriebene Ereignisse koennte sie verpassen. Darum warten alle
    /// Tests hier, bevor sie etwas schreiben.
    async fn verbinden(&self, token: &str) -> (Socket, v1::Ready) {
        let url = format!("{}?v=1&encoding=proto", self.ws_base);
        let (mut socket, _) = tokio_tungstenite::connect_async(&url).await.unwrap();

        let hallo = frame(&mut socket).await;
        assert_eq!(hallo.op(), v1::Opcode::Hello);

        send(&mut socket, &identify(token)).await;
        let ready = frame(&mut socket).await;
        assert_eq!(ready.seq, 1, "READY traegt die Sequenz 1");
        let Some(v1::frame::Payload::Ready(r)) = ready.payload else {
            panic!("READY ohne Nutzlast");
        };
        (socket, r)
    }
}

/// Liest den naechsten Rahmen, mit Frist, damit ein Test nicht haengt.
async fn frame(socket: &mut Socket) -> v1::Frame {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .expect("Frist beim Lesen")
            .expect("Socket beendet")
            .expect("Socket-Fehler");
        match msg {
            WsMessage::Binary(b) => return v1::Frame::decode(&b[..]).expect("Rahmen lesbar"),
            WsMessage::Ping(_) | WsMessage::Pong(_) => continue,
            other => panic!("unerwartete Nachricht: {other:?}"),
        }
    }
}

async fn send(socket: &mut Socket, frame: &v1::Frame) {
    socket
        .send(WsMessage::Binary(frame.encode_to_vec()))
        .await
        .unwrap();
}

fn identify(token: &str) -> v1::Frame {
    v1::Frame {
        op: v1::Opcode::Identify as i32,
        seq: 0,
        payload: Some(v1::frame::Payload::Identify(v1::Identify {
            token: token.to_owned(),
            intents: 0,
            client_name: "test".to_owned(),
            client_version: "0".to_owned(),
            os: "linux".to_owned(),
            compression_dict: 0,
        })),
    }
}

fn resume_frame(token: &str, session_id: &str, seq: u64) -> v1::Frame {
    v1::Frame {
        op: v1::Opcode::Resume as i32,
        seq: 0,
        payload: Some(v1::frame::Payload::Resume(v1::Resume {
            token: token.to_owned(),
            session_id: session_id.to_owned(),
            seq,
        })),
    }
}

fn heartbeat() -> v1::Frame {
    v1::Frame {
        op: v1::Opcode::Heartbeat as i32,
        seq: 0,
        payload: Some(v1::frame::Payload::Heartbeat(v1::Heartbeat { seq: 1 })),
    }
}

/// Liest das naechste `DISPATCH` und gibt dessen Ereignis zurueck.
async fn dispatch(socket: &mut Socket) -> (u64, v1::dispatch::Event) {
    let f = frame(socket).await;
    assert_eq!(f.op(), v1::Opcode::Dispatch, "{f:?}");
    let Some(v1::frame::Payload::Dispatch(d)) = f.payload else {
        panic!("DISPATCH ohne Dispatch-Nutzlast: nicht erwartet hier");
    };
    (f.seq, d.event.expect("Dispatch ohne Ereignis"))
}

/// Die Nachricht aus dem naechsten `DISPATCH`.
async fn message(socket: &mut Socket) -> (u64, v1::Message) {
    let (seq, e) = dispatch(socket).await;
    let v1::dispatch::Event::MessageCreate(m) = e else {
        panic!("kein MESSAGE_CREATE: {e:?}");
    };
    (seq, m)
}

/// Prueft, dass **kein** Ereignis anliegt: der naechste Rahmen ist die
/// Antwort auf einen Herzschlag.
///
/// Ein `timeout` mit einer Wartezeit waere die naheliegende Form und die
/// schlechtere: sie macht den Test langsam und auf einem ausgelasteten
/// Laeufer trotzdem unzuverlaessig. Der Herzschlag laeuft durch dieselbe
/// Verbindung wie ein `DISPATCH` und beantwortet die Frage ohne Warten.
async fn nichts_anliegend(socket: &mut Socket) {
    send(socket, &heartbeat()).await;
    let f = frame(socket).await;
    assert_eq!(
        f.op(),
        v1::Opcode::HeartbeatAck,
        "es lag ein Ereignis an, das nicht haette kommen duerfen: {f:?}",
    );
}

/// Gilde und Textkanal, angelegt von `token`.
async fn gilde_mit_kanal(w: &Welt, token: &str) -> (String, String) {
    let (status, gilde) = w
        .post(
            "/api/v1/guilds",
            Some(token),
            json!({"name": "Die Kraehen"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{gilde}");
    let gilde_id = gilde["id"].as_str().unwrap().to_owned();

    let (status, kanal) = w
        .post(
            &format!("/api/v1/guilds/{gilde_id}/channels"),
            Some(token),
            json!({"name": "allgemein"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{kanal}");
    (gilde_id, kanal["id"].as_str().unwrap().to_owned())
}

/// `beitreter` tritt der Gilde bei, eingeladen von `inhaber`.
///
/// Der Beitritt ueber die Server-ID gab es bis zu den Einladungen; seither
/// fuehrt nur noch ein Code hinein, und diese Tests gehen damit denselben
/// Weg wie jeder Client. An dem, was sie pruefen, aendert das nichts: eine
/// Einladung anzulegen verteilt kein Ereignis, der Beitritt also weiter
/// genau `GuildCreate` an den Beitretenden und `MemberAdd` an die Gilde.
///
/// Zwei Aufrufe fuer einen Beitritt, und das ist kein Umweg, den man sich
/// sparen koennte: eine Einladung je Beitritt haelt die Tests
/// unabhaengig — ein geteilter Code mit begrenzten Verwendungen waere
/// gemeinsamer Zustand zwischen ihnen.
async fn beitreten(w: &Welt, gilde_id: &str, inhaber: &str, beitreter: &str) {
    let (status, einladung) = w
        .post(
            &format!("/api/v1/guilds/{gilde_id}/invites"),
            Some(inhaber),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{einladung}");
    let code = einladung["code"].as_str().unwrap();

    let (status, mitglied) = w
        .post(
            &format!("/api/v1/invites/{code}"),
            Some(beitreter),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{mitglied}");
}

#[tokio::test]
async fn zwei_clients_unterhalten_sich() {
    let w = welt().await;
    let a = w.nutzer("kraehe").await;
    let b = w.nutzer("dohle").await;

    // a legt Gilde und Kanal an, b tritt bei — alles ueber REST, bevor
    // irgendein Socket steht.
    let (gilde_id, kanal_id) = gilde_mit_kanal(&w, &a).await;
    beitreten(&w, &gilde_id, &a, &b).await;

    // Beide verbinden sich. READY nennt die Gilde — das ist der Punkt, an
    // dem guild_ids nicht mehr leer ist.
    let (mut sa, ready_a) = w.verbinden(&a).await;
    let (mut sb, ready_b) = w.verbinden(&b).await;
    let gilde_roh: u64 = gilde_id.parse().unwrap();
    assert_eq!(ready_a.guild_ids, vec![gilde_roh]);
    assert_eq!(ready_b.guild_ids, vec![gilde_roh]);
    assert_ne!(ready_a.session_id, ready_b.session_id);

    // a schreibt.
    let (status, geschrieben) = w
        .post(
            &format!("/api/v1/channels/{kanal_id}/messages"),
            Some(&a),
            json!({"content": "hallo?", "nonce": "a-1"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{geschrieben}");

    // Beide bekommen sie — auch der Absender. Das ist Absicht: der Client
    // fuehrt seine optimistische Kopie ueber die `nonce` zusammen, und ein
    // Sonderfall "nicht an den Absender" waere genau die Art Abweichung, an
    // der zweite Geraete desselben Nutzers leer bleiben.
    for (socket, wer) in [(&mut sa, "a"), (&mut sb, "b")] {
        let (seq, m) = message(socket).await;
        assert_eq!(seq, 2, "erstes DISPATCH nach READY ({wer})");
        assert_eq!(m.content, "hallo?", "{wer}");
        assert_eq!(m.nonce, "a-1", "{wer}");
        assert_eq!(m.channel_id.to_string(), kanal_id, "{wer}");
        assert_eq!(m.guild_id, gilde_roh, "{wer}");
        assert_eq!(
            m.id,
            geschrieben["id"].as_str().unwrap().parse::<u64>().unwrap()
        );
        assert_eq!(m.kind(), v1::MessageKind::Default, "{wer}");
    }

    // b antwortet, und a sieht es. Damit ist die Unterhaltung in beide
    // Richtungen belegt.
    let (status, _) = w
        .post(
            &format!("/api/v1/channels/{kanal_id}/messages"),
            Some(&b),
            json!({"content": "ja, da!"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);

    for socket in [&mut sa, &mut sb] {
        let (seq, m) = message(socket).await;
        assert_eq!(seq, 3, "die Sequenz zaehlt je Verbindung weiter");
        assert_eq!(m.content, "ja, da!");
        assert!(m.nonce.is_empty(), "ohne Kennung bleibt das Feld leer");
    }
}

/// Ein 1:1-Kanal zwischen zwei Nutzern, ueber die REST-Pfade.
///
/// Mit der Freundschaft davor, weil ein Kanal ohne Server sie voraussetzt.
async fn direktnachricht(w: &Welt, a: &str, b: &str, b_name: &str) -> String {
    let (status, body) = w
        .post(
            "/api/v1/users/@me/relationships",
            Some(a),
            json!({"username": b_name}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let a_id = w.eigene_id(a).await;
    let (status, body) = w
        .put(&format!("/api/v1/users/@me/relationships/{a_id}"), b)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let b_id = w.eigene_id(b).await;
    let (status, kanal) = w
        .post(
            "/api/v1/users/@me/channels",
            Some(a),
            json!({"recipient_id": b_id}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{kanal}");
    kanal["id"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn eine_direktnachricht_erreicht_beide_ohne_eine_zeile_im_gateway() {
    // Das Abnahmekriterium der Direktnachrichten, und zwar ueber echte
    // WebSockets: eine Nachricht in einem Kanal **ohne Server** erreicht
    // jeden Teilnehmer, den Verfasser eingeschlossen.
    //
    // Dass im Gateway dafuer keine Zeile hinzukam, steht nicht nur im
    // Kommentar, sondern hier: `READY.guild_ids` ist **leer** — diese
    // Sockets abonnieren keine einzige Gilde. Was sie haben, ist das
    // persoenliche Subject `user.<id>`, dem das Gateway bei `IDENTIFY`
    // schon folgte, bevor es Direktnachrichten gab. Kaeme die Nachricht
    // ueber ein Gilden-Subject, bekaeme sie hier niemand.
    let w = welt().await;
    let a = w.nutzer("kraehe").await;
    let b = w.nutzer("dohle").await;
    let fremd = w.nutzer("fremdling").await;
    let kanal_id = direktnachricht(&w, &a, &b, "dohle").await;

    let (mut sa, ready_a) = w.verbinden(&a).await;
    let (mut sb, ready_b) = w.verbinden(&b).await;
    let (mut sf, ready_f) = w.verbinden(&fremd).await;
    for (ready, wer) in [(&ready_a, "a"), (&ready_b, "b"), (&ready_f, "fremd")] {
        assert!(
            ready.guild_ids.is_empty(),
            "kein Server im Spiel ({wer}): {:?}",
            ready.guild_ids,
        );
    }

    let (status, geschrieben) = w
        .post(
            &format!("/api/v1/channels/{kanal_id}/messages"),
            Some(&a),
            json!({"content": "nur fuer dich", "nonce": "a-1"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{geschrieben}");

    for (socket, wer) in [(&mut sa, "a"), (&mut sb, "b")] {
        let (seq, m) = message(socket).await;
        assert_eq!(seq, 2, "erstes DISPATCH nach READY ({wer})");
        assert_eq!(m.content, "nur fuer dich", "{wer}");
        assert_eq!(m.channel_id.to_string(), kanal_id, "{wer}");
        // 0 heisst auf dem Draht "kein Server". Und das ist die Falle, auf
        // die der ganze Schritt achtet: waere daraus unterwegs eine
        // Server-ID geworden, laege die Nachricht im Subject
        // `guild.0.channel.<id>`.
        assert_eq!(m.guild_id, 0, "{wer}");
    }

    // Und wer nicht teilnimmt, bekommt nichts — ohne Gilde, ohne
    // Mitgliedschaft und ohne irgendeine Pruefung im Gateway: sein Subject
    // ist ein anderes.
    nichts_anliegend(&mut sf).await;

    // Die Antwort zurueck, damit die Unterhaltung in beide Richtungen
    // belegt ist.
    let (status, _) = w
        .post(
            &format!("/api/v1/channels/{kanal_id}/messages"),
            Some(&b),
            json!({"content": "angekommen"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    for (socket, wer) in [(&mut sa, "a"), (&mut sb, "b")] {
        let (seq, m) = message(socket).await;
        assert_eq!(seq, 3, "die Sequenz zaehlt je Verbindung weiter ({wer})");
        assert_eq!(m.content, "angekommen", "{wer}");
    }
    nichts_anliegend(&mut sf).await;
}

#[tokio::test]
async fn ein_neuer_dm_kanal_erreicht_seine_teilnehmer() {
    // Das Gegenstueck zu `ein_neuer_kanal_erreicht_die_mitglieder`, nur
    // ohne Server: `DmChannelCreate` traegt den ganzen Kanal samt
    // Teilnehmern, damit der Client ihn ohne REST-Runde anzeigen kann. Ein
    // eigenes Feld (50) und nicht `channel_create` (9) — ein Client, der
    // nicht verzweigt, wuerde ihn sonst unter einem Server mit der ID 0
    // einsortieren.
    let w = welt().await;
    let a = w.nutzer("kraehe").await;
    let b = w.nutzer("dohle").await;

    // Erst befreunden, dann verbinden, dann den Kanal anlegen: so liegt
    // das Ereignis hinter den Abonnements und nicht davor.
    let (status, body) = w
        .post(
            "/api/v1/users/@me/relationships",
            Some(&a),
            json!({"username": "dohle"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let a_id = w.eigene_id(&a).await;
    let b_id = w.eigene_id(&b).await;
    let (status, body) = w
        .put(&format!("/api/v1/users/@me/relationships/{a_id}"), &b)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (mut sa, _) = w.verbinden(&a).await;
    let (mut sb, _) = w.verbinden(&b).await;

    let (status, kanal) = w
        .post(
            "/api/v1/users/@me/channels",
            Some(&a),
            json!({"recipient_id": b_id}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{kanal}");
    let kanal_roh: u64 = kanal["id"].as_str().unwrap().parse().unwrap();

    // Beide erfahren davon, auch der Anlegende: seine anderen Geraete
    // sollen den Kanal auch sehen.
    for (socket, wer) in [(&mut sa, "a"), (&mut sb, "b")] {
        let (_, e) = dispatch(socket).await;
        let v1::dispatch::Event::DmChannelCreate(c) = e else {
            panic!("kein DM_CHANNEL_CREATE ({wer}): {e:?}");
        };
        assert_eq!(c.id, kanal_roh, "{wer}");
        assert_eq!(c.guild_id, 0, "kein Server ({wer})");
        assert_eq!(c.kind(), v1::ChannelKind::Dm, "{wer}");
        let mut teilnehmer = c.recipient_ids.clone();
        teilnehmer.sort_unstable();
        let mut erwartet = vec![a_id.parse::<u64>().unwrap(), b_id.parse().unwrap()];
        erwartet.sort_unstable();
        assert_eq!(teilnehmer, erwartet, "{wer}");
    }

    // Ein zweiter Aufruf ist idempotent und schickt darum nichts.
    let (status, noch_mal) = w
        .post(
            "/api/v1/users/@me/channels",
            Some(&b),
            json!({"recipient_id": a_id}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{noch_mal}");
    assert_eq!(
        noch_mal["id"].as_str().unwrap().parse::<u64>().unwrap(),
        kanal_roh
    );
    nichts_anliegend(&mut sa).await;
    nichts_anliegend(&mut sb).await;
}

#[tokio::test]
async fn wer_nicht_mitglied_ist_bekommt_nichts() {
    let w = welt().await;
    let a = w.nutzer("kraehe").await;
    let fremd = w.nutzer("fremdling").await;
    let (_, kanal_id) = gilde_mit_kanal(&w, &a).await;

    let (mut sa, _) = w.verbinden(&a).await;
    let (mut sf, ready) = w.verbinden(&fremd).await;
    assert!(ready.guild_ids.is_empty(), "ohne Gilde ist die Liste leer");

    w.post(
        &format!("/api/v1/channels/{kanal_id}/messages"),
        Some(&a),
        json!({"content": "geheim"}),
    )
    .await;

    // a bekommt sie, der Fremde nicht.
    let (_, m) = message(&mut sa).await;
    assert_eq!(m.content, "geheim");
    nichts_anliegend(&mut sf).await;
}

#[tokio::test]
async fn wer_waehrend_der_verbindung_beitritt_sieht_die_gilde_sofort() {
    // Ohne GUILD_CREATE bliebe der Filter der Verbindung auf dem Stand des
    // IDENTIFY, und b saehe in dieser Gilde nichts bis zum naechsten
    // Verbinden. Das waere der Fehler, den niemand im Test bemerkt, weil
    // jeder Test erst beitritt und dann verbindet.
    let w = welt().await;
    let a = w.nutzer("kraehe").await;
    let b = w.nutzer("dohle").await;
    let (gilde_id, kanal_id) = gilde_mit_kanal(&w, &a).await;

    let (mut sb, ready) = w.verbinden(&b).await;
    assert!(ready.guild_ids.is_empty());

    beitreten(&w, &gilde_id, &a, &b).await;

    let (seq, e) = dispatch(&mut sb).await;
    assert_eq!(seq, 2);
    let v1::dispatch::Event::GuildCreate(g) = e else {
        panic!("kein GUILD_CREATE: {e:?}");
    };
    assert_eq!(g.id.to_string(), gilde_id);
    assert_eq!(g.name, "Die Kraehen");

    // Und ab jetzt zaehlt die Gilde fuer diese Verbindung.
    w.post(
        &format!("/api/v1/channels/{kanal_id}/messages"),
        Some(&a),
        json!({"content": "willkommen"}),
    )
    .await;
    let (seq, m) = message(&mut sb).await;
    assert_eq!(seq, 3);
    assert_eq!(m.content, "willkommen");
}

#[tokio::test]
async fn wer_waehrend_der_verbindung_geht_verliert_die_gilde_sofort() {
    // Das Gegenstueck zum Beitritt, und die schaerfere Haelfte: ohne das
    // Raeumen bliebe der Filter der Verbindung auf dem Stand des IDENTIFY,
    // und b bekaeme bis zum naechsten Verbinden weiter jede Nachricht eines
    // Servers, in dem er nicht mehr ist. Das ist der Fehler, den kein Test
    // bemerkt, der nur das Beitreten prueft.
    let w = welt().await;
    let a = w.nutzer("kraehe").await;
    let b = w.nutzer("dohle").await;
    let (gilde_id, kanal_id) = gilde_mit_kanal(&w, &a).await;
    beitreten(&w, &gilde_id, &a, &b).await;
    let b_id = w.eigene_id(&b).await;

    let (mut sa, _) = w.verbinden(&a).await;
    let (mut sb, ready) = w.verbinden(&b).await;
    assert_eq!(ready.guild_ids.len(), 1);

    let (status, _) = w
        .mit(
            "DELETE",
            &format!("/api/v1/guilds/{gilde_id}/members/@me"),
            Some(&b),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    // Der Betroffene erfaehrt es — und **einmal**, obwohl der Dienst das
    // Ereignis an zwei Empfaengerkreise verteilt: an die Gilde fuer die
    // Mitgliederliste und an ihn selbst, weil er die Gilde in diesem
    // Augenblick nicht mehr hoert. Fuer eine Verbindung, die beide
    // Lieferungen sieht, ist das dieselbe Nachricht.
    let (_, e) = dispatch(&mut sb).await;
    let v1::dispatch::Event::MemberRemove(weg) = e else {
        panic!("kein MEMBER_REMOVE: {e:?}");
    };
    assert_eq!(weg.guild_id.to_string(), gilde_id);
    assert_eq!(weg.user_id.to_string(), b_id);
    nichts_anliegend(&mut sb).await;

    // Und die Gilde ist fuer ihn weg: eine Nachricht darin erreicht ihn
    // nicht mehr. Geprueft wird beides — dass bei b nichts ankommt **und**
    // dass bei a etwas ankommt; ein Test, der nur das Erste prueft, wird
    // auch von einem Gateway gruen, das gar nichts mehr zustellt.
    let (_, e) = dispatch(&mut sa).await;
    assert!(
        matches!(e, v1::dispatch::Event::MemberRemove(_)),
        "die Gilde erfaehrt es auch: {e:?}"
    );
    w.post(
        &format!("/api/v1/channels/{kanal_id}/messages"),
        Some(&a),
        json!({"content": "unter uns"}),
    )
    .await;
    let (_, m) = message(&mut sa).await;
    assert_eq!(m.content, "unter uns");
    nichts_anliegend(&mut sb).await;
}

#[tokio::test]
async fn ein_neuer_kanal_erreicht_die_mitglieder() {
    let w = welt().await;
    let a = w.nutzer("kraehe").await;
    let b = w.nutzer("dohle").await;
    let (gilde_id, _) = gilde_mit_kanal(&w, &a).await;
    beitreten(&w, &gilde_id, &a, &b).await;

    let (mut sb, _) = w.verbinden(&b).await;
    let (status, kanal) = w
        .post(
            &format!("/api/v1/guilds/{gilde_id}/channels"),
            Some(&a),
            json!({"name": "neues-thema", "position": 3}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{kanal}");

    let (_, e) = dispatch(&mut sb).await;
    let v1::dispatch::Event::ChannelCreate(c) = e else {
        panic!("kein CHANNEL_CREATE: {e:?}");
    };
    assert_eq!(c.id.to_string(), kanal["id"].as_str().unwrap());
    assert_eq!(c.name, "neues-thema");
    assert_eq!(c.position, 3);
    assert_eq!(c.kind(), v1::ChannelKind::Text);
    assert_eq!(c.guild_id.to_string(), gilde_id);
}

// ── Der feine Filter: welche Kanaele darf diese Verbindung sehen? ──────────
//
// Ein Knoten abonniert `guild.<id>.>` und bekommt damit **jeden** Kanal
// eines Servers (03-gateway-protokoll.md §3.4). Ohne den Filter in
// `Sitzung::annehmen` stellte er auch die zu, die die REST-API demselben
// Nutzer verbirgt — und das waere die schlimmste Art Luecke: niemand sieht
// sie, bis jemand mitliest. Jeder Test hier prueft darum zweierlei, dass
// nichts ankommt **und** dass etwas ankommt; ein Test, der nur das Erste
// prueft, wird auch von einem Gateway gruen, das gar nichts zustellt.

/// Legt einen weiteren Kanal in dieser Gilde an.
async fn kanal(w: &Welt, token: &str, gilde_id: &str, name: &str) -> String {
    let (status, kanal) = w
        .post(
            &format!("/api/v1/guilds/{gilde_id}/channels"),
            Some(token),
            json!({"name": name}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{kanal}");
    kanal["id"].as_str().unwrap().to_owned()
}

/// Setzt die Ueberschreibung fuer `@everyone` in diesem Kanal.
///
/// Das Ziel ist die Gilden-ID, und das ist kein Trick: die Standardrolle hat
/// `id == guild_id`. Darum braucht kein Test hier einen Aufruf, um sie zu
/// finden.
async fn ueberschreiben(
    w: &Welt,
    token: &str,
    kanal_id: &str,
    gilde_id: &str,
    allow: Permissions,
    deny: Permissions,
) {
    let (status, body) = w
        .mit(
            "PUT",
            &format!("/api/v1/channels/{kanal_id}/permissions/{gilde_id}"),
            Some(token),
            json!({
                "kind": "role",
                "allow": allow.bits().to_string(),
                "deny": deny.bits().to_string(),
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// Schreibt eine Nachricht in diesen Kanal.
async fn schreiben(w: &Welt, token: &str, kanal_id: &str, text: &str) {
    let (status, body) = w
        .post(
            &format!("/api/v1/channels/{kanal_id}/messages"),
            Some(token),
            json!({"content": text}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// Eine Gilde mit einem offenen und einem fuer `@everyone` verborgenen
/// Kanal; `b` ist Mitglied, `a` ist Inhaber.
///
/// Verborgen wird **vor** dem Verbinden: so liegt kein
/// `CHANNEL_OVERWRITES_UPDATE` mehr im Strom, und jeder Test, der eins
/// erwartet, erzeugt es selbst.
async fn welt_mit_verborgenem_kanal() -> (Welt, String, String, String, String, String) {
    let w = welt().await;
    let a = w.nutzer("kraehe").await;
    let b = w.nutzer("dohle").await;
    let (gilde_id, offen) = gilde_mit_kanal(&w, &a).await;
    let verborgen = kanal(&w, &a, &gilde_id, "verborgen").await;
    beitreten(&w, &gilde_id, &a, &b).await;
    ueberschreiben(
        &w,
        &a,
        &verborgen,
        &gilde_id,
        Permissions::NONE,
        Permissions::VIEW_CHANNEL,
    )
    .await;
    (w, a, b, gilde_id, offen, verborgen)
}

#[tokio::test]
async fn ein_verborgener_kanal_bleibt_verborgen_ein_offener_nicht() {
    let (w, a, b, _gilde, offen, verborgen) = welt_mit_verborgenem_kanal().await;
    let (mut sb, _) = w.verbinden(&b).await;

    // Erst die verborgene. Dass danach die offene ankommt, ist der Beweis,
    // dass hier gefiltert und nicht geschwiegen wird — und dass die
    // Sequenznummer der offenen 2 ist, dass die verworfene keine bekam: ein
    // Filter, der hochzaehlt und dann verwirft, risse ein Loch in die
    // Zaehlung, und `gap_within` liesse jedes Fortsetzen scheitern.
    schreiben(&w, &a, &verborgen, "nicht fuer dich").await;
    schreiben(&w, &a, &offen, "fuer alle").await;

    let (seq, m) = message(&mut sb).await;
    assert_eq!(m.content, "fuer alle");
    assert_eq!(m.channel_id.to_string(), offen);
    assert_eq!(
        seq, 2,
        "die verworfene Lieferung hat keine Nummer verbraucht"
    );
    nichts_anliegend(&mut sb).await;
}

#[tokio::test]
async fn der_inhaber_bekommt_auch_aus_einem_kanal_mit_deny() {
    // Der Inhaber umgeht die Auswertung vollstaendig, auch ein `deny` auf
    // `@everyone` — sonst sperrte er sich mit einer falschen
    // Ueberschreibung aus seinem eigenen Server aus, und niemand koennte
    // ihn wieder hereinlassen. Dass der Gateway-Filter dieselbe Rechnung
    // benutzt wie die REST-API, ist genau hier zu sehen.
    let (w, a, _b, _gilde, _offen, verborgen) = welt_mit_verborgenem_kanal().await;
    let (mut sa, _) = w.verbinden(&a).await;

    schreiben(&w, &a, &verborgen, "nur fuer mich").await;
    let (_, m) = message(&mut sa).await;
    assert_eq!(m.content, "nur fuer mich");
    assert_eq!(m.channel_id.to_string(), verborgen);
}

#[tokio::test]
async fn ein_neuer_kanal_bleibt_verborgen_wenn_niemand_ihn_sehen_darf() {
    // `CHANNEL_CREATE` ist selbst die Auskunft, die verborgen bleiben soll:
    // Name und ID eines Kanals. Verborgen wird hier ueber die Rechte von
    // `@everyone` und nicht ueber eine Ueberschreibung, weil ein Kanal im
    // Augenblick seiner Entstehung noch keine hat.
    let w = welt().await;
    let a = w.nutzer("kraehe").await;
    let b = w.nutzer("dohle").await;
    let (gilde_id, _) = gilde_mit_kanal(&w, &a).await;
    beitreten(&w, &gilde_id, &a, &b).await;

    let (mut sb, _) = w.verbinden(&b).await;
    let (mut sa, _) = w.verbinden(&a).await;

    let (status, body) = w
        .mit(
            "PATCH",
            &format!("/api/v1/guilds/{gilde_id}/roles/{gilde_id}"),
            Some(&a),
            json!({
                "permissions": Permissions::EVERYONE_DEFAULT
                    .difference(Permissions::VIEW_CHANNEL)
                    .bits()
                    .to_string(),
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Das Rollenereignis selbst geht durch — der Client muss Rollen
    // anzeigen koennen.
    let (_, e) = dispatch(&mut sb).await;
    assert!(
        matches!(e, v1::dispatch::Event::RoleUpdate(_)),
        "kein ROLE_UPDATE: {e:?}"
    );

    let neu = kanal(&w, &a, &gilde_id, "neues-thema").await;
    // Der Inhaber sieht ihn; b nicht.
    let (_, e) = dispatch(&mut sa).await;
    let v1::dispatch::Event::RoleUpdate(_) = e else {
        panic!("kein ROLE_UPDATE beim Inhaber: {e:?}");
    };
    let (_, e) = dispatch(&mut sa).await;
    let v1::dispatch::Event::ChannelCreate(c) = e else {
        panic!("kein CHANNEL_CREATE beim Inhaber: {e:?}");
    };
    assert_eq!(c.id.to_string(), neu);
    nichts_anliegend(&mut sb).await;
}

#[tokio::test]
async fn ein_neuer_kanal_erreicht_auch_eine_warme_sitzung() {
    // Der Fall, den die gepruefte Sichtbarkeit beinahe verschluckt haette:
    // die Menge der sichtbaren Kanaele liegt in der Sitzung und wird beim
    // ersten Inhalt geladen. Ein Kanal, der **danach** entsteht, steht in
    // dieser Menge nicht -- gepruefft wie eine Nachricht waere sein
    // `CHANNEL_CREATE` damit bei jedem Socket weggefallen, der in diesem
    // Server schon etwas gesehen hat. Kein Leck, aber eine Kanalliste, die
    // erst beim Neuladen stimmt.
    let w = welt().await;
    let a = w.nutzer("kraehe").await;
    let b = w.nutzer("dohle").await;
    let (gilde_id, offen) = gilde_mit_kanal(&w, &a).await;
    beitreten(&w, &gilde_id, &a, &b).await;

    let (mut sb, _) = w.verbinden(&b).await;

    // Erst Inhalt: danach ist die Menge geladen und warm.
    schreiben(&w, &a, &offen, "hallo").await;
    let (_, m) = message(&mut sb).await;
    assert_eq!(m.content, "hallo");

    // Und nun ein Kanal, den diese Menge nicht kennen kann.
    let neu = kanal(&w, &a, &gilde_id, "neues-thema").await;
    let (_, e) = dispatch(&mut sb).await;
    let v1::dispatch::Event::ChannelCreate(c) = e else {
        panic!("kein CHANNEL_CREATE in der warmen Sitzung: {e:?}");
    };
    assert_eq!(c.id.to_string(), neu);

    // Und er ist jetzt auch benutzbar: die Menge wurde mit der Pruefung neu
    // gerechnet und nicht nur fuer dieses eine Ereignis.
    schreiben(&w, &a, &neu, "erste Zeile").await;
    let (_, m) = message(&mut sb).await;
    assert_eq!(m.content, "erste Zeile");
}

#[tokio::test]
async fn eine_freigabe_laesst_die_naechste_nachricht_durch() {
    // Der Beweis fuer die Invalidierung in der einen Richtung: die Menge der
    // sichtbaren Kanaele liegt in der Sitzung, und ohne das
    // `CHANNEL_OVERWRITES_UPDATE` wegzuwerfen bliebe sie auf dem Stand, den
    // sie beim ersten Inhalt hatte.
    let (w, a, b, gilde_id, _offen, verborgen) = welt_mit_verborgenem_kanal().await;
    let (mut sb, _) = w.verbinden(&b).await;

    schreiben(&w, &a, &verborgen, "noch nicht").await;
    nichts_anliegend(&mut sb).await;

    // Freigeben: die Ueberschreibung faellt weg.
    let (status, _) = w
        .mit(
            "DELETE",
            &format!("/api/v1/channels/{verborgen}/permissions/{gilde_id}?kind=role"),
            Some(&a),
            Value::Null,
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (_, e) = dispatch(&mut sb).await;
    assert!(
        matches!(e, v1::dispatch::Event::ChannelOverwritesUpdate(_)),
        "kein CHANNEL_OVERWRITES_UPDATE: {e:?}"
    );

    schreiben(&w, &a, &verborgen, "jetzt schon").await;
    let (_, m) = message(&mut sb).await;
    assert_eq!(m.content, "jetzt schon");
}

#[tokio::test]
async fn ein_verbergen_haelt_die_naechste_nachricht_zurueck() {
    // Die andere Richtung, und die wichtigere: hier wird eine Menge
    // entwertet, die schon geladen **war**. Ohne Invalidierung behielte diese
    // Verbindung ein Recht, das ihr genommen wurde — fuer die ganze Dauer des
    // Sockets, und niemand saehe es. Das ist der Grund, aus dem die
    // Invalidierung ueber Verursachung laeuft und nicht ueber eine Uhr: eine
    // TTL baut dieses Fenster erst ein.
    let (w, a, b, gilde_id, offen, _verborgen) = welt_mit_verborgenem_kanal().await;
    let (mut sb, _) = w.verbinden(&b).await;

    // Erst eine Nachricht, damit die Menge geladen ist und `offen` darin
    // steht. Ohne diesen Schritt pruefte der Test nur, dass faul geladen
    // wird.
    schreiben(&w, &a, &offen, "noch offen").await;
    let (_, m) = message(&mut sb).await;
    assert_eq!(m.content, "noch offen");

    ueberschreiben(
        &w,
        &a,
        &offen,
        &gilde_id,
        Permissions::NONE,
        Permissions::VIEW_CHANNEL,
    )
    .await;
    let (_, e) = dispatch(&mut sb).await;
    assert!(
        matches!(e, v1::dispatch::Event::ChannelOverwritesUpdate(_)),
        "kein CHANNEL_OVERWRITES_UPDATE: {e:?}"
    );

    schreiben(&w, &a, &offen, "ab jetzt nicht mehr").await;
    nichts_anliegend(&mut sb).await;
}

#[tokio::test]
async fn ein_rollenereignis_geht_auch_an_wen_den_kanal_nicht_sieht() {
    // Entwertende Ereignisse gehen **durch**: ein Client, der Rollen
    // anzeigt, braucht sie, und keines davon traegt Kanalinhalt. Dass das
    // Durchlassen den Kanal nicht mit aufmacht, prueft der zweite Teil.
    let (w, a, b, gilde_id, _offen, verborgen) = welt_mit_verborgenem_kanal().await;
    let (mut sb, _) = w.verbinden(&b).await;

    let (status, rolle) = w
        .post(
            &format!("/api/v1/guilds/{gilde_id}/roles"),
            Some(&a),
            json!({"name": "Aufsicht"}),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{rolle}");

    let (seq, e) = dispatch(&mut sb).await;
    assert_eq!(seq, 2);
    let v1::dispatch::Event::RoleCreate(r) = e else {
        panic!("kein ROLE_CREATE: {e:?}");
    };
    assert_eq!(r.id.to_string(), rolle["id"].as_str().unwrap());
    assert_eq!(r.name, "Aufsicht");

    schreiben(&w, &a, &verborgen, "trotzdem nicht").await;
    nichts_anliegend(&mut sb).await;
}

#[tokio::test]
async fn zwei_geraete_desselben_nutzers_bekommen_beide() {
    // Das ist der Grund, warum der Empfaengerkreis Gilde und Nutzer kennt und
    // nicht Verbindung: wer auf dem Rechner schreibt, soll es auf dem Telefon
    // sehen.
    let w = welt().await;
    let a = w.nutzer("kraehe").await;
    let (_, kanal_id) = gilde_mit_kanal(&w, &a).await;

    // Zweimal anmelden heisst zwei Sitzungen und zwei Token.
    let a2 = {
        let (status, body) = w
            .post(
                "/api/v1/auth/login",
                None,
                json!({"identifier": "kraehe", "password": "korrekt pferd batterie"}),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        body["token"].as_str().unwrap().to_owned()
    };
    assert_ne!(a, a2);

    let (mut rechner, _) = w.verbinden(&a).await;
    let (mut telefon, _) = w.verbinden(&a2).await;

    w.post(
        &format!("/api/v1/channels/{kanal_id}/messages"),
        Some(&a),
        json!({"content": "vom Rechner"}),
    )
    .await;

    for socket in [&mut rechner, &mut telefon] {
        let (_, m) = message(socket).await;
        assert_eq!(m.content, "vom Rechner");
    }
}

#[tokio::test]
async fn herzschlaege_laufen_neben_dem_dispatch_weiter() {
    let w = welt().await;
    let a = w.nutzer("kraehe").await;
    let (_, kanal_id) = gilde_mit_kanal(&w, &a).await;
    let (mut socket, _) = w.verbinden(&a).await;

    // Ein Herzschlag zwischen zwei Nachrichten darf die Sequenz nicht
    // anfassen: sie zaehlt DISPATCH, nicht Rahmen.
    w.post(
        &format!("/api/v1/channels/{kanal_id}/messages"),
        Some(&a),
        json!({"content": "eins"}),
    )
    .await;
    let (seq, m) = message(&mut socket).await;
    assert_eq!((seq, m.content.as_str()), (2, "eins"));

    nichts_anliegend(&mut socket).await;

    w.post(
        &format!("/api/v1/channels/{kanal_id}/messages"),
        Some(&a),
        json!({"content": "zwei"}),
    )
    .await;
    let (seq, m) = message(&mut socket).await;
    assert_eq!((seq, m.content.as_str()), (3, "zwei"));
}

// ---------------------------------------------------------------------------
// Fortsetzen
// ---------------------------------------------------------------------------

impl Welt {
    /// Verbindet sich und liest das `HELLO`, ohne sich zu identifizieren.
    async fn begruessen(&self) -> Socket {
        let url = format!("{}?v=1&encoding=proto", self.ws_base);
        let (mut socket, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
        let hallo = frame(&mut socket).await;
        assert_eq!(hallo.op(), v1::Opcode::Hello);
        socket
    }
}

/// Erwartet ein `INVALID_SESSION` und danach das Schliessen.
///
/// Immer mit `resumable = false`: keiner der Gruende, ein Resume
/// abzulehnen, heilt von selbst, und ein zweiter Versuch mit derselben
/// Kennung waere nur eine weitere Runde.
async fn abgelehnt(socket: &mut Socket) {
    let f = frame(socket).await;
    assert_eq!(f.op(), v1::Opcode::InvalidSession, "{f:?}");
    let Some(v1::frame::Payload::InvalidSession(i)) = f.payload else {
        panic!("INVALID_SESSION ohne Nutzlast");
    };
    assert!(
        !i.resumable,
        "nicht erneut versuchen, sondern identifizieren"
    );
}

/// Erwartet das Schliessen mit einem bestimmten Code.
async fn geschlossen_mit(socket: &mut Socket, code: u16) {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .expect("Frist beim Lesen")
            .expect("Socket beendet")
            .expect("Socket-Fehler");
        match msg {
            WsMessage::Close(Some(c)) => {
                assert_eq!(u16::from(c.code), code, "Grund: {}", c.reason);
                return;
            }
            WsMessage::Ping(_) | WsMessage::Pong(_) => continue,
            other => panic!("erwartete das Schliessen, bekam {other:?}"),
        }
    }
}

#[tokio::test]
async fn eine_unterbrochene_verbindung_setzt_fort_und_zaehlt_weiter() {
    // Der Fall, den Resume wirklich abdeckt: der Server hat gesendet, beim
    // Client ist es nicht angekommen, und er weiss das, weil seine
    // Sequenz hinterherhaengt. Genau so verliert ein Mobilfunkwechsel
    // Rahmen — geschrieben in den Socket, nie gelesen.
    let w = welt().await;
    let a = w.nutzer("kraehe").await;
    let b = w.nutzer("dohle").await;
    let (gilde_id, kanal_id) = gilde_mit_kanal(&w, &a).await;
    beitreten(&w, &gilde_id, &a, &b).await;

    let (mut sa, _) = w.verbinden(&a).await;
    let (mut sb, ready_b) = w.verbinden(&b).await;

    w.post(
        &format!("/api/v1/channels/{kanal_id}/messages"),
        Some(&a),
        json!({"content": "erste"}),
    )
    .await;
    // Beide lesen sie, damit der Test nicht an einer Frist haengt. Dass b
    // sie *gelesen* hat, ist fuer den Server nicht erkennbar — gleich tut
    // b, als waere sie nie angekommen, und das ist der Punkt.
    assert_eq!(message(&mut sa).await.0, 2);
    assert_eq!(message(&mut sb).await.0, 2);

    drop(sb);

    // Neue Verbindung, altes Sitzungsgedaechtnis: Stand 1, also fehlt 2.
    let mut sb = w.begruessen().await;
    send(&mut sb, &resume_frame(&b, &ready_b.session_id, 1)).await;

    let (seq, m) = message(&mut sb).await;
    assert_eq!(seq, 2, "der fehlende Rahmen, mit seiner alten Nummer");
    assert_eq!(m.content, "erste");
    // Und nichts darueber hinaus: kein zweites READY, keine Dublette.
    nichts_anliegend(&mut sb).await;

    // Die Zaehlung laeuft weiter, wo sie war — nicht wieder bei 2.
    w.post(
        &format!("/api/v1/channels/{kanal_id}/messages"),
        Some(&a),
        json!({"content": "zweite"}),
    )
    .await;
    let (seq, m) = message(&mut sb).await;
    assert_eq!(seq, 3, "die fortgesetzte Sitzung zaehlt weiter");
    assert_eq!(m.content, "zweite");
}

#[tokio::test]
async fn wer_nichts_verpasst_hat_bekommt_beim_fortsetzen_nichts() {
    let w = welt().await;
    let a = w.nutzer("kraehe").await;
    let (_, ready) = w.verbinden(&a).await;

    let mut s = w.begruessen().await;
    send(&mut s, &resume_frame(&a, &ready.session_id, 1)).await;
    nichts_anliegend(&mut s).await;
}

#[tokio::test]
async fn resume_auf_eine_fremde_sitzung_wird_abgelehnt() {
    // Die Sitzungskennung steht in READY und ist kein Geheimnis. Ohne
    // Besitzpruefung koennte jeder mit einem gueltigen Token eine fremde
    // Sitzung fortsetzen und deren Ereignisse mitlesen. In der
    // Protokollbeschreibung steht diese Pruefung nicht — deshalb steht sie
    // hier im Test.
    let w = welt().await;
    let a = w.nutzer("kraehe").await;
    let b = w.nutzer("dohle").await;
    let (_sa, ready_a) = w.verbinden(&a).await;

    let mut sb = w.begruessen().await;
    send(&mut sb, &resume_frame(&b, &ready_a.session_id, 1)).await;
    abgelehnt(&mut sb).await;
}

#[tokio::test]
async fn resume_auf_eine_unbekannte_sitzung_wird_abgelehnt() {
    let w = welt().await;
    let a = w.nutzer("kraehe").await;

    for kennung in ["7", "keine-zahl", ""] {
        let mut s = w.begruessen().await;
        send(&mut s, &resume_frame(&a, kennung, 1)).await;
        abgelehnt(&mut s).await;
    }
}

#[tokio::test]
async fn ein_falsches_token_beim_fortsetzen_wird_abgelehnt() {
    let w = welt().await;
    let a = w.nutzer("kraehe").await;
    let (_sa, ready) = w.verbinden(&a).await;

    let mut s = w.begruessen().await;
    send(&mut s, &resume_frame("unsinn", &ready.session_id, 1)).await;
    // Hier kein INVALID_SESSION: nicht die Sitzung ist das Problem,
    // sondern das Token. Der Client soll sich nicht neu identifizieren,
    // sondern neu anmelden — und dafuer gibt es einen eigenen Code.
    geschlossen_mit(&mut s, 4004).await;
}

#[tokio::test]
async fn wer_zu_weit_zurueck_liegt_bekommt_invalid_session() {
    // Der Puffer haelt zwei Rahmen. Nach drei Nachrichten ist der Stand 1
    // nicht mehr erreichbar, und ein READY, das die Luecke verschweigt,
    // waere schlimmer als ein ehrliches Neuanmelden.
    let w = welt_mit_puffer(2).await;
    let a = w.nutzer("kraehe").await;
    let (_, kanal_id) = gilde_mit_kanal(&w, &a).await;
    let (mut sa, ready) = w.verbinden(&a).await;

    for n in 1..=3 {
        w.post(
            &format!("/api/v1/channels/{kanal_id}/messages"),
            Some(&a),
            json!({"content": format!("nummer {n}")}),
        )
        .await;
        assert_eq!(message(&mut sa).await.0, n + 1);
    }

    let mut s = w.begruessen().await;
    send(&mut s, &resume_frame(&a, &ready.session_id, 1)).await;
    abgelehnt(&mut s).await;
}

// ---------------------------------------------------------------------------
// Die Sitzung ueberlebt den Socket
// ---------------------------------------------------------------------------

impl Welt {
    /// Wartet, bis der Nachklang den Rahmen `seq` abgelegt hat.
    ///
    /// Ohne dieses Warten waere jeder Nachklang-Test ein Rennen: ein
    /// `RESUME` nimmt das Schreibrecht mit, und ein Nachklang, der noch
    /// nicht abgelegt hat, kommt danach nicht mehr dazu. Der Test wuerde
    /// dann gelegentlich gruen sein, ohne geprueft zu haben, was er prueft.
    async fn abgelegt(&self, session: &str, seq: u64) {
        let id = Snowflake::from_raw(session.parse().expect("Kennung"));
        let frist = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(Replay::Frames(f)) = self.puffer.replay(id, seq - 1).await {
                if f.first().map(|(s, _)| *s) == Some(seq) {
                    return;
                }
            }
            assert!(
                tokio::time::Instant::now() < frist,
                "Rahmen {seq} nicht im Puffer von {session}",
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

#[tokio::test]
async fn was_in_der_unterbrechung_entsteht_wird_nachgespielt() {
    // Der eigentliche Zweck des Nachklangs. Ohne ihn liesse sich nur
    // nachspielen, was der Server schon geschrieben hatte — hier entsteht
    // die Nachricht erst, *nachdem* der Socket weg ist.
    let w = welt().await;
    let a = w.nutzer("kraehe").await;
    let b = w.nutzer("dohle").await;
    let (gilde_id, kanal_id) = gilde_mit_kanal(&w, &a).await;
    beitreten(&w, &gilde_id, &a, &b).await;

    let (mut sa, _) = w.verbinden(&a).await;
    let (sb, ready_b) = w.verbinden(&b).await;

    // Socket weg, Sitzung bleibt.
    drop(sb);

    w.post(
        &format!("/api/v1/channels/{kanal_id}/messages"),
        Some(&a),
        json!({"content": "waehrend b weg war"}),
    )
    .await;
    assert_eq!(message(&mut sa).await.0, 2, "a bekommt sie sofort");
    w.abgelegt(&ready_b.session_id, 2).await;

    // Jetzt fortsetzen. b war beim Stand 1 und hat die Nachricht nie
    // gesehen — sie kommt aus dem Nachklang.
    let mut sb = w.begruessen().await;
    send(&mut sb, &resume_frame(&b, &ready_b.session_id, 1)).await;
    let (seq, m) = message(&mut sb).await;
    assert_eq!(seq, 2);
    assert_eq!(m.content, "waehrend b weg war");
    nichts_anliegend(&mut sb).await;

    // Und es laeuft weiter, als waere nichts gewesen.
    w.post(
        &format!("/api/v1/channels/{kanal_id}/messages"),
        Some(&a),
        json!({"content": "danach"}),
    )
    .await;
    let (seq, m) = message(&mut sb).await;
    assert_eq!(seq, 3);
    assert_eq!(m.content, "danach");
}

#[tokio::test]
async fn der_nachklang_endet_mit_dem_fenster_und_wirft_weg() {
    // Das Ende des Nachklangs muss das Ende der Sitzung sein. Lebte der
    // Puffer laenger als sein Schreiber, gelaenge ein Fortsetzen danach
    // und unterschlueg alles, was in der Zwischenzeit entstand — bei
    // lueckenlosen Nummern, also unsichtbar.
    let w = welt_mit(1000, Duration::from_millis(300)).await;
    let a = w.nutzer("kraehe").await;
    let (socket, ready) = w.verbinden(&a).await;
    let id = Snowflake::from_raw(ready.session_id.parse().unwrap());

    drop(socket);
    let frist = tokio::time::Instant::now() + Duration::from_secs(5);
    while w.puffer.replay(id, 0).await.unwrap() != Replay::Impossible {
        assert!(
            tokio::time::Instant::now() < frist,
            "Sitzung nach dem Fenster nicht verworfen",
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let mut s = w.begruessen().await;
    send(&mut s, &resume_frame(&a, &ready.session_id, 1)).await;
    abgelehnt(&mut s).await;
}

#[tokio::test]
async fn eine_uebernahme_schliesst_die_alte_verbindung() {
    // Zwei Sockets mit derselben Sitzungskennung wuerden unabhaengig
    // weiterzaehlen. Der alte muss das merken, und zwar *bevor* er einen
    // Rahmen mit einer Nummer sendet, die beim neuen schon anders belegt
    // ist — darum wird abgelegt, bevor gesendet wird.
    let w = welt().await;
    let a = w.nutzer("kraehe").await;
    let (_, kanal_id) = gilde_mit_kanal(&w, &a).await;
    let (mut alt, ready) = w.verbinden(&a).await;

    let mut neu = w.begruessen().await;
    send(&mut neu, &resume_frame(&a, &ready.session_id, 1)).await;
    nichts_anliegend(&mut neu).await;

    w.post(
        &format!("/api/v1/channels/{kanal_id}/messages"),
        Some(&a),
        json!({"content": "an die neue"}),
    )
    .await;

    // Die neue fuehrt die Sitzung.
    let (seq, m) = message(&mut neu).await;
    assert_eq!(seq, 2);
    assert_eq!(m.content, "an die neue");
    // Die alte wird geschlossen, ohne den Rahmen bekommen zu haben.
    geschlossen_mit(&mut alt, 4012).await;

    // Und die Sitzung gehoert weiter der neuen. Das ist nicht
    // selbstverstaendlich: die abgeloeste Verbindung durchlaeuft denselben
    // Ausklang wie jede andere, und wuerde sie dabei wegwerfen, waere die
    // Sitzung der *lebenden* Verbindung zerstoert. Genau so war es, und
    // gezeigt hat es kein Test, sondern ein Blick in die Schluessel von
    // Redis nach einem Lauf gegen den echten Dienst.
    //
    // Geprueft wird ueber eine Schonfrist und nicht einmalig: der
    // Schliessrahmen geht *vor* dem Ausklang hinaus, ein einzelner Blick
    // direkt danach waere also auch mit dem Fehler oft gruen gewesen.
    let id = Snowflake::from_raw(ready.session_id.parse().unwrap());
    let frist = tokio::time::Instant::now() + Duration::from_millis(200);
    while tokio::time::Instant::now() < frist {
        assert!(
            matches!(w.puffer.replay(id, 1).await.unwrap(), Replay::Frames(f) if f.len() == 1),
            "die abgeloeste Verbindung hat die Sitzung der neuen weggeworfen",
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    drop(neu);
    let mut dritte = w.begruessen().await;
    send(&mut dritte, &resume_frame(&a, &ready.session_id, 2)).await;
    nichts_anliegend(&mut dritte).await;
}

#[tokio::test]
async fn zweimal_fortsetzen_laesst_den_ersten_versuch_zurueck() {
    // Derselbe Mechanismus, nur ohne lebenden Vorgaenger: zwei
    // Fortsetzungsversuche nacheinander, der zweite gewinnt.
    let w = welt().await;
    let a = w.nutzer("kraehe").await;
    let (_, kanal_id) = gilde_mit_kanal(&w, &a).await;
    let (erste, ready) = w.verbinden(&a).await;
    drop(erste);

    let mut zweite = w.begruessen().await;
    send(&mut zweite, &resume_frame(&a, &ready.session_id, 1)).await;
    nichts_anliegend(&mut zweite).await;

    let mut dritte = w.begruessen().await;
    send(&mut dritte, &resume_frame(&a, &ready.session_id, 1)).await;
    nichts_anliegend(&mut dritte).await;

    w.post(
        &format!("/api/v1/channels/{kanal_id}/messages"),
        Some(&a),
        json!({"content": "an die letzte"}),
    )
    .await;
    assert_eq!(message(&mut dritte).await.0, 2);
    geschlossen_mit(&mut zweite, 4012).await;
}
