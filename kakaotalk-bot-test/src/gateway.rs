use std::net::SocketAddr;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::{WebSocketStream, accept_async};

#[derive(Debug)]
pub struct TestGatewayServer {
    listener: TcpListener,
    addr: SocketAddr,
}

impl TestGatewayServer {
    pub async fn bind() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback test gateway");
        let addr = listener.local_addr().expect("local addr");
        Self { listener, addr }
    }

    pub fn url(&self) -> String {
        format!("ws://{}", self.addr)
    }

    pub const fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub async fn accept(&self) -> TestGatewayConn {
        let (stream, _) = self.listener.accept().await.expect("accept tcp");
        let ws = accept_async(stream).await.expect("accept ws");
        TestGatewayConn { ws }
    }
}

#[derive(Debug)]
pub struct TestGatewayConn {
    ws: WebSocketStream<TcpStream>,
}

impl TestGatewayConn {
    pub async fn send_hello(&mut self, heartbeat_interval_ms: u64) {
        self.send_json(&json!({
            "op": 10,
            "d": { "heartbeat_interval": heartbeat_interval_ms }
        }))
        .await;
    }

    pub async fn send_ready(&mut self, session_id: &str, bot_id: &str) {
        self.send_json(&json!({
            "op": 3,
            "d": {
                "session_id": session_id,
                "bot": { "id": bot_id }
            }
        }))
        .await;
    }

    pub async fn send_message_dispatch(&mut self, seq: u64, group_key: &str, content: &str) {
        let id = 10_000_i64 + i64::try_from(seq).expect("seq fits i64");
        self.send_json(&json!({
            "op": 0,
            "s": seq,
            "t": "MESSAGE_CREATE",
            "d": {
                "id": id,
                "content": content,
                "timestamp": "2026-12-09T00:00:00Z",
                "isChannelChatroom": false,
                "botGroupKey": group_key,
                "botUserKey": "usr-test",
                "callbackToken": format!("cb-seq-{seq}")
            }
        }))
        .await;
    }

    pub async fn recv_json(&mut self) -> Value {
        loop {
            match self.ws.next().await {
                Some(Ok(Message::Text(text))) => {
                    return serde_json::from_str(text.as_str()).expect("valid json frame");
                }
                Some(Ok(Message::Ping(payload))) => {
                    self.ws
                        .send(Message::Pong(payload))
                        .await
                        .expect("send ws pong");
                }
                Some(Ok(Message::Pong(_))) => {}
                other => {
                    panic!("expected text frame from gateway client, got: {other:?}");
                }
            }
        }
    }

    pub async fn expect_identify(&mut self) -> Value {
        let frame = self.recv_json().await;
        assert_eq!(frame["op"], 2, "expected IDENTIFY (op 2)");
        frame
    }

    pub async fn expect_resume(&mut self) -> Value {
        let frame = self.recv_json().await;
        assert_eq!(frame["op"], 6, "expected RESUME (op 6)");
        frame
    }

    pub async fn expect_heartbeat_and_ack(&mut self) {
        let frame = self.recv_json().await;
        assert_eq!(frame["op"], 1, "expected HEARTBEAT (op 1)");
        self.send_json(&json!({ "op": 11 })).await;
    }

    pub async fn send_json(&mut self, value: &Value) {
        self.ws
            .send(Message::Text(value.to_string().into()))
            .await
            .expect("send ws text");
    }

    pub async fn close(&mut self, code: u16, reason: &str) {
        let _ = self
            .ws
            .close(Some(CloseFrame {
                code: CloseCode::from(code),
                reason: reason.to_owned().into(),
            }))
            .await;
    }
}
