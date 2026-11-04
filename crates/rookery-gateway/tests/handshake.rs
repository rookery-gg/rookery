//! Das Abnahmekriterium der ersten Stufe, von vorn bis hinten: ein Nutzer
//! registriert sich ueber die REST-API, meldet sich an, baut mit dem Token
//! einen echten WebSocket auf und bekommt `READY`.
//!
//! Der REST-Teil laeuft ueber `oneshot` ohne Netz, der Gateway-Teil ueber
//! einen echten Socket auf einem echten Port — denn genau dort sitzen die
//! Fehler, die ein Test gegen den Router allein nicht findet.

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
use rookery_chat::{Chat, Stores};
use rookery_gateway::{close_code, GatewayState};
use rookery_proto::v1;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tower::ServiceExt as _;

/// Kurz, damit der Fristtest nicht wartet.
const BEAT: Duration = Duration::from_millis(300);

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

struct Welt {
    api: Router,
    gateway: Router,
    ws_base: String,
}

async fn welt() -> Welt {
    let auth = Arc::new(
        Auth::new(
            Arc::new(MemoryUserStore::new()),
            Arc::new(MemorySessionStore::new()),
            SystemClock,
            Passwords::weak_for_tests(),
            3,
            Duration::from_secs(3600),
        )
        .unwrap(),
    );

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

    // Dieselbe lesende Haelfte, die der Dienst benutzt: der feine Filter des
    // Gateways rechnet damit nach derselben Rechnung wie `Chat::channels`.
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
        Arc::new(rookery_gateway::MemoryResumeBuffer::new(
            Duration::from_secs(120),
            1000,
        )),
        BEAT,
        Duration::from_secs(120),
        "test-knoten".to_owned(),
    ));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let serviert = gateway.clone();
    tokio::spawn(async move {
        axum::serve(listener, serviert).await.unwrap();
    });

    Welt {
        api,
        gateway,
        ws_base: format!("ws://{addr}/"),
    }
}

