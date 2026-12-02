//! Clean-room MEP-2 Section 7 conformance tests: NDJSON vectors, forward
//! compatibility, 16 KiB cap, loopback enforcement, throttling,
//! live StatusServer <-> StatusClient transport roundtrips, and C-API FFI.

use melee_status::{
    CharacterRef, Descriptor, Error, EventMessage, HostInfo, LobbyInfo, MAX_LINE_BYTES, MatchEndReason, MatchState,
    Message, OnlineState, PROTOCOL_VERSION, PlayerKind, PlayerState, StageRef, StateMessage, StatusTracker, Transport,
    decode_line, encode_line, parse_push_env,
};

#[test]
fn mep2_section_7_conformance_vectors() {
    // 1. hello
    let hello_line = r#"{"type":"hello","v":1,"instance_id":"9f2c8d1a-4b7e-4c11-9a2d-0123456789ab","pid":48120,"host":{"name":"example-host","version":"1.0.0"},"caps":["session","online","match","replay","events"]}"#;
    let msg = decode_line(hello_line).unwrap();
    assert!(matches!(&msg, Message::Hello(h) if h.v == 1 && h.pid == 48120 && h.host.name == "example-host"));
    assert_eq!(decode_line(&encode_line(&msg).unwrap()).unwrap(), msg);

    // 2. state (session)
    let session_line =
        r#"{"type":"state","topic":"session","data":{"activity":"match","profile":"competitive","replay_path":null}}"#;
    let msg = decode_line(session_line).unwrap();
    assert!(matches!(
        &msg,
        Message::State(StateMessage::Session(s)) if s.activity == "match" && s.profile.as_deref() == Some("competitive")
    ));

    // 3. state (match active)
    let match_line = r#"{"type":"state","topic":"match","data":{"stage":{"id":31,"slug":"battlefield","name":"Battlefield"},"match_kind":"stock","timer_secs":462,"time_limit_secs":480,"teams":false,"paused":false,"frame":1080,"players":[{"port":1,"kind":"human","character":{"id":2,"slug":"fox"},"costume":0,"stocks":4,"percent":34,"team":0,"tag":"P1","connect_code":null}]}}"#;
    let msg = decode_line(match_line).unwrap();
    match &msg {
        Message::State(StateMessage::Match(Some(m))) => {
            assert_eq!(m.stage, StageRef::from_id(31));
            assert_eq!(m.players[0].character, CharacterRef::from_id(2));
            assert_eq!(m.players[0].stocks, 4);
            assert_eq!(m.players[0].percent, 34);
        }
        other => panic!("unexpected: {other:?}"),
    }

    // 4. state (match cleared)
    let clear_line = r#"{"type":"state","topic":"match","data":null}"#;
    assert_eq!(
        decode_line(clear_line).unwrap(),
        Message::State(StateMessage::Match(None))
    );

    // 5. event (match_ended)
    let ended_line =
        r#"{"type":"event","name":"match_ended","data":{"match":null,"winners":[1],"end_reason":"stocks"}}"#;
    match decode_line(ended_line).unwrap() {
        Message::Event(EventMessage::MatchEnded(ev)) => {
            assert_eq!(ev.winners, vec![1]);
            assert_eq!(ev.end_reason, MatchEndReason::Stocks);
        }
        other => panic!("unexpected: {other:?}"),
    }

    // 6. Forward compatibility: unknown topic / type / fields never fail.
    let future_topic = r#"{"type":"state","topic":"future_topic","data":{"x":1},"extra_field":true}"#;
    assert!(matches!(
        decode_line(future_topic).unwrap(),
        Message::State(StateMessage::Unknown { topic, .. }) if topic == "future_topic"
    ));

    let future_msg = r#"{"type":"future_message","v":1}"#;
    assert!(matches!(
        decode_line(future_msg).unwrap(),
        Message::Unknown { msg_type, .. } if msg_type == "future_message"
    ));
}

