use std::fmt;
use std::future::Future;
use std::time::{Duration, SystemTime};

use http::header::{ALLOW, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use http::{Method, Request, Response, StatusCode};
use http_body::Body;
use http_body_util::{BodyExt, LengthLimitError, Limited};
use subtle::ConstantTimeEq;
use thiserror::Error;
use zeroize::Zeroizing;

use crate::event::{Dispatch, EventError, parse_dispatch};

pub const MAX_AUTH_HEADERS: usize = 3;
pub const DEFAULT_MAX_BODY_BYTES: usize = 1024 * 1024;
pub const DEFAULT_ADMIT_TIMEOUT: Duration = Duration::from_millis(800);

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum HeaderAuthError {
    #[error("at least one custom header is required; use HeaderAuth::Disabled to opt out")]
    EmptyHeaders,
    #[error("at most {max} custom headers are allowed, got {actual}")]
    TooManyHeaders { max: usize, actual: usize },
    #[error("duplicate custom header name: {0}")]
    DuplicateHeaderName(HeaderName),
    #[error("invalid header name: {0}")]
    InvalidHeaderName(#[from] http::header::InvalidHeaderName),
    #[error("invalid header value: {0}")]
    InvalidHeaderValue(#[from] http::header::InvalidHeaderValue),
    #[error("custom header value must not be empty")]
    EmptyHeaderValue,
}

#[derive(Clone)]
struct HeaderRule {
    name: HeaderName,
    expected: Zeroizing<Vec<u8>>,
}

impl fmt::Debug for HeaderRule {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HeaderRule")
            .field("name", &self.name)
            .field("expected", &"[REDACTED]")
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct HeaderRules(Vec<HeaderRule>);

impl HeaderRules {
    pub fn new<I, N, V>(pairs: I) -> Result<Self, HeaderAuthError>
    where
        I: IntoIterator<Item = (N, V)>,
        N: AsRef<str>,
        V: AsRef<str>,
    {
        let mut rules: Vec<HeaderRule> = Vec::new();
        for (raw_name, raw_value) in pairs {
            let name = HeaderName::from_bytes(raw_name.as_ref().as_bytes())?;
            if rules.iter().any(|existing| existing.name == name) {
                return Err(HeaderAuthError::DuplicateHeaderName(name));
            }
            let value_str = raw_value.as_ref();
            if value_str.is_empty() {
                return Err(HeaderAuthError::EmptyHeaderValue);
            }
            let validated = HeaderValue::from_str(value_str)?;
            rules.push(HeaderRule {
                name,
                expected: Zeroizing::new(validated.as_bytes().to_vec()),
            });
        }
        if rules.is_empty() {
            return Err(HeaderAuthError::EmptyHeaders);
        }
        if rules.len() > MAX_AUTH_HEADERS {
            return Err(HeaderAuthError::TooManyHeaders {
                max: MAX_AUTH_HEADERS,
                actual: rules.len(),
            });
        }
        Ok(Self(rules))
    }

    pub const fn len(&self) -> usize {
        self.0.len()
    }

    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[derive(Debug, Clone)]
pub enum HeaderAuth {
    Required(HeaderRules),
    Disabled,
}

impl HeaderAuth {
    pub fn required<I, N, V>(pairs: I) -> Result<Self, HeaderAuthError>
    where
        I: IntoIterator<Item = (N, V)>,
        N: AsRef<str>,
        V: AsRef<str>,
    {
        Ok(Self::Required(HeaderRules::new(pairs)?))
    }
}

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum BadRequestReason {
    #[error("webhook body exceeded limit of {limit} bytes")]
    BodyTooLarge { limit: usize },
    #[error("failed to read webhook body: {detail}")]
    BodyReadFailed { detail: String },
    #[error("invalid webhook event payload: {0}")]
    InvalidPayload(#[from] EventError),
}

#[derive(Debug)]
#[non_exhaustive]
pub enum AdmitFailure<E> {
    Rejected(E),
    TimedOut,
}

#[derive(Debug)]
#[non_exhaustive]
pub enum Outcome<E> {
    Accepted,
    MethodNotAllowed,
    UnsupportedMediaType,
    Unauthorized,
    BadRequest(BadRequestReason),
    AdmitFailed(AdmitFailure<E>),
}

impl<E> Outcome<E> {
    pub const fn status_code(&self) -> StatusCode {
        match self {
            Self::Accepted => StatusCode::NO_CONTENT,
            Self::MethodNotAllowed => StatusCode::METHOD_NOT_ALLOWED,
            Self::UnsupportedMediaType => StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Self::Unauthorized => StatusCode::UNAUTHORIZED,
            Self::BadRequest(_) => StatusCode::BAD_REQUEST,
            Self::AdmitFailed(_) => StatusCode::SERVICE_UNAVAILABLE,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Handler {
    auth: HeaderAuth,
    max_body_bytes: usize,
    admit_timeout: Duration,
}

impl Handler {
    pub const fn new(auth: HeaderAuth) -> Self {
        Self {
            auth,
            max_body_bytes: DEFAULT_MAX_BODY_BYTES,
            admit_timeout: DEFAULT_ADMIT_TIMEOUT,
        }
    }

    #[must_use]
    pub const fn with_max_body_bytes(mut self, limit: usize) -> Self {
        self.max_body_bytes = limit;
        self
    }

    #[must_use]
    pub const fn with_admit_timeout(mut self, timeout: Duration) -> Self {
        self.admit_timeout = timeout;
        self
    }

    #[must_use]
    pub async fn handle<B, F, Fut, E>(
        &self,
        request: Request<B>,
        admit: F,
    ) -> (Response<()>, Outcome<E>)
    where
        B: Body,
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
        F: FnOnce(Dispatch) -> Fut,
        Fut: Future<Output = Result<(), E>>,
    {
        self.handle_at(request, SystemTime::now(), admit).await
    }

    #[must_use]
    pub async fn handle_at<B, F, Fut, E>(
        &self,
        request: Request<B>,
        received_at: SystemTime,
        admit: F,
    ) -> (Response<()>, Outcome<E>)
    where
        B: Body,
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
        F: FnOnce(Dispatch) -> Fut,
        Fut: Future<Output = Result<(), E>>,
    {
        if request.method() != Method::POST {
            return response_with(Outcome::MethodNotAllowed);
        }
        if !is_json_content_type(request.headers()) {
            return response_with(Outcome::UnsupportedMediaType);
        }
        if !verify_headers(request.headers(), &self.auth) {
            return response_with(Outcome::Unauthorized);
        }
        let body = match read_limited_body(request.into_body(), self.max_body_bytes).await {
            Ok(bytes) => bytes,
            Err(reason) => return response_with(Outcome::BadRequest(reason)),
        };
        let dispatch = match parse_dispatch(&body, received_at) {
            Ok(dispatch) => dispatch,
            Err(err) => {
                return response_with(Outcome::BadRequest(BadRequestReason::InvalidPayload(err)));
            }
        };
        admit_dispatch(dispatch, self.admit_timeout, admit).await
    }
}

fn response_with<E>(outcome: Outcome<E>) -> (Response<()>, Outcome<E>) {
    let mut response = Response::new(());
    *response.status_mut() = outcome.status_code();
    if matches!(outcome, Outcome::MethodNotAllowed) {
        response
            .headers_mut()
            .insert(ALLOW, HeaderValue::from_static("POST"));
    }
    (response, outcome)
}

fn is_json_content_type(headers: &HeaderMap) -> bool {
    let mut values = headers.get_all(CONTENT_TYPE).iter();
    let (Some(raw), None) = (values.next(), values.next()) else {
        return false;
    };
    let Ok(text) = raw.to_str() else {
        return false;
    };
    let media_type = text.split(';').next().map_or("", str::trim);
    media_type.eq_ignore_ascii_case("application/json")
}

fn verify_headers(headers: &HeaderMap, auth: &HeaderAuth) -> bool {
    let HeaderAuth::Required(rules) = auth else {
        return true;
    };
    let mut all_match = true;
    for rule in &rules.0 {
        let mut values = headers.get_all(&rule.name).iter();
        let (present, actual) = match (values.next(), values.next()) {
            (Some(value), None) => (true, value.as_bytes()),
            _ => (false, rule.expected.as_slice()),
        };
        let eq = bool::from(actual.ct_eq(rule.expected.as_slice()));
        all_match &= present & eq;
    }
    all_match
}

async fn read_limited_body<B>(body: B, limit: usize) -> Result<bytes::Bytes, BadRequestReason>
where
    B: Body,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let limited = Limited::new(body, limit);
    match limited.collect().await {
        Ok(collected) => Ok(collected.to_bytes()),
        Err(err) => {
            if err.is::<LengthLimitError>() {
                Err(BadRequestReason::BodyTooLarge { limit })
            } else {
                Err(BadRequestReason::BodyReadFailed {
                    detail: err.to_string(),
                })
            }
        }
    }
}

async fn admit_dispatch<F, Fut, E>(
    dispatch: Dispatch,
    timeout: Duration,
    admit: F,
) -> (Response<()>, Outcome<E>)
where
    F: FnOnce(Dispatch) -> Fut,
    Fut: Future<Output = Result<(), E>>,
{
    match tokio::time::timeout(timeout, admit(dispatch)).await {
        Ok(Ok(())) => response_with(Outcome::Accepted),
        Ok(Err(err)) => response_with(Outcome::AdmitFailed(AdmitFailure::Rejected(err))),
        Err(_) => response_with(Outcome::AdmitFailed(AdmitFailure::TimedOut)),
    }
}
