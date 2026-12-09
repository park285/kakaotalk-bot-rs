#[cfg(feature = "gateway")]
#[cfg(test)]
mod gateway_machine {
    use std::time::{Duration, UNIX_EPOCH};

    use kakaotalk_bot::event::Event;
    use kakaotalk_bot::gateway::{
        Action, CLOSE_AUTH_FAILED, CLOSE_INVALID_PAYLOAD, CLOSE_REPLACED, CLOSE_SERVER_RESTART,
        CLOSE_SESSION_TIMEOUT, GatewayError, HANDSHAKE_TIMEOUT, INITIAL_BACKOFF, MAX_BACKOFF,
        SessionState, Signal, StateMachine,
    };
    use kakaotalk_bot::model::BotToken;
    use serde_json::Value;

    fn frames_fixture() -> Value {
        serde_json::from_str(include_str!("../testdata/gateway_frames.json")).expect("fixture")
    }

    fn events_fixture() -> Value {
        serde_json::from_str(include_str!("../testdata/events.json")).expect("fixture")
    }

    fn make_machine(session: Option<SessionState>) -> StateMachine {
        StateMachine::new(BotToken::new("test-bot-token").expect("token"), session)
    }

    fn assert_identify_frame(actions: &[Action], expected: &Value) {
        assert!(!format!("{actions:?}").contains("test-bot-token"));
        let Action::SendFrame(sent) = &actions[0] else {
            panic!("expected IDENTIFY frame");
        };
        assert_eq!(
            serde_json::from_str::<Value>(sent).expect("json"),
            *expected
        );
    }

    fn establish_session(machine: &mut StateMachine) {
        let frames = frames_fixture();
        let connected = machine.on_connected();
        assert!(matches!(
            connected.as_slice(),
            [Action::ScheduleHandshakeTimeout(t)] if *t == HANDSHAKE_TIMEOUT
        ));
        let hello_actions = machine.on_text_frame(&frames["hello"].to_string(), UNIX_EPOCH);
        assert_identify_frame(&hello_actions, &frames["identify"]);
        let ready_actions = machine.on_text_frame(&frames["ready"].to_string(), UNIX_EPOCH);
        assert!(matches!(
            ready_actions.as_slice(),
            [Action::CancelHandshakeTimeout, Action::ScheduleHeartbeat(period)]
                if *period == Duration::from_millis(37_125)
        ));
    }

    #[test]
    fn handshake_and_dispatch_update_session_sequence() {
        let events = events_fixture();
        let mut machine = make_machine(None);
        establish_session(&mut machine);
        assert_eq!(machine.bot_id(), Some("69faff070249322a44bff744"));

        let actions =
            machine.on_text_frame(&events["gateway_message_create"].to_string(), UNIX_EPOCH);
        assert!(matches!(
            actions.as_slice(),
            [Action::Emit(Signal::Dispatch(d))]
                if d.sequence == Some(1) && matches!(d.event, Event::MessageCreate(_))
        ));
        assert_eq!(
            machine.session(),
            Some(SessionState {
                session_id: "sess_abc12345".to_owned(),
                last_sequence: 1,
            })
        );
    }

    #[test]
    fn heartbeat_ack_and_missed_ack_trigger_close() {
        let frames = frames_fixture();
        let mut machine = make_machine(None);
        establish_session(&mut machine);

        let hb_actions = machine.on_heartbeat_tick();
        let Action::SendFrame(hb) = &hb_actions[0] else {
            panic!("expected HEARTBEAT");
        };
        assert_eq!(
            serde_json::from_str::<Value>(hb).expect("json"),
            frames["heartbeat"]
        );
        assert!(
            machine
                .on_text_frame(&frames["heartbeat_ack"].to_string(), UNIX_EPOCH)
                .is_empty()
        );

        let second_hb = machine.on_heartbeat_tick();
        assert!(matches!(second_hb[0], Action::SendFrame(_)));
        let missed = machine.on_heartbeat_tick();
        assert!(matches!(
            missed.as_slice(),
            [Action::CancelHeartbeat, Action::CloseConnection]
        ));
    }

