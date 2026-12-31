#[cfg(test)]
mod harness_integration {
    use std::assert_matches;
    use std::time::Duration;

    use kakaotalk_bot::model::BotToken;
    use kakaotalk_bot_framework::bot::Bot;
    use kakaotalk_bot_framework::context::Context;
    use kakaotalk_bot_framework::dispatcher::DispatchOutcome;
    use kakaotalk_bot_test::TestBotHarness;

    #[tokio::test]
    async fn harness_drives_bot_commands_and_clock_without_network() {
        let token = BotToken::new("test-token").expect("token");
        let bot = Bot::with_state(token, "v1")
            .command("ping", |ctx: Context<&'static str>| async move {
                format!("pong:{}", ctx.state())
            })
            .on_chat_join(|_ctx: Context<&'static str>| async { "welcome" });

        let harness = TestBotHarness::from_bot(bot).expect("harness");
        let out = harness.send_message("room-1", "user-1", "/ping").await;
        assert_matches!(out, DispatchOutcome::Handled { .. });
        harness.assert_callback_count(1);
        harness.assert_last_callback_contains("pong:v1");
        assert_eq!(harness.recorded_callback_texts(), vec!["pong:v1"]);

        let join = harness.event_builder().chat_join("room-1", "user-2");
        let _ = harness.send_envelope(join).await;
        harness.assert_callback_count(2);
        harness.assert_last_callback_contains("welcome");

        harness.advance_clock(Duration::from_secs(301));
        let expired = harness
            .event_builder()
            .received_at(harness.now() - Duration::from_secs(301))
            .message_create("room-1", "user-1", "/ping");
        let _ = harness.send_envelope(expired).await;
        harness.assert_callback_count(2);
    }

    #[tokio::test]
    async fn event_builder_covers_lifecycle_and_unrecognized_events() {
        let token = BotToken::new("ev-token").expect("token");
        let bot = Bot::builder(token)
            .on_entrance(|_ctx: Context| async { "entered" })
            .on_leave(|_ctx: Context| async {})
            .on_ad_reward(|_ctx: Context| async { "rewarded" });
        let harness = TestBotHarness::from_bot(bot).expect("harness");

        let _ = harness
            .send_envelope(harness.event_builder().entrance("r1", "u1"))
            .await;
        let _ = harness
            .send_envelope(harness.event_builder().leave("r1"))
            .await;
        let _ = harness
            .send_envelope(harness.event_builder().ad_reward("r1", "u2"))
            .await;
        let unknown = harness
            .event_builder()
            .unrecognized("FUTURE_EVENT", serde_json::json!({ "ok": true }));
        let outcome = harness.send_envelope(unknown).await;
        assert_matches!(outcome, DispatchOutcome::Unhandled);
        assert_eq!(
            harness.recorded_callback_texts(),
            vec!["entered", "rewarded"]
        );
    }

    #[cfg(feature = "webhook")]
    #[tokio::test]
    async fn webhook_request_builder_drives_bot_webhook_bridge() {
        use std::sync::Arc;

        use http::StatusCode;
        use kakaotalk_bot::webhook::HeaderAuth;
        use kakaotalk_bot_runtime::egress::{MockSender, Sender};
        use kakaotalk_bot_test::{WebhookRequestBuilder, message_webhook_payload};

        let token = BotToken::new("wh-token").expect("token");
        let mock = MockSender::new();
        let bridge = Bot::builder(token)
            .command("hi", |_ctx: Context| async { "hello" })
            .build_webhook_bridge(
                HeaderAuth::required([("x-secret", "s1")]).expect("auth"),
                Sender::from_mock(Arc::clone(&mock)),
            )
            .expect("bridge");

        let req = WebhookRequestBuilder::post_json(message_webhook_payload("r1", "u1", "/hi"))
            .header("Content-Type", "application/json")
            .header("x-secret", "s1")
            .build();
        let (resp, _) = bridge.handle(req).await;
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    }

