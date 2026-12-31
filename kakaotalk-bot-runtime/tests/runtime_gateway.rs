#[cfg(feature = "gateway")]
#[cfg(test)]
mod runtime_gateway_tests {
    use std::assert_matches;
    use std::net::SocketAddr;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use futures_util::{SinkExt, StreamExt};
    use kakaotalk_bot::gateway::GatewayConfig;
    use kakaotalk_bot::model::BotToken;
    use kakaotalk_bot_runtime::ingress::{
        AdmissionOutcome, EventEnvelope, EventSink, LifecycleSignal, OverflowPolicy,
        RecordingLifecycleHook, SinkError,
    };
    use kakaotalk_bot_runtime::runtime::BotRuntime;
    use kakaotalk_bot_runtime::session::MemorySessionStore;
    use serde_json::{Value, json};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::{Notify, oneshot};
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::{WebSocketStream, accept_async};

    type ServerWs = WebSocketStream<TcpStream>;

    async fn accept_ws<F, Fut>(stream: TcpStream, handler: Arc<F>)
    where
        F: Fn(ServerWs) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        if let Ok(ws) = accept_async(stream).await {
            handler(ws).await;
        }
    }

    async fn spawn_ws_server<F, Fut>(handler: F) -> (SocketAddr, tokio::task::JoinHandle<()>)
    where
        F: Fn(ServerWs) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handler = Arc::new(handler);
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(accept_ws(stream, Arc::clone(&handler)));
            }
        });
        (addr, task)
    }

    fn dispatch_frame(seq: u64, content: &str) -> String {
        json!({
            "op": 0,
            "s": seq,
            "t": "MESSAGE_CREATE",
            "d": {
                "id": 10_000_i64 + i64::try_from(seq).expect("seq"),
                "content": content,
                "timestamp": "2026-12-09T00:00:00Z",
                "isChannelChatroom": false,
                "botGroupKey": "grp-1",
                "botUserKey": "usr-1",
                "callbackToken": "cb-1"
            }
        })
        .to_string()
    }

    async fn send_text(ws: &mut ServerWs, text: String) {
        ws.send(Message::Text(text.into())).await.expect("send");
    }

    async fn recv_json(ws: &mut ServerWs) -> Value {
        let Some(Ok(Message::Text(text))) = ws.next().await else {
            panic!("expected client json frame");
        };
        serde_json::from_str(text.as_str()).expect("json")
    }

    #[derive(Debug)]
    struct GateSink {
        release: Arc<Notify>,
        entered: Arc<Notify>,
        admitted_count: AtomicUsize,
    }

    impl GateSink {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                release: Arc::new(Notify::new()),
                entered: Arc::new(Notify::new()),
                admitted_count: AtomicUsize::new(0),
            })
        }
    }

    impl EventSink for GateSink {
        async fn admit(&self, _envelope: EventEnvelope) -> Result<AdmissionOutcome, SinkError> {
            self.entered.notify_one();
            self.release.notified().await;
            self.admitted_count.fetch_add(1, Ordering::SeqCst);
            Ok(AdmissionOutcome::Accepted)
        }
    }

    #[derive(Debug)]
    struct PanicSink;

    impl EventSink for PanicSink {
        async fn admit(&self, _envelope: EventEnvelope) -> Result<AdmissionOutcome, SinkError> {
            panic!("simulated sink panic");
        }
    }

    async fn wait_oneshot(rx: oneshot::Receiver<()>) {
        let _ = rx.await;
    }

    async fn serve_single_dispatch(mut ws: ServerWs) {
        handshake_ready(&mut ws, 10_000, "sess-panic").await;
        send_text(&mut ws, dispatch_frame(1, "boom")).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    }

    async fn exchange_one_heartbeat(ws: &mut ServerWs, hb_notify: &Notify) {
        let hb = recv_json(ws).await;
        assert_eq!(hb["op"], 1);
        send_text(ws, json!({"op": 11}).to_string()).await;
        hb_notify.notify_one();
    }

    async fn serve_backpressure_hb(mut ws: ServerWs, hb_notify: Arc<Notify>) {
        handshake_ready(&mut ws, 80, "sess-bp").await;
        send_text(&mut ws, dispatch_frame(1, "one")).await;
        send_text(&mut ws, dispatch_frame(2, "two")).await;
        send_text(&mut ws, dispatch_frame(3, "three")).await;
        exchange_one_heartbeat(&mut ws, &hb_notify).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    }

    async fn handshake_ready(ws: &mut ServerWs, interval_ms: u64, session_id: &str) {
        send_text(
            ws,
            json!({"op": 10, "d": {"heartbeat_interval": interval_ms}}).to_string(),
        )
        .await;
        let auth = recv_json(ws).await;
        assert_eq!(auth["op"], 2);
        send_text(
            ws,
            json!({"op": 3, "d": {"session_id": session_id, "bot": {"id": "b1"}}}).to_string(),
        )
        .await;
    }

    async fn serve_heartbeat_scenario(mut ws: ServerWs, hb_notify: Arc<Notify>) {
        handshake_ready(&mut ws, 80, "sess-rt").await;
        send_text(&mut ws, dispatch_frame(1, "slow")).await;
        let hb = recv_json(&mut ws).await;
        assert_eq!(hb["op"], 1);
        send_text(&mut ws, json!({"op": 11}).to_string()).await;
        hb_notify.notify_one();
        tokio::time::sleep(Duration::from_secs(5)).await;
    }

    async fn serve_overload_scenario(mut ws: ServerWs) {
        handshake_ready(&mut ws, 10_000, "sess-ov").await;
        send_text(&mut ws, dispatch_frame(1, "one")).await;
        send_text(&mut ws, dispatch_frame(2, "two")).await;
        send_text(&mut ws, dispatch_frame(3, "three")).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    }

    #[tokio::test]
    async fn slow_sink_does_not_block_heartbeat_and_checkpoint_waits_for_admit() {
        let heartbeat_seen = Arc::new(Notify::new());
        let hb_srv = Arc::clone(&heartbeat_seen);
        let (addr, server_task) =
            spawn_ws_server(move |ws| serve_heartbeat_scenario(ws, Arc::clone(&hb_srv))).await;

        let sink = GateSink::new();
        let store = Arc::new(MemorySessionStore::new());
        let hook = Arc::new(RecordingLifecycleHook::new());
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

        let token = BotToken::new("rt-token-1").expect("token");
        let runtime = BotRuntime::builder(token, Arc::clone(&sink))
            .gateway_config(GatewayConfig::new().with_url(format!("ws://{addr}")))
            .session_store(Arc::clone(&store))
            .lifecycle_hook(Arc::clone(&hook))
            .queue_capacity(8)
            .build()
            .expect("build");

        let handle = tokio::spawn(runtime.run_until(wait_oneshot(shutdown_rx)));
        sink.entered.notified().await;
        assert_eq!(store.snapshot().expect("saved").committed_sequence, 0);

        tokio::time::timeout(Duration::from_secs(2), heartbeat_seen.notified())
            .await
            .expect("heartbeat must fire while sink is blocked");

        sink.release.notify_one();
        let _ = shutdown_tx.send(());

        let report = handle.await.expect("join").expect("runtime ok");
        assert!(report.drained_cleanly);
        assert_eq!(report.admitted, 1);
        assert_eq!(store.snapshot().expect("saved").committed_sequence, 1);
        assert!(
            hook.signals()
                .iter()
                .any(|sig| matches!(sig, LifecycleSignal::ShutdownRequested))
        );
        server_task.abort();
    }

    #[tokio::test]
    async fn reject_newest_emits_overload_and_does_not_advance_past_dropped_gap() {
        let (addr, server_task) = spawn_ws_server(serve_overload_scenario).await;
        let sink = GateSink::new();
        let store = Arc::new(MemorySessionStore::new());
        let hook = Arc::new(RecordingLifecycleHook::new());
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

        let token = BotToken::new("rt-token-2").expect("token");
        let runtime = BotRuntime::builder(token, Arc::clone(&sink))
            .gateway_config(GatewayConfig::new().with_url(format!("ws://{addr}")))
            .session_store(Arc::clone(&store))
            .lifecycle_hook(Arc::clone(&hook))
            .queue_capacity(1)
            .overflow_policy(OverflowPolicy::RejectNewest)
            .build()
            .expect("build");

        let handle = tokio::spawn(runtime.run_until(wait_oneshot(shutdown_rx)));
        sink.entered.notified().await;
        tokio::time::sleep(Duration::from_millis(80)).await;
        sink.release.notify_waiters();
        tokio::time::sleep(Duration::from_millis(30)).await;
        sink.release.notify_waiters();
        let _ = shutdown_tx.send(());

        let report = handle.await.expect("join").expect("runtime ok");
        assert!(report.overloaded >= 1);
        assert!(store.snapshot().expect("saved").committed_sequence < 3);
        assert!(hook.signals().iter().any(|sig| matches!(
            sig,
            LifecycleSignal::QueueOverloaded {
                policy: OverflowPolicy::RejectNewest
            }
        )));
        server_task.abort();
    }

    #[derive(Debug)]
    struct SlowSink {
        entered: Arc<Notify>,
    }

    impl EventSink for SlowSink {
        async fn admit(&self, _envelope: EventEnvelope) -> Result<AdmissionOutcome, SinkError> {
            self.entered.notify_one();
            tokio::time::sleep(Duration::from_millis(40)).await;
            Ok(AdmissionOutcome::Accepted)
        }
    }

    async fn serve_burst_scenario(mut ws: ServerWs, entered: Arc<Notify>) {
        handshake_ready(&mut ws, 10_000, "sess-burst").await;
        send_text(&mut ws, dispatch_frame(1, "first")).await;
        entered.notified().await;
        for seq in 2..=5 {
            send_text(&mut ws, dispatch_frame(seq, "burst")).await;
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }

    #[tokio::test]
    async fn backpressure_buffers_a_burst_up_to_queue_capacity() {
        let entered = Arc::new(Notify::new());
        let srv_entered = Arc::clone(&entered);
        let (addr, server_task) =
            spawn_ws_server(move |ws| serve_burst_scenario(ws, Arc::clone(&srv_entered))).await;
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let sink = Arc::new(SlowSink { entered });
        let runtime = BotRuntime::builder(BotToken::new("rt-token-burst").expect("tok"), sink)
            .gateway_config(GatewayConfig::new().with_url(format!("ws://{addr}")))
            .queue_capacity(2)
            .overflow_policy(OverflowPolicy::Backpressure)
            .admit_timeout(Duration::from_secs(2))
            .shutdown_drain_timeout(Duration::from_secs(1))
            .build()
            .expect("build");
        let handle = tokio::spawn(runtime.run_until(wait_oneshot(shutdown_rx)));
        tokio::time::sleep(Duration::from_millis(500)).await;
        let _ = shutdown_tx.send(());
        let report = handle.await.expect("join").expect("runtime ok");
        assert_eq!((report.overloaded, report.admitted), (0, 5));
        server_task.abort();
    }

    #[tokio::test]
    async fn backpressure_saturation_keeps_heartbeats_alive_and_times_out() {
        let hb_seen = Arc::new(Notify::new());
        let hb_srv = Arc::clone(&hb_seen);
        let (addr, server_task) =
            spawn_ws_server(move |ws| serve_backpressure_hb(ws, Arc::clone(&hb_srv))).await;

        let sink = GateSink::new();
        let hook = Arc::new(RecordingLifecycleHook::new());
        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let runtime = BotRuntime::builder(BotToken::new("rt-token-3").expect("tok"), sink)
            .gateway_config(GatewayConfig::new().with_url(format!("ws://{addr}")))
            .lifecycle_hook(Arc::clone(&hook))
            .queue_capacity(1)
            .overflow_policy(OverflowPolicy::Backpressure)
            .admit_timeout(Duration::from_millis(60))
            .shutdown_drain_timeout(Duration::from_millis(120))
            .build()
            .expect("build");

        let handle = tokio::spawn(runtime.run_until(wait_oneshot(shutdown_rx)));
        tokio::time::timeout(Duration::from_secs(2), hb_seen.notified())
            .await
            .expect("heartbeat fires under backpressure saturation");
        let _ = shutdown_tx.send(());

        let report = handle.await.expect("join").expect("runtime ok");
        assert!(report.overloaded >= 1);
        assert!(hook.signals().iter().any(|sig| matches!(
            sig,
            LifecycleSignal::QueueOverloaded {
                policy: OverflowPolicy::Backpressure
            }
        )));
        server_task.abort();
    }

    #[tokio::test]
    async fn worker_panic_terminates_runtime_with_worker_panicked_error() {
        let (addr, server_task) = spawn_ws_server(serve_single_dispatch).await;
        let runtime = BotRuntime::builder(
            BotToken::new("rt-token-4").expect("tok"),
            Arc::new(PanicSink),
        )
        .gateway_config(GatewayConfig::new().with_url(format!("ws://{addr}")))
        .build()
        .expect("build");

        let result = tokio::time::timeout(
            Duration::from_secs(2),
            runtime.run_until(std::future::pending::<()>()),
        )
        .await
        .expect("must not spin after worker panic");
        assert_matches!(
            result,
            Err(kakaotalk_bot_runtime::runtime::RuntimeError::WorkerPanicked)
        );
        server_task.abort();
    }

    #[test]
    fn oversized_queue_is_a_build_error() {
        let result = BotRuntime::builder(
            BotToken::new("queue-limit").expect("token"),
            GateSink::new(),
        )
        .queue_capacity(usize::MAX)
        .build();
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn shutdown_interrupts_initial_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let url = format!("ws://{}", listener.local_addr().expect("address"));
        let runtime = BotRuntime::builder(
            BotToken::new("startup-stop").expect("token"),
            GateSink::new(),
        )
        .gateway_config(GatewayConfig::new().with_url(url))
        .build()
        .expect("runtime");
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let task = tokio::spawn(runtime.run_until(wait_oneshot(shutdown_rx)));
        let (_stream, _) = listener.accept().await.expect("connect");
        shutdown_tx.send(()).expect("shutdown");
        tokio::time::pause();
        let report = tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("shutdown deadline")
            .expect("task")
            .expect("shutdown");
        assert!(report.drained_cleanly);
        assert_eq!(report.admitted, 0);
    }

    async fn wait_until_saved(store: &MemorySessionStore) {
        while store.snapshot().is_none() {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn configured_resume_point_is_persisted_when_store_is_empty() {
        let (addr, server) = spawn_ws_server(|mut ws| async move {
            send_text(
                &mut ws,
                json!({"op":10,"d":{"heartbeat_interval":10_000}}).to_string(),
            )
            .await;
            let _ = ws.next().await;
            let _ = ws.next().await;
        })
        .await;
        let config = GatewayConfig::new()
            .with_url(format!("ws://{addr}"))
            .with_session(kakaotalk_bot::gateway::SessionState {
                session_id: "saved".to_owned(),
                last_sequence: 7,
            });
        let store = Arc::new(MemorySessionStore::new());
        let runtime = BotRuntime::builder(
            BotToken::new("initial-checkpoint").expect("token"),
            GateSink::new(),
        )
        .gateway_config(config)
        .session_store(Arc::clone(&store))
        .build()
        .expect("runtime");
        let wait_for_save = wait_until_saved(&store);
        let _ = tokio::time::timeout(Duration::from_secs(2), runtime.run_until(wait_for_save))
            .await
            .expect("progress")
            .expect("shutdown");
        assert_eq!(store.snapshot().expect("saved").committed_sequence, 7);
        server.abort();
    }
}