#[test]
fn mep2_rejects_oversized_lines_bad_versions_and_non_loopback() {
    // 16 KiB limit
    let huge = format!("{{\"type\":\"future\",\"pad\":\"{}\"}}", "a".repeat(MAX_LINE_BYTES));
    assert!(matches!(decode_line(&huge), Err(Error::LineTooLong { .. })));

    // Unsupported hello version
    let bad_v = r#"{"type":"hello","v":2,"instance_id":"x","pid":1,"host":{"name":"h","version":"1"},"caps":[]}"#;
    assert!(matches!(decode_line(bad_v), Err(Error::Protocol(_))));

    // Non-loopback TCP descriptor rejected
    let bad_desc = Descriptor {
        v: PROTOCOL_VERSION,
        instance_id: "abc".into(),
        pid: 1,
        started_at_ms: 1,
        host: HostInfo {
            name: "test".into(),
            version: "1.0.0".into(),
        },
        transport: Transport {
            tcp: Some("192.168.1.50:9000".into()),
            ..Transport::default()
        },
    };
    assert!(matches!(bad_desc.validate(), Err(Error::NonLoopback(_))));

    // MELEE_STATUS_PUSH validation
    let push = parse_push_env("127.0.0.1:45123:secret-token").unwrap();
    assert_eq!(push.addr.port(), 45123);
    assert_eq!(push.token, "secret-token");
    assert!(matches!(
        parse_push_env("0.0.0.0:45123:tok"),
        Err(Error::NonLoopback(_))
    ));
    assert!(matches!(parse_push_env("127.0.0.1:45123:"), Err(Error::Protocol(_))));
}

#[test]
fn tracker_throttles_continuous_updates() {
    let mut tracker = StatusTracker::new(
        "inst-1",
        100,
        HostInfo {
            name: "test-host".into(),
            version: "0.2.0".into(),
        },
    );

    let online_msg = tracker
        .set_online(OnlineState {
            state: "lobby_waiting".into(),
            queue: None,
            search_ms: None,
            players: vec!["P1".into()],
            lobby: Some(LobbyInfo {
                host: "P1".into(),
                players: vec!["P1".into()],
                max: 4,
            }),
            reason: None,
        })
        .unwrap();
    match online_msg {
        Message::State(StateMessage::Online(o)) => {
            assert_eq!(o.lobby.unwrap().host, "P1");
        }
        other => panic!("unexpected: {other:?}"),
    }

    // Match start emits immediately.
    let mut m = MatchState {
        stage: StageRef::from_id(31),
        match_kind: "stock".into(),
        timer_secs: Some(480),
        time_limit_secs: Some(480),
        teams: false,
        paused: false,
        frame: Some(0),
        players: vec![PlayerState {
            port: 1,
            kind: PlayerKind::Human,
            character: CharacterRef::from_id(2),
            costume: 0,
            stocks: 4,
            percent: 0,
            team: 0,
            tag: None,
            connect_code: None,
        }],
    };
    assert!(tracker.set_match(Some(m.clone()), 1000).is_some());

    // Continuous percent change within 250 ms is coalesced (suppressed).
    m.players[0].percent = 12;
    assert!(tracker.set_match(Some(m.clone()), 1100).is_none());

    // Structural change (stock loss) emits immediately even within 250 ms!
    m.players[0].stocks = 3;
    assert!(tracker.set_match(Some(m.clone()), 1120).is_some());

    // Another percent change within 250 ms is coalesced until flush at +250 ms.
    m.players[0].percent = 24;
    assert!(tracker.set_match(Some(m.clone()), 1200).is_none());
    assert!(tracker.flush_throttled(1300).is_empty());
    let flushed = tracker.flush_throttled(1370);
    assert_eq!(flushed.len(), 1);
}

