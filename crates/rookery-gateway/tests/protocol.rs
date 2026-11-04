//! Die Protokolllogik ohne Socket.

use prost::Message as _;
use rookery_gateway::protocol::{self, close_code, Closing, VERSION};
use rookery_gateway::Params;
use rookery_id::Snowflake;
use rookery_proto::v1;

fn params(v: Option<u32>, encoding: Option<&str>, compress: Option<&str>) -> Params {
    Params {
        v,
        encoding: encoding.map(str::to_owned),
        compress: compress.map(str::to_owned),
    }
}

#[test]
fn fehlende_parameter_nehmen_die_standardwerte() {
    assert!(params(None, None, None).check().is_ok());
    assert!(params(Some(VERSION), Some("proto"), None).check().is_ok());
    assert!(params(None, None, Some("none")).check().is_ok());
    assert!(params(None, None, Some("")).check().is_ok());
}

#[test]
fn abgelehnte_parameter_nennen_das_feld() {
    for (p, feld) in [
        (params(Some(0), None, None), "v"),
        (params(Some(2), None, None), "v"),
        (params(None, Some("json"), None), "encoding"),
        (params(None, Some("msgpack"), None), "encoding"),
        (params(None, Some("PROTO"), None), "encoding"),
        (params(None, None, Some("zstd")), "compress"),
        (params(None, None, Some("zlib")), "compress"),
    ] {
        let err = p.check().unwrap_err();
        assert_eq!(err.to_proto().field, feld, "{p:?}");
        assert_eq!(err.status().as_u16(), 400, "{p:?}");
    }
}

#[test]
fn json_und_zstd_sagen_warum() {
    // Beide sind im Protokoll vorgesehen. Ein Client, der sie anfragt, soll
    // nicht raten muessen, ob er sich vertippt hat.
    let err = params(None, Some("json"), None).check().unwrap_err();
    assert!(err.to_string().contains("noch nicht gebaut"), "{err}");

    let err = params(None, None, Some("zstd")).check().unwrap_err();
    assert!(err.to_string().contains("noch nicht gebaut"), "{err}");
}

#[test]
fn hello_traegt_intervall_und_knoten() {
    let f = protocol::hello(41_000, "gw-3");
    assert_eq!(f.op(), v1::Opcode::Hello);
    assert_eq!(f.seq, 0);
    let Some(v1::frame::Payload::Hello(h)) = f.payload else {
        panic!("keine Nutzlast");
    };
    assert_eq!(h.heartbeat_interval_ms, 41_000);
    assert_eq!(h.node, "gw-3");
}

#[test]
fn ready_nennt_die_sitzung_als_string() {
    let session = Snowflake::from_parts(1_767_225_600_000, 3, 1).unwrap();
    let user = Snowflake::from_parts(1_767_225_600_000, 3, 2).unwrap();
    let gilde = Snowflake::from_parts(1_767_225_600_000, 3, 3).unwrap();
    let f = protocol::ready(session, user, &[gilde], 120);

    let Some(v1::frame::Payload::Ready(r)) = f.payload else {
        panic!("keine Nutzlast");
    };
    // session_id ist eine Zeichenkette, user_id ein fixed64 — so steht es im
    // Schema, und der Client gibt die Zeichenkette unveraendert zurueck.
    assert_eq!(r.session_id, session.to_string());
    assert_eq!(r.user_id, user.raw());
    assert_eq!(r.resume_window_s, 120);
    // Die Gilden sind rohe fixed64, nicht Dezimalstrings: das ist Protobuf
    // und nicht JSON.
    assert_eq!(r.guild_ids, vec![gilde.raw()]);
    assert_eq!(f.seq, protocol::READY_SEQ);
}

