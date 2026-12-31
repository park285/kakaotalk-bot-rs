#[cfg(test)]
mod session_and_egress {
    use std::assert_matches;
    use std::sync::Arc;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use http::StatusCode;
    use kakaotalk_bot::event::{Dispatch, Event};
    use kakaotalk_bot::model::{BotGroupKey, CallbackToken, SkillResponse};
    use kakaotalk_bot::wire::{RejectedError, SendReceipt, UnknownOutcome};
    use kakaotalk_bot_runtime::clock::{Clock, FixedClock};
    use kakaotalk_bot_runtime::egress::{
        CallbackPermit, CallbackPermitState, DeliveryOutcome, MockSender, Sender,
    };
    use kakaotalk_bot_runtime::ingress::{EventEnvelope, EventIdentity, IngressSource};
    use kakaotalk_bot_runtime::session::{
        MemorySessionStore, SequenceTracker, SessionRecord, SessionStore,
    };

    fn text_response(text: &str) -> SkillResponse {
        SkillResponse::simple_text(text)
    }

    fn test_token(received_at: SystemTime) -> CallbackToken {
        CallbackToken::restore("cb-secret-token", received_at).expect("valid callback token")
    }

    #[test]
    fn sequence_tracker_advances_only_on_contiguous_commits() {
        let mut tracker = SequenceTracker::new(1, 0);
        tracker.register(1);
        tracker.register(2);
        tracker.register(3);

        assert_eq!(tracker.mark_admitted(1, 2), None);
        assert_eq!(tracker.committed_sequence(), 0);
        assert_eq!(tracker.mark_admitted(1, 1), Some(2));
        assert_eq!(tracker.committed_sequence(), 2);
        assert_eq!(tracker.mark_admitted(1, 3), Some(3));
        assert_eq!(tracker.in_flight_count(), 0);
    }

    #[test]
    fn sequence_tracker_ignores_stale_generation_and_resets() {
        let mut tracker = SequenceTracker::new(1, 0);
        tracker.register(1);
        assert_eq!(tracker.mark_admitted(99, 1), None);
        assert_eq!(tracker.mark_admitted(1, 1), Some(1));

        tracker.reset_generation(2);
        assert_eq!(tracker.generation(), 2);
        assert_eq!(tracker.committed_sequence(), 0);
        assert_eq!(tracker.mark_admitted(1, 1), None);
    }

    #[test]
    fn sequence_tracker_bounds_memory_after_gap_failure() {
        let mut tracker = SequenceTracker::new(1, 0);
        tracker.register(1);
        tracker.register(2);
        tracker.mark_failed(1, 2);
        for seq in 3..50 {
            tracker.register(seq);
            assert_eq!(tracker.mark_admitted(1, seq), None);
        }
        assert_eq!(tracker.in_flight_count(), 1);
        assert_eq!(tracker.mark_admitted(1, 1), Some(1));
        assert_eq!(tracker.committed_sequence(), 1);
        assert_eq!(tracker.in_flight_count(), 0);
    }

    #[test]
    fn sequence_tracker_clears_gap_block_on_resume() {
        let mut tracker = SequenceTracker::new(1, 1);
        tracker.register(2);
        tracker.mark_failed(1, 2);
        let old_epoch = tracker.epoch();

        tracker.on_resumed();
        assert_eq!(tracker.blocked_at(), None);
        assert_eq!(tracker.committed_sequence(), 1);
        assert_eq!(tracker.mark_admitted_in_epoch(1, old_epoch, 2), None);

        let new_epoch = tracker.epoch();
        tracker.register(2);
        assert_eq!(tracker.mark_admitted_in_epoch(1, new_epoch, 2), Some(2));
        assert_eq!(tracker.committed_sequence(), 2);
    }

    #[test]
    fn lifecycle_unrecognized_frame_debug_redacts_raw_body() {
        let sig = kakaotalk_bot_runtime::ingress::LifecycleSignal::UnrecognizedFrame {
            op: Some(3),
            raw: r#"{"callbackToken":"cb-secret"}"#.to_owned(),
        };
        assert!(!format!("{sig:?}").contains("cb-secret"));
    }

    #[tokio::test]
    async fn memory_session_store_and_debug_redaction() {
        let store = MemorySessionStore::new();
        assert!(store.load().await.expect("load").is_none());

        let record = SessionRecord {
            session_id: "sess-secret-value".to_owned(),
            committed_sequence: 7,
            generation: 2,
        };
        let debug_text = format!("{record:?}");
        assert!(!debug_text.contains("sess-secret-value"));
        assert!(debug_text.contains("[REDACTED]"));

        store.save(record.clone()).await.expect("save");
        assert_eq!(store.load().await.expect("load"), Some(record));
        store.clear().await.expect("clear");
        assert!(store.load().await.expect("load").is_none());
    }