    #[cfg(feature = "gateway")]
    struct NotifySink {
        admitted: std::sync::Arc<tokio::sync::Notify>,
    }

    #[cfg(feature = "gateway")]
    impl kakaotalk_bot_runtime::ingress::EventSink for NotifySink {
        fn admit(
            &self,
            _envelope: kakaotalk_bot_runtime::ingress::EventEnvelope,
        ) -> impl Future<
            Output = Result<
                kakaotalk_bot_runtime::ingress::AdmissionOutcome,
                kakaotalk_bot_runtime::ingress::SinkError,
            >,
        > + Send {
            let admitted = std::sync::Arc::clone(&self.admitted);
            async move {
                admitted.notify_one();
                Ok(kakaotalk_bot_runtime::ingress::AdmissionOutcome::Accepted)
            }
        }
    }

    #[cfg(feature = "gateway")]
    #[tokio::test]
    async fn test_gateway_server_drives_bot_runtime_end_to_end() {
        use std::sync::Arc;

        use kakaotalk_bot::gateway::GatewayConfig;
        use kakaotalk_bot_runtime::runtime::BotRuntime;
        use kakaotalk_bot_test::TestGatewayServer;
        use tokio::sync::Notify;

        let server = TestGatewayServer::bind().await;
        let url = server.url();
        let admitted = Arc::new(Notify::new());
        let shutdown_signal = Arc::clone(&admitted);

        let server_task = tokio::spawn(async move {
            let mut conn = server.accept().await;
            conn.send_hello(50).await;
            let _ = conn.expect_identify().await;
            conn.send_ready("sess-test", "bot-test").await;
            conn.expect_heartbeat_and_ack().await;
            conn.send_message_dispatch(1, "room-1", "/ping").await;
            tokio::time::sleep(Duration::from_secs(5)).await;
            conn.close(1000, "done").await;
        });

        let runtime = BotRuntime::builder(
            BotToken::new("gw-test-tok").expect("tok"),
            Arc::new(NotifySink { admitted }),
        )
        .gateway_config(GatewayConfig::new().with_url(url))
        .build()
        .expect("runtime");

        let report = tokio::time::timeout(
            Duration::from_secs(5),
            runtime.run_until(async move {
                shutdown_signal.notified().await;
            }),
        )
        .await
        .expect("runtime did not complete in time")
        .expect("run ok");
        assert_eq!(report.admitted, 1);
        server_task.abort();
    }

    #[cfg(feature = "gateway")]
    async fn serve_one_slow_dispatch(server: kakaotalk_bot_test::TestGatewayServer) {
        let mut conn = server.accept().await;
        conn.send_hello(10_000).await;
        let _ = conn.expect_identify().await;
        conn.send_ready("sess-drain", "bot-drain").await;
        conn.send_message_dispatch(1, "room-1", "slow").await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    }

    #[cfg(feature = "gateway")]
    #[derive(Clone, Default)]
    struct DrainProbe {
        entered: std::sync::Arc<tokio::sync::Notify>,
        release: std::sync::Arc<tokio::sync::Notify>,
        finished: std::sync::Arc<std::sync::atomic::AtomicBool>,
        store: std::sync::Arc<kakaotalk_bot_runtime::session::MemorySessionStore>,
    }

