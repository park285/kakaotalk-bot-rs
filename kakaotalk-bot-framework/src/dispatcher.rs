use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::mem::DropGuard;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use kakaotalk_bot::model::SkillResponse;
use kakaotalk_bot_runtime::clock::{Clock, SystemClock};
use kakaotalk_bot_runtime::egress::{DeliveryOutcome, Sender};
use kakaotalk_bot_runtime::ingress::{
    AdmissionOutcome, Completion, CompletionNotifier, EventEnvelope, EventSink, IngressSource,
    SinkError,
};
use tokio::sync::{Mutex, Notify, Semaphore};
use tokio::task::{AbortHandle, JoinHandle};

use crate::context::{Context, EventMeta, PermitSlot};
use crate::middleware::MiddlewareOutcome;
use crate::router::Router;

#[cfg(test)]
mod tests;

pub const DEFAULT_HANDLER_TIMEOUT: Duration = Duration::from_secs(30);
pub const DEFAULT_MAX_CONCURRENCY: usize = 32;
pub const DEFAULT_ROOM_QUEUE_CAPACITY: usize = 16;
pub const DEFAULT_MAX_ACTIVE_ROOMS: usize = 1024;
const ERROR_REPLY_RESERVE: Duration = Duration::from_secs(1);
const AFTER_HOOK_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DispatchPolicy {
    Sequential,
    PerRoom {
        max_concurrency: usize,
        room_queue_capacity: usize,
    },
    Concurrent {
        max_concurrency: usize,
    },
}

