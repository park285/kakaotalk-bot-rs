use std::fmt;
use std::time::{Duration, SystemTime};

use serde_json::Value;
use thiserror::Error;

use crate::event::{Dispatch, Event, parse_dispatch_parts};
use crate::model::BotToken;

use super::protocol::{
    CLOSE_AUTH_FAILED, CLOSE_INVALID_PAYLOAD, CLOSE_REPLACED, CLOSE_SERVER_RESTART,
    CLOSE_SESSION_TIMEOUT, IncomingFrame, OP_DISPATCH, OP_HEARTBEAT_ACK, OP_HELLO, OP_READY,
    SessionState, encode_heartbeat, encode_identify, encode_resume, parse_hello, parse_ready,
};

pub const INITIAL_BACKOFF: Duration = Duration::from_secs(1);
pub const MAX_BACKOFF: Duration = Duration::from_secs(30);
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum ResumePolicy {
    #[default]
    ReceivedSequence,
    ExplicitCheckpoint,
}

#[derive(Error)]
#[non_exhaustive]
pub enum GatewayError {
    #[error("a gateway connection for this bot token is already active")]
    AlreadyConnected,
    #[error("failed to connect to gateway: {detail}")]
    Connect { detail: String },
    #[error("gateway TLS configuration failed: {detail}")]
    TlsConfig { detail: String },
    #[error("gateway authentication failed (close 4001)")]
    AuthFailed { reason: String },
    #[error("gateway rejected payload (close 4003)")]
    InvalidPayload { reason: String },
    #[error("gateway connection replaced by another session (close 4004)")]
    SessionReplaced { reason: String },
    #[error("gateway handshake closed before READY (code {code:?})")]
    HandshakeClosed { code: Option<u16>, reason: String },
}

impl fmt::Debug for GatewayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

#[non_exhaustive]
pub enum Signal {
    Dispatch(Dispatch),
    Disconnected { code: Option<u16>, reason: String },
    Resumed,
    SessionReset,
    UnrecognizedFrame { op: Option<u64>, raw: String },
}

impl fmt::Debug for Signal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Dispatch(dispatch) => formatter.debug_tuple("Dispatch").field(dispatch).finish(),
            Self::Disconnected { code, .. } => formatter
                .debug_struct("Disconnected")
                .field("code", code)
                .finish_non_exhaustive(),
            Self::Resumed => formatter.write_str("Resumed"),
            Self::SessionReset => formatter.write_str("SessionReset"),
            Self::UnrecognizedFrame { op, raw } => formatter
                .debug_struct("UnrecognizedFrame")
                .field("op", op)
                .field("raw_len", &raw.len())
                .finish(),
        }
    }
}

#[non_exhaustive]
pub enum Action {
    SendFrame(String),
    ScheduleHeartbeat(Duration),
    CancelHeartbeat,
    ScheduleHandshakeTimeout(Duration),
    CancelHandshakeTimeout,
    CloseConnection,
    ReconnectAfter(Duration),
    Emit(Signal),
    Terminate(GatewayError),
}

impl fmt::Debug for Action {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SendFrame(_) => formatter.write_str("SendFrame([REDACTED])"),
            Self::ScheduleHeartbeat(delay) => formatter
                .debug_tuple("ScheduleHeartbeat")
                .field(delay)
                .finish(),
            Self::CancelHeartbeat => formatter.write_str("CancelHeartbeat"),
            Self::ScheduleHandshakeTimeout(delay) => formatter
                .debug_tuple("ScheduleHandshakeTimeout")
                .field(delay)
                .finish(),
            Self::CancelHandshakeTimeout => formatter.write_str("CancelHandshakeTimeout"),
            Self::CloseConnection => formatter.write_str("CloseConnection"),
            Self::ReconnectAfter(delay) => formatter
                .debug_tuple("ReconnectAfter")
                .field(delay)
                .finish(),
            Self::Emit(signal) => formatter.debug_tuple("Emit").field(signal).finish(),
            Self::Terminate(err) => formatter.debug_tuple("Terminate").field(err).finish(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Disconnected,
    AwaitingHello,
    Identifying { heartbeat_period: Duration },
    Resuming { heartbeat_period: Duration },
    Active { heartbeat_period: Duration },
    Terminated,
}

#[derive(Debug)]
pub struct StateMachine {
    token: BotToken,
    session: Option<SessionState>,
    bot_id: Option<String>,
    phase: Phase,
    resume_policy: ResumePolicy,
    awaiting_ack: bool,
    backoff: Duration,
    pending_session_reset: bool,
    received_sequence: u64,
}

impl StateMachine {
    pub const fn new(token: BotToken, session: Option<SessionState>) -> Self {
        Self::with_resume_policy(token, session, ResumePolicy::ReceivedSequence)
    }