    #[tokio::test]
    async fn callback_permit_preserves_token_on_not_sent_and_blocks_reuse_on_rejected_or_unknown() {
        let start = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let clock = Arc::new(FixedClock::new(start));
        let mock = MockSender::new();
        let sender = Sender::from_mock(Arc::clone(&mock)).with_clock(clock);

        mock.push_callback_outcome(DeliveryOutcome::NotSent {
            detail: "dns failed".to_owned(),
        });
        let permit = CallbackPermit::from_token(test_token(start));
        let first = sender.reply(permit, &text_response("first")).await;
        assert_eq!(first.permit.state(), CallbackPermitState::NotSent);
        assert!(first.outcome.is_retry_safe());

        let second = sender.reply(first.permit, &text_response("retry")).await;
        assert_eq!(second.permit.state(), CallbackPermitState::Consumed);
        assert_matches!(second.outcome, DeliveryOutcome::AllSent(_));

        let third = sender.reply(second.permit, &text_response("dup")).await;
        assert_eq!(
            third.outcome,
            DeliveryOutcome::TokenUnavailable {
                state: CallbackPermitState::Consumed
            }
        );
        assert_eq!(mock.recorded_callbacks().len(), 2);
    }

    #[tokio::test]
    async fn callback_permit_blocks_reuse_on_rejected_unknown_and_expired() {
        let start = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let clock = Arc::new(FixedClock::new(start));
        let mock = MockSender::new();
        let sender =
            Sender::from_mock(Arc::clone(&mock)).with_clock(Arc::clone(&clock) as Arc<dyn Clock>);

        mock.push_callback_outcome(DeliveryOutcome::Rejected(RejectedError::new(
            StatusCode::BAD_REQUEST,
            -881,
            "expired",
            None,
        )));
        let rej = sender
            .reply(
                CallbackPermit::from_token(test_token(start)),
                &text_response("a"),
            )
            .await;
        assert_eq!(rej.permit.state(), CallbackPermitState::Rejected);
        let rej_again = sender.reply(rej.permit, &text_response("b")).await;
        assert_matches!(
            rej_again.outcome,
            DeliveryOutcome::TokenUnavailable {
                state: CallbackPermitState::Rejected
            },
        );

        mock.push_callback_outcome(DeliveryOutcome::OutcomeUnknown(UnknownOutcome::Transport {
            detail: "timed out".to_owned(),
        }));
        let unk = sender
            .reply(
                CallbackPermit::from_token(test_token(start)),
                &text_response("c"),
            )
            .await;
        assert_eq!(unk.permit.state(), CallbackPermitState::Unknown);
        let unk_again = sender.reply(unk.permit, &text_response("d")).await;
        assert_matches!(
            unk_again.outcome,
            DeliveryOutcome::TokenUnavailable {
                state: CallbackPermitState::Unknown
            },
        );

        let expired_permit = CallbackPermit::from_token(test_token(start));
        clock.advance(Duration::from_secs(301));
        let exp = sender.reply(expired_permit, &text_response("e")).await;
        assert_eq!(exp.permit.state(), CallbackPermitState::Expired);
        assert_matches!(exp.outcome, DeliveryOutcome::TokenExpired { .. });
    }

    #[tokio::test]
    async fn delivery_outcome_classifies_receipts_and_envelope_identity_and_redaction() {
        assert_matches!(
            DeliveryOutcome::from_receipt(SendReceipt {
                total: 2,
                sent: 2,
                failed: 0
            }),
            DeliveryOutcome::AllSent(_),
        );
        assert_matches!(
            DeliveryOutcome::from_receipt(SendReceipt {
                total: 2,
                sent: 1,
                failed: 1
            }),
            DeliveryOutcome::PartialSuccess(_),
        );
        assert_matches!(
            DeliveryOutcome::from_receipt(SendReceipt {
                total: 2,
                sent: 0,
                failed: 2
            }),
            DeliveryOutcome::AllFailed(_),
        );

        let mock = MockSender::new();
        let sender = Sender::from_mock(Arc::clone(&mock));
        let group = BotGroupKey::new("group-1").expect("group");
        let send_outcome = sender.send_message(&group, &text_response("hi")).await;
        assert_matches!(send_outcome, DeliveryOutcome::AllSent(_));
        assert_eq!(mock.recorded_sends().len(), 1);

        let dispatch = Dispatch {
            sequence: Some(42),
            event: Event::Unrecognized {
                kind: "CUSTOM".to_owned(),
                data: serde_json::json!({"ok": true}),
            },
        };
        let mut envelope = EventEnvelope::new(dispatch, IngressSource::Gateway, UNIX_EPOCH);
        envelope.session_id = Some("sess-hidden".to_owned());
        envelope.session_generation = 3;
        assert_eq!(
            envelope.identity(),
            EventIdentity::SessionSequence {
                generation: 3,
                sequence: 42
            }
        );
        let debug_text = format!("{envelope:?}");
        assert!(!debug_text.contains("sess-hidden"));
        assert!(debug_text.contains("[REDACTED]"));
    }

    #[test]
    fn missing_sequence_cannot_be_checkpointed_over() {
        let mut tracker = SequenceTracker::new(4, 6);
        tracker.register(7);
        tracker.register(9);
        assert_eq!(tracker.mark_admitted(4, 7), Some(7));
        assert_eq!(tracker.mark_admitted(4, 9), None);
        assert_eq!(tracker.committed_sequence(), 7);
        tracker.on_resumed();
        tracker.register(8);
        assert_eq!(tracker.mark_admitted(4, 8), Some(8));
    }
}
