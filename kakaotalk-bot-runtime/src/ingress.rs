use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Poll, Waker};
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
    Deferred(Completion),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CompletionState {
    Pending,
    Completed,
    Abandoned,
}

#[derive(Debug)]
struct CompletionShared {
    state: CompletionState,
    wakers: Vec<Waker>,
}

impl CompletionShared {
    fn poll_settled(&mut self, waker: &Waker) -> Poll<bool> {
        match self.state {
            CompletionState::Completed => Poll::Ready(true),
            CompletionState::Abandoned => Poll::Ready(false),
            CompletionState::Pending => {
                if !self.wakers.iter().any(|w| w.will_wake(waker)) {
                    self.wakers.push(waker.clone());
                }
                Poll::Pending
            }
        }
    }
}

fn lock_shared(shared: &Mutex<CompletionShared>) -> std::sync::MutexGuard<'_, CompletionShared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone)]
pub struct Completion {
    shared: Arc<Mutex<CompletionShared>>,
}

impl Completion {
    pub fn channel() -> (CompletionNotifier, Self) {
        let shared = Arc::new(Mutex::new(CompletionShared {
            state: CompletionState::Pending,
            wakers: Vec::new(),
        }));
        (
            CompletionNotifier {
                shared: Some(Arc::clone(&shared)),
            },
            Self { shared },
        )
    }

    pub async fn wait(&self) -> bool {
        std::future::poll_fn(|cx| lock_shared(&self.shared).poll_settled(cx.waker())).await
    }
}

impl PartialEq for Completion {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.shared, &other.shared)
    }
}

impl Eq for Completion {}

impl fmt::Debug for Completion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Completion")
            .field("state", &lock_shared(&self.shared).state)
            .finish()
    }
}

pub struct CompletionNotifier {
    shared: Option<Arc<Mutex<CompletionShared>>>,
}

impl CompletionNotifier {
    pub fn complete(mut self) {
        self.settle(CompletionState::Completed);
    }

    fn settle(&mut self, state: CompletionState) {
        let Some(shared) = self.shared.take() else {
            return;
        };
        let wakers = {
            let mut guard = lock_shared(&shared);
            guard.state = state;
            std::mem::take(&mut guard.wakers)
        };
        for waker in wakers {
            waker.wake();
        }
    }
}

impl Drop for CompletionNotifier {
    fn drop(&mut self) {
        self.settle(CompletionState::Abandoned);
    }
}

impl fmt::Debug for CompletionNotifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompletionNotifier")
            .field("settled", &self.shared.is_none())
            .finish()
    }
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
            Self::Disconnected { code, .. } => f
                .debug_struct("Disconnected")
                .field("code", code)
                .finish_non_exhaustive(),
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
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl LifecycleHook for RecordingLifecycleHook {
    fn on_signal(&self, signal: LifecycleSignal) {
        self.signals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(signal);
    }
}
