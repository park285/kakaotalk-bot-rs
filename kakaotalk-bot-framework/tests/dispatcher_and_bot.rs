#[cfg(test)]
mod dispatcher_and_bot {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use kakaotalk_bot::event::parse_dispatch;
    use kakaotalk_bot::model::BotToken;
    use kakaotalk_bot_framework::bot::{Bot, BotError};
    use kakaotalk_bot_framework::context::{Context, EventMeta};
    use kakaotalk_bot_framework::dispatcher::{
        DispatchOutcome, DispatchPolicy, Dispatcher, ErrorReplyPolicy,
    };
    use kakaotalk_bot_framework::middleware::{BoxFuture, Middleware, MiddlewareOutcome};
    use kakaotalk_bot_framework::router::Router;
    use kakaotalk_bot_runtime::clock::{Clock, FixedClock};
    use kakaotalk_bot_runtime::egress::{MockSender, Sender};
    use kakaotalk_bot_runtime::ingress::{
        AdmissionOutcome, Completion, EventEnvelope, EventSink, IngressSource,
    };

    fn deferred(outcome: AdmissionOutcome) -> Completion {
        match outcome {
            AdmissionOutcome::Deferred(completion) => completion,
            other => panic!("expected deferred admission, got {other:?}"),
        }
    }

    fn msg_envelope(room: &str, content: &str, received_at: SystemTime) -> EventEnvelope {
        let raw = serde_json::json!({
            "op": 0,
            "s": 1,
            "t": "MESSAGE_CREATE",
            "d": {
                "id": 77,
                "content": content,
                "timestamp": "2026-12-09T00:00:00Z",
                "isChannelChatroom": false,
                "botGroupKey": room,
                "botUserKey": "usr-1",
                "callbackToken": "cb-tok"
            }
        })
        .to_string();
        let dispatch = parse_dispatch(raw.as_bytes(), received_at).expect("dispatch");
        EventEnvelope::new(dispatch, IngressSource::Gateway, received_at)
    }

    #[tokio::test]
    async fn direct_reply_prevents_double_consumption_from_return_value() {
        let mock = MockSender::new();
        let sender = Sender::from_mock(Arc::clone(&mock));
        let router = Router::<()>::new()
            .command("once", |mut ctx: Context| async move {
                let _ = ctx.reply("direct").await;
                "returned-should-not-send"
            })
            .expect("cmd");
        let dispatcher = Dispatcher::new(router, Arc::new(()), sender);

        let now = SystemTime::now();
        let outcome = dispatcher
            .dispatch_now(msg_envelope("r1", "/once", now))
            .await;
        assert!(matches!(
            outcome,
            DispatchOutcome::Handled { delivery: None }
        ));

        let sent = mock.recorded_callbacks();
        assert_eq!(sent.len(), 1);
        assert!(
            serde_json::to_string(&sent[0])
                .expect("json")
                .contains("direct")
        );
    }

    #[derive(Debug)]
    struct GateMiddleware {
        block: bool,
        after_count: AtomicUsize,
    }

    impl Middleware<()> for GateMiddleware {
        fn before<'a>(&'a self, _ctx: &'a mut Context<()>) -> BoxFuture<'a, MiddlewareOutcome> {
            let outcome = if self.block {
                MiddlewareOutcome::ShortCircuit(Some(
                    kakaotalk_bot::model::SkillResponse::simple_text("blocked"),
                ))
            } else {
                MiddlewareOutcome::Continue
            };
            Box::pin(std::future::ready(outcome))
        }