impl Welt {
    async fn post(
        &self,
        pfad: &str,
        koerper: serde_json::Value,
    ) -> (StatusCode, serde_json::Value) {
        let res = self
            .api
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(pfad)
                    .header("content-type", "application/json")
                    .body(Body::from(koerper.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
        (status, json)
    }

    /// Registriert einen Nutzer und gibt dessen Token zurueck.
    async fn token(&self) -> String {
        let (status, _) = self
            .post(
                "/api/v1/auth/register",
                serde_json::json!({
                    "username": "kraehe",
                    "email": "lk@example.com",
                    "password": "korrekt pferd batterie",
                }),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, body) = self
            .post(
                "/api/v1/auth/login",
                serde_json::json!({
                    "identifier": "kraehe",
                    "password": "korrekt pferd batterie",
                }),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        body["token"].as_str().unwrap().to_owned()
    }

    async fn connect(&self) -> Socket {
        let url = format!("{}?v=1&encoding=proto", self.ws_base);
        let (socket, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
        socket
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

/// Wartet auf das Schliessen und gibt den Code zurueck.
async fn close_code(socket: &mut Socket) -> u16 {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .expect("Frist beim Warten auf das Schliessen");
        match msg {
            Some(Ok(WsMessage::Close(Some(f)))) => return f.code.into(),
            Some(Ok(WsMessage::Close(None))) | None => panic!("ohne Grund geschlossen"),
            Some(Ok(_)) => continue,
            Some(Err(e)) => panic!("Socket-Fehler: {e}"),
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

#[tokio::test]
async fn registrieren_anmelden_und_ready_bekommen() {
    let w = welt().await;
    let token = w.token().await;
    let mut socket = w.connect().await;

    // HELLO kommt unaufgefordert und zuerst.
    let hallo = frame(&mut socket).await;
    assert_eq!(hallo.op(), v1::Opcode::Hello);
    let Some(v1::frame::Payload::Hello(h)) = hallo.payload else {
        panic!("HELLO ohne Nutzlast");
    };
    assert_eq!(h.heartbeat_interval_ms, 300);
    assert_eq!(h.node, "test-knoten");

    // IDENTIFY mit dem Token aus der REST-Anmeldung.
    send(&mut socket, &identify(&token)).await;

    let ready = frame(&mut socket).await;
    assert_eq!(ready.op(), v1::Opcode::Dispatch);
    assert_eq!(ready.seq, 1);
    let Some(v1::frame::Payload::Ready(r)) = ready.payload else {
        panic!("READY ohne Nutzlast");
    };
    assert!(!r.session_id.is_empty());
    assert_ne!(r.user_id, 0);
    assert_eq!(r.resume_window_s, 120);
    // Dieser Nutzer ist in keiner Gilde; dass READY sie nennt, sobald es
    // welche gibt, steht in tests/dispatch.rs.
    assert!(r.guild_ids.is_empty());
    // Ungelesen-Zaehler brauchen read_states, und die liegen laut
    // Datenmodell in ScyllaDB.
    assert!(r.read_states.is_empty());
}

#[tokio::test]
async fn herzschlag_wird_bestaetigt() {
    let w = welt().await;
    let token = w.token().await;
    let mut socket = w.connect().await;
    frame(&mut socket).await;
    send(&mut socket, &identify(&token)).await;
    frame(&mut socket).await;

    for _ in 0..3 {
        send(
            &mut socket,
            &v1::Frame {
                op: v1::Opcode::Heartbeat as i32,
                seq: 0,
                payload: Some(v1::frame::Payload::Heartbeat(v1::Heartbeat { seq: 1 })),
            },
        )
        .await;
        assert_eq!(frame(&mut socket).await.op(), v1::Opcode::HeartbeatAck);
    }
}

#[tokio::test]
async fn falsches_token_wird_abgewiesen() {
    let w = welt().await;
    let mut socket = w.connect().await;
    frame(&mut socket).await;
    send(
        &mut socket,
        &identify("rky_AAAAAAAAAAA.AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"),
    )
    .await;
    assert_eq!(
        close_code(&mut socket).await,
        close_code::AUTHENTICATION_FAILED
    );
}

#[tokio::test]
async fn ohne_identify_laeuft_die_frist_ab() {
    let w = welt().await;
    let mut socket = w.connect().await;
    frame(&mut socket).await;
    // Nichts senden. Ein Socket, der sich nie identifiziert, kostet trotzdem
    // einen Dateideskriptor.
    assert_eq!(close_code(&mut socket).await, close_code::SESSION_TIMED_OUT);
}

#[tokio::test]
async fn ohne_herzschlag_laeuft_die_frist_ab() {
    let w = welt().await;
    let token = w.token().await;
    let mut socket = w.connect().await;
    frame(&mut socket).await;
    send(&mut socket, &identify(&token)).await;
    frame(&mut socket).await;
    assert_eq!(close_code(&mut socket).await, close_code::SESSION_TIMED_OUT);
}

#[tokio::test]
async fn zweites_identify_schliesst() {
    let w = welt().await;
    let token = w.token().await;
    let mut socket = w.connect().await;
    frame(&mut socket).await;
    send(&mut socket, &identify(&token)).await;
    frame(&mut socket).await;
    send(&mut socket, &identify(&token)).await;
    assert_eq!(
        close_code(&mut socket).await,
        close_code::ALREADY_AUTHENTICATED
    );
}

#[tokio::test]
async fn resume_prueft_das_token_vor_der_sitzung() {
    // Die Reihenfolge ist keine Geschmacksfrage. Wuerde der Server erst
    // nachsehen, ob es die Sitzung gibt, koennte jeder ohne Anmeldung
    // Kennungen durchprobieren und an der Antwort ablesen, welche
    // existieren. Also erst anmelden, dann fragen, wem sie gehoert.
    //
    // Deshalb kommt hier auch kein INVALID_SESSION: das Token ist das
    // Problem. Was ein angemeldeter Client auf eine fremde oder zu alte
    // Sitzung bekommt, steht in `dispatch.rs` — dort gibt es echte Nutzer.
    let w = welt().await;
    let mut socket = w.connect().await;
    frame(&mut socket).await;
    send(
        &mut socket,
        &v1::Frame {
            op: v1::Opcode::Resume as i32,
            seq: 0,
            payload: Some(v1::frame::Payload::Resume(v1::Resume {
                token: "rky_x.y".to_owned(),
                session_id: "123".to_owned(),
                seq: 7,
            })),
        },
    )
    .await;

    assert_eq!(
        close_code(&mut socket).await,
        close_code::AUTHENTICATION_FAILED
    );
}

#[tokio::test]
async fn resume_ohne_nutzlast_ist_ein_decodefehler() {
    let w = welt().await;
    let mut socket = w.connect().await;
    frame(&mut socket).await;
    send(
        &mut socket,
        &v1::Frame {
            op: v1::Opcode::Resume as i32,
            seq: 0,
            payload: None,
        },
    )
    .await;
    assert_eq!(close_code(&mut socket).await, close_code::DECODE_ERROR);
}

#[tokio::test]
async fn erster_rahmen_muss_identify_sein() {
    let w = welt().await;
    let mut socket = w.connect().await;
    frame(&mut socket).await;
    send(
        &mut socket,
        &v1::Frame {
            op: v1::Opcode::Heartbeat as i32,
            seq: 0,
            payload: None,
        },
    )
    .await;
    assert_eq!(close_code(&mut socket).await, close_code::NOT_AUTHENTICATED);
}

#[tokio::test]
async fn textrahmen_und_muell_werden_abgelehnt() {
    let w = welt().await;

    let mut socket = w.connect().await;
    frame(&mut socket).await;
    socket.send(WsMessage::Text("{}".into())).await.unwrap();
    assert_eq!(close_code(&mut socket).await, close_code::DECODE_ERROR);

    let mut socket = w.connect().await;
    frame(&mut socket).await;
    // Feldnummer 1 mit Drahttyp 7, den es nicht gibt.
    socket
        .send(WsMessage::Binary(vec![0x0f, 0xff, 0xff]))
        .await
        .unwrap();
    assert_eq!(close_code(&mut socket).await, close_code::DECODE_ERROR);
}

#[tokio::test]
async fn serverseitige_opcodes_vom_client_sind_ein_fehler() {
    let w = welt().await;
    let token = w.token().await;
    let mut socket = w.connect().await;
    frame(&mut socket).await;
    send(&mut socket, &identify(&token)).await;
    frame(&mut socket).await;

    send(
        &mut socket,
        &v1::Frame {
            op: v1::Opcode::Hello as i32,
            seq: 0,
            payload: None,
        },
    )
    .await;
    assert_eq!(close_code(&mut socket).await, close_code::UNKNOWN_OPCODE);
}

#[tokio::test]
async fn unbrauchbare_parameter_werden_vor_dem_socket_abgelehnt() {
    // Ueber einen echten Port, nicht ueber `oneshot`: axum verlangt den
    // Upgrade-Zustand, den nur ein laufender hyper-Server in die Anfrage
    // legt. Ohne ihn scheitert schon der Extraktor mit 426, und die
    // Parameterpruefung im Handler kommt nie dran.
    let w = welt().await;

    for (query, feld) in [
        ("?v=2&encoding=proto", "v"),
        ("?v=1&encoding=json", "encoding"),
        ("?v=1&encoding=msgpack", "encoding"),
        ("?v=1&encoding=proto&compress=zstd", "compress"),
    ] {
        let url = format!("{}{query}", w.ws_base);
        let fehler = tokio_tungstenite::connect_async(&url)
            .await
            .expect_err(&format!("{query} haette abgelehnt werden muessen"));

        let tokio_tungstenite::tungstenite::Error::Http(res) = fehler else {
            panic!("{query}: unerwarteter Fehler: {fehler:?}");
        };
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(
            res.headers().get("content-type").unwrap(),
            "application/problem+json",
            "{query}",
        );

        let json: serde_json::Value =
            serde_json::from_slice(res.body().as_deref().unwrap()).unwrap();
        assert_eq!(
            json["type"], "urn:rookery:error:invalid-argument",
            "{query}"
        );
        assert_eq!(json["field"], feld, "{query}");
        assert_eq!(json["status"], 400, "{query}");
    }
}

#[tokio::test]
async fn parameter_sind_freiwillig() {
    // Ohne Angaben gelten v=1 und encoding=proto.
    let w = welt().await;
    for query in [
        "",
        "?v=1",
        "?encoding=proto",
        "?v=1&encoding=proto&compress=none",
    ] {
        let url = format!("{}{query}", w.ws_base);
        assert!(
            tokio_tungstenite::connect_async(&url).await.is_ok(),
            "{query:?} haette angenommen werden muessen",
        );
    }
}

#[tokio::test]
async fn gesundheitspfad_antwortet_ohne_socket() {
    let w = welt().await;
    let res = w
        .gateway
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
}