impl Default for DispatchPolicy {
    fn default() -> Self {
        Self::PerRoom {
            max_concurrency: DEFAULT_MAX_CONCURRENCY,
            room_queue_capacity: DEFAULT_ROOM_QUEUE_CAPACITY,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum ErrorReplyPolicy {
    #[default]
    Silent,
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DispatchOutcome {
    Handled {
        delivery: Option<DeliveryOutcome>,
    },
    ShortCircuited {
        delivery: Option<DeliveryOutcome>,
    },
    Unhandled,
    HandlerFailed {
        detail: String,
        error_reply: Option<DeliveryOutcome>,
    },
    TimedOut {
        error_reply: Option<DeliveryOutcome>,
    },
}

#[derive(Debug)]
struct TrackedHandles {
    handles: Vec<AbortHandle>,
    next_prune_at: usize,
    aborted: bool,
    closed: bool,
}

#[derive(Debug)]
struct TaskTracker {
    active_count: AtomicUsize,
    idle_notify: Notify,
    handles: std::sync::Mutex<TrackedHandles>,
}

impl TaskTracker {
    fn new() -> Self {
        Self {
            active_count: AtomicUsize::new(0),
            idle_notify: Notify::new(),
            handles: std::sync::Mutex::new(TrackedHandles {
                handles: Vec::new(),
                next_prune_at: 32,
                aborted: false,
                closed: false,
            }),
        }
    }

    fn enter(self: &Arc<Self>) -> Option<ActiveTaskGuard> {
        let guard = self
            .handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.closed {
            return None;
        }
        self.active_count.fetch_add(1, Ordering::SeqCst);
        Some(ActiveTaskGuard {
            tracker: Arc::clone(self),
        })
    }

    fn close(&self) {
        self.handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .closed = true;
    }

    fn spawn<F>(self: &Arc<Self>, future: F) -> Option<JoinHandle<F::Output>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let mut guard = self
            .handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.aborted {
            return None;
        }
        if guard.handles.len() >= guard.next_prune_at {
            guard.handles.retain(|existing| !existing.is_finished());
            guard.next_prune_at = guard.handles.len().saturating_mul(2).max(32);
        }
        self.active_count.fetch_add(1, Ordering::SeqCst);
        let active = ActiveTaskGuard {
            tracker: Arc::clone(self),
        };
        let handle = tokio::spawn(async move {
            let _active = active;
            future.await
        });
        guard.handles.push(handle.abort_handle());
        Some(handle)
    }

    fn is_idle(&self) -> bool {
        self.active_count.load(Ordering::SeqCst) == 0
    }

    fn abort_all(&self) {
        let mut guard = self
            .handles
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.aborted = true;
        for handle in guard.handles.drain(..) {
            handle.abort();
        }
        guard.next_prune_at = 32;
    }
}

struct ActiveTaskGuard {
    tracker: Arc<TaskTracker>,
}

impl Drop for ActiveTaskGuard {
    fn drop(&mut self) {
        if self.tracker.active_count.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.tracker.idle_notify.notify_waiters();
        }
    }
}

#[derive(Debug)]
struct QueuedEvent {
    envelope: EventEnvelope,
    notifier: CompletionNotifier,
}

#[derive(Debug)]
struct RoomQueues {
    rooms: HashMap<Arc<str>, VecDeque<QueuedEvent>>,
}

impl RoomQueues {
    fn new() -> Self {
        Self {
            rooms: HashMap::new(),
        }
    }
}

#[derive(Debug)]
struct DispatchCore<S> {
    router: Arc<Router<S>>,
    state: Arc<S>,
    sender: Sender,
    clock: Arc<dyn Clock>,
    handler_timeout: Duration,
    error_reply_policy: ErrorReplyPolicy,
}

impl<S> Clone for DispatchCore<S> {
    fn clone(&self) -> Self {
        Self {
            router: Arc::clone(&self.router),
            state: Arc::clone(&self.state),
            sender: self.sender.clone(),
            clock: Arc::clone(&self.clock),
            handler_timeout: self.handler_timeout,
            error_reply_policy: self.error_reply_policy.clone(),
        }
    }
}

impl<S: Send + Sync + 'static> DispatchCore<S> {
    async fn execute(&self, envelope: EventEnvelope) -> DispatchOutcome {
        let (ctx, permit_slot) = Context::from_envelope(
            envelope,
            Arc::clone(&self.state),
            self.sender.clone(),
            Arc::clone(&self.clock),
        );
        let budget = self.effective_timeout(&permit_slot).await;
        let meta = (!self.router.middlewares().is_empty()).then(|| ctx.meta().clone());
        let entered = AtomicUsize::new(0);
        let pipeline = self.run_pipeline(ctx, &permit_slot, &entered);
        let outcome = match tokio::time::timeout(budget, pipeline).await {
            Ok(outcome) => outcome,
            Err(_) => DispatchOutcome::TimedOut {
                error_reply: tokio::time::timeout(
                    self.handler_timeout,
                    self.maybe_send_error_reply(&permit_slot),
                )
                .await
                .ok()
                .flatten(),
            },
        };
        if let Some(meta) = meta {
            let after = self.run_after(&meta, &outcome, entered.into_inner());
            let _ = tokio::time::timeout(self.after_hook_timeout(), after).await;
        }
        outcome
    }

    fn after_hook_timeout(&self) -> Duration {
        self.handler_timeout.min(AFTER_HOOK_TIMEOUT)
    }

    #[cfg(feature = "gateway")]
    fn execution_budget(&self) -> Duration {
        self.handler_timeout
            .saturating_add(self.handler_timeout)
            .saturating_add(self.after_hook_timeout())
    }

    async fn run_after(&self, meta: &EventMeta, outcome: &DispatchOutcome, entered: usize) {
        for middleware in self.router.middlewares().iter().take(entered).rev() {
            middleware.after(meta, outcome).await;
        }
    }

    async fn run_pipeline(
        &self,
        mut ctx: Context<S>,
        permit_slot: &PermitSlot,
        entered: &AtomicUsize,
    ) -> DispatchOutcome {
        for mw in self.router.middlewares() {
            let before = mw.before(&mut ctx).await;
            entered.fetch_add(1, Ordering::Relaxed);
            if let MiddlewareOutcome::ShortCircuit(resp) = before {
                let delivery = send_if_available(permit_slot, resp).await;
                return DispatchOutcome::ShortCircuited { delivery };
            }
        }
        let Some((handler, parsed)) = self.router.resolve(ctx.event()) else {
            return DispatchOutcome::Unhandled;
        };
        if let Some(cmd) = parsed {
            ctx.set_command(cmd);
        }
        self.invoke(handler, ctx, permit_slot).await
    }

    async fn effective_timeout(&self, permit_slot: &PermitSlot) -> Duration {
        let Some(remaining) = permit_slot.remaining_ttl(self.clock.now()).await else {
            return self.handler_timeout;
        };
        let reserve = match self.error_reply_policy {
            ErrorReplyPolicy::Text(_) => ERROR_REPLY_RESERVE,
            ErrorReplyPolicy::Silent => Duration::ZERO,
        };
        self.handler_timeout.min(remaining.saturating_sub(reserve))
    }

    async fn invoke(
        &self,
        handler: crate::router::HandlerFn<S>,
        ctx: Context<S>,
        permit_slot: &PermitSlot,
    ) -> DispatchOutcome {
        match handler(ctx).await {
            Ok(response) => {
                let delivery = send_if_available(permit_slot, response).await;
                DispatchOutcome::Handled { delivery }
            }
            Err(err) => {
                let error_reply = self.maybe_send_error_reply(permit_slot).await;
                DispatchOutcome::HandlerFailed {
                    detail: err.detail,
                    error_reply,
                }
            }
        }
    }

    async fn maybe_send_error_reply(&self, permit_slot: &PermitSlot) -> Option<DeliveryOutcome> {
        let ErrorReplyPolicy::Text(ref message) = self.error_reply_policy else {
            return None;
        };
        let reply = SkillResponse::simple_text(message.clone());
        send_if_available(permit_slot, Some(reply)).await
    }
}

async fn send_if_available(
    permit_slot: &PermitSlot,
    response: Option<SkillResponse>,
) -> Option<DeliveryOutcome> {
    let response = response?;
    let mut responder = permit_slot.take_if_fresh().await?;
    responder.reply(response).await
}

#[derive(Debug)]
pub struct Dispatcher<S = ()> {
    core: Arc<DispatchCore<S>>,
    policy: DispatchPolicy,
    max_active_rooms: usize,
    semaphore: Arc<Semaphore>,
    rooms: Arc<Mutex<RoomQueues>>,
    tracker: Arc<TaskTracker>,
}

impl<S: Send + Sync + 'static> Dispatcher<S> {
    pub fn new(router: Router<S>, state: Arc<S>, sender: Sender) -> Self {
        let policy = DispatchPolicy::default();
        let concurrency = policy_concurrency(policy);
        Self {
            core: Arc::new(DispatchCore {
                router: Arc::new(router),
                state,
                sender,
                clock: Arc::new(SystemClock),
                handler_timeout: DEFAULT_HANDLER_TIMEOUT,
                error_reply_policy: ErrorReplyPolicy::Silent,
            }),
            policy,
            max_active_rooms: DEFAULT_MAX_ACTIVE_ROOMS,
            semaphore: Arc::new(Semaphore::new(concurrency)),
            rooms: Arc::new(Mutex::new(RoomQueues::new())),
            tracker: Arc::new(TaskTracker::new()),
        }
    }