#[cfg(feature = "transport")]
#[test]
fn server_discovery_client_streaming_and_cleanup() {
    use std::time::Duration;

    use melee_status::{SessionState, StatusClient, StatusServer, discover_instances_in};

    let dir = tempfile::tempdir().unwrap();
    let host = HostInfo {
        name: "test-host".into(),
        version: "1.0.0".into(),
    };
    let mut server = StatusServer::bind_in(dir.path(), host).unwrap();

    let found = discover_instances_in(dir.path()).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].pid, std::process::id());

    let mut client = StatusClient::connect(&found[0]).unwrap();
    client.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    server.poll(1000);
    assert_eq!(server.observer_count(), 1);

    // Expect hello + 4 initial state topics.
    assert!(matches!(client.next_message().unwrap().unwrap(), Message::Hello(_)));
    assert!(matches!(
        client.next_message().unwrap().unwrap(),
        Message::State(StateMessage::Session(_))
    ));
    assert!(matches!(
        client.next_message().unwrap().unwrap(),
        Message::State(StateMessage::Online(_))
    ));
    assert!(matches!(
        client.next_message().unwrap().unwrap(),
        Message::State(StateMessage::Match(None))
    ));
    assert!(matches!(
        client.next_message().unwrap().unwrap(),
        Message::State(StateMessage::Replay(None))
    ));

    // Incremental update + one-shot event.
    server.set_session(SessionState {
        activity: "match".into(),
        profile: Some("competitive".into()),
        replay_path: None,
    });
    server.emit_event(EventMessage::Restarting).unwrap();
    server.poll(1016);

    assert!(matches!(
        client.next_message().unwrap().unwrap(),
        Message::State(StateMessage::Session(s)) if s.activity == "match"
    ));
    assert_eq!(
        client.next_message().unwrap().unwrap(),
        Message::Event(EventMessage::Restarting)
    );

    // Dropping the server removes its registry descriptor cleanly.
    drop(server);
    assert!(discover_instances_in(dir.path()).unwrap().is_empty());
}

#[cfg(feature = "c-api")]
#[test]
fn c_api_ffi_roundtrip_with_u8_flags() {
    use std::ffi::CString;
    use std::ptr;
    use std::time::Duration;

    use melee_status::ffi::{
        MeleeStatusMatch, MeleeStatusPlayer, server_bind, server_emit_match_ended, server_free, server_poll,
        server_set_match, server_set_session,
    };
    use melee_status::{StatusClient, discover_instances_in};

    let dir = tempfile::tempdir().unwrap();
    let host = CString::new("ffi-host").unwrap();
    let ver = CString::new("0.2.0").unwrap();
    let dir_c = CString::new(dir.path().to_str().unwrap()).unwrap();

    let srv = unsafe { server_bind(host.as_ptr(), ver.as_ptr(), dir_c.as_ptr()) };
    assert!(!srv.is_null());

    let act = CString::new("match").unwrap();
    let tag = CString::new("P1").unwrap();
    let kind = CString::new("stock").unwrap();
    let players = [MeleeStatusPlayer {
        port: 1,
        kind: 0,
        character_id: 2,
        costume: 0,
        stocks: 4,
        percent: 55,
        team: 0,
        character_slug: ptr::null(),
        tag: tag.as_ptr(),
        connect_code: ptr::null(),
    }];
    let m = MeleeStatusMatch {
        stage_id: 31,
        stage_slug: ptr::null(),
        stage_name: ptr::null(),
        match_kind: kind.as_ptr(),
        timer_secs: 450,
        time_limit_secs: 480,
        has_timer: 1,
        has_time_limit: 1,
        teams: 0,
        paused: 0,
        has_frame: 1,
        frame: 1800,
        players: players.as_ptr(),
        player_count: players.len(),
    };

    unsafe {
        server_set_session(srv, act.as_ptr(), ptr::null(), ptr::null());
        server_set_match(srv, &m, 1000);
    }

    let instances = discover_instances_in(dir.path()).unwrap();
    assert_eq!(instances.len(), 1);
    let mut client = StatusClient::connect(&instances[0]).unwrap();
    client.set_read_timeout(Some(Duration::from_secs(2))).unwrap();

    unsafe { server_poll(srv, 1016) };

    assert!(matches!(client.next_message().unwrap().unwrap(), Message::Hello(h) if h.host.name == "ffi-host"));
    let mut saw_match = false;
    for _ in 0..4 {
        if let Message::State(StateMessage::Match(Some(snap))) = client.next_message().unwrap().unwrap() {
            assert_eq!(snap.stage.slug, "battlefield");
            assert_eq!(snap.players[0].character.slug, "fox");
            assert_eq!(snap.players[0].percent, 55);
            saw_match = true;
        }
    }
    assert!(saw_match);

    let reason = CString::new("stocks").unwrap();
    let winners = [1u8];
    unsafe {
        server_emit_match_ended(srv, &m, winners.as_ptr(), winners.len(), reason.as_ptr());
        server_free(srv);
    }

    assert!(matches!(
        client.next_message().unwrap().unwrap(),
        Message::Event(EventMessage::MatchEnded(ev)) if ev.winners == vec![1]
    ));
}