        fn after<'a>(
            &'a self,
            _meta: &'a EventMeta,
            _outcome: &'a DispatchOutcome,
        ) -> BoxFuture<'a, ()> {
            self.after_count.fetch_add(1, Ordering::SeqCst);
            Box::pin(std::future::ready(()))
        }
    }

    #[tokio::test]
    async fn middleware_short_circuits_and_runs_after_hook() {
        let mock = MockSender::new();
        let sender = Sender::from_mock(Arc::clone(&mock));
        let mw = Arc::new(GateMiddleware {
            block: true,
            after_count: AtomicUsize::new(0),
        });
        let router = Router::<()>::new()
            .middleware(Arc::clone(&mw) as Arc<dyn Middleware<()>>)
            .command("secret", |_ctx: Context| async { "leaked" })
            .expect("cmd");
        let dispatcher = Dispatcher::new(router, Arc::new(()), sender);

        let outcome = dispatcher
            .dispatch_now(msg_envelope("r1", "/secret", SystemTime::now()))
            .await;
        assert!(matches!(outcome, DispatchOutcome::ShortCircuited { .. }));
        assert_eq!(mw.after_count.load(Ordering::SeqCst), 1);
        let sent = mock.recorded_callbacks();
        assert_eq!(sent.len(), 1);
        assert!(
            serde_json::to_string(&sent[0])
                .expect("json")
                .contains("blocked")
        );
    }

    #[tokio::test]
    async fn timeout_clamps_to_remaining_callback_ttl_and_honors_error_reply_policy() {
        let start = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let clock = Arc::new(FixedClock::new(start));
        let mock = MockSender::new();
        let sender =
            Sender::from_mock(Arc::clone(&mock)).with_clock(Arc::clone(&clock) as Arc<dyn Clock>);

        let router = Router::<()>::new()
            .command("slow", |_ctx: Context| async {
                tokio::time::sleep(Duration::from_secs(5)).await;
                "late"
            })
            .expect("cmd")
            .command("fail", |_ctx: Context| async {
                Err::<&'static str, &'static str>("boom")
            })
            .expect("cmd");

        let dispatcher = Dispatcher::new(router, Arc::new(()), sender)
            .with_clock(Arc::clone(&clock) as Arc<dyn Clock>)
            .with_handler_timeout(Duration::from_secs(10))
            .with_error_reply_policy(ErrorReplyPolicy::Text("failed".to_owned()));

        let fail_out = dispatcher
            .dispatch_now(msg_envelope("r1", "/fail", start))
            .await;
        assert!(matches!(fail_out, DispatchOutcome::HandlerFailed { .. }));
        assert_eq!(mock.recorded_callbacks().len(), 1);

        let near_expiry = msg_envelope("r1", "/slow", start);
        clock.advance(Duration::from_millis(299_960));
        let timeout_out = dispatcher.dispatch_now(near_expiry).await;
        assert!(matches!(timeout_out, DispatchOutcome::TimedOut { .. }));
    }

    fn build_gated_router(
        order: Arc<Mutex<Vec<String>>>,
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
    ) -> Router<()> {
        Router::<()>::new().on_message(move |ctx: Context| {
            record_or_wait(
                ctx,
                Arc::clone(&order),
                Arc::clone(&entered),
                Arc::clone(&release),
            )
        })
    }

    async fn record_or_wait(
        ctx: Context,
        log: Arc<Mutex<Vec<String>>>,
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
    ) {
        let text = ctx.message().map_or_default(|m| m.content.clone());
        if text == "first" {
            entered.notify_one();
            release.notified().await;
        }
        log.lock().expect("lock").push(text);
    }

    #[tokio::test]
    async fn per_room_preserves_order_enforces_queue_cap_and_cleans_idle_rooms() {
        let order = Arc::new(Mutex::new(Vec::<String>::new()));
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let router = build_gated_router(
            Arc::clone(&order),
            Arc::clone(&entered),
            Arc::clone(&release),
        );

        let dispatcher =
            Dispatcher::new(router, Arc::new(()), Sender::from_mock(MockSender::new()))
                .with_policy(DispatchPolicy::PerRoom {
                    max_concurrency: 4,
                    room_queue_capacity: 2,
                });

        let now = SystemTime::now();
        let first = dispatcher.admit(msg_envelope("room-a", "first", now)).await;
        let first = deferred(first.expect("admit"));
        entered.notified().await;
        assert!(
            tokio::time::timeout(Duration::from_millis(50), first.wait())
                .await
                .is_err()
        );

        let second = dispatcher
            .admit(msg_envelope("room-a", "second", now))
            .await;
        let third = dispatcher.admit(msg_envelope("room-a", "third", now)).await;
        let fourth = dispatcher
            .admit(msg_envelope("room-a", "fourth", now))
            .await;
        let second = deferred(second.expect("admit"));
        let third = deferred(third.expect("admit"));
        assert!(matches!(
            fourth.expect("admit"),
            AdmissionOutcome::Rejected { .. }
        ));

        release.notify_one();
        assert!(first.wait().await && second.wait().await && third.wait().await);
        assert!(dispatcher.wait_idle(Duration::from_secs(2)).await);
        assert_eq!(dispatcher.active_room_count().await, 0);
        assert_eq!(
            *order.lock().expect("lock"),
            vec!["first", "second", "third"]
        );
    }

    #[tokio::test]
    async fn bot_builder_validates_config_and_builds_offline_dispatcher() {
        let token = BotToken::new("bot-tok").expect("token");
        let mock = MockSender::new();
        let err = Bot::builder(token.clone())
            .command("dup", |_ctx: Context| async { "1" })
            .command("dup", |_ctx: Context| async { "2" })
            .build_dispatcher(Sender::from_mock(Arc::clone(&mock)));
        assert!(matches!(err, Err(BotError::Router(_))));

        let zero_timeout = Bot::builder(token.clone())
            .handler_timeout(Duration::ZERO)
            .build_dispatcher(Sender::from_mock(Arc::clone(&mock)));
        assert!(matches!(zero_timeout, Err(BotError::InvalidConfig { .. })));

        let dispatcher = Bot::with_state(token, 42_u32)
            .command("answer", |ctx: Context<u32>| async move {
                format!("answer={}", ctx.state())
            })
            .build_dispatcher(Sender::from_mock(Arc::clone(&mock)))
            .expect("dispatcher");
        let out = dispatcher
            .dispatch_now(msg_envelope("r1", "/answer", SystemTime::now()))
            .await;
        assert!(matches!(out, DispatchOutcome::Handled { .. }));
        assert!(
            serde_json::to_string(&mock.recorded_callbacks()[0])
                .expect("json")
                .contains("answer=42")
        );
    }

    async fn take_and_reply(
        mut ctx: Context,
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
    ) -> &'static str {
        entered.notify_one();
        release.notified().await;
        if let Some(mut responder) = ctx.take_responder().await {
            let _ = responder.reply("owned").await;
        }
        "ignored-after-take"
    }

    #[tokio::test]
    async fn take_responder_transfers_ownership_and_concurrent_caps_inflight() {
        let mock = MockSender::new();
        let entered = Arc::new(tokio::sync::Notify::new());
        let entered_ref = Arc::clone(&entered);
        let release = Arc::new(tokio::sync::Notify::new());
        let release_ref = Arc::clone(&release);

        let router = Router::<()>::new()
            .command("take", move |ctx: Context| {
                take_and_reply(ctx, Arc::clone(&entered_ref), Arc::clone(&release_ref))
            })
            .expect("cmd");

        let dispatcher =
            Dispatcher::new(router, Arc::new(()), Sender::from_mock(Arc::clone(&mock)))
                .with_policy(DispatchPolicy::Concurrent { max_concurrency: 1 });

        let now = SystemTime::now();
        let first = dispatcher.admit(msg_envelope("r1", "/take", now)).await;
        let first = deferred(first.expect("admit"));
        entered.notified().await;

        let second = dispatcher.admit(msg_envelope("r2", "/take", now)).await;
        assert!(matches!(
            second.expect("admit"),
            AdmissionOutcome::Rejected { .. }
        ));

        release.notify_one();
        assert!(first.wait().await);
        assert!(dispatcher.wait_idle(Duration::from_secs(2)).await);
        assert_eq!(mock.recorded_callbacks().len(), 1);
        assert!(
            serde_json::to_string(&mock.recorded_callbacks()[0])
                .expect("json")
                .contains("owned")
        );
    }

    async fn panic_or_record(ctx: Context, seen: Arc<Mutex<Vec<String>>>) {
        let text = ctx.message().map_or_default(|m| m.content.clone());
        tokio::task::yield_now().await;
        assert!(text != "panic", "intentional handler panic");
        seen.lock().expect("lock").push(text);
    }

    #[tokio::test]
    async fn per_room_recovers_from_handler_panic_and_enforces_max_active_rooms() {
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_ref = Arc::clone(&seen);
        let router = Router::<()>::new()
            .on_message(move |ctx: Context| panic_or_record(ctx, Arc::clone(&seen_ref)));

        let dispatcher =
            Dispatcher::new(router, Arc::new(()), Sender::from_mock(MockSender::new()))
                .with_policy(DispatchPolicy::PerRoom {
                    max_concurrency: 2,
                    room_queue_capacity: 4,
                })
                .with_max_active_rooms(2);

        let now = SystemTime::now();
        let panicked = deferred(
            dispatcher
                .admit(msg_envelope("r1", "panic", now))
                .await
                .expect("admit"),
        );
        let after = deferred(
            dispatcher
                .admit(msg_envelope("r1", "after", now))
                .await
                .expect("admit"),
        );
        assert!(panicked.wait().await && after.wait().await);
        assert!(dispatcher.wait_idle(Duration::from_secs(2)).await);
        assert_eq!(dispatcher.active_room_count().await, 0);
        assert_eq!(*seen.lock().expect("lock"), vec!["after"]);
    }

    #[tokio::test]
    async fn error_reply_policy_does_not_resend_after_consumed_reply() {
        let mock = MockSender::new();
        let router = Router::<()>::new()
            .command("replied_then_fail", |mut ctx: Context| async move {
                let _ = ctx.reply("sent-once").await;
                Err::<&'static str, &'static str>("late-error")
            })
            .expect("cmd");
        let dispatcher =
            Dispatcher::new(router, Arc::new(()), Sender::from_mock(Arc::clone(&mock)))
                .with_error_reply_policy(ErrorReplyPolicy::Text("error-fallback".to_owned()));

        let out = dispatcher
            .dispatch_now(msg_envelope("r1", "/replied_then_fail", SystemTime::now()))
            .await;
        assert!(matches!(
            out,
            DispatchOutcome::HandlerFailed {
                error_reply: None,
                ..
            }
        ));
        assert_eq!(mock.recorded_callbacks().len(), 1);
    }

    #[derive(Debug)]
    struct WaitingMiddleware {
        wait_before: bool,
    }

    impl Middleware<()> for WaitingMiddleware {
        fn before<'a>(&'a self, _ctx: &'a mut Context) -> BoxFuture<'a, MiddlewareOutcome> {
            if self.wait_before {
                Box::pin(std::future::pending())
            } else {
                Box::pin(std::future::ready(MiddlewareOutcome::Continue))
            }
        }

        fn after<'a>(
            &'a self,
            _meta: &'a EventMeta,
            _outcome: &'a DispatchOutcome,
        ) -> BoxFuture<'a, ()> {
            Box::pin(std::future::pending())
        }
    }

    #[tokio::test(start_paused = true)]
    async fn middleware_cannot_hold_a_dispatch_slot_indefinitely() {
        for wait_before in [true, false] {
            let router = Router::new().middleware(Arc::new(WaitingMiddleware { wait_before }));
            let dispatcher =
                Dispatcher::new(router, Arc::new(()), Sender::from_mock(MockSender::new()))
                    .with_handler_timeout(Duration::from_millis(100));
            let outcome = tokio::time::timeout(
                Duration::from_secs(1),
                dispatcher.dispatch_now(msg_envelope("r", "hello", SystemTime::now())),
            )
            .await;
            assert!(outcome.is_ok());
        }
    }

    #[test]
    fn concurrency_configuration_accepts_large_limits_without_panicking() {
        let dispatcher = Dispatcher::new(
            Router::new(),
            Arc::new(()),
            Sender::from_mock(MockSender::new()),
        )
        .with_policy(DispatchPolicy::Concurrent {
            max_concurrency: usize::MAX,
        });
        assert!(matches!(
            dispatcher.policy(),
            DispatchPolicy::Concurrent { .. }
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn sequential_webhook_acknowledges_before_handler_completes() {
        let release = Arc::new(tokio::sync::Notify::new());
        let gate = Arc::clone(&release);
        let router =
            Router::new().on_message(move |_ctx: Context| Arc::clone(&gate).notified_owned());
        let dispatcher =
            Dispatcher::new(router, Arc::new(()), Sender::from_mock(MockSender::new()))
                .with_policy(DispatchPolicy::Sequential);
        let mut event = msg_envelope("room", "hello", SystemTime::now());
        event.source = IngressSource::Webhook;
        let ack = tokio::time::timeout(Duration::from_millis(800), dispatcher.admit(event)).await;
        assert!(matches!(ack, Ok(Ok(AdmissionOutcome::Deferred(_)))));
        release.notify_one();
        assert!(dispatcher.wait_idle(Duration::from_secs(1)).await);
    }

    #[cfg(feature = "webhook")]
    #[tokio::test]
    async fn webhook_bridge_exposes_its_dispatcher_for_bounded_shutdown() {
        let router = Router::new().on_message(|_ctx: Context| async {});
        let bridge = Bot::builder(BotToken::new("bridge-token").expect("token"))
            .router(router)
            .build_webhook_bridge(
                kakaotalk_bot::webhook::HeaderAuth::Disabled,
                Sender::from_mock(MockSender::new()),
            )
            .expect("bridge");
        assert!(bridge.sink().shutdown(Duration::from_millis(50)).await);
    }

    #[tokio::test]
    async fn shutdown_abandons_unfinished_deferred_work() {
        let router = Router::new().on_message(|_ctx: Context| std::future::pending::<()>());
        let dispatcher =
            Dispatcher::new(router, Arc::new(()), Sender::from_mock(MockSender::new()));
        let queued = dispatcher
            .admit(msg_envelope("room", "hello", SystemTime::now()))
            .await;
        let completion = deferred(queued.expect("admit"));
        assert!(!dispatcher.shutdown(Duration::from_millis(20)).await);
        assert!(!completion.wait().await);
    }

    #[tokio::test]
    async fn sequential_gateway_isolates_handler_panic() {
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_ref = Arc::clone(&seen);
        let router = Router::<()>::new()
            .on_message(move |ctx: Context| panic_or_record(ctx, Arc::clone(&seen_ref)));
        let dispatcher =
            Dispatcher::new(router, Arc::new(()), Sender::from_mock(MockSender::new()))
                .with_policy(DispatchPolicy::Sequential);
        let now = SystemTime::now();
        let panicked = dispatcher.admit(msg_envelope("r1", "panic", now)).await;
        assert_eq!(panicked.expect("admit"), AdmissionOutcome::Accepted);
        let after = dispatcher.admit(msg_envelope("r1", "after", now)).await;
        assert_eq!(after.expect("admit"), AdmissionOutcome::Accepted);
        assert_eq!(*seen.lock().expect("lock"), vec!["after"]);
    }

    #[tokio::test(start_paused = true)]
    async fn sequential_gateway_stays_active_until_synchronous_completion() {
        let order = Arc::new(Mutex::new(Vec::new()));
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let dispatcher = Dispatcher::new(
            build_gated_router(
                Arc::clone(&order),
                Arc::clone(&entered),
                Arc::clone(&release),
            ),
            Arc::new(()),
            Sender::from_mock(MockSender::new()),
        )
        .with_policy(DispatchPolicy::Sequential);
        let dispatcher = Arc::new(dispatcher);
        let running = Arc::clone(&dispatcher);
        let task = tokio::spawn(async move {
            running
                .admit(msg_envelope("room", "first", SystemTime::now()))
                .await
        });
        entered.notified().await;
        assert!(!task.is_finished());
        assert!(!dispatcher.wait_idle(Duration::from_millis(25)).await);
        let finish = async {
            tokio::task::yield_now().await;
            release.notify_one();
        };
        let (drained, ()) = tokio::join!(dispatcher.shutdown(Duration::from_secs(1)), finish);
        assert!(drained);
        assert_eq!(
            task.await.expect("join").expect("admit"),
            AdmissionOutcome::Accepted
        );
        assert_eq!(*order.lock().expect("lock"), ["first"]);
    }

    #[tokio::test(start_paused = true)]
    async fn sequential_gateway_shutdown_aborts_running_and_waiting_work() {
        let order = Arc::new(Mutex::new(Vec::new()));
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let dispatcher = Dispatcher::new(
            build_gated_router(
                Arc::clone(&order),
                Arc::clone(&entered),
                Arc::clone(&release),
            ),
            Arc::new(()),
            Sender::from_mock(MockSender::new()),
        )
        .with_policy(DispatchPolicy::Sequential);
        let dispatcher = Arc::new(dispatcher);
        let running = Arc::clone(&dispatcher);
        let first = tokio::spawn(async move {
            running
                .admit(msg_envelope("room", "first", SystemTime::now()))
                .await
        });
        entered.notified().await;
        let waiting = Arc::clone(&dispatcher);
        let second = tokio::spawn(async move {
            waiting
                .admit(msg_envelope("room", "second", SystemTime::now()))
                .await
        });
        tokio::task::yield_now().await;
        assert!(!dispatcher.shutdown(Duration::from_millis(25)).await);
        assert!(first.await.expect("join").is_err());
        assert!(second.await.expect("join").is_err());
        assert!(dispatcher.wait_idle(Duration::from_secs(1)).await);
        release.notify_one();
        tokio::task::yield_now().await;
        assert!(order.lock().expect("lock").is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn dropping_sequential_admission_cancels_its_handler() {
        let order = Arc::new(Mutex::new(Vec::new()));
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let dispatcher = Dispatcher::new(
            build_gated_router(
                Arc::clone(&order),
                Arc::clone(&entered),
                Arc::clone(&release),
            ),
            Arc::new(()),
            Sender::from_mock(MockSender::new()),
        )
        .with_policy(DispatchPolicy::Sequential);
        let dispatcher = Arc::new(dispatcher);
        let running = Arc::clone(&dispatcher);
        let task = tokio::spawn(async move {
            running
                .admit(msg_envelope("room", "first", SystemTime::now()))
                .await
        });
        entered.notified().await;
        task.abort();
        assert!(task.await.expect_err("canceled admission").is_cancelled());
        assert!(dispatcher.wait_idle(Duration::from_secs(1)).await);
        release.notify_one();
        tokio::task::yield_now().await;
        assert!(order.lock().expect("lock").is_empty());
    }

    #[tokio::test]
    async fn shutdown_closes_admission_for_every_dispatch_policy() {
        for policy in [
            DispatchPolicy::Sequential,
            DispatchPolicy::PerRoom {
                max_concurrency: 1,
                room_queue_capacity: 1,
            },
            DispatchPolicy::Concurrent { max_concurrency: 1 },
        ] {
            let dispatcher = Dispatcher::new(
                Router::new(),
                Arc::new(()),
                Sender::from_mock(MockSender::new()),
            )
            .with_policy(policy);
            assert!(dispatcher.shutdown(Duration::from_secs(1)).await);
            let gateway = msg_envelope("room", "hello", SystemTime::now());
            let mut webhook = msg_envelope("room", "hello", SystemTime::now());
            webhook.source = IngressSource::Webhook;
            assert!(dispatcher.admit(gateway).await.is_err());
            assert!(dispatcher.admit(webhook).await.is_err());
            assert!(dispatcher.wait_idle(Duration::ZERO).await);
            assert_eq!(dispatcher.active_room_count().await, 0);
        }
    }

    #[derive(Debug, Default)]
    struct CountingMiddleware {
        before_count: AtomicUsize,
        after_count: AtomicUsize,
    }

    impl Middleware<()> for CountingMiddleware {
        fn before<'a>(&'a self, _ctx: &'a mut Context<()>) -> BoxFuture<'a, MiddlewareOutcome> {
            self.before_count.fetch_add(1, Ordering::SeqCst);
            Box::pin(std::future::ready(MiddlewareOutcome::Continue))
        }

        fn after<'a>(
            &'a self,
            _meta: &'a EventMeta,
            _outcome: &'a DispatchOutcome,
        ) -> BoxFuture<'a, ()> {
            Box::pin(async move {
                tokio::task::yield_now().await;
                self.after_count.fetch_add(1, Ordering::SeqCst);
            })
        }
    }

    #[tokio::test]
    async fn after_hooks_run_only_for_middlewares_whose_before_ran() {
        let gate = Arc::new(GateMiddleware {
            block: true,
            after_count: AtomicUsize::new(0),
        });
        let counter = Arc::new(CountingMiddleware::default());
        let router = Router::<()>::new()
            .middleware(Arc::clone(&gate) as Arc<dyn Middleware<()>>)
            .middleware(Arc::clone(&counter) as Arc<dyn Middleware<()>>);
        let dispatcher =
            Dispatcher::new(router, Arc::new(()), Sender::from_mock(MockSender::new()));
        let outcome = dispatcher
            .dispatch_now(msg_envelope("r1", "hello", SystemTime::now()))
            .await;
        assert!(matches!(outcome, DispatchOutcome::ShortCircuited { .. }));
        assert_eq!(gate.after_count.load(Ordering::SeqCst), 1);
        assert_eq!(counter.before_count.load(Ordering::SeqCst), 0);
        assert_eq!(counter.after_count.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn after_hooks_still_run_when_the_handler_exhausts_its_budget() {
        let counter = Arc::new(CountingMiddleware::default());
        let router = Router::<()>::new()
            .middleware(Arc::clone(&counter) as Arc<dyn Middleware<()>>)
            .on_message(|_ctx: Context| std::future::pending::<()>());
        let dispatcher =
            Dispatcher::new(router, Arc::new(()), Sender::from_mock(MockSender::new()))
                .with_handler_timeout(Duration::from_millis(100));
        let outcome = dispatcher
            .dispatch_now(msg_envelope("r1", "hello", SystemTime::now()))
            .await;
        assert!(matches!(outcome, DispatchOutcome::TimedOut { .. }));
        assert_eq!(counter.before_count.load(Ordering::SeqCst), 1);
        assert_eq!(counter.after_count.load(Ordering::SeqCst), 1);
    }

    #[derive(Debug)]
    struct StuckAfterMiddleware;

    impl Middleware<()> for StuckAfterMiddleware {
        fn after<'a>(
            &'a self,
            _meta: &'a EventMeta,
            _outcome: &'a DispatchOutcome,
        ) -> BoxFuture<'a, ()> {
            Box::pin(std::future::pending())
        }
    }

    #[tokio::test(start_paused = true)]
    async fn after_hooks_get_a_short_fixed_budget() {
        let router = Router::<()>::new()
            .middleware(Arc::new(StuckAfterMiddleware) as Arc<dyn Middleware<()>>)
            .on_message(|_ctx: Context| async {});
        let dispatcher =
            Dispatcher::new(router, Arc::new(()), Sender::from_mock(MockSender::new()))
                .with_handler_timeout(Duration::from_secs(60));
        let started = tokio::time::Instant::now();
        let _ = dispatcher
            .dispatch_now(msg_envelope("r1", "hello", SystemTime::now()))
            .await;
        assert!(started.elapsed() <= Duration::from_secs(5));
    }

    #[tokio::test]
    async fn error_reply_is_sent_before_a_ttl_limited_budget_expires_the_token() {
        let mock = MockSender::new();
        let router = Router::<()>::new().on_message(|_ctx: Context| async {
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        let dispatcher =
            Dispatcher::new(router, Arc::new(()), Sender::from_mock(Arc::clone(&mock)))
                .with_error_reply_policy(ErrorReplyPolicy::Text("too slow".to_owned()));
        let age = kakaotalk_bot::model::CALLBACK_TOKEN_TTL
            .checked_sub(Duration::from_millis(1_500))
            .expect("ttl exceeds fixture margin");
        let received_at = SystemTime::now()
            .checked_sub(age)
            .expect("clock after epoch");
        let outcome = dispatcher
            .dispatch_now(msg_envelope("r1", "hello", received_at))
            .await;
        assert!(matches!(outcome, DispatchOutcome::TimedOut { .. }));
        assert_eq!(mock.recorded_callbacks().len(), 1);
    }
}
