use std::time::{Duration, SystemTime, UNIX_EPOCH};

use kakaotalk_bot::event::parse_dispatch_value;
use kakaotalk_bot_runtime::ingress::{EventEnvelope, IngressSource};
use serde_json::{Value, json};

pub const DEFAULT_TEST_EPOCH_SECS: u64 = 1_700_000_000;

pub fn default_test_epoch() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(DEFAULT_TEST_EPOCH_SECS)
}

#[derive(Clone)]
pub struct EventBuilder {
    sequence: Option<u64>,
    source: IngressSource,
    received_at: SystemTime,
    bot_instance: Option<String>,
    session_id: Option<String>,
    session_generation: u64,
    callback_token: Option<String>,
    timestamp: String,
    is_channel_chatroom: bool,
    message_id: i64,
}

impl std::fmt::Debug for EventBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventBuilder")
            .field("source", &self.source)
            .field("sequence", &self.sequence)
            .field("session_generation", &self.session_generation)
            .finish_non_exhaustive()
    }
}

impl Default for EventBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl EventBuilder {
    pub fn new() -> Self {
        Self {
            sequence: Some(1),
            source: IngressSource::Gateway,
            received_at: default_test_epoch(),
            bot_instance: None,
            session_id: None,
            session_generation: 1,
            callback_token: Some("cb-test-token".to_owned()),
            timestamp: "2026-12-09T00:00:00Z".to_owned(),
            is_channel_chatroom: false,
            message_id: 1001,
        }
    }

    #[must_use]
    pub const fn sequence(mut self, seq: Option<u64>) -> Self {
        self.sequence = seq;
        self
    }

    #[must_use]
    pub const fn source(mut self, source: IngressSource) -> Self {
        self.source = source;
        self
    }

    #[must_use]
    pub const fn received_at(mut self, at: SystemTime) -> Self {
        self.received_at = at;
        self
    }

    #[must_use]
    pub fn bot_instance(mut self, instance: impl Into<String>) -> Self {
        self.bot_instance = Some(instance.into());
        self
    }

    #[must_use]
    pub fn session(mut self, session_id: impl Into<String>, generation: u64) -> Self {
        self.session_id = Some(session_id.into());
        self.session_generation = generation;
        self
    }

    #[must_use]
    pub fn callback_token(mut self, token: Option<String>) -> Self {
        self.callback_token = token;
        self
    }

    #[must_use]
    pub const fn message_id(mut self, id: i64) -> Self {
        self.message_id = id;
        self
    }

    #[must_use]
    pub const fn channel_chatroom(mut self, is_channel: bool) -> Self {
        self.is_channel_chatroom = is_channel;
        self
    }

    pub fn message_create(&self, group_key: &str, user_key: &str, content: &str) -> EventEnvelope {
        let mut data = json!({
            "id": self.message_id,
            "content": content,
            "timestamp": self.timestamp,
            "isChannelChatroom": self.is_channel_chatroom,
            "botGroupKey": group_key,
            "botUserKey": user_key,
        });
        insert_callback_token(&mut data, self.callback_token.as_deref());
        self.finish("MESSAGE_CREATE", data)
    }

    pub fn entrance(&self, group_key: &str, inviter_key: &str) -> EventEnvelope {
        let mut data = json!({
            "botGroupKey": group_key,
            "inviter": { "botUserKey": inviter_key },
            "params": {},
            "timestamp": self.timestamp,
        });
        insert_callback_token(&mut data, self.callback_token.as_deref());
        self.finish("ENTRANCE", data)
    }

    pub fn chat_join(&self, group_key: &str, user_key: &str) -> EventEnvelope {
        let mut data = json!({
            "botGroupKey": group_key,
            "user": { "botUserKey": user_key },
            "timestamp": self.timestamp,
        });
        insert_callback_token(&mut data, self.callback_token.as_deref());
        self.finish("CHAT_JOIN", data)
    }

    pub fn leave(&self, group_key: &str) -> EventEnvelope {
        let data = json!({
            "botGroupKey": group_key,
            "timestamp": self.timestamp,
        });
        self.finish("LEAVE", data)
    }

    pub fn ad_reward(&self, group_key: &str, viewer_key: &str) -> EventEnvelope {
        let mut data = json!({
            "botGroupKey": group_key,
            "viewer": { "botUserKey": viewer_key },
            "params": {},
            "timestamp": self.timestamp,
        });
        insert_callback_token(&mut data, self.callback_token.as_deref());
        self.finish("AD_REWARD", data)
    }

    pub fn unrecognized(&self, kind: &str, data: Value) -> EventEnvelope {
        self.finish(kind, data)
    }

    fn finish(&self, event_type: &str, data: Value) -> EventEnvelope {
        let mut obj = serde_json::Map::with_capacity(4);
        obj.insert("op".to_owned(), Value::from(0));
        obj.insert("t".to_owned(), Value::from(event_type));
        obj.insert("d".to_owned(), data);
        if let Some(seq) = self.sequence {
            obj.insert("s".to_owned(), Value::from(seq));
        }
        let dispatch = parse_dispatch_value(Value::Object(obj), self.received_at)
            .expect("valid fixture dispatch");
        let mut envelope = EventEnvelope::new(dispatch, self.source, self.received_at);
        envelope.bot_instance.clone_from(&self.bot_instance);
        envelope.session_id.clone_from(&self.session_id);
        envelope.session_generation = self.session_generation;
        envelope
    }
}

fn insert_callback_token(data: &mut Value, token: Option<&str>) {
    if let Some(tok) = token
        && let Some(obj) = data.as_object_mut()
    {
        obj.insert("callbackToken".to_owned(), Value::String(tok.to_owned()));
    }
}