    #[must_use]
    pub fn with_policy(mut self, policy: DispatchPolicy) -> Self {
        self.policy = policy;
        self.semaphore = Arc::new(Semaphore::new(policy_concurrency(policy)));
        self
    }

    #[must_use]
    pub fn with_max_active_rooms(mut self, limit: usize) -> Self {
        self.max_active_rooms = limit.max(1);
        self
    }

    #[must_use]
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        Arc::make_mut(&mut self.core).clock = clock;
        self
    }

    #[must_use]
    pub fn with_handler_timeout(mut self, timeout: Duration) -> Self {
        Arc::make_mut(&mut self.core).handler_timeout = timeout;
        self
    }

    #[must_use]
    pub fn with_error_reply_policy(mut self, policy: ErrorReplyPolicy) -> Self {
        Arc::make_mut(&mut self.core).error_reply_policy = policy;
        self
    }

    pub const fn policy(&self) -> DispatchPolicy {
        self.policy
    }

    pub async fn active_room_count(&self) -> usize {
        self.rooms.lock().await.rooms.len()
    }

    #[cfg(feature = "gateway")]
    pub(crate) fn execution_budget(&self) -> Duration {
        self.core.execution_budget()
    }

    pub async fn dispatch_now(&self, envelope: EventEnvelope) -> DispatchOutcome {
        self.core.execute(envelope).await
    }

    pub async fn wait_idle(&self, timeout: Duration) -> bool {
        if self.tracker.is_idle() {
            return true;
        }
        tokio::time::timeout(timeout, await_idle_loop(&self.tracker))
            .await
            .is_ok()
    }

    pub async fn shutdown(&self, timeout: Duration) -> bool {
        self.tracker.close();
        let drained = self.wait_idle(timeout).await;
        if !drained {
            self.tracker.abort_all();
            self.semaphore.close();
            self.rooms.lock().await.rooms.clear();
        }
        drained
    }

    async fn submit_per_room(
        &self,
        envelope: EventEnvelope,
        room_queue_capacity: usize,
        active: ActiveTaskGuard,
    ) -> AdmissionOutcome {
        let mut guard = self.rooms.lock().await;
        let room_key_ref = if self.policy == DispatchPolicy::Sequential {
            "__global__"
        } else {
            room_key_str(&envelope)
        };
        if let Some(queue) = guard.rooms.get_mut(room_key_ref) {
            if queue.len() >= room_queue_capacity {
                return AdmissionOutcome::Rejected {
                    reason: format!("room queue full for {room_key_ref}"),
                };
            }
            let (notifier, completion) = Completion::channel();
            queue.push_back(QueuedEvent { envelope, notifier });
            return AdmissionOutcome::Deferred(completion);
        }
        if guard.rooms.len() >= self.max_active_rooms {
            return AdmissionOutcome::Rejected {
                reason: "max active rooms limit reached".to_owned(),
            };
        }
        let room_key: Arc<str> = Arc::from(room_key_ref);
        let (notifier, completion) = Completion::channel();
        let mut queue = VecDeque::with_capacity(room_queue_capacity.min(8));
        queue.push_back(QueuedEvent { envelope, notifier });
        guard.rooms.insert(Arc::clone(&room_key), queue);
        if !self.spawn_room_worker(Arc::clone(&room_key), active) {
            guard.rooms.remove(&room_key);
            return AdmissionOutcome::Rejected {
                reason: "dispatcher closed".to_owned(),
            };
        }
        AdmissionOutcome::Deferred(completion)
    }

    fn spawn_room_worker(&self, room_key: Arc<str>, active: ActiveTaskGuard) -> bool {
        let core = Arc::clone(&self.core);
        let rooms = Arc::clone(&self.rooms);
        let semaphore = Arc::clone(&self.semaphore);
        self.tracker
            .spawn(run_room_loop(RoomWorker {
                core,
                rooms,
                semaphore,
                room_key,
                _active: active,
                tracker: Arc::clone(&self.tracker),
            }))
            .is_some()
    }

    fn submit_concurrent(
        &self,
        envelope: EventEnvelope,
        active: ActiveTaskGuard,
    ) -> AdmissionOutcome {
        let Ok(permit) = Arc::clone(&self.semaphore).try_acquire_owned() else {
            return AdmissionOutcome::Rejected {
                reason: "dispatcher concurrency limit reached".to_owned(),
            };
        };
        let core = Arc::clone(&self.core);
        let tracker = Arc::clone(&self.tracker);
        let (notifier, completion) = Completion::channel();
        let handle = self.tracker.spawn(async move {
            let _permit = permit;
            let _active = active;
            if execute_isolated(&core, envelope, &tracker).await {
                notifier.complete();
            }
        });
        if handle.is_some() {
            AdmissionOutcome::Deferred(completion)
        } else {
            AdmissionOutcome::Rejected {
                reason: "dispatcher closed".to_owned(),
            }
        }
    }

    async fn submit_sequential(
        &self,
        envelope: EventEnvelope,
        active: ActiveTaskGuard,
    ) -> Result<AdmissionOutcome, SinkError> {
        let permit = Arc::clone(&self.semaphore)
            .acquire_owned()
            .await
            .map_err(|_| SinkError::Failed {
                detail: "dispatcher closed".to_owned(),
            })?;
        let core = Arc::clone(&self.core);
        let handle = self
            .tracker
            .spawn(async move {
                let _active = active;
                let _permit = permit;
                core.execute(envelope).await
            })
            .ok_or_else(|| SinkError::Failed {
                detail: "dispatcher closed".to_owned(),
            })?;
        let mut child = DropGuard::new(handle, |handle| handle.abort());
        let result = (&mut *child).await;
        DropGuard::dismiss(child);
        match result {
            Ok(_) => Ok(AdmissionOutcome::Accepted),
            Err(error) if error.is_panic() => Ok(AdmissionOutcome::Accepted),
            Err(_) => Err(SinkError::Failed {
                detail: "dispatcher execution canceled".to_owned(),
            }),
        }
    }
}