    pub const fn with_resume_policy(
        token: BotToken,
        session: Option<SessionState>,
        resume_policy: ResumePolicy,
    ) -> Self {
        Self {
            token,
            session,
            bot_id: None,
            phase: Phase::Disconnected,
            resume_policy,
            awaiting_ack: false,
            backoff: INITIAL_BACKOFF,
            pending_session_reset: false,
            received_sequence: 0,
        }
    }

    pub fn acknowledge_sequence(&mut self, sequence: u64) {
        if sequence > self.received_sequence {
            return;
        }
        if let Some(session) = self.session.as_mut() {
            session.last_sequence = session.last_sequence.max(sequence);
        }
    }

    pub fn acknowledge_session_sequence(&mut self, session_id: &str, sequence: u64) {
        if self.session_id() == Some(session_id) {
            self.acknowledge_sequence(sequence);
        }
    }

    pub fn session(&self) -> Option<SessionState> {
        self.session.clone()
    }

    pub fn session_id(&self) -> Option<&str> {
        self.session.as_ref().map(|s| s.session_id.as_str())
    }

    pub fn bot_id(&self) -> Option<&str> {
        self.bot_id.as_deref()
    }

    pub(crate) const fn is_awaiting_heartbeat_ack(&self) -> bool {
        self.awaiting_ack
    }

    pub(crate) const fn is_handshaking(&self) -> bool {
        matches!(self.phase, Phase::AwaitingHello | Phase::Identifying { .. })
    }

    pub const fn is_active_or_resuming(&self) -> bool {
        matches!(self.phase, Phase::Active { .. } | Phase::Resuming { .. })
    }

    pub const fn is_terminated(&self) -> bool {
        matches!(self.phase, Phase::Terminated)
    }

    #[must_use]
    pub fn on_connected(&mut self) -> Vec<Action> {
        if self.is_terminated() {
            return Vec::new();
        }
        self.phase = Phase::AwaitingHello;
        self.awaiting_ack = false;
        vec![Action::ScheduleHandshakeTimeout(HANDSHAKE_TIMEOUT)]
    }

    #[must_use]
    pub fn on_text_frame(&mut self, text: &str, received_at: SystemTime) -> Vec<Action> {
        if self.is_terminated() {
            return Vec::new();
        }
        let Ok(frame) = serde_json::from_str::<IncomingFrame>(text) else {
            return unrecognized(None, text);
        };
        match frame.op {
            OP_HELLO => self.handle_hello(frame.d, text),
            OP_READY => self.handle_ready(frame.d, text),
            OP_DISPATCH => self.handle_dispatch(frame, text, received_at),
            OP_HEARTBEAT_ACK => self.handle_heartbeat_ack(),
            op => unrecognized(Some(op), text),
        }
    }

    #[must_use]
    pub fn on_heartbeat_tick(&mut self) -> Vec<Action> {
        let (Phase::Active { heartbeat_period } | Phase::Resuming { heartbeat_period }) =
            self.phase
        else {
            return Vec::new();
        };
        if self.awaiting_ack {
            return vec![Action::CancelHeartbeat, Action::CloseConnection];
        }
        self.awaiting_ack = true;
        vec![
            Action::SendFrame(encode_heartbeat()),
            Action::ScheduleHeartbeat(heartbeat_period),
        ]
    }

