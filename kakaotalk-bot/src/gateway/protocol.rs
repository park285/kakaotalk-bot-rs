use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::model::BotToken;

pub const DEFAULT_GATEWAY_URL: &str = "wss://bot-gateway.kakao.com/gateway";

pub const OP_DISPATCH: u64 = 0;
pub const OP_HEARTBEAT: u64 = 1;
pub const OP_IDENTIFY: u64 = 2;
pub const OP_READY: u64 = 3;
pub const OP_RESUME: u64 = 6;
pub const OP_HELLO: u64 = 10;
pub const OP_HEARTBEAT_ACK: u64 = 11;

pub const CLOSE_SERVER_RESTART: u16 = 1001;
pub const CLOSE_AUTH_FAILED: u16 = 4001;
pub const CLOSE_INVALID_PAYLOAD: u16 = 4003;
pub const CLOSE_REPLACED: u16 = 4004;
pub const CLOSE_SESSION_TIMEOUT: u16 = 4009;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionState {
    pub session_id: String,
    pub last_sequence: u64,
}

impl fmt::Debug for SessionState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SessionState")
            .field("session_id", &"[REDACTED]")
            .field("last_sequence", &self.last_sequence)
            .finish()
    }
}

#[derive(Deserialize)]
pub struct HelloData {
    pub heartbeat_interval: u64,
}

#[derive(Deserialize)]
pub struct ReadyBot {
    pub id: String,
}

#[derive(Deserialize)]
pub struct ReadyData {
    pub session_id: String,
    pub bot: ReadyBot,
}

pub fn encode_heartbeat() -> String {
    json!({ "op": OP_HEARTBEAT }).to_string()
}

pub fn encode_identify(token: &BotToken) -> String {
    json!({
        "op": OP_IDENTIFY,
        "d": {
            "token": token.expose(),
        }
    })
    .to_string()
}

pub fn encode_resume(token: &BotToken, session: &SessionState) -> String {
    json!({
        "op": OP_RESUME,
        "d": {
            "token": token.expose(),
            "session_id": session.session_id,
            "seq": session.last_sequence,
        }
    })
    .to_string()
}

#[derive(Deserialize)]
pub struct IncomingFrame {
    pub op: u64,
    #[serde(default)]
    pub s: Option<u64>,
    #[serde(default)]
    pub t: Option<String>,
    #[serde(default)]
    pub d: Option<Value>,
}

pub fn parse_hello(data: Value) -> Option<HelloData> {
    serde_json::from_value(data).ok()
}

pub fn parse_ready(data: Value) -> Option<ReadyData> {
    serde_json::from_value(data).ok()
}
