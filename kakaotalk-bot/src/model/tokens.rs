use std::fmt;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;
use zeroize::Zeroizing;

pub const CALLBACK_TOKEN_TTL: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum TokenError {
    #[error("token must not be empty")]
    Empty,
    #[error("token contains characters not allowed in HTTP headers")]
    InvalidHeaderCharacters,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum KeyError {
    #[error("{kind} must not be empty")]
    Empty { kind: &'static str },
}

fn validate_header_token(value: &str) -> Result<(), TokenError> {
    if value.trim().is_empty() {
        return Err(TokenError::Empty);
    }
    if value.bytes().any(|byte| !byte.is_ascii_graphic()) {
        return Err(TokenError::InvalidHeaderCharacters);
    }
    Ok(())
}

#[derive(Clone, PartialEq, Eq)]
pub struct BotToken(Arc<Zeroizing<String>>);

impl BotToken {
    pub fn new(value: impl Into<String>) -> Result<Self, TokenError> {
        let raw = Zeroizing::new(value.into());
        validate_header_token(&raw)?;
        Ok(Self(Arc::new(raw)))
    }

    pub fn expose(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for BotToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("BotToken([REDACTED])")
    }
}

pub struct CallbackToken {
    value: Zeroizing<String>,
    received_at: SystemTime,
}

impl CallbackToken {
    pub fn restore(value: impl Into<String>, received_at: SystemTime) -> Result<Self, TokenError> {
        let value = Zeroizing::new(value.into());
        validate_header_token(&value)?;
        Ok(Self { value, received_at })
    }

    pub fn expose(&self) -> &str {
        self.value.as_str()
    }

    pub const fn received_at(&self) -> SystemTime {
        self.received_at
    }

    pub fn expires_at(&self) -> SystemTime {
        self.received_at
            .checked_add(CALLBACK_TOKEN_TTL)
            .unwrap_or(self.received_at)
    }

    pub fn is_expired_at(&self, now: SystemTime) -> bool {
        now >= self.expires_at()
    }

    pub fn remaining_ttl_at(&self, now: SystemTime) -> Option<Duration> {
        self.expires_at()
            .duration_since(now)
            .ok()
            .filter(|remaining| !remaining.is_zero())
    }
}

impl fmt::Debug for CallbackToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CallbackToken")
            .field("value", &"[REDACTED]")
            .field("received_at", &self.received_at)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BotGroupKey(String);

impl BotGroupKey {
    pub fn new(value: impl Into<String>) -> Result<Self, KeyError> {
        let raw = value.into();
        if raw.trim().is_empty() {
            return Err(KeyError::Empty {
                kind: "botGroupKey",
            });
        }
        Ok(Self(raw))
    }

    pub const fn as_str(&self) -> &str {
        self.0.as_str()
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl AsRef<str> for BotGroupKey {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for BotGroupKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl Serialize for BotGroupKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for BotGroupKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::new(raw).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BotUserKey(String);

impl BotUserKey {
    pub fn new(value: impl Into<String>) -> Result<Self, KeyError> {
        let raw = value.into();
        if raw.trim().is_empty() {
            return Err(KeyError::Empty { kind: "botUserKey" });
        }
        Ok(Self(raw))
    }

    pub const fn as_str(&self) -> &str {
        self.0.as_str()
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl AsRef<str> for BotUserKey {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for BotUserKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl Serialize for BotUserKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for BotUserKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::new(raw).map_err(serde::de::Error::custom)
    }
}
