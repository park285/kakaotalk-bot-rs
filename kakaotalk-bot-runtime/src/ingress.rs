use std::fmt;
use std::sync::Mutex;
use std::time::SystemTime;

use kakaotalk_bot::event::{Dispatch, Event};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum IngressSource {
    Gateway,
    Webhook,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum OverflowPolicy {
    Backpressure,
    RejectNewest,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum EventIdentity {
    MessageId(i64),
    SessionSequence { generation: u64, sequence: u64 },
    Unkeyed,
}

pub struct EventEnvelope {
    pub dispatch: Dispatch,
    pub source: IngressSource,
    pub received_at: SystemTime,
    pub bot_instance: Option<String>,
    pub session_id: Option<String>,
    pub session_generation: u64,
}

impl fmt::Debug for EventEnvelope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventEnvelope")
            .field("dispatch", &self.dispatch)
            .field("source", &self.source)
            .field("received_at", &self.received_at)
            .field("bot_instance", &self.bot_instance)
            .field(
                "session_id",
                &self.session_id.as_ref().map(|_| "[REDACTED]"),
            )
            .field("session_generation", &self.session_generation)
            .finish()
    }
}

impl EventEnvelope {
    pub const fn new(dispatch: Dispatch, source: IngressSource, received_at: SystemTime) -> Self {
        Self {
            dispatch,
            source,
            received_at,
            bot_instance: None,
            session_id: None,
            session_generation: 0,
        }
    }

    pub const fn identity(&self) -> EventIdentity {
        if let Event::MessageCreate(ref msg) = self.dispatch.event {
            return EventIdentity::MessageId(msg.id);
        }
        if let Some(sequence) = self.dispatch.sequence {
            return EventIdentity::SessionSequence {
                generation: self.session_generation,
                sequence,
            };
        }
        EventIdentity::Unkeyed
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum AdmissionOutcome {
    Accepted,
    AlreadyAccepted,
    Rejected { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum SinkError {
    #[error("event sink failed: {detail}")]
    Failed { detail: String },
    #[error("event sink admission timed out")]
    TimedOut,
}

pub trait EventSink: Send + Sync {
    fn admit(
        &self,
        envelope: EventEnvelope,
    ) -> impl Future<Output = Result<AdmissionOutcome, SinkError>> + Send;
}

#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LifecycleSignal {
    Connected,
    Disconnected {
        code: Option<u16>,
        reason: String,
    },
    Resumed,
    SessionReset {
        generation: u64,
    },
    UnrecognizedFrame {
        op: Option<u64>,
        raw: String,
    },
    QueueOverloaded {
        policy: OverflowPolicy,
    },
    SinkRejected {
        source: IngressSource,
        reason: String,
    },
    SinkFailed {
        source: IngressSource,
        detail: String,
    },
    SessionStoreFailed {
        detail: String,
    },
    ShutdownRequested,
}

impl fmt::Debug for LifecycleSignal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connected => f.write_str("Connected"),
            Self::Disconnected { code, reason } => f
                .debug_struct("Disconnected")
                .field("code", code)
                .field("reason", reason)
                .finish(),
            Self::Resumed => f.write_str("Resumed"),
            Self::SessionReset { generation } => f
                .debug_struct("SessionReset")
                .field("generation", generation)
                .finish(),
            Self::UnrecognizedFrame { op, raw } => f
                .debug_struct("UnrecognizedFrame")
                .field("op", op)
                .field("raw_len", &raw.len())
                .finish(),
            Self::QueueOverloaded { policy } => f
                .debug_struct("QueueOverloaded")
                .field("policy", policy)
                .finish(),
            Self::SinkRejected { source, reason } => f
                .debug_struct("SinkRejected")
                .field("source", source)
                .field("reason", reason)
                .finish(),
            Self::SinkFailed { source, detail } => f
                .debug_struct("SinkFailed")
                .field("source", source)
                .field("detail", detail)
                .finish(),
            Self::SessionStoreFailed { detail } => f
                .debug_struct("SessionStoreFailed")
                .field("detail", detail)
                .finish(),
            Self::ShutdownRequested => f.write_str("ShutdownRequested"),
        }
    }
}

pub trait LifecycleHook: Send + Sync {
    fn on_signal(&self, signal: LifecycleSignal);
}

#[derive(Debug, Default, Clone, Copy)]
pub struct NoopLifecycleHook;

impl LifecycleHook for NoopLifecycleHook {
    fn on_signal(&self, _signal: LifecycleSignal) {}
}

#[derive(Debug, Default)]
pub struct RecordingLifecycleHook {
    signals: Mutex<Vec<LifecycleSignal>>,
}

impl RecordingLifecycleHook {
    pub const fn new() -> Self {
        Self {
            signals: Mutex::new(Vec::new()),
        }
    }

    pub fn signals(&self) -> Vec<LifecycleSignal> {
        self.signals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl LifecycleHook for RecordingLifecycleHook {
    fn on_signal(&self, signal: LifecycleSignal) {
        self.signals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(signal);
    }
}