    #[test]
    fn resume_confirms_on_heartbeat_ack() {
        let frames = frames_fixture();
        let mut machine = make_machine(Some(SessionState {
            session_id: "sess_abc12345".to_owned(),
            last_sequence: 5,
        }));
        let _ = machine.on_connected();
        let hello = machine.on_text_frame(&frames["hello"].to_string(), UNIX_EPOCH);
        assert!(!format!("{hello:?}").contains("test-bot-token"));
        let Action::SendFrame(sent) = &hello[1] else {
            panic!("expected RESUME");
        };
        assert_eq!(
            serde_json::from_str::<Value>(sent).expect("json"),
            frames["resume"]
        );
        let _ = machine.on_heartbeat_tick();
        let ack = machine.on_text_frame(&frames["heartbeat_ack"].to_string(), UNIX_EPOCH);
        assert!(matches!(ack.as_slice(), [Action::Emit(Signal::Resumed)]));
    }

    #[test]
    fn reconnect_1001_resumes_and_confirms_on_dispatch() {
        let frames = frames_fixture();
        let events = events_fixture();
        let mut machine = make_machine(None);
        establish_session(&mut machine);

        let disc = machine.on_disconnected(Some(CLOSE_SERVER_RESTART), "restart".to_owned());
        assert!(matches!(
            disc.as_slice(),
            [
                Action::CancelHeartbeat,
                Action::CancelHandshakeTimeout,
                Action::Emit(Signal::Disconnected { code: Some(1001), .. }),
                Action::ReconnectAfter(delay)
            ] if *delay == Duration::ZERO
        ));

        let _ = machine.on_connected();
        let _ = machine.on_text_frame(&frames["hello"].to_string(), UNIX_EPOCH);
        let resumed =
            machine.on_text_frame(&events["gateway_message_create"].to_string(), UNIX_EPOCH);
        assert!(matches!(
            resumed.as_slice(),
            [
                Action::Emit(Signal::Resumed),
                Action::Emit(Signal::Dispatch(_))
            ]
        ));
    }

    #[test]
    fn consecutive_1001_outside_active_phase_uses_backoff() {
        let mut machine = make_machine(None);
        let _ = machine.on_connected();
        let disc = machine.on_disconnected(Some(CLOSE_SERVER_RESTART), "restart".to_owned());
        assert!(matches!(
            disc.as_slice(),
            [
                Action::CancelHeartbeat,
                Action::CancelHandshakeTimeout,
                Action::Emit(Signal::Disconnected { code: Some(1001), .. }),
                Action::ReconnectAfter(delay)
            ] if *delay == INITIAL_BACKOFF
        ));
    }

    #[test]
    fn dispatch_before_ready_is_treated_as_unrecognized() {
        let events = events_fixture();
        let mut machine = make_machine(None);
        let _ = machine.on_connected();
        let early =
            machine.on_text_frame(&events["gateway_message_create"].to_string(), UNIX_EPOCH);
        assert!(matches!(
            early.as_slice(),
            [Action::Emit(Signal::UnrecognizedFrame { op: Some(0), .. })]
        ));
    }

    #[test]
    fn failed_resume_drops_session_and_emits_session_reset_on_reidentify() {
        let frames = frames_fixture();
        let mut machine = make_machine(Some(SessionState {
            session_id: "sess_old".to_owned(),
            last_sequence: 7,
        }));
        let _ = machine.on_connected();
        let _ = machine.on_text_frame(&frames["hello"].to_string(), UNIX_EPOCH);

        let failed = machine.on_disconnected(None, "closed immediately".to_owned());
        assert!(matches!(
            failed[2],
            Action::Emit(Signal::Disconnected { .. })
        ));
        assert_eq!(machine.session(), None);

        let _ = machine.on_connected();
        let identify = machine.on_text_frame(&frames["hello"].to_string(), UNIX_EPOCH);
        let Action::SendFrame(frame) = &identify[0] else {
            panic!("expected IDENTIFY");
        };
        assert_eq!(
            serde_json::from_str::<Value>(frame).expect("json"),
            frames["identify"]
        );
        let ready = machine.on_text_frame(&frames["ready"].to_string(), UNIX_EPOCH);
        assert!(matches!(
            ready.as_slice(),
            [
                Action::CancelHandshakeTimeout,
                Action::ScheduleHeartbeat(_),
                Action::Emit(Signal::SessionReset)
            ]
        ));
    }