    #[must_use]
    pub fn on_handshake_timeout(&mut self) -> Vec<Action> {
        if matches!(self.phase, Phase::AwaitingHello | Phase::Identifying { .. }) {
            return vec![Action::CancelHandshakeTimeout, Action::CloseConnection];
        }
        Vec::new()
    }

    #[must_use]
    pub fn on_disconnected(&mut self, code: Option<u16>, reason: String) -> Vec<Action> {
        if self.is_terminated() {
            return Vec::new();
        }
        if let Some(fatal) = classify_fatal_close(code, &reason) {
            self.phase = Phase::Terminated;
            return vec![
                Action::CancelHeartbeat,
                Action::CancelHandshakeTimeout,
                Action::Terminate(fatal),
            ];
        }
        let prev_phase = self.phase;
        self.phase = Phase::Disconnected;
        self.awaiting_ack = false;
        let reset_required =
            code == Some(CLOSE_SESSION_TIMEOUT) || matches!(prev_phase, Phase::Resuming { .. });
        if reset_required && self.session.take().is_some() {
            self.pending_session_reset = true;
        }
        let delay =
            if code == Some(CLOSE_SERVER_RESTART) && matches!(prev_phase, Phase::Active { .. }) {
                Duration::ZERO
            } else {
                self.next_backoff()
            };
        vec![
            Action::CancelHeartbeat,
            Action::CancelHandshakeTimeout,
            Action::Emit(Signal::Disconnected { code, reason }),
            Action::ReconnectAfter(delay),
        ]
    }

    fn handle_hello(&mut self, data: Option<Value>, raw: &str) -> Vec<Action> {
        if self.phase != Phase::AwaitingHello {
            return unrecognized(Some(OP_HELLO), raw);
        }
        let Some(hello) = data
            .and_then(parse_hello)
            .filter(|hello| hello.heartbeat_interval > 0)
        else {
            return unrecognized(Some(OP_HELLO), raw);
        };
        let period = heartbeat_period_from_ms(hello.heartbeat_interval);
        self.awaiting_ack = false;
        if let Some(session) = &self.session {
            self.received_sequence = session.last_sequence;
            self.phase = Phase::Resuming {
                heartbeat_period: period,
            };
            vec![
                Action::CancelHandshakeTimeout,
                Action::SendFrame(encode_resume(&self.token, session)),
                Action::ScheduleHeartbeat(period),
            ]
        } else {
            self.phase = Phase::Identifying {
                heartbeat_period: period,
            };
            vec![
                Action::SendFrame(encode_identify(&self.token)),
                Action::ScheduleHandshakeTimeout(HANDSHAKE_TIMEOUT),
            ]
        }
    }

    fn handle_ready(&mut self, data: Option<Value>, raw: &str) -> Vec<Action> {
        let phase = self.phase;
        if !matches!(phase, Phase::Identifying { .. } | Phase::Resuming { .. }) {
            return unrecognized(Some(OP_READY), raw);
        }
        let Some(ready) = data.and_then(parse_ready) else {
            return unrecognized(Some(OP_READY), raw);
        };
        let same_session = self
            .session
            .as_ref()
            .is_some_and(|existing| existing.session_id == ready.session_id);
        self.bot_id = Some(ready.bot.id);
        self.backoff = INITIAL_BACKOFF;
        match phase {
            Phase::Identifying { heartbeat_period } => {
                self.received_sequence = 0;
                self.session = Some(SessionState {
                    session_id: ready.session_id,
                    last_sequence: 0,
                });
                self.finish_identify_ready(heartbeat_period)
            }
            Phase::Resuming { heartbeat_period } => {
                self.finish_resume_ready(heartbeat_period, ready.session_id, same_session)
            }
            _ => Vec::new(),
        }
    }

    fn finish_identify_ready(&mut self, heartbeat_period: Duration) -> Vec<Action> {
        self.phase = Phase::Active { heartbeat_period };
        let mut actions = vec![
            Action::CancelHandshakeTimeout,
            Action::ScheduleHeartbeat(heartbeat_period),
        ];
        if self.pending_session_reset {
            self.pending_session_reset = false;
            actions.push(Action::Emit(Signal::SessionReset));
        }
        actions
    }