    #[cfg(feature = "gateway")]
    impl DrainProbe {
        async fn handle(self) {
            self.entered.notify_one();
            self.release.notified().await;
            self.finished
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[cfg(feature = "gateway")]
    async fn run_slow_handler_through_shutdown(
        token: &str,
        drain: Duration,
        release_after: Duration,
    ) -> (kakaotalk_bot_runtime::runtime::ShutdownReport, DrainProbe) {
        use std::sync::Arc;

        use kakaotalk_bot::gateway::GatewayConfig;
        use kakaotalk_bot_runtime::egress::{MockSender, Sender};
        use kakaotalk_bot_test::TestGatewayServer;
        use tokio::sync::oneshot;

        let server = TestGatewayServer::bind().await;
        let url = server.url();
        let server_task = tokio::spawn(serve_one_slow_dispatch(server));
        let probe = DrainProbe::default();
        let handler_probe = probe.clone();
        let bot = Bot::builder(BotToken::new(token).expect("tok"))
            .on_message(move |_ctx: Context| handler_probe.clone().handle())
            .gateway_config(GatewayConfig::new().with_url(url))
            .session_store(Arc::clone(&probe.store))
            .shutdown_drain_timeout(drain);
        let (stop_tx, stop_rx) = oneshot::channel::<()>();
        let run = tokio::spawn(bot.run_with_sender_until(
            Sender::from_mock(MockSender::new()),
            async move {
                let _ = stop_rx.await;
            },
        ));
        tokio::time::timeout(Duration::from_secs(5), probe.entered.notified())
            .await
            .expect("handler starts");
        let _ = stop_tx.send(());
        tokio::time::sleep(release_after).await;
        probe.release.notify_one();
        let report = tokio::time::timeout(Duration::from_secs(5), run)
            .await
            .expect("bot stops")
            .expect("join")
            .expect("run ok");
        server_task.abort();
        (report, probe)
    }

    #[cfg(feature = "gateway")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn bot_commits_work_that_finishes_during_shutdown_drain() {
        let (report, probe) = run_slow_handler_through_shutdown(
            "drain-commit-tok",
            Duration::from_secs(2),
            Duration::from_millis(100),
        )
        .await;
        assert!(report.drained_cleanly);
        assert!(probe.finished.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(probe.store.snapshot().expect("saved").committed_sequence, 1);
    }

    #[cfg(feature = "gateway")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn bot_never_finishes_work_it_can_no_longer_commit() {
        let (report, probe) = run_slow_handler_through_shutdown(
            "drain-abort-tok",
            Duration::from_millis(300),
            Duration::from_millis(450),
        )
        .await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!report.drained_cleanly);
        assert!(!probe.finished.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(probe.store.snapshot().expect("saved").committed_sequence, 0);
    }

    #[test]
    fn event_builder_diagnostics_hide_credentials() {
        let builder = kakaotalk_bot_test::EventBuilder::new()
            .callback_token(Some("fixture-callback".to_owned()))
            .session("fixture-session", 1);
        let debug = format!("{builder:?}");
        assert!(!debug.contains("fixture-callback"));
        assert!(!debug.contains("fixture-session"));
    }

    #[cfg(feature = "webhook")]
    #[test]
    fn webhook_builder_diagnostics_hide_header_and_body() {
        let builder = kakaotalk_bot_test::WebhookRequestBuilder::post_json("fixture-body")
            .header("x-example", "fixture-header");
        assert!(!format!("{builder:?}").contains("fixture-"));
        let request = builder.build();
        assert!(request.headers()["x-example"].is_sensitive());
    }

    #[cfg(feature = "gateway")]
    #[tokio::test]
    async fn test_gateway_encodes_the_full_sequence_range() {
        use futures_util::StreamExt;
        use kakaotalk_bot_test::TestGatewayServer;
        use serde_json::Value;
        use tokio_tungstenite::connect_async;

        let server = TestGatewayServer::bind().await;
        let url = server.url();
        let send = async {
            let mut connection = server.accept().await;
            connection
                .send_message_dispatch(u64::MAX, "room", "end")
                .await;
        };
        let receive = async {
            let (mut socket, _) = connect_async(url).await.expect("connect");
            let frame = socket.next().await.expect("frame").expect("message");
            let data: Value = serde_json::from_str(frame.to_text().expect("text")).expect("json");
            assert_eq!(data["s"].as_u64(), Some(u64::MAX));
            assert_eq!(data["d"]["id"].as_i64(), Some(9999));
        };
        tokio::join!(send, receive);
    }
}
