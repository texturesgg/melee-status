//! Clean-room MEP-2 Section 7 conformance tests: NDJSON vectors, forward
//! compatibility, 16 KiB cap, loopback enforcement, throttling,
//! live StatusServer <-> StatusClient transport roundtrips, and C-API FFI.

use melee_status::{
    CharacterRef, Descriptor, Error, EventMessage, HostInfo, LobbyInfo, MAX_CUSTOM_NAME_BYTES, MAX_CUSTOM_TOPICS,
    MAX_LINE_BYTES, MatchEndReason, MatchState, Message, OnlineState, PROTOCOL_VERSION, PlayerKind, PlayerState,
    StageRef, StateMessage, StatusTracker, Transport, decode_line, encode_line, parse_push_env, validate_custom_name,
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

#[test]
fn custom_name_validation_enforces_mep2_section_5_7() {
    // Valid x.* names.
    assert!(validate_custom_name("x.a").is_ok());
    assert!(validate_custom_name("x.tgg.combo").is_ok());
    assert!(validate_custom_name("x.vendor-1.sub_topic:v2").is_ok());
    let max_valid = format!("x.{}", "a".repeat(MAX_CUSTOM_NAME_BYTES - 2));
    assert_eq!(max_valid.len(), MAX_CUSTOM_NAME_BYTES);
    assert!(validate_custom_name(&max_valid).is_ok());

    // Core topics/events must never be spoofable via custom helpers.
    for core in [
        "session",
        "online",
        "match",
        "replay",
        "match_ended",
        "replay_saved",
        "restarting",
    ] {
        assert!(matches!(validate_custom_name(core), Err(Error::Protocol(_))));
    }

    // Invalid prefixes, whitespace, control chars, non-ASCII, empty, or >128 bytes.
    let too_long = format!("x.{}", "a".repeat(MAX_CUSTOM_NAME_BYTES - 1));
    for bad in [
        "",
        "x",
        "x.",
        "X.foo",
        "y.foo",
        "x.foo bar",
        "x.foo\tbar",
        "x.foo\nbar",
        "x.foo\x7f",
        "x.café",
        too_long.as_str(),
    ] {
        assert!(
            matches!(validate_custom_name(bad), Err(Error::Protocol(_))),
            "expected `{bad:?}` to be rejected"
        );
    }
}

#[test]
fn tracker_custom_state_bounds_and_dedup() {
    let mut tracker = StatusTracker::new(
        "inst-custom",
        101,
        HostInfo {
            name: "test-host".into(),
            version: "0.2.2".into(),
        },
    );

    // Reject core topic spoof.
    assert!(matches!(
        tracker.set_custom_state("session", Some(serde_json::json!({"activity": "spoof"}))),
        Err(Error::Protocol(_))
    ));

    // Reject >16 KiB line.
    let huge = serde_json::json!({"blob": "z".repeat(MAX_LINE_BYTES)});
    assert!(matches!(
        tracker.set_custom_state("x.test.big", Some(huge)),
        Err(Error::LineTooLong { .. })
    ));
    assert!(tracker.custom_states().is_empty());

    // Fill up to MAX_CUSTOM_TOPICS (64).
    for i in 0..MAX_CUSTOM_TOPICS {
        let topic = format!("x.test.topic_{i:02}");
        let msg = tracker
            .set_custom_state(&topic, Some(serde_json::json!({"idx": i})))
            .unwrap();
        assert!(msg.is_some());
    }
    assert_eq!(tracker.custom_states().len(), MAX_CUSTOM_TOPICS);

    // 65th distinct topic fails closed.
    assert!(matches!(
        tracker.set_custom_state("x.test.overflow", Some(serde_json::json!({"ok": false}))),
        Err(Error::Protocol(_))
    ));

    // Updating an existing topic still succeeds; identical update deduplicates.
    assert!(
        tracker
            .set_custom_state("x.test.topic_00", Some(serde_json::json!({"idx": 999})))
            .unwrap()
            .is_some()
    );
    assert!(
        tracker
            .set_custom_state("x.test.topic_00", Some(serde_json::json!({"idx": 999})))
            .unwrap()
            .is_none()
    );

    // Clearing frees a slot so a new topic can be added.
    let cleared = tracker.set_custom_state("x.test.topic_00", None).unwrap();
    assert_eq!(
        cleared,
        Some(Message::State(StateMessage::Unknown {
            topic: "x.test.topic_00".into(),
            data: serde_json::Value::Null,
        }))
    );
    assert!(tracker.set_custom_state("x.test.topic_00", None).unwrap().is_none());
    assert!(
        tracker
            .set_custom_state("x.test.replacement", Some(serde_json::json!({"ok": true})))
            .unwrap()
            .is_some()
    );
}

#[cfg(feature = "transport")]
#[test]
fn server_custom_state_replay_clear_and_events() {
    use std::time::Duration;

    use melee_status::{StatusClient, StatusServer, discover_instances_in};

    let dir = tempfile::tempdir().unwrap();
    let host = HostInfo {
        name: "custom-host".into(),
        version: "0.2.2".into(),
    };
    let mut server = StatusServer::bind_in(dir.path(), host).unwrap();

    // Non-x.* names are rejected on both state and events.
    assert!(matches!(
        server.set_custom_state("match", Some(serde_json::json!({}))),
        Err(Error::Protocol(_))
    ));
    assert!(matches!(
        server.emit_custom_event("match_ended", serde_json::json!({})),
        Err(Error::Protocol(_))
    ));

    // Set a custom topic BEFORE observer 1 connects to verify initial replay-on-connect.
    server
        .set_custom_state("x.tgg.mod_hud", Some(serde_json::json!({"combo": 7, "active": true})))
        .unwrap();

    let found = discover_instances_in(dir.path()).unwrap();
    let mut client1 = StatusClient::connect(&found[0]).unwrap();
    client1.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    server.poll(1000);

    // Expect hello + 4 core topics + 1 replayed custom topic.
    assert!(matches!(client1.next_message().unwrap().unwrap(), Message::Hello(_)));
    for _ in 0..4 {
        assert!(matches!(client1.next_message().unwrap().unwrap(), Message::State(_)));
    }
    assert_eq!(
        client1.next_message().unwrap().unwrap(),
        Message::State(StateMessage::Unknown {
            topic: "x.tgg.mod_hud".into(),
            data: serde_json::json!({"combo": 7, "active": true}),
        })
    );

    // Emit a custom event and verify live delivery.
    server
        .emit_custom_event("x.tgg.goal_scored", serde_json::json!({"port": 1, "points": 3}))
        .unwrap();
    server.poll(1016);
    assert_eq!(
        client1.next_message().unwrap().unwrap(),
        Message::Event(EventMessage::Unknown {
            name: "x.tgg.goal_scored".into(),
            data: serde_json::json!({"port": 1, "points": 3}),
        })
    );

    // Clear the custom topic and verify live `data: null` broadcast.
    server.set_custom_state("x.tgg.mod_hud", None).unwrap();
    server.poll(1032);
    assert_eq!(
        client1.next_message().unwrap().unwrap(),
        Message::State(StateMessage::Unknown {
            topic: "x.tgg.mod_hud".into(),
            data: serde_json::Value::Null,
        })
    );

    // Observer 2 connecting AFTER clear must NOT receive the cleared custom topic,
    // only hello + 4 core topics, followed by any subsequent event.
    let mut client2 = StatusClient::connect(&found[0]).unwrap();
    client2.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    server.poll(1048);
    server.emit_custom_event("x.tgg.ping", serde_json::json!({})).unwrap();
    server.poll(1064);

    assert!(matches!(client2.next_message().unwrap().unwrap(), Message::Hello(_)));
    for _ in 0..4 {
        assert!(matches!(client2.next_message().unwrap().unwrap(), Message::State(_)));
    }
    assert_eq!(
        client2.next_message().unwrap().unwrap(),
        Message::Event(EventMessage::Unknown {
            name: "x.tgg.ping".into(),
            data: serde_json::json!({}),
        })
    );
}

#[cfg(feature = "c-api")]
#[test]
fn c_api_custom_state_and_event_ffi_roundtrip() {
    use std::ffi::CString;
    use std::ptr;
    use std::time::Duration;

    use melee_status::ffi::{server_bind, server_emit_custom, server_free, server_poll, server_set_custom};
    use melee_status::{StatusClient, discover_instances_in};

    let dir = tempfile::tempdir().unwrap();
    let host = CString::new("ffi-custom-host").unwrap();
    let ver = CString::new("0.2.2").unwrap();
    let dir_c = CString::new(dir.path().to_str().unwrap()).unwrap();

    let srv = unsafe { server_bind(host.as_ptr(), ver.as_ptr(), dir_c.as_ptr()) };
    assert!(!srv.is_null());

    let bad_topic = CString::new("session").unwrap();
    let bad_event = CString::new("match_ended").unwrap();
    let good_topic = CString::new("x.tgg.training").unwrap();
    let good_event = CString::new("x.tgg.reset").unwrap();
    let good_json = CString::new(r#"{"savestate":2}"#).unwrap();
    let bad_json = CString::new("{not-json").unwrap();
    let empty_cstr = CString::new("").unwrap();
    let huge_json = CString::new(format!(r#"{{"pad":"{}"}}"#, "a".repeat(MAX_LINE_BYTES))).unwrap();

    unsafe {
        // Rejection paths return -1.
        assert_eq!(
            server_set_custom(ptr::null_mut(), good_topic.as_ptr(), good_json.as_ptr()),
            -1
        );
        assert_eq!(server_set_custom(srv, ptr::null(), good_json.as_ptr()), -1);
        assert_eq!(server_set_custom(srv, bad_topic.as_ptr(), good_json.as_ptr()), -1);
        assert_eq!(server_set_custom(srv, good_topic.as_ptr(), bad_json.as_ptr()), -1);
        assert_eq!(server_set_custom(srv, good_topic.as_ptr(), huge_json.as_ptr()), -1);

        assert_eq!(
            server_emit_custom(ptr::null_mut(), good_event.as_ptr(), ptr::null()),
            -1
        );
        assert_eq!(server_emit_custom(srv, ptr::null(), ptr::null()), -1);
        assert_eq!(server_emit_custom(srv, bad_event.as_ptr(), good_json.as_ptr()), -1);
        assert_eq!(server_emit_custom(srv, good_event.as_ptr(), bad_json.as_ptr()), -1);
        assert_eq!(server_emit_custom(srv, good_event.as_ptr(), huge_json.as_ptr()), -1);

        // Set custom state before observer connects.
        assert_eq!(server_set_custom(srv, good_topic.as_ptr(), good_json.as_ptr()), 0);
    }

    let instances = discover_instances_in(dir.path()).unwrap();
    let mut client = StatusClient::connect(&instances[0]).unwrap();
    client.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    unsafe { server_poll(srv, 1000) };

    assert!(matches!(client.next_message().unwrap().unwrap(), Message::Hello(_)));
    for _ in 0..4 {
        assert!(matches!(client.next_message().unwrap().unwrap(), Message::State(_)));
    }
    assert_eq!(
        client.next_message().unwrap().unwrap(),
        Message::State(StateMessage::Unknown {
            topic: "x.tgg.training".into(),
            data: serde_json::json!({"savestate": 2}),
        })
    );

    // Emit custom event with NULL and "" -> both emit `{}`.
    unsafe {
        assert_eq!(server_emit_custom(srv, good_event.as_ptr(), ptr::null()), 0);
        assert_eq!(server_emit_custom(srv, good_event.as_ptr(), empty_cstr.as_ptr()), 0);
        assert_eq!(server_set_custom(srv, good_topic.as_ptr(), ptr::null()), 0);
        server_poll(srv, 1016);
        server_free(srv);
    }

    for _ in 0..2 {
        assert_eq!(
            client.next_message().unwrap().unwrap(),
            Message::Event(EventMessage::Unknown {
                name: "x.tgg.reset".into(),
                data: serde_json::json!({}),
            })
        );
    }
    assert_eq!(
        client.next_message().unwrap().unwrap(),
        Message::State(StateMessage::Unknown {
            topic: "x.tgg.training".into(),
            data: serde_json::Value::Null,
        })
    );
}