    #[test]
    fn close_4009_clears_session_for_reidentify() {
        let mut machine = make_machine(Some(SessionState {
            session_id: "sess_1".to_owned(),
            last_sequence: 3,
        }));
        let actions = machine.on_disconnected(Some(CLOSE_SESSION_TIMEOUT), "expired".to_owned());
        assert_eq!(machine.session(), None);
        assert!(matches!(
            actions[2],
            Action::Emit(Signal::Disconnected {
                code: Some(4009),
                ..
            })
        ));
    }

    #[test]
    fn fatal_close_codes_terminate_and_block_further_transitions() {
        let mut m1 = make_machine(None);
        let o1 = m1.on_disconnected(Some(CLOSE_AUTH_FAILED), "auth".to_owned());
        assert!(
            m1.is_terminated()
                && matches!(o1[2], Action::Terminate(GatewayError::AuthFailed { .. }))
        );
        assert!(m1.on_connected().is_empty() && m1.on_text_frame("{}", UNIX_EPOCH).is_empty());

        let mut m2 = make_machine(None);
        let o2 = m2.on_disconnected(Some(CLOSE_INVALID_PAYLOAD), "payload".to_owned());
        assert!(
            m2.is_terminated()
                && matches!(
                    o2[2],
                    Action::Terminate(GatewayError::InvalidPayload { .. })
                )
        );

        let mut m3 = make_machine(None);
        let o3 = m3.on_disconnected(Some(CLOSE_REPLACED), "replaced".to_owned());
        assert!(
            m3.is_terminated()
                && matches!(
                    o3[2],
                    Action::Terminate(GatewayError::SessionReplaced { .. })
                )
        );
    }

