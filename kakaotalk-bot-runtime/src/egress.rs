use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use kakaotalk_bot::model::{
    BotGroupKey, CallbackToken, CommandList, Guide, SkillResponse, UtteranceResponse,
};
use kakaotalk_bot::wire::{RejectedError, SendReceipt, UnknownOutcome};

use crate::clock::{Clock, SystemClock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CallbackPermitState {
    Available,
    InFlight,
    Consumed,
    NotSent,
    Rejected,
    Unknown,
    Expired,
}

#[derive(Debug)]
pub struct CallbackPermit {
    token: Option<CallbackToken>,
    state: CallbackPermitState,
    received_at: SystemTime,
    expires_at: SystemTime,
}

impl CallbackPermit {
    pub fn from_token(token: CallbackToken) -> Self {
        let received_at = token.received_at();
        let expires_at = token.expires_at();
        Self {
            token: Some(token),
            state: CallbackPermitState::Available,
            received_at,
            expires_at,
        }
    }

    pub const fn state(&self) -> CallbackPermitState {
        self.state
    }

    pub const fn received_at(&self) -> SystemTime {
        self.received_at
    }

    pub const fn expires_at(&self) -> SystemTime {
        self.expires_at
    }

    pub fn remaining_ttl(&self, now: SystemTime) -> Option<Duration> {
        self.expires_at
            .duration_since(now)
            .ok()
            .filter(|remaining| !remaining.is_zero())
    }

    pub fn is_expired_at(&self, now: SystemTime) -> bool {
        now >= self.expires_at
    }

    pub fn into_token(self) -> Option<CallbackToken> {
        match self.state {
            CallbackPermitState::Available | CallbackPermitState::NotSent => self.token,
            _ => None,
        }
    }

    fn take_for_send(&mut self, now: SystemTime) -> Result<CallbackToken, DeliveryOutcome> {
        if !matches!(
            self.state,
            CallbackPermitState::Available | CallbackPermitState::NotSent
        ) {
            return Err(DeliveryOutcome::TokenUnavailable { state: self.state });
        }
        if self.is_expired_at(now) {
            self.token = None;
            self.state = CallbackPermitState::Expired;
            return Err(DeliveryOutcome::TokenExpired {
                expired_at: self.expires_at,
            });
        }
        let Some(token) = self.token.take() else {
            return Err(DeliveryOutcome::TokenUnavailable { state: self.state });
        };
        self.state = CallbackPermitState::InFlight;
        Ok(token)
    }

    fn settle(&mut self, outcome: &DeliveryOutcome, returned_token: Option<CallbackToken>) {
        match outcome {
            DeliveryOutcome::AllSent(_)
            | DeliveryOutcome::PartialSuccess(_)
            | DeliveryOutcome::AllFailed(_) => {
                self.state = CallbackPermitState::Consumed;
            }
            DeliveryOutcome::NotSent { .. } => {
                self.state = CallbackPermitState::NotSent;
                self.token = returned_token;
            }
            DeliveryOutcome::Rejected(_) => {
                self.state = CallbackPermitState::Rejected;
            }
            DeliveryOutcome::OutcomeUnknown(_) => {
                self.state = CallbackPermitState::Unknown;
            }
            DeliveryOutcome::TokenExpired { .. } => {
                self.state = CallbackPermitState::Expired;
            }
            DeliveryOutcome::TokenUnavailable { .. } => {}
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DeliveryOutcome {
    AllSent(SendReceipt),
    PartialSuccess(SendReceipt),
    AllFailed(SendReceipt),
    NotSent { detail: String },
    Rejected(RejectedError),
    OutcomeUnknown(UnknownOutcome),
    TokenUnavailable { state: CallbackPermitState },
    TokenExpired { expired_at: SystemTime },
}

impl DeliveryOutcome {
    pub const fn from_receipt(receipt: SendReceipt) -> Self {
        if receipt.is_complete() {
            Self::AllSent(receipt)
        } else if receipt.sent == 0 {
            Self::AllFailed(receipt)
        } else {
            Self::PartialSuccess(receipt)
        }
    }

    pub const fn is_retry_safe(&self) -> bool {
        matches!(self, Self::NotSent { .. })
    }

    pub const fn receipt(&self) -> Option<SendReceipt> {
        match self {
            Self::AllSent(r) | Self::PartialSuccess(r) | Self::AllFailed(r) => Some(*r),
            _ => None,
        }
    }
}

#[must_use]
#[derive(Debug)]
pub struct CallbackAttempt {
    pub outcome: DeliveryOutcome,
    pub permit: CallbackPermit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedSend {
    pub group_key: BotGroupKey,
    pub response: SkillResponse,
}

type CommandsResult = Result<Vec<UtteranceResponse>, DeliveryOutcome>;

#[derive(Debug, Default)]
struct MockState {
    callback_outcomes: VecDeque<DeliveryOutcome>,
    send_outcomes: VecDeque<DeliveryOutcome>,
    commands_results: VecDeque<CommandsResult>,
    guide_results: VecDeque<Result<Guide, DeliveryOutcome>>,
    recorded_callbacks: Vec<SkillResponse>,
    recorded_sends: Vec<RecordedSend>,
    recorded_command_updates: Vec<CommandList>,
    recorded_guide_updates: Vec<String>,
}

#[derive(Debug, Default)]
pub struct MockSender {
    state: Mutex<MockState>,
}

impl MockSender {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn push_callback_outcome(&self, outcome: DeliveryOutcome) {
        self.lock().callback_outcomes.push_back(outcome);
    }

    pub fn push_send_outcome(&self, outcome: DeliveryOutcome) {
        self.lock().send_outcomes.push_back(outcome);
    }

    pub fn push_commands_result(&self, result: Result<Vec<UtteranceResponse>, DeliveryOutcome>) {
        self.lock().commands_results.push_back(result);
    }

    pub fn push_guide_result(&self, result: Result<Guide, DeliveryOutcome>) {
        self.lock().guide_results.push_back(result);
    }

    pub fn recorded_callbacks(&self) -> Vec<SkillResponse> {
        self.lock().recorded_callbacks.clone()
    }

    pub fn recorded_sends(&self) -> Vec<RecordedSend> {
        self.lock().recorded_sends.clone()
    }

    pub fn recorded_command_updates(&self) -> Vec<CommandList> {
        self.lock().recorded_command_updates.clone()
    }

    pub fn recorded_guide_updates(&self) -> Vec<String> {
        self.lock().recorded_guide_updates.clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, MockState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn handle_callback(&self, response: &SkillResponse) -> DeliveryOutcome {
        let mut guard = self.lock();
        guard.recorded_callbacks.push(response.clone());
        guard
            .callback_outcomes
            .pop_front()
            .unwrap_or(DeliveryOutcome::AllSent(SendReceipt {
                total: 1,
                sent: 1,
                failed: 0,
            }))
    }

    fn handle_send(&self, group_key: &BotGroupKey, response: &SkillResponse) -> DeliveryOutcome {
        let mut guard = self.lock();
        guard.recorded_sends.push(RecordedSend {
            group_key: group_key.clone(),
            response: response.clone(),
        });
        guard
            .send_outcomes
            .pop_front()
            .unwrap_or(DeliveryOutcome::AllSent(SendReceipt {
                total: 1,
                sent: 1,
                failed: 0,
            }))
    }

    fn handle_commands(
        &self,
        update: Option<&CommandList>,
    ) -> Result<Vec<UtteranceResponse>, DeliveryOutcome> {
        let mut guard = self.lock();
        if let Some(list) = update {
            guard.recorded_command_updates.push(list.clone());
        }
        guard
            .commands_results
            .pop_front()
            .unwrap_or_else(|| Ok(Vec::new()))
    }

    fn handle_guide(&self, update: Option<&str>) -> Result<Guide, DeliveryOutcome> {
        let mut guard = self.lock();
        if let Some(contents) = update {
            guard.recorded_guide_updates.push(contents.to_owned());
        }
        guard.guide_results.pop_front().unwrap_or_else(|| {
            Ok(Guide {
                contents: update.unwrap_or_default().to_owned(),
                created_at: String::new(),
                updated_at: None,
            })
        })
    }
}

#[derive(Debug, Clone)]
enum SenderBackend {
    #[cfg(feature = "client")]
    Http(kakaotalk_bot::Client),
    Mock(Arc<MockSender>),
}

#[derive(Debug, Clone)]
pub struct Sender {
    backend: SenderBackend,
    clock: Arc<dyn Clock>,
}

impl Sender {
    #[cfg(feature = "client")]
    pub fn from_client(client: kakaotalk_bot::Client) -> Self {
        Self {
            backend: SenderBackend::Http(client),
            clock: Arc::new(SystemClock),
        }
    }

    pub fn from_mock(mock: Arc<MockSender>) -> Self {
        Self {
            backend: SenderBackend::Mock(mock),
            clock: Arc::new(SystemClock),
        }
    }

    #[must_use]
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    #[cfg_attr(
        not(feature = "client"),
        allow(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "public async signature stays consistent without the client feature"
        )
    )]
    pub async fn reply(
        &self,
        mut permit: CallbackPermit,
        response: &SkillResponse,
    ) -> CallbackAttempt {
        let token = match permit.take_for_send(self.clock.now()) {
            Ok(token) => token,
            Err(outcome) => return CallbackAttempt { outcome, permit },
        };
        let (outcome, returned_token) = match &self.backend {
            #[cfg(feature = "client")]
            SenderBackend::Http(client) => match client.callback(token, response).await {
                Ok(receipt) => (DeliveryOutcome::from_receipt(receipt), None),
                Err(err) => {
                    let (api_err, returned) = err.into_parts();
                    (map_api_error(api_err), Some(returned))
                }
            },
            SenderBackend::Mock(mock) => {
                let outcome = mock.handle_callback(response);
                let returned = outcome.is_retry_safe().then_some(token);
                (outcome, returned)
            }
        };
        permit.settle(&outcome, returned_token);
        CallbackAttempt { outcome, permit }
    }

    #[cfg_attr(
        not(feature = "client"),
        allow(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "public async signature stays consistent without the client feature"
        )
    )]
    pub async fn send_message(
        &self,
        group_key: &BotGroupKey,
        response: &SkillResponse,
    ) -> DeliveryOutcome {
        match &self.backend {
            #[cfg(feature = "client")]
            SenderBackend::Http(client) => match client.send_message(group_key, response).await {
                Ok(receipt) => DeliveryOutcome::from_receipt(receipt),
                Err(err) => map_api_error(err),
            },
            SenderBackend::Mock(mock) => mock.handle_send(group_key, response),
        }
    }

    #[cfg_attr(
        not(feature = "client"),
        allow(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "public async signature stays consistent without the client feature"
        )
    )]
    pub async fn commands(&self) -> Result<Vec<UtteranceResponse>, DeliveryOutcome> {
        match &self.backend {
            #[cfg(feature = "client")]
            SenderBackend::Http(client) => client.commands().await.map_err(map_api_error),
            SenderBackend::Mock(mock) => mock.handle_commands(None),
        }
    }

    #[cfg_attr(
        not(feature = "client"),
        allow(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "public async signature stays consistent without the client feature"
        )
    )]
    pub async fn update_commands(
        &self,
        commands: &CommandList,
    ) -> Result<Vec<UtteranceResponse>, DeliveryOutcome> {
        match &self.backend {
            #[cfg(feature = "client")]
            SenderBackend::Http(client) => client
                .update_commands(commands)
                .await
                .map_err(map_api_error),
            SenderBackend::Mock(mock) => mock.handle_commands(Some(commands)),
        }
    }

    #[cfg_attr(
        not(feature = "client"),
        allow(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "public async signature stays consistent without the client feature"
        )
    )]
    pub async fn guide(&self) -> Result<Guide, DeliveryOutcome> {
        match &self.backend {
            #[cfg(feature = "client")]
            SenderBackend::Http(client) => client.guide().await.map_err(map_api_error),
            SenderBackend::Mock(mock) => mock.handle_guide(None),
        }
    }

    #[cfg_attr(
        not(feature = "client"),
        allow(
            clippy::unused_async,
            clippy::unused_async_trait_impl,
            reason = "public async signature stays consistent without the client feature"
        )
    )]
    pub async fn update_guide(&self, contents: &str) -> Result<Guide, DeliveryOutcome> {
        match &self.backend {
            #[cfg(feature = "client")]
            SenderBackend::Http(client) => {
                client.update_guide(contents).await.map_err(map_api_error)
            }
            SenderBackend::Mock(mock) => mock.handle_guide(Some(contents)),
        }
    }
}

#[cfg(feature = "client")]
fn map_api_error(error: kakaotalk_bot::ApiError) -> DeliveryOutcome {
    match error {
        kakaotalk_bot::ApiError::NotSent(err) => DeliveryOutcome::NotSent {
            detail: err.to_string(),
        },
        kakaotalk_bot::ApiError::Rejected(err) => DeliveryOutcome::Rejected(err),
        kakaotalk_bot::ApiError::OutcomeUnknown(err) => DeliveryOutcome::OutcomeUnknown(err),
    }
}
