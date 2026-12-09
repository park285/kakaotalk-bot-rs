use http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::{Guide, UtteranceResponse};

use super::error::{
    DecodeError, ErrorExtras, MAX_RESPONSE_BODY_BYTES, RejectedError, RejectionKind,
    UnknownOutcome, preview_body,
};

#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendReceipt {
    #[serde(rename = "totalCount")]
    pub total: u32,
    #[serde(rename = "sendCount")]
    pub sent: u32,
    #[serde(rename = "errorCount")]
    pub failed: u32,
}

impl SendReceipt {
    pub const fn is_complete(self) -> bool {
        self.failed == 0 && self.sent == self.total
    }

    pub const fn has_failures(self) -> bool {
        self.failed > 0
    }
}

#[derive(Deserialize)]
struct CommandsEnvelope {
    utterances: Vec<UtteranceResponse>,
}

const fn ensure_body_limit(body: &[u8], limit: usize) -> Result<(), DecodeError> {
    if body.len() > limit {
        return Err(DecodeError::OutcomeUnknown(UnknownOutcome::BodyTooLarge {
            limit,
        }));
    }
    Ok(())
}

pub fn decode_error_response(status: StatusCode, body: &[u8]) -> DecodeError {
    decode_error_response_with_limit(status, body, MAX_RESPONSE_BODY_BYTES)
}

pub fn decode_error_response_with_limit(
    status: StatusCode,
    body: &[u8],
    limit: usize,
) -> DecodeError {
    if let Err(err) = ensure_body_limit(body, limit) {
        return err;
    }
    let Ok(Value::Object(mut map)) = serde_json::from_slice::<Value>(body) else {
        return DecodeError::OutcomeUnknown(UnknownOutcome::UnexpectedResponse {
            status,
            body_preview: preview_body(body),
        });
    };
    let Some(code) = map
        .get("code")
        .and_then(Value::as_i64)
        .and_then(|value| i32::try_from(value).ok())
    else {
        return DecodeError::OutcomeUnknown(UnknownOutcome::UnexpectedResponse {
            status,
            body_preview: preview_body(body),
        });
    };
    let msg = match map.remove("msg") {
        Some(Value::String(msg)) => msg,
        _ => String::new(),
    };
    let extras = map
        .remove("extras")
        .filter(|value| !value.is_null())
        .map(ErrorExtras::from_value);
    DecodeError::Rejected(RejectedError {
        status,
        code,
        kind: RejectionKind::from_code(code),
        msg,
        extras,
    })
}

fn decode_ok_json<T: for<'de> Deserialize<'de>>(
    status: StatusCode,
    body: &[u8],
    limit: usize,
) -> Result<T, DecodeError> {
    ensure_body_limit(body, limit)?;
    if status != StatusCode::OK {
        return Err(decode_error_response_with_limit(status, body, limit));
    }
    serde_json::from_slice(body).map_err(|err| {
        DecodeError::OutcomeUnknown(UnknownOutcome::InvalidBody {
            status,
            detail: err.to_string(),
        })
    })
}

pub fn decode_send_response(status: StatusCode, body: &[u8]) -> Result<SendReceipt, DecodeError> {
    decode_send_response_with_limit(status, body, MAX_RESPONSE_BODY_BYTES)
}

pub fn decode_send_response_with_limit(
    status: StatusCode,
    body: &[u8],
    limit: usize,
) -> Result<SendReceipt, DecodeError> {
    let receipt: SendReceipt = decode_ok_json(status, body, limit)?;
    if receipt.sent.checked_add(receipt.failed) != Some(receipt.total) {
        return Err(UnknownOutcome::InvalidBody {
            status,
            detail: "inconsistent send counts".to_owned(),
        }
        .into());
    }
    Ok(receipt)
}

pub fn decode_commands_response(
    status: StatusCode,
    body: &[u8],
) -> Result<Vec<UtteranceResponse>, DecodeError> {
    decode_commands_response_with_limit(status, body, MAX_RESPONSE_BODY_BYTES)
}

pub fn decode_commands_response_with_limit(
    status: StatusCode,
    body: &[u8],
    limit: usize,
) -> Result<Vec<UtteranceResponse>, DecodeError> {
    let envelope: CommandsEnvelope = decode_ok_json(status, body, limit)?;
    Ok(envelope.utterances)
}

pub fn decode_guide_response(status: StatusCode, body: &[u8]) -> Result<Guide, DecodeError> {
    decode_guide_response_with_limit(status, body, MAX_RESPONSE_BODY_BYTES)
}

pub fn decode_guide_response_with_limit(
    status: StatusCode,
    body: &[u8],
    limit: usize,
) -> Result<Guide, DecodeError> {
    decode_ok_json(status, body, limit)
}
