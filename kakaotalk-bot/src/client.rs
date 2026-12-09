use std::sync::Arc;
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use http::StatusCode;
use thiserror::Error;

use crate::model::{
    BotGroupKey, BotToken, CallbackToken, CommandList, Guide, SkillResponse, UtteranceResponse,
};
use crate::wire::{
    DEFAULT_API_BASE_URL, DecodeError, MAX_RESPONSE_BODY_BYTES, RejectedError, SendReceipt,
    UnknownOutcome, WireBuildError, build_callback_request, build_get_commands_request,
    build_get_guide_request, build_send_message_request, build_update_commands_request,
    build_update_guide_request, decode_commands_response_with_limit,
    decode_guide_response_with_limit, decode_send_response_with_limit,
};

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ClientBuildError {
    #[error("failed to build HTTP client: {0}")]
    Http(#[from] reqwest::Error),
}

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum NotSentError {
    #[error("failed to construct request before transmission: {0}")]
    Build(#[from] WireBuildError),
    #[error("HTTP request was not transmitted: {0}")]
    Connect(#[from] reqwest::Error),
}

#[derive(Debug, Error)]
pub enum ApiError {
    #[error(transparent)]
    NotSent(#[from] NotSentError),
    #[error(transparent)]
    Rejected(#[from] RejectedError),
    #[error(transparent)]
    OutcomeUnknown(#[from] UnknownOutcome),
}

impl From<DecodeError> for ApiError {
    fn from(value: DecodeError) -> Self {
        match value {
            DecodeError::Rejected(err) => Self::Rejected(err),
            DecodeError::OutcomeUnknown(err) => Self::OutcomeUnknown(err),
        }
    }
}

#[derive(Debug, Error)]
#[error("{error}")]
pub struct CallbackError {
    #[source]
    error: Box<ApiError>,
    token: CallbackToken,
}

impl CallbackError {
    pub fn error(&self) -> &ApiError {
        &self.error
    }

    pub const fn token(&self) -> &CallbackToken {
        &self.token
    }

    pub fn into_parts(self) -> (ApiError, CallbackToken) {
        (*self.error, self.token)
    }

    pub fn into_token(self) -> CallbackToken {
        self.token
    }

    pub fn into_error(self) -> ApiError {
        *self.error
    }
}

#[derive(Clone)]
pub struct Client {
    token: BotToken,
    http: reqwest::Client,
    base_url: Arc<str>,
    max_response_bytes: usize,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("max_response_bytes", &self.max_response_bytes)
            .finish_non_exhaustive()
    }
}

impl Client {
    pub fn new(token: BotToken) -> Result<Self, ClientBuildError> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(DEFAULT_CONNECT_TIMEOUT)
            .timeout(DEFAULT_TIMEOUT)
            .tcp_nodelay(true)
            .build()?;
        Ok(Self::with_http_client(token, http))
    }

    pub fn with_http_client(token: BotToken, http: reqwest::Client) -> Self {
        Self {
            token,
            http,
            base_url: Arc::from(DEFAULT_API_BASE_URL),
            max_response_bytes: MAX_RESPONSE_BODY_BYTES,
        }
    }

    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = Arc::from(base_url.into());
        self
    }

    #[must_use]
    pub const fn with_max_response_bytes(mut self, limit: usize) -> Self {
        self.max_response_bytes = limit;
        self
    }

    pub async fn callback(
        &self,
        token: CallbackToken,
        response: &SkillResponse,
    ) -> Result<SendReceipt, CallbackError> {
        let request = match build_callback_request(&self.base_url, &self.token, &token, response) {
            Ok(req) => req,
            Err(err) => {
                return Err(CallbackError {
                    error: Box::new(ApiError::NotSent(NotSentError::Build(err))),
                    token,
                });
            }
        };
        let (status, body) = match self.execute(request).await {
            Ok(pair) => pair,
            Err(error) => {
                return Err(CallbackError {
                    error: Box::new(error),
                    token,
                });
            }
        };
        match decode_send_response_with_limit(status, &body, self.max_response_bytes) {
            Ok(receipt) => Ok(receipt),
            Err(err) => Err(CallbackError {
                error: Box::new(err.into()),
                token,
            }),
        }
    }

    pub async fn send_message(
        &self,
        group_key: &BotGroupKey,
        response: &SkillResponse,
    ) -> Result<SendReceipt, ApiError> {
        let request = build_send_message_request(&self.base_url, &self.token, group_key, response)
            .map_err(NotSentError::Build)?;
        let (status, body) = self.execute(request).await?;
        decode_send_response_with_limit(status, &body, self.max_response_bytes)
            .map_err(ApiError::from)
    }

    pub async fn commands(&self) -> Result<Vec<UtteranceResponse>, ApiError> {
        let request =
            build_get_commands_request(&self.base_url, &self.token).map_err(NotSentError::Build)?;
        let (status, body) = self.execute(request).await?;
        decode_commands_response_with_limit(status, &body, self.max_response_bytes)
            .map_err(ApiError::from)
    }

    pub async fn update_commands(
        &self,
        commands: &CommandList,
    ) -> Result<Vec<UtteranceResponse>, ApiError> {
        let request = build_update_commands_request(&self.base_url, &self.token, commands)
            .map_err(NotSentError::Build)?;
        let (status, body) = self.execute(request).await?;
        decode_commands_response_with_limit(status, &body, self.max_response_bytes)
            .map_err(ApiError::from)
    }

    pub async fn guide(&self) -> Result<Guide, ApiError> {
        let request =
            build_get_guide_request(&self.base_url, &self.token).map_err(NotSentError::Build)?;
        let (status, body) = self.execute(request).await?;
        decode_guide_response_with_limit(status, &body, self.max_response_bytes)
            .map_err(ApiError::from)
    }

    pub async fn update_guide(&self, contents: &str) -> Result<Guide, ApiError> {
        let request = build_update_guide_request(&self.base_url, &self.token, contents)
            .map_err(NotSentError::Build)?;
        let (status, body) = self.execute(request).await?;
        decode_guide_response_with_limit(status, &body, self.max_response_bytes)
            .map_err(ApiError::from)
    }

    async fn execute(
        &self,
        request: http::Request<Bytes>,
    ) -> Result<(StatusCode, Bytes), ApiError> {
        let (parts, body) = request.into_parts();
        let req = self
            .http
            .request(parts.method, parts.uri.to_string())
            .headers(parts.headers)
            .body(body)
            .build()
            .map_err(|err| NotSentError::Connect(err.without_url()))?;
        let response = self
            .http
            .execute(req)
            .await
            .map_err(classify_reqwest_error)?;
        let status = response.status();
        let bytes = read_bounded_body(response, self.max_response_bytes).await?;
        Ok((status, bytes))
    }
}

fn classify_reqwest_error(err: reqwest::Error) -> ApiError {
    let err = err.without_url();
    if err.is_builder() || err.is_connect() {
        ApiError::NotSent(NotSentError::Connect(err))
    } else {
        ApiError::OutcomeUnknown(UnknownOutcome::Transport {
            detail: err.to_string(),
        })
    }
}

async fn read_bounded_body(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<Bytes, ApiError> {
    let initial_content_len = response.content_length();
    if initial_content_len.is_some_and(|len| !usize::try_from(len).is_ok_and(|n| n <= limit)) {
        return Err(ApiError::OutcomeUnknown(UnknownOutcome::BodyTooLarge {
            limit,
        }));
    }
    let Some(first) = read_next_chunk(&mut response).await? else {
        return Ok(Bytes::new());
    };
    if first.len() > limit {
        return Err(ApiError::OutcomeUnknown(UnknownOutcome::BodyTooLarge {
            limit,
        }));
    }
    let Some(second) = read_next_chunk(&mut response).await? else {
        return Ok(first);
    };
    let combined = first.len().saturating_add(second.len());
    if combined > limit {
        return Err(ApiError::OutcomeUnknown(UnknownOutcome::BodyTooLarge {
            limit,
        }));
    }
    let capacity = initial_content_len
        .and_then(|len| usize::try_from(len).ok())
        .unwrap_or(combined)
        .min(limit)
        .min(64 * 1024)
        .max(combined);
    let mut buffer = BytesMut::with_capacity(capacity);
    buffer.extend_from_slice(&first);
    buffer.extend_from_slice(&second);
    while let Some(chunk) = read_next_chunk(&mut response).await? {
        append_bounded(&mut buffer, &chunk, limit)?;
    }
    Ok(buffer.freeze())
}

async fn read_next_chunk(response: &mut reqwest::Response) -> Result<Option<Bytes>, ApiError> {
    response.chunk().await.map_err(|err| {
        ApiError::OutcomeUnknown(UnknownOutcome::Transport {
            detail: err.to_string(),
        })
    })
}

fn append_bounded(buffer: &mut BytesMut, chunk: &[u8], limit: usize) -> Result<(), ApiError> {
    if buffer.len().saturating_add(chunk.len()) > limit {
        return Err(ApiError::OutcomeUnknown(UnknownOutcome::BodyTooLarge {
            limit,
        }));
    }
    buffer.extend_from_slice(chunk);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloned_clients_share_endpoint_storage_and_hide_url_details() {
        let client = Client::new(BotToken::new("fixture").expect("bot token"))
            .expect("client")
            .with_base_url("http://example.org/path?fixture-secret");
        let clone = client.clone();
        assert!(std::ptr::eq(
            client.base_url.as_bytes(),
            clone.base_url.as_bytes()
        ));
        assert!(!format!("{client:?}").contains("fixture-secret"));
    }
}