impl<S: Send + Sync + 'static> EventSink for Dispatcher<S> {
    async fn admit(&self, envelope: EventEnvelope) -> Result<AdmissionOutcome, SinkError> {
        let active = self.tracker.enter().ok_or_else(|| SinkError::Failed {
            detail: "dispatcher closed".to_owned(),
        })?;
        match self.policy {
            DispatchPolicy::Sequential if envelope.source == IngressSource::Webhook => Ok(self
                .submit_per_room(envelope, DEFAULT_ROOM_QUEUE_CAPACITY, active)
                .await),
            DispatchPolicy::Sequential => self.submit_sequential(envelope, active).await,
            DispatchPolicy::PerRoom {
                room_queue_capacity,
                ..
            } => Ok(self
                .submit_per_room(envelope, room_queue_capacity, active)
                .await),
            DispatchPolicy::Concurrent { .. } => Ok(self.submit_concurrent(envelope, active)),
        }
    }
}

struct RoomWorker<S> {
    core: Arc<DispatchCore<S>>,
    rooms: Arc<Mutex<RoomQueues>>,
    semaphore: Arc<Semaphore>,
    room_key: Arc<str>,
    _active: ActiveTaskGuard,
    tracker: Arc<TaskTracker>,
}

async fn await_idle_loop(tracker: &TaskTracker) {
    loop {
        let notified = tracker.idle_notify.notified();
        if tracker.is_idle() {
            return;
        }
        notified.await;
    }
}

