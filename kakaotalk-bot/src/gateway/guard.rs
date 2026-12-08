use std::fmt;
use std::sync::{Mutex, OnceLock};

use zeroize::Zeroizing;

use crate::model::BotToken;

use super::machine::GatewayError;

type ActiveTokenList = Vec<Zeroizing<String>>;

static ACTIVE_TOKENS: OnceLock<Mutex<ActiveTokenList>> = OnceLock::new();

fn registry() -> &'static Mutex<ActiveTokenList> {
    ACTIVE_TOKENS.get_or_init(|| Mutex::new(Vec::new()))
}

pub struct TokenLease {
    token: Zeroizing<String>,
}

impl TokenLease {
    pub fn acquire(token: &BotToken) -> Result<Self, GatewayError> {
        let mut active = registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if active.iter().any(|entry| entry.as_str() == token.expose()) {
            return Err(GatewayError::AlreadyConnected);
        }
        let owned = Zeroizing::new(token.expose().to_owned());
        active.push(owned.clone());
        Ok(Self { token: owned })
    }
}

impl Drop for TokenLease {
    fn drop(&mut self) {
        let mut active = registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(index) = active
            .iter()
            .position(|entry| entry.as_str() == self.token.as_str())
        {
            active.swap_remove(index);
        }
    }
}

impl fmt::Debug for TokenLease {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("TokenLease([REDACTED])")
    }
}
