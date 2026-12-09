#[cfg(feature = "gateway")]
#[cfg(test)]
mod gateway_driver {
    use std::net::SocketAddr;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use futures_util::{SinkExt, StreamExt};
    use kakaotalk_bot::event::Event;
    use kakaotalk_bot::gateway::{
        CLOSE_AUTH_FAILED, CLOSE_SERVER_RESTART, Gateway, GatewayConfig, GatewayError,
        SessionState, Signal,
    };
    use kakaotalk_bot::model::BotToken;
    use serde_json::{Value, json};
    use tokio::net::{TcpListener, TcpStream};
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::tungstenite::protocol::CloseFrame;
    use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
    use tokio_tungstenite::{WebSocketStream, accept_async};

    type ServerWs = WebSocketStream<TcpStream>;

    async fn accept_ws_conn<F, Fut>(stream: TcpStream, conn_idx: usize, handler: Arc<F>)
    where
        F: Fn(usize, ServerWs) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        if let Ok(ws) = accept_async(stream).await {
            handler(conn_idx, ws).await;
        }
    }

    async fn spawn_ws_server<F, Fut>(handler: F) -> (SocketAddr, tokio::task::JoinHandle<()>)
    where
        F: Fn(usize, ServerWs) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handler = Arc::new(handler);
        let counter = Arc::new(AtomicUsize::new(0));
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let conn_idx = counter.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(accept_ws_conn(stream, conn_idx, Arc::clone(&handler)));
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
                "id": 558_185_822_630_215_770_i64 + i64::try_from(seq).expect("seq fits"),
                "content": content,
                "timestamp": "2026-06-09T12:34:56.789Z",
                "isChannelChatroom": false,
                "botGroupKey": "bgk_test",
                "botUserKey": "buk_test",
                "callbackToken": "cb_test"
            }
        })
        .to_string()
    }

    async fn send_text(ws: &mut ServerWs, text: String) {
        ws.send(Message::Text(text.into())).await.expect("send");
    }

    async fn recv_json(ws: &mut ServerWs) -> Value {
        let Some(Ok(Message::Text(text))) = ws.next().await else {
            panic!("expected text frame from client");
        };
        serde_json::from_str(text.as_str()).expect("valid json")
    }

    async fn close_with(ws: &mut ServerWs, code: u16, reason: &'static str) {
        let _ = ws
            .close(Some(CloseFrame {
                code: CloseCode::from(code),
                reason: reason.into(),
            }))
            .await;
    }

    async fn flood_dispatches(mut sink: futures_util::stream::SplitSink<ServerWs, Message>) {
        for seq in 1..=2_000 {
            let frame = Message::Text(dispatch_frame(seq, "flood").into());
            if sink.send(frame).await.is_err() {
                return;
            }
        }
    }

    async fn consume_slowly(gw: &mut Gateway) {
        while let Some(Ok(_)) = gw.next().await {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }

    async fn serve_flood_and_watch_heartbeat(
        _: usize,
        mut ws: ServerWs,
        heartbeat_seen: Arc<tokio::sync::Notify>,
    ) {
        send_text(
            &mut ws,
            json!({"op": 10, "d": {"heartbeat_interval": 50}}).to_string(),
        )
        .await;
        let _identify = recv_json(&mut ws).await;
        send_text(
            &mut ws,
            json!({"op": 3, "d": {"session_id": "flood", "bot": {"id": "b1"}}}).to_string(),
        )
        .await;
        let (sink, mut stream) = ws.split();
        let flood = tokio::spawn(flood_dispatches(sink));
        while let Some(Ok(Message::Text(text))) = stream.next().await {
            let frame: Value = serde_json::from_str(text.as_str()).expect("json");
            if frame["op"] == 1 {
                heartbeat_seen.notify_one();
                break;
            }
        }
        flood.abort();
        tokio::time::sleep(Duration::from_secs(5)).await;
    }

    #[tokio::test]
    async fn heartbeat_is_sent_while_frames_stay_buffered() {
        let heartbeat_seen = Arc::new(tokio::sync::Notify::new());
        let seen = Arc::clone(&heartbeat_seen);
        let (addr, server) = spawn_ws_server(move |idx, ws| {
            serve_flood_and_watch_heartbeat(idx, ws, Arc::clone(&seen))
        })
        .await;
        let token = BotToken::new("flood-token").expect("token");
        let mut gw = Gateway::connect(token, GatewayConfig::new().with_url(format!("ws://{addr}")))
            .await
            .expect("connect");
        tokio::select! {
            () = heartbeat_seen.notified() => {}
            () = consume_slowly(&mut gw) => panic!("gateway stream ended before a heartbeat"),
            () = tokio::time::sleep(Duration::from_secs(1)) => panic!("heartbeat starved by buffered frames"),
        }
        server.abort();
    }

    async fn serve_resume_first_conn(mut ws: ServerWs, auth: &Value) {
        assert_eq!(auth["op"], 2);
        send_text(
            &mut ws,
            json!({"op": 3, "d": {"session_id": "sess_a", "bot": {"id": "bot_1"}}}).to_string(),
        )
        .await;
        send_text(&mut ws, dispatch_frame(1, "first")).await;
        assert_eq!(recv_json(&mut ws).await["op"], 1);
        send_text(&mut ws, json!({"op": 11}).to_string()).await;
        close_with(&mut ws, CLOSE_SERVER_RESTART, "restarting").await;
    }

    async fn serve_resume_second_conn(mut ws: ServerWs, auth: &Value) {
        assert_eq!(
            (&auth["op"], &auth["d"]["session_id"], &auth["d"]["seq"]),
            (&json!(6), &json!("sess_a"), &json!(1))
        );
        send_text(&mut ws, dispatch_frame(2, "second")).await;
        close_with(&mut ws, CLOSE_AUTH_FAILED, "revoked").await;
    }

    async fn serve_resume_scenario(conn_idx: usize, mut ws: ServerWs) {
        send_text(
            &mut ws,
            json!({"op": 10, "d": {"heartbeat_interval": 10_000}}).to_string(),
        )
        .await;
        let auth = recv_json(&mut ws).await;
        if conn_idx == 0 {
            serve_resume_first_conn(ws, &auth).await;
        } else {
            serve_resume_second_conn(ws, &auth).await;
        }
    }

    async fn send_hello_and_recv_resume(ws: &mut ServerWs) -> Value {
        send_text(
            ws,
            json!({"op": 10, "d": {"heartbeat_interval": 10_000}}).to_string(),
        )
        .await;
        let auth = recv_json(ws).await;
        assert_eq!(auth["op"], 6);
        assert_eq!(recv_json(ws).await["op"], 1);
        send_text(ws, json!({"op": 11}).to_string()).await;
        auth
    }

    async fn serve_missed_ack_scenario(conn_idx: usize, mut ws: ServerWs) {
        let auth = send_hello_and_recv_resume(&mut ws).await;
        if conn_idx == 0 {
            assert_eq!(
                (&auth["d"]["session_id"], &auth["d"]["seq"]),
                (&json!("persisted_sess"), &json!(42))
            );
            assert_eq!(recv_json(&mut ws).await["op"], 1);
        }
        let _ = ws.next().await;
    }

    #[tokio::test]
    async fn duplicate_token_connection_is_rejected_until_dropped() {
        let (addr, server) = spawn_ws_server(|_, mut ws| async move {
            send_text(
                &mut ws,
                json!({"op": 10, "d": {"heartbeat_interval": 40_000}}).to_string(),
            )
            .await;
            let _ = recv_json(&mut ws).await;
            send_text(
                &mut ws,
                json!({"op": 3, "d": {"session_id": "s1", "bot": {"id": "b1"}}}).to_string(),
            )
            .await;
            let _ = ws.next().await;
        })
        .await;

        let token = BotToken::new("unique-guard-token").expect("token");
        let url = format!("ws://{addr}/fixture-secret");
        assert!(!format!("{:?}", GatewayConfig::new().with_url(&url)).contains("fixture-secret"));
        let gw1 = Gateway::connect(token.clone(), GatewayConfig::new().with_url(url.clone()))
            .await
            .expect("first connects");
        assert!(!format!("{gw1:?}").contains("fixture-secret"));
        let dup = Gateway::connect(token.clone(), GatewayConfig::new().with_url(url.clone()))
            .await
            .expect_err("duplicate rejected");
        assert!(matches!(dup, GatewayError::AlreadyConnected));

        drop(gw1);
        let gw2 = Gateway::connect(token, GatewayConfig::new().with_url(url))
            .await
            .expect("connects after drop");
        assert_eq!(gw2.bot_id(), Some("b1"));
        server.abort();
    }

    #[tokio::test]
    async fn heartbeat_resume_and_cancel_safe_next_with_frozen_clock() {
        let (addr, server) = spawn_ws_server(serve_resume_scenario).await;
        let token = BotToken::new("frozen-clock-token").expect("token");
        let mut gw = Gateway::connect(token, GatewayConfig::new().with_url(format!("ws://{addr}")))
            .await
            .expect("connect");

        let first = gw.next().await.expect("some").expect("ok");
        assert!(matches!(first, Signal::Dispatch(d) if d.sequence == Some(1)));

        tokio::time::pause();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), gw.next())
                .await
                .is_err()
        );

        let disconnected = gw.next().await.expect("some").expect("ok");
        assert!(matches!(
            disconnected,
            Signal::Disconnected {
                code: Some(1001),
                ..
            }
        ));
        assert!(matches!(
            gw.next().await.expect("some").expect("ok"),
            Signal::Resumed
        ));

        let second = gw.next().await.expect("some").expect("ok");
        assert!(matches!(
            second,
            Signal::Dispatch(d)
                if d.sequence == Some(2)
                    && matches!(d.event, Event::MessageCreate(ref m) if m.content == "second")
        ));
        assert!(matches!(
            gw.next().await.expect("err"),
            Err(GatewayError::AuthFailed { .. })
        ));
        assert!(gw.next().await.is_none());
        server.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn missed_heartbeat_ack_triggers_reconnect_and_saved_session_resumes() {
        let (addr, server) = spawn_ws_server(serve_missed_ack_scenario).await;
        let saved = SessionState {
            session_id: "persisted_sess".to_owned(),
            last_sequence: 42,
        };
        let token = BotToken::new("resume-saved-token").expect("token");
        let config = GatewayConfig::new()
            .with_url(format!("ws://{addr}"))
            .with_session(saved.clone());
        let mut gw = Gateway::connect(token, config).await.expect("connect");
        assert_eq!(gw.session(), Some(saved));

        assert!(matches!(
            gw.next().await.expect("some").expect("ok"),
            Signal::Resumed
        ));
        assert!(matches!(
            gw.next().await.expect("some").expect("ok"),
            Signal::Disconnected { code: None, .. }
        ));
        assert!(matches!(
            gw.next().await.expect("some").expect("ok"),
            Signal::Resumed
        ));
        server.abort();
    }

    async fn serve_silent_first(mut ws: ServerWs, auth: &Value) {
        assert_eq!(auth["op"], 2);
        send_text(
            &mut ws,
            json!({"op": 3, "d": {"session_id": "s_hang", "bot": {"id": "b"}}}).to_string(),
        )
        .await;
        close_with(&mut ws, CLOSE_SERVER_RESTART, "drop").await;
    }

    async fn serve_silent_third(mut ws: ServerWs, auth: &Value) {
        assert_eq!(auth["op"], 6);
        assert_eq!(recv_json(&mut ws).await["op"], 1);
        send_text(&mut ws, json!({"op": 11}).to_string()).await;
        close_with(&mut ws, CLOSE_AUTH_FAILED, "done").await;
    }

    async fn serve_silent_then_recover(conn_idx: usize, mut ws: ServerWs) {
        if conn_idx == 1 {
            let _ = ws.next().await;
            return;
        }
        send_text(
            &mut ws,
            json!({"op": 10, "d": {"heartbeat_interval": 40_000}}).to_string(),
        )
        .await;
        let auth = recv_json(&mut ws).await;
        if conn_idx == 0 {
            serve_silent_first(ws, &auth).await;
        } else {
            serve_silent_third(ws, &auth).await;
        }
    }

    #[tokio::test]
    async fn silent_reconnect_handshake_times_out_and_terminal_releases_lease() {
        let (addr, server) = spawn_ws_server(serve_silent_then_recover).await;
        let token = BotToken::new("silent-handshake-token").expect("token");
        let url = format!("ws://{addr}");
        let mut gw = Gateway::connect(token.clone(), GatewayConfig::new().with_url(url.clone()))
            .await
            .expect("connect");

        assert!(matches!(
            gw.next().await.expect("some").expect("ok"),
            Signal::Disconnected {
                code: Some(1001),
                ..
            }
        ));
        tokio::time::pause();
        assert!(
            tokio::time::timeout(Duration::from_millis(100), gw.next())
                .await
                .is_err()
        );
        assert!(matches!(
            gw.next().await.expect("some").expect("ok"),
            Signal::Disconnected { code: None, .. }
        ));
        assert!(matches!(
            gw.next().await.expect("some").expect("ok"),
            Signal::Resumed
        ));
        assert!(matches!(
            gw.next().await.expect("err"),
            Err(GatewayError::AuthFailed { .. })
        ));
        assert!(gw.next().await.is_none());

        let reopened = Gateway::connect(token, GatewayConfig::new().with_url(url)).await;
        assert!(!matches!(reopened, Err(GatewayError::AlreadyConnected)));
        server.abort();
    }

    #[tokio::test]
    async fn upgrade_has_a_deadline_before_hello() {
        use kakaotalk_bot::gateway::HANDSHAKE_TIMEOUT;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("listener");
        let url = format!("ws://{}", listener.local_addr().expect("address"));
        let task = tokio::spawn(Gateway::connect(
            BotToken::new("upgrade-deadline").expect("token"),
            GatewayConfig::new().with_url(url),
        ));
        let (_connection, _) = listener.accept().await.expect("connected");
        tokio::time::pause();
        let result = tokio::time::timeout(HANDSHAKE_TIMEOUT * 2, task).await;
        assert!(matches!(result, Ok(Ok(Err(GatewayError::Connect { .. })))));
    }

    async fn serve_unexpected_handshake(_: usize, mut ws: ServerWs) {
        for _ in 0..9 {
            send_text(&mut ws, r#"{"op":99}"#.to_owned()).await;
        }
        send_text(
            &mut ws,
            r#"{"op":10,"d":{"heartbeat_interval":1000}}"#.to_owned(),
        )
        .await;
        let _ = ws.next().await;
        let _ = ws
            .send(Message::text(
                r#"{"op":3,"d":{"session_id":"s","bot":{"id":"1"}}}"#,
            ))
            .await;
    }

    #[tokio::test]
    async fn initial_handshake_bounds_deferred_signals() {
        let (addr, server) = spawn_ws_server(serve_unexpected_handshake).await;
        let result = Gateway::connect(
            BotToken::new("pending-frames").expect("token"),
            GatewayConfig::new().with_url(format!("ws://{addr}")),
        )
        .await;
        server.abort();
        assert!(matches!(result, Err(GatewayError::HandshakeClosed { .. })));
    }

    #[tokio::test]
    async fn ambiguous_gateway_urls_fail_during_configuration() {
        for value in [
            "ws://user@127.0.0.1:0/gateway",
            "ws://127.0.0.1:0/gateway#fragment",
            r"ws://127.0.0.1:0/a\b",
            "https://127.0.0.1:0/gateway",
        ] {
            let result = Gateway::connect(
                BotToken::new("url-validation").expect("token"),
                GatewayConfig::new().with_url(value),
            )
            .await;
            assert!(
                matches!(result, Err(GatewayError::Connect { detail }) if detail == "invalid gateway URL")
            );
        }
    }
}
