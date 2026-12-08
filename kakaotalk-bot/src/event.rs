use std::time::SystemTime;

use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};
use thiserror::Error;

use crate::model::{BotGroupKey, BotUserKey, CallbackToken, TokenError};

pub const OP_DISPATCH: u64 = 0;

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum EventError {
    #[error("invalid event JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unexpected opcode {actual}; expected DISPATCH (0)")]
    UnexpectedOpcode { actual: u64 },
    #[error("missing DISPATCH event type field `t`")]
    MissingEventType,
    #[error("missing DISPATCH payload field `d`")]
    MissingPayload,
    #[error("invalid callbackToken in event: {0}")]
    InvalidCallbackToken(#[from] TokenError),
}

#[derive(Debug)]
pub struct Dispatch {
    pub sequence: Option<u64>,
    pub event: Event,
}

#[derive(Debug)]
#[non_exhaustive]
pub enum Event {
    MessageCreate(MessageCreateEvent),
    Entrance(EntranceEvent),
    ChatJoin(ChatJoinEvent),
    Leave(LeaveEvent),
    AdReward(AdRewardEvent),
    Unrecognized { kind: String, data: Value },
}

impl Event {
    pub const fn bot_group_key(&self) -> Option<&BotGroupKey> {
        match self {
            Self::MessageCreate(event) => Some(&event.bot_group_key),
            Self::Entrance(event) => Some(&event.bot_group_key),
            Self::ChatJoin(event) => Some(&event.bot_group_key),
            Self::Leave(event) => Some(&event.bot_group_key),
            Self::AdReward(event) => Some(&event.bot_group_key),
            Self::Unrecognized { .. } => None,
        }
    }

    #[must_use]
    pub const fn take_callback_token(&mut self) -> Option<CallbackToken> {
        match self {
            Self::MessageCreate(event) => event.callback_token.take(),
            Self::Entrance(event) => event.callback_token.take(),
            Self::ChatJoin(event) => event.callback_token.take(),
            Self::AdReward(event) => event.callback_token.take(),
            Self::Leave(_) | Self::Unrecognized { .. } => None,
        }
    }
}

#[derive(Debug)]
#[non_exhaustive]
pub struct MessageCreateEvent {
    pub id: i64,
    pub content: String,
    pub timestamp: String,
    pub is_channel_chatroom: bool,
    pub bot_group_key: BotGroupKey,
    pub bot_user_key: BotUserKey,
    pub callback_token: Option<CallbackToken>,
}

#[derive(Debug)]
#[non_exhaustive]
pub struct EntranceEvent {
    pub bot_group_key: BotGroupKey,
    pub inviter: BotUserKey,
    pub params: Map<String, Value>,
    pub timestamp: String,
    pub callback_token: Option<CallbackToken>,
}

#[derive(Debug)]
#[non_exhaustive]
pub struct ChatJoinEvent {
    pub bot_group_key: BotGroupKey,
    pub user: BotUserKey,
    pub timestamp: String,
    pub callback_token: Option<CallbackToken>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LeaveEvent {
    pub bot_group_key: BotGroupKey,
    pub timestamp: String,
}

#[derive(Debug)]
#[non_exhaustive]
pub struct AdRewardEvent {
    pub bot_group_key: BotGroupKey,
    pub viewer: BotUserKey,
    pub params: Map<String, Value>,
    pub timestamp: String,
    pub callback_token: Option<CallbackToken>,
}

#[derive(Deserialize)]
struct DispatchEnvelope {
    op: u64,
    #[serde(default)]
    s: Option<u64>,
    #[serde(default)]
    t: Option<String>,
    #[serde(default)]
    d: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UserRefWire {
    bot_user_key: BotUserKey,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MessageCreateWire {
    id: i64,
    content: String,
    timestamp: String,
    is_channel_chatroom: bool,
    bot_group_key: BotGroupKey,
    bot_user_key: BotUserKey,
    #[serde(default)]
    callback_token: Option<String>,
}

fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EntranceWire {
    bot_group_key: BotGroupKey,
    inviter: UserRefWire,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    params: Map<String, Value>,
    timestamp: String,
    #[serde(default)]
    callback_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatJoinWire {
    bot_group_key: BotGroupKey,
    user: UserRefWire,
    timestamp: String,
    #[serde(default)]
    callback_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LeaveWire {
    bot_group_key: BotGroupKey,
    timestamp: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AdRewardWire {
    bot_group_key: BotGroupKey,
    viewer: UserRefWire,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    params: Map<String, Value>,
    timestamp: String,
    #[serde(default)]
    callback_token: Option<String>,
}

fn restore_optional_token(
    raw: Option<String>,
    received_at: SystemTime,
) -> Result<Option<CallbackToken>, EventError> {
    raw.map(|value| CallbackToken::restore(value, received_at))
        .transpose()
        .map_err(EventError::from)
}

fn decode_event(kind: String, data: Value, received_at: SystemTime) -> Result<Event, EventError> {
    match kind.as_str() {
        "MESSAGE_CREATE" => decode_message_create(data, received_at),
        "ENTRANCE" => decode_entrance(data, received_at),
        "CHAT_JOIN" => decode_chat_join(data, received_at),
        "LEAVE" => decode_leave(data),
        "AD_REWARD" => decode_ad_reward(data, received_at),
        _ => Ok(Event::Unrecognized { kind, data }),
    }
}

fn decode_message_create(data: Value, received_at: SystemTime) -> Result<Event, EventError> {
    let wire: MessageCreateWire = serde_json::from_value(data)?;
    Ok(Event::MessageCreate(MessageCreateEvent {
        id: wire.id,
        content: wire.content,
        timestamp: wire.timestamp,
        is_channel_chatroom: wire.is_channel_chatroom,
        bot_group_key: wire.bot_group_key,
        bot_user_key: wire.bot_user_key,
        callback_token: restore_optional_token(wire.callback_token, received_at)?,
    }))
}

fn decode_entrance(data: Value, received_at: SystemTime) -> Result<Event, EventError> {
    let wire: EntranceWire = serde_json::from_value(data)?;
    Ok(Event::Entrance(EntranceEvent {
        bot_group_key: wire.bot_group_key,
        inviter: wire.inviter.bot_user_key,
        params: wire.params,
        timestamp: wire.timestamp,
        callback_token: restore_optional_token(wire.callback_token, received_at)?,
    }))
}

fn decode_chat_join(data: Value, received_at: SystemTime) -> Result<Event, EventError> {
    let wire: ChatJoinWire = serde_json::from_value(data)?;
    Ok(Event::ChatJoin(ChatJoinEvent {
        bot_group_key: wire.bot_group_key,
        user: wire.user.bot_user_key,
        timestamp: wire.timestamp,
        callback_token: restore_optional_token(wire.callback_token, received_at)?,
    }))
}

fn decode_leave(data: Value) -> Result<Event, EventError> {
    let wire: LeaveWire = serde_json::from_value(data)?;
    Ok(Event::Leave(LeaveEvent {
        bot_group_key: wire.bot_group_key,
        timestamp: wire.timestamp,
    }))
}

fn decode_ad_reward(data: Value, received_at: SystemTime) -> Result<Event, EventError> {
    let wire: AdRewardWire = serde_json::from_value(data)?;
    Ok(Event::AdReward(AdRewardEvent {
        bot_group_key: wire.bot_group_key,
        viewer: wire.viewer.bot_user_key,
        params: wire.params,
        timestamp: wire.timestamp,
        callback_token: restore_optional_token(wire.callback_token, received_at)?,
    }))
}

pub fn parse_dispatch(bytes: &[u8], received_at: SystemTime) -> Result<Dispatch, EventError> {
    let envelope: DispatchEnvelope = serde_json::from_slice(bytes)?;
    parse_dispatch_envelope(envelope, received_at)
}

pub fn parse_dispatch_value(value: Value, received_at: SystemTime) -> Result<Dispatch, EventError> {
    let envelope: DispatchEnvelope = serde_json::from_value(value)?;
    parse_dispatch_envelope(envelope, received_at)
}

fn parse_dispatch_envelope(
    envelope: DispatchEnvelope,
    received_at: SystemTime,
) -> Result<Dispatch, EventError> {
    if envelope.op != OP_DISPATCH {
        return Err(EventError::UnexpectedOpcode {
            actual: envelope.op,
        });
    }
    let kind = envelope.t.ok_or(EventError::MissingEventType)?;
    let data = envelope.d.ok_or(EventError::MissingPayload)?;
    let event = decode_event(kind, data, received_at)?;
    Ok(Dispatch {
        sequence: envelope.s,
        event,
    })
}
