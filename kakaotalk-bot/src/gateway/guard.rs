use std::fmt;
use std::sync::{Arc, Mutex, OnceLock};

use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use crate::model::BotToken;

use super::machine::GatewayError;

type Fingerprint = Arc<Zeroizing<[u8; 32]>>;
type ActiveTokenList = Vec<Fingerprint>;

static ACTIVE_TOKENS: OnceLock<Mutex<ActiveTokenList>> = OnceLock::new();

fn registry() -> &'static Mutex<ActiveTokenList> {
    ACTIVE_TOKENS.get_or_init(|| Mutex::new(Vec::new()))
}

pub struct TokenLease {
    fingerprint: Fingerprint,
}

impl TokenLease {
    pub fn acquire(token: &BotToken) -> Result<Self, GatewayError> {
        let digest = crate::secret::fingerprint(token.expose().as_bytes());
        let mut active = registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let duplicate = active
            .iter()
            .fold(subtle::Choice::from(0), |matched, entry| {
                matched | entry.as_slice().ct_eq(digest.as_slice())
            });
        if bool::from(duplicate) {
            return Err(GatewayError::AlreadyConnected);
        }
        let fingerprint = Arc::new(digest);
        active.push(Arc::clone(&fingerprint));
        Ok(Self { fingerprint })
    }
}

impl Drop for TokenLease {
    fn drop(&mut self) {
        let mut active = registry()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(index) = active
            .iter()
            .position(|entry| Arc::ptr_eq(entry, &self.fingerprint))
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
