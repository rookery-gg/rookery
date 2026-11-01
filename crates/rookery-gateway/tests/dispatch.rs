//! Das Abnahmekriterium dieser Stufe: **zwei angemeldete Clients unterhalten
//! sich ueber das Gateway.**
//!
//! Geschrieben wird ueber die REST-API, gelesen ueber echte WebSockets auf
//! einem echten Port — denn genau dort sitzen die Fehler, die ein Test gegen
//! den Router allein nicht findet.
//!
//! Was hier **nicht** geprueft wird und auch nicht geprueft werden kann:
//! Auslieferung ueber mehr als einen Knoten. Die Verteilung liegt im
//! Arbeitsspeicher dieses Prozesses; zwei Knoten brauchen NATS, siehe
//! `rookery_chat::events`.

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
use rookery_chat::store::{MemoryChannelStore, MemoryGuildStore, MemoryMessageStore};
use rookery_chat::{Chat, LocalEvents};
use rookery_gateway::GatewayState;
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
}

async fn welt() -> Welt {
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

    // Derselbe Gildenspeicher fuer Dienst und Gateway, dieselbe Verteilung
    // fuer Schreibpfad und Sockets. Genau diese beiden Zeiger sind der Grund,
    // warum API und Gateway heute noch in einem Prozess laufen muessen.
    let guilds = Arc::new(MemoryGuildStore::new());
    let events = LocalEvents::new();
    let chat = Arc::new(Chat::new(
        Arc::clone(&guilds) as _,
        Arc::new(MemoryChannelStore::new()),
        Arc::new(MemoryMessageStore::new()),
        auth.ids_shared(),
        events.clone(),
    ));

    let api = rookery_api::router(rookery_api::AppState::new(Arc::clone(&auth), chat));
    let gateway = rookery_gateway::router(GatewayState::new(
        auth,
        guilds,
        events,
        BEAT,
        Duration::from_secs(120),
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
        let mut req = Request::builder()
            .method("POST")
            .uri(pfad)
            .header("content-type", "application/json");
        if let Some(t) = token {
            req = req.header("authorization", format!("Bearer {t}"));
        }
        self.anfrage(req.body(Body::from(body.to_string())).unwrap())
            .await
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

#[tokio::test]
async fn zwei_clients_unterhalten_sich() {
    let w = welt().await;
    let a = w.nutzer("kraehe").await;
    let b = w.nutzer("dohle").await;

    // a legt Gilde und Kanal an, b tritt bei — alles ueber REST, bevor
    // irgendein Socket steht.
    let (gilde_id, kanal_id) = gilde_mit_kanal(&w, &a).await;
    let (status, _) = w
        .post(
            &format!("/api/v1/guilds/{gilde_id}/members/@me"),
            Some(&b),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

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

    let (status, _) = w
        .post(
            &format!("/api/v1/guilds/{gilde_id}/members/@me"),
            Some(&b),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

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
async fn ein_neuer_kanal_erreicht_die_mitglieder() {
    let w = welt().await;
    let a = w.nutzer("kraehe").await;
    let b = w.nutzer("dohle").await;
    let (gilde_id, _) = gilde_mit_kanal(&w, &a).await;
    w.post(
        &format!("/api/v1/guilds/{gilde_id}/members/@me"),
        Some(&b),
        json!({}),
    )
    .await;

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
