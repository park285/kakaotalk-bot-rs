use std::fmt;

use http::StatusCode;
use serde_json::Value;
use thiserror::Error;

pub const MAX_RESPONSE_BODY_BYTES: usize = 1024 * 1024;
const BODY_PREVIEW_LIMIT: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RejectionKind {
    Internal,
    InvalidRequest,
    QuotaExceeded,
    Unauthorized,
    ApiFailure,
    InvalidBot,
    TooManyCommands,
    DuplicateCommand,
    InvalidGroupKey,
    NotChannelFriend,
    InvalidBubble,
    NotificationsOff,
    BotNotInRoom,
    CallbackTokenSpent,
    Unclassified,
}

impl RejectionKind {
    pub const fn from_code(code: i32) -> Self {
        match code {
            -1 => Self::Internal,
            -2 => Self::InvalidRequest,
            -10 => Self::QuotaExceeded,
            -401 => Self::Unauthorized,
            -872..=-870 => Self::ApiFailure,
            -873 => Self::InvalidBot,
            -874 => Self::TooManyCommands,
            -875 => Self::DuplicateCommand,
            -876 => Self::InvalidGroupKey,
            -877 => Self::NotChannelFriend,
            -878 => Self::InvalidBubble,
            -879 => Self::NotificationsOff,
            -880 => Self::BotNotInRoom,
            -881 => Self::CallbackTokenSpent,
            _ => Self::Unclassified,
        }
    }

    pub const fn is_transient(self) -> bool {
        matches!(self, Self::Internal | Self::QuotaExceeded)
    }
}

#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ErrorExtras {
    pub code: Option<String>,
    pub message: Option<String>,
    pub raw: Value,
}

impl fmt::Debug for ErrorExtras {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ErrorExtras").finish_non_exhaustive()
    }
}

impl ErrorExtras {
    pub fn from_value(raw: Value) -> Self {
        let code = raw.get("code").and_then(extract_extras_code);
        let message = raw
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_owned);
        Self { code, message, raw }
    }
}

fn extract_extras_code(value: &Value) -> Option<String> {
    if let Some(text) = value.as_str() {
        return Some(text.to_owned());
    }
    if let Some(number) = value.as_i64() {
        return Some(number.to_string());
    }
    value.as_u64().map(|number| number.to_string())
}

#[derive(Clone, PartialEq, Eq, Error)]
#[error("kakao api rejected request (status {status}, code {code}, kind {kind:?})")]
#[non_exhaustive]
pub struct RejectedError {
    pub status: StatusCode,
    pub code: i32,
    pub kind: RejectionKind,
    pub msg: String,
    pub extras: Option<ErrorExtras>,
}

impl fmt::Debug for RejectedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl RejectedError {
    pub fn new(
        status: StatusCode,
        code: i32,
        msg: impl Into<String>,
        extras: Option<ErrorExtras>,
    ) -> Self {
        Self {
            status,
            code,
            kind: RejectionKind::from_code(code),
            msg: msg.into(),
            extras,
        }
    }

    pub const fn is_transient(&self) -> bool {
        self.kind.is_transient()
    }
}

#[derive(Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum UnknownOutcome {
    #[error("response body exceeded limit of {limit} bytes")]
    BodyTooLarge { limit: usize },
    #[error("failed to decode HTTP {status} response body")]
    InvalidBody { status: StatusCode, detail: String },
    #[error("HTTP {status} response did not contain a Kakao error code")]
    UnexpectedResponse {
        status: StatusCode,
        body_preview: String,
    },
    #[error("transport failure after connection attempt")]
    Transport { detail: String },
}

impl fmt::Debug for UnknownOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DecodeError {
    #[error(transparent)]
    Rejected(#[from] RejectedError),
    #[error(transparent)]
    OutcomeUnknown(#[from] UnknownOutcome),
}

#[derive(Error)]
#[non_exhaustive]
pub enum WireBuildError {
    #[error("invalid base URL")]
    InvalidBaseUrl(String),
    #[error("failed to serialize request body: {0}")]
    Serialize(#[from] serde_json::Error),
    #[error("failed to construct HTTP request: {0}")]
    Http(#[from] http::Error),
    #[error("invalid HTTP header value: {0}")]
    HeaderValue(#[from] http::header::InvalidHeaderValue),
}

impl fmt::Debug for WireBuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

pub fn preview_body(body: &[u8]) -> String {
    let slice = &body[..body.len().min(BODY_PREVIEW_LIMIT * 4)];
    let text = String::from_utf8_lossy(slice);
    if body.len() <= BODY_PREVIEW_LIMIT && text.len() <= BODY_PREVIEW_LIMIT {
        return text.into_owned();
    }
    let mut end = text.len().min(BODY_PREVIEW_LIMIT);
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &text[..end])
}