    #[test]
    fn zero_heartbeat_interval_rejected_and_handshake_timeout_closes() {
        let mut machine = make_machine(None);
        let _ = machine.on_connected();

        let zero_hello =
            machine.on_text_frame(r#"{"op":10,"d":{"heartbeat_interval":0}}"#, UNIX_EPOCH);
        assert!(matches!(
            zero_hello.as_slice(),
            [Action::Emit(Signal::UnrecognizedFrame { op: Some(10), .. })]
        ));
        assert!(matches!(
            machine.on_handshake_timeout().as_slice(),
            [Action::CancelHandshakeTimeout, Action::CloseConnection]
        ));
    }

    #[test]
    fn unexpected_hello_or_ready_while_active_preserves_sequence() {
        let frames = frames_fixture();
        let events = events_fixture();
        let mut machine = make_machine(None);
        establish_session(&mut machine);
        let _ = machine.on_text_frame(&events["gateway_message_create"].to_string(), UNIX_EPOCH);

        let dup_hello = machine.on_text_frame(&frames["hello"].to_string(), UNIX_EPOCH);
        assert!(matches!(
            dup_hello.as_slice(),
            [Action::Emit(Signal::UnrecognizedFrame { op: Some(10), .. })]
        ));
        let dup_ready = machine.on_text_frame(&frames["ready"].to_string(), UNIX_EPOCH);
        assert!(matches!(
            dup_ready.as_slice(),
            [Action::Emit(Signal::UnrecognizedFrame { op: Some(3), .. })]
        ));
        assert_eq!(machine.session().expect("session").last_sequence, 1);
    }

    #[test]
    fn backoff_doubles_to_max() {
        let mut machine = make_machine(None);
        for secs in [1, 2, 4, 8, 16, 30, 30] {
            let actions = machine.on_disconnected(None, "net".to_owned());
            assert!(matches!(
                actions[3],
                Action::ReconnectAfter(d) if d == Duration::from_secs(secs) && d <= MAX_BACKOFF
            ));
        }
    }

    #[test]
    fn unrecognized_frames_surface_signal() {
        let mut machine = make_machine(None);
        let unknown = machine.on_text_frame(r#"{"op":99,"d":{}}"#, UNIX_EPOCH);
        assert!(matches!(
            unknown.as_slice(),
            [Action::Emit(Signal::UnrecognizedFrame { op: Some(99), .. })]
        ));
        let non_json = machine.on_text_frame("not-json", UNIX_EPOCH);
        assert!(matches!(
            non_json.as_slice(),
            [Action::Emit(Signal::UnrecognizedFrame { op: None, .. })]
        ));
    }

    #[test]
    fn explicit_checkpoint_policy_only_advances_sequence_on_acknowledge() {
        let events = events_fixture();
        let token = BotToken::new("test-bot-token").expect("token");
        let mut machine = StateMachine::with_resume_policy(
            token,
            None,
            kakaotalk_bot::gateway::ResumePolicy::ExplicitCheckpoint,
        );
        establish_session(&mut machine);

        let _ = machine.on_text_frame(&events["gateway_message_create"].to_string(), UNIX_EPOCH);
        assert_eq!(machine.session().expect("session").last_sequence, 0);

        machine.acknowledge_sequence(1);
        assert_eq!(machine.session().expect("session").last_sequence, 1);
        machine.acknowledge_sequence(0);
        assert_eq!(machine.session().expect("session").last_sequence, 1);
        machine.acknowledge_sequence(9);
        assert_eq!(machine.session().expect("session").last_sequence, 1);
    }

    #[test]
    fn session_scoped_acknowledge_ignores_other_sessions() {
        let events = events_fixture();
        let token = BotToken::new("test-bot-token").expect("token");
        let mut machine = StateMachine::with_resume_policy(
            token,
            None,
            kakaotalk_bot::gateway::ResumePolicy::ExplicitCheckpoint,
        );
        establish_session(&mut machine);
        let _ = machine.on_text_frame(&events["gateway_message_create"].to_string(), UNIX_EPOCH);
        let current = machine.session_id().expect("session id").to_owned();

        machine.acknowledge_session_sequence("previous-session", 1);
        assert_eq!(machine.session().expect("session").last_sequence, 0);
        machine.acknowledge_session_sequence(&current, 1);
        assert_eq!(machine.session().expect("session").last_sequence, 1);
    }

    #[test]
    fn resume_ready_preserves_sequence_for_same_session_and_resets_for_new_session() {
        let frames = frames_fixture();
        let ready_session_id = frames["ready"]["d"]["session_id"]
            .as_str()
            .expect("fixture session_id")
            .to_owned();
        let mut same = make_machine(Some(SessionState {
            session_id: ready_session_id,
            last_sequence: 12,
        }));
        let _ = same.on_connected();
        let _ = same.on_text_frame(&frames["hello"].to_string(), UNIX_EPOCH);
        let ready_same = same.on_text_frame(&frames["ready"].to_string(), UNIX_EPOCH);
        assert!(matches!(
            ready_same.as_slice(),
            [
                Action::CancelHandshakeTimeout,
                Action::Emit(Signal::Resumed)
            ]
        ));
        assert_eq!(same.session().expect("same").last_sequence, 12);

        let mut rotated = make_machine(Some(SessionState {
            session_id: "sess_different".to_owned(),
            last_sequence: 12,
        }));
        let _ = rotated.on_connected();
        let _ = rotated.on_text_frame(&frames["hello"].to_string(), UNIX_EPOCH);
        let ready_new = rotated.on_text_frame(&frames["ready"].to_string(), UNIX_EPOCH);
        assert!(matches!(
            ready_new.as_slice(),
            [
                Action::CancelHandshakeTimeout,
                Action::Emit(Signal::SessionReset)
            ]
        ));
        assert_eq!(rotated.session().expect("rotated").last_sequence, 0);
    }

    #[test]
    fn session_state_and_unrecognized_frame_debug_redact_sensitive_values() {
        let state = SessionState {
            session_id: "secret-session-id".to_owned(),
            last_sequence: 3,
        };
        let state_dbg = format!("{state:?}");
        assert!(!state_dbg.contains("secret-session-id"));
        assert!(state_dbg.contains("[REDACTED]"));

        let sig = Signal::UnrecognizedFrame {
            op: Some(99),
            raw: r#"{"session_id":"secret-in-raw"}"#.to_owned(),
        };
        assert!(!format!("{sig:?}").contains("secret-in-raw"));
    }

    #[test]
    fn gateway_dispatch_requires_positive_sequence_and_never_rewinds() {
        let mut machine = make_machine(None);
        establish_session(&mut machine);
        let mut event = events_fixture()["gateway_message_create"].clone();
        for seq in [None, Some(0)] {
            event["s"] = serde_json::json!(seq);
            let actions = machine.on_text_frame(&event.to_string(), UNIX_EPOCH);
            assert!(matches!(
                &actions[..],
                [Action::Emit(Signal::UnrecognizedFrame { .. })]
            ));
        }
        for seq in [1, 2, 1] {
            event["s"] = seq.into();
            let _ = machine.on_text_frame(&event.to_string(), UNIX_EPOCH);
        }
        assert_eq!(machine.session().expect("ready").last_sequence, 2);
    }

    #[test]
    fn forward_gap_requests_recovery_from_the_last_sequence() {
        let mut machine = make_machine(None);
        establish_session(&mut machine);
        let mut event = events_fixture()["gateway_message_create"].clone();
        let _ = machine.on_text_frame(&event.to_string(), UNIX_EPOCH);
        event["s"] = 3.into();
        let actions = machine.on_text_frame(&event.to_string(), UNIX_EPOCH);
        assert!(actions.iter().any(|a| matches!(a, Action::CloseConnection)));
        assert_eq!(machine.session().expect("session").last_sequence, 1);
    }

    #[test]
    fn undecodable_dispatch_consumes_its_sequence() {
        let mut machine = make_machine(None);
        establish_session(&mut machine);
        let mut broken = events_fixture()["gateway_message_create"].clone();
        broken["s"] = 1.into();
        broken["d"]
            .as_object_mut()
            .expect("payload object")
            .remove("content");
        let actions = machine.on_text_frame(&broken.to_string(), UNIX_EPOCH);
        assert!(actions.iter().any(|a| matches!(
            a,
            Action::Emit(Signal::Dispatch(d))
                if d.sequence == Some(1)
                    && matches!(d.event, Event::Unrecognized { ref kind, .. } if kind == "MESSAGE_CREATE")
        )));

        let mut next = events_fixture()["gateway_message_create"].clone();
        next["s"] = 2.into();
        let actions = machine.on_text_frame(&next.to_string(), UNIX_EPOCH);
        assert!(!actions.iter().any(|a| matches!(a, Action::CloseConnection)));
        assert!(actions.iter().any(|a| matches!(
            a,
            Action::Emit(Signal::Dispatch(d)) if d.sequence == Some(2)
        )));
    }

    #[test]
    fn gateway_diagnostics_omit_peer_close_text() {
        let mut machine = make_machine(None);
        let actions = machine.on_disconnected(Some(CLOSE_AUTH_FAILED), "fixture-secret".to_owned());
        let Some(Action::Terminate(error)) = actions.last() else {
            panic!("expected fatal close")
        };
        assert!(!format!("{error:?} {error}").contains("fixture-secret"));
    }

    #[test]
    fn resume_waits_for_a_solicited_ack() {
        let frames = frames_fixture();
        let mut machine = make_machine(Some(SessionState {
            session_id: "s".to_owned(),
            last_sequence: 3,
        }));
        let _ = machine.on_connected();
        let _ = machine.on_text_frame(&frames["hello"].to_string(), UNIX_EPOCH);
        let ack = frames["heartbeat_ack"].to_string();
        assert!(machine.on_text_frame(&ack, UNIX_EPOCH).is_empty());
        let _ = machine.on_heartbeat_tick();
        assert!(matches!(
            machine.on_text_frame(&ack, UNIX_EPOCH).as_slice(),
            [Action::Emit(Signal::Resumed)]
        ));
    }
}