    fn finish_resume_ready(
        &mut self,
        heartbeat_period: Duration,
        session_id: String,
        same_session: bool,
    ) -> Vec<Action> {
        self.phase = Phase::Active { heartbeat_period };
        if same_session {
            return vec![
                Action::CancelHandshakeTimeout,
                Action::Emit(Signal::Resumed),
            ];
        }
        self.received_sequence = 0;
        self.session = Some(SessionState {
            session_id,
            last_sequence: 0,
        });
        vec![
            Action::CancelHandshakeTimeout,
            Action::Emit(Signal::SessionReset),
        ]
    }

    fn handle_dispatch(
        &mut self,
        frame: IncomingFrame,
        raw: &str,
        received_at: SystemTime,
    ) -> Vec<Action> {
        if !self.is_active_or_resuming() {
            return unrecognized(Some(OP_DISPATCH), raw);
        }
        let (Some(sequence @ 1..), Some(kind), Some(data)) = (frame.s, frame.t, frame.d) else {
            return unrecognized(Some(OP_DISPATCH), raw);
        };
        if sequence > self.received_sequence.saturating_add(1) {
            return vec![Action::CloseConnection];
        }
        let dispatch = match parse_dispatch_parts(Some(sequence), kind, data, received_at) {
            Ok(dispatch) => dispatch,
            Err(_) => match undecodable_dispatch(sequence, raw) {
                Some(dispatch) => dispatch,
                None => return unrecognized(Some(OP_DISPATCH), raw),
            },
        };
        self.received_sequence = self.received_sequence.max(sequence);
        if self.resume_policy == ResumePolicy::ReceivedSequence {
            self.acknowledge_sequence(sequence);
        }
        let mut actions = self.confirm_resume_if_pending();
        actions.push(Action::Emit(Signal::Dispatch(dispatch)));
        actions
    }

    fn handle_heartbeat_ack(&mut self) -> Vec<Action> {
        if !self.awaiting_ack {
            return Vec::new();
        }
        self.awaiting_ack = false;
        self.confirm_resume_if_pending()
    }

    fn confirm_resume_if_pending(&mut self) -> Vec<Action> {
        let Phase::Resuming { heartbeat_period } = self.phase else {
            return Vec::new();
        };
        self.phase = Phase::Active { heartbeat_period };
        self.backoff = INITIAL_BACKOFF;
        vec![Action::Emit(Signal::Resumed)]
    }

    fn next_backoff(&mut self) -> Duration {
        let current = self.backoff;
        self.backoff = current.saturating_mul(2).min(MAX_BACKOFF);
        current
    }
}

fn heartbeat_period_from_ms(interval_ms: u64) -> Duration {
    let ninety_percent = interval_ms.saturating_mul(9) / 10;
    Duration::from_millis(ninety_percent.max(1))
}

pub(super) fn classify_fatal_close(code: Option<u16>, reason: &str) -> Option<GatewayError> {
    match code {
        Some(CLOSE_AUTH_FAILED) => Some(GatewayError::AuthFailed {
            reason: reason.to_owned(),
        }),
        Some(CLOSE_INVALID_PAYLOAD) => Some(GatewayError::InvalidPayload {
            reason: reason.to_owned(),
        }),
        Some(CLOSE_REPLACED) => Some(GatewayError::SessionReplaced {
            reason: reason.to_owned(),
        }),
        _ => None,
    }
}

fn undecodable_dispatch(sequence: u64, raw: &str) -> Option<Dispatch> {
    let frame = serde_json::from_str::<IncomingFrame>(raw).ok()?;
    Some(Dispatch {
        sequence: Some(sequence),
        event: Event::Unrecognized {
            kind: frame.t?,
            data: frame.d?,
        },
    })
}

fn unrecognized(op: Option<u64>, raw: &str) -> Vec<Action> {
    vec![Action::Emit(Signal::UnrecognizedFrame {
        op,
        raw: raw.to_owned(),
    })]
}
