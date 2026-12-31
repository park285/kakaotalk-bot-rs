#[cfg(feature = "webhook")]
#[cfg(test)]
mod webhook_bridge_tests {
    use std::assert_matches;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, UNIX_EPOCH};

    use bytes::Bytes;
    use http::{Method, Request, StatusCode};
    use http_body_util::Full;
    use kakaotalk_bot::webhook::{HeaderAuth, Outcome};
    use kakaotalk_bot_runtime::clock::FixedClock;
    use kakaotalk_bot_runtime::ingress::{
        AdmissionOutcome, EventEnvelope, EventIdentity, EventSink, IngressSource, LifecycleSignal,
        RecordingLifecycleHook, SinkError,
    };
    use kakaotalk_bot_runtime::webhook_bridge::WebhookBridge;

    const SAMPLE_PAYLOAD: &str = r#"{
        "op": 0,
        "t": "MESSAGE_CREATE",
        "d": {
            "id": 999,
            "content": "hello",
            "timestamp": "2026-12-09T00:00:00Z",
            "isChannelChatroom": false,
            "botGroupKey": "grp-1",
            "botUserKey": "usr-1",
            "callbackToken": "cb-123"
        }
    }"#;

    #[derive(Debug, PartialEq, Eq)]
    struct SeenEvent {
        source: IngressSource,
        identity: EventIdentity,
        bot_instance: Option<String>,
    }

    #[derive(Debug)]
    struct StubSink {
        mode: StubMode,
        seen: Mutex<Vec<SeenEvent>>,
    }

    #[derive(Debug, Clone)]
    enum StubMode {
        Accept,
        AlreadyAccepted,
        Reject(String),
        Fail,
        Slow(Duration),
    }

    impl StubSink {
        fn new(mode: StubMode) -> Arc<Self> {
            Arc::new(Self {
                mode,
                seen: Mutex::new(Vec::new()),
            })
        }

        fn seen_count(&self) -> usize {
            self.seen.lock().expect("lock").len()
        }
    }

    impl EventSink for StubSink {
        async fn admit(&self, envelope: EventEnvelope) -> Result<AdmissionOutcome, SinkError> {
            self.seen.lock().expect("lock").push(SeenEvent {
                source: envelope.source,
                identity: envelope.identity(),
                bot_instance: envelope.bot_instance.clone(),
            });
            match &self.mode {
                StubMode::Accept => Ok(AdmissionOutcome::Accepted),
                StubMode::AlreadyAccepted => Ok(AdmissionOutcome::AlreadyAccepted),
                StubMode::Reject(reason) => Ok(AdmissionOutcome::Rejected {
                    reason: reason.clone(),
                }),
                StubMode::Fail => Err(SinkError::Failed {
                    detail: "db unavailable".to_owned(),
                }),
                StubMode::Slow(delay) => {
                    tokio::time::sleep(*delay).await;
                    Ok(AdmissionOutcome::Accepted)
                }
            }
        }
    }

    fn build_request() -> Request<Full<Bytes>> {
        Request::builder()
            .method(Method::POST)
            .uri("/webhook")
            .header("content-type", "application/json")
            .header("x-bot-secret", "top-secret")
            .body(Full::new(Bytes::from_static(SAMPLE_PAYLOAD.as_bytes())))
            .expect("request")
    }

    fn test_auth() -> HeaderAuth {
        HeaderAuth::required([("x-bot-secret", "top-secret")]).expect("auth")
    }

    #[tokio::test]
    async fn webhook_bridge_maps_accepted_and_already_accepted_to_204() {
        let clock = Arc::new(FixedClock::new(UNIX_EPOCH + Duration::from_secs(100)));
        let sink = StubSink::new(StubMode::Accept);
        let bridge = WebhookBridge::new(test_auth(), Arc::clone(&sink))
            .with_clock(clock)
            .with_bot_instance("bot-a");

        let (resp, outcome) = bridge.handle(build_request()).await;
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        assert_matches!(outcome, Outcome::Accepted);
        assert_eq!(sink.seen_count(), 1);
        assert_eq!(
            sink.seen.lock().expect("lock")[0],
            SeenEvent {
                source: IngressSource::Webhook,
                identity: EventIdentity::MessageId(999),
                bot_instance: Some("bot-a".to_owned()),
            }
        );

        let dup_bridge = WebhookBridge::new(test_auth(), StubSink::new(StubMode::AlreadyAccepted));
        let (dup_resp, dup_outcome) = dup_bridge.handle(build_request()).await;
        assert_eq!(dup_resp.status(), StatusCode::NO_CONTENT);
        assert_matches!(dup_outcome, Outcome::Accepted);
    }

    #[tokio::test]
    async fn webhook_bridge_maps_rejected_error_and_timeout_to_503_with_signals() {
        let hook = Arc::new(RecordingLifecycleHook::new());
        let rej_bridge = WebhookBridge::new(
            test_auth(),
            StubSink::new(StubMode::Reject("full".to_owned())),
        )
        .with_lifecycle_hook(Arc::clone(&hook));
        let (resp, _) = rej_bridge.handle(build_request()).await;
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);

        let fail_bridge = WebhookBridge::new(test_auth(), StubSink::new(StubMode::Fail))
            .with_lifecycle_hook(Arc::clone(&hook));
        let (resp, _) = fail_bridge.handle(build_request()).await;
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);

        let slow_bridge = WebhookBridge::new(
            test_auth(),
            StubSink::new(StubMode::Slow(Duration::from_millis(120))),
        )
        .with_admit_timeout(Duration::from_millis(20))
        .with_lifecycle_hook(Arc::clone(&hook));
        let (resp, _) = slow_bridge.handle(build_request()).await;
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);

        let signals = hook.signals();
        assert_eq!(signals.len(), 3);
        assert_matches!(
            &signals[0],
            LifecycleSignal::SinkRejected {
                source: IngressSource::Webhook,
                reason
            } if reason == "full",
        );
        assert_matches!(
            &signals[1],
            LifecycleSignal::SinkFailed {
                source: IngressSource::Webhook,
                ..
            },
        );
        assert_matches!(
            &signals[2],
            LifecycleSignal::SinkFailed {
                source: IngressSource::Webhook,
                ..
            },
        );
    }
}