#[test]
fn dispatch_zaehlt_die_sequenz_und_traegt_die_nachricht() {
    let message = rookery_chat::Message {
        id: Snowflake::from_parts(1_767_225_600_000, 3, 7).unwrap(),
        channel_id: Snowflake::from_parts(1_767_225_600_000, 3, 8).unwrap(),
        guild_id: Some(Snowflake::from_parts(1_767_225_600_000, 3, 9).unwrap()),
        author_id: Snowflake::from_parts(1_767_225_600_000, 3, 10).unwrap(),
        content: "hallo".to_owned(),
        nonce: "abc".to_owned(),
        mentions: Vec::new(),
        pinned: false,
        attachments: Vec::new(),
    };
    let f = protocol::dispatch(
        7,
        rookery_bus::dispatch(&rookery_chat::Event::MessageCreate(message.clone())),
    );

    assert_eq!(f.op(), v1::Opcode::Dispatch);
    assert_eq!(f.seq, 7);
    let Some(v1::frame::Payload::Dispatch(d)) = f.payload else {
        panic!("keine Nutzlast");
    };
    let Some(v1::dispatch::Event::MessageCreate(m)) = d.event else {
        panic!("kein MESSAGE_CREATE");
    };
    assert_eq!(m.id, message.id.raw());
    assert_eq!(m.channel_id, message.channel_id.raw());
    // `unwrap` statt einer Fallunterscheidung: der Test setzt die Gilde
    // selbst, und 0 auf dem Draht hiesse hier „kein Server" — das soll kein
    // gleichwertiger Ausgang sein.
    assert_eq!(m.guild_id, message.guild_id.unwrap().raw());
    assert_eq!(m.author_id, message.author_id.raw());
    assert_eq!(m.content, "hallo");
    assert_eq!(m.nonce, "abc");
    assert_eq!(m.kind(), v1::MessageKind::Default);
    // Was der Dienst noch nicht fuellt, bleibt leer und wird nicht geraten.
    assert_eq!(m.edited_at_ms, 0);
    assert!(m.attachments.is_empty());
    assert!(m.reactions.is_empty());
}

#[test]
fn rahmen_ueberleben_den_umweg_ueber_die_leitung() {
    let f = protocol::hello(41_000, "gw-3");
    let zurueck = protocol::decode(&protocol::encode(&f)).unwrap();
    assert_eq!(zurueck, f);
}

#[test]
fn muell_ergibt_einen_dekodierfehler() {
    // Feldnummer 1 mit Drahttyp 7, den Protobuf nicht kennt.
    let err = protocol::decode(&[0x0f, 0xff, 0xff]).unwrap_err();
    assert_eq!(err.code, close_code::DECODE_ERROR);
    // Eine abgeschnittene Laengenangabe.
    assert!(protocol::decode(&[0x52, 0x40]).is_err());
}

#[test]
fn leere_bytes_sind_ein_gueltiger_leerer_rahmen() {
    // Protobuf kennt keine Pflichtfelder; ein leerer Rahmen ist DISPATCH
    // ohne Nutzlast. Der Zustandsautomat weist ihn ab, nicht der Dekodierer.
    let f = protocol::decode(&[]).unwrap();
    assert_eq!(f.op(), v1::Opcode::Dispatch);
    assert!(f.payload.is_none());
}

#[test]
fn unbekannter_opcode_bleibt_lesbar() {
    // Ein Client einer neueren Version schickt vielleicht Opcode 99. Prost
    // behaelt die Zahl, und `op()` faellt auf den Standardwert zurueck.
    let roh = v1::Frame {
        op: 99,
        seq: 0,
        payload: None,
    }
    .encode_to_vec();
    let f = protocol::decode(&roh).unwrap();
    assert_eq!(f.op, 99);
    assert_eq!(f.op(), v1::Opcode::Dispatch);
}

#[test]
fn zu_langer_schliessgrund_wird_gekappt() {
    // Das WebSocket-Protokoll erlaubt 123 Bytes; ein laengerer Grund macht
    // den Schliessrahmen ungueltig, und dann sieht der Client gar keinen.
    let c = Closing::new(close_code::UNKNOWN_ERROR, "x".repeat(500));
    assert_eq!(c.reason.len(), 123);
    assert!(c.reason.ends_with("..."));

    let kurz = Closing::new(1000, "fertig");
    assert_eq!(kurz.reason, "fertig");
}

#[test]
fn schliesscodes_liegen_im_anwendungsbereich() {
    for code in [
        close_code::UNKNOWN_ERROR,
        close_code::UNKNOWN_OPCODE,
        close_code::DECODE_ERROR,
        close_code::NOT_AUTHENTICATED,
        close_code::AUTHENTICATION_FAILED,
        close_code::ALREADY_AUTHENTICATED,
        close_code::SESSION_TIMED_OUT,
        close_code::INVALID_VERSION,
    ] {
        assert!((4000..5000).contains(&code), "{code}");
    }
}