async fn execute_isolated<S: Send + Sync + 'static>(
    core: &Arc<DispatchCore<S>>,
    envelope: EventEnvelope,
    tracker: &Arc<TaskTracker>,
) -> bool {
    let core = Arc::clone(core);
    let Some(handle) = tracker.spawn(async move { core.execute(envelope).await }) else {
        return false;
    };
    let mut child = DropGuard::new(handle, |handle| handle.abort());
    let finished = match (&mut *child).await {
        Ok(_) => true,
        Err(err) => err.is_panic(),
    };
    DropGuard::dismiss(child);
    finished
}

async fn run_room_loop<S: Send + Sync + 'static>(worker: RoomWorker<S>) {
    while let Some(queued) = pop_room_event(&worker.rooms, &worker.room_key).await {
        let Ok(_permit) = worker.semaphore.acquire().await else {
            continue;
        };
        if execute_isolated(&worker.core, queued.envelope, &worker.tracker).await {
            queued.notifier.complete();
        }
    }
}

async fn pop_room_event(rooms: &Mutex<RoomQueues>, room_key: &str) -> Option<QueuedEvent> {
    let mut guard = rooms.lock().await;
    let next = guard.rooms.get_mut(room_key).and_then(VecDeque::pop_front);
    if next.is_none() {
        guard.rooms.remove(room_key);
    }
    next
}

fn policy_concurrency(policy: DispatchPolicy) -> usize {
    match policy {
        DispatchPolicy::Sequential => 1,
        DispatchPolicy::PerRoom {
            max_concurrency, ..
        }
        | DispatchPolicy::Concurrent { max_concurrency } => {
            max_concurrency.clamp(1, Semaphore::MAX_PERMITS)
        }
    }
}

fn room_key_str(envelope: &EventEnvelope) -> &str {
    envelope
        .dispatch
        .event
        .bot_group_key()
        .map_or("__global__", |key| key.as_str())
}

pub fn event_meta_summary(meta: &EventMeta) -> String {
    format!(
        "source={:?} gen={} seq={:?}",
        meta.source, meta.session_generation, meta.sequence
    )
}
