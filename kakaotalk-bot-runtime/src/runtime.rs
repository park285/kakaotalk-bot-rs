mod worker;

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use kakaotalk_bot::gateway::{
    Gateway, GatewayConfig, GatewayError, ResumePolicy, SessionState, Signal,
};
use kakaotalk_bot::model::BotToken;
use thiserror::Error;
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use crate::clock::{Clock, SystemClock};
use crate::ingress::{
    EventEnvelope, EventSink, IngressSource, LifecycleHook, LifecycleSignal, NoopLifecycleHook,
    OverflowPolicy,
};
use crate::session::{
    NoopSessionStore, SequenceTracker, SessionRecord, SessionStore, SessionStoreError,
};

use self::worker::{
    AckOutcome, QueuedEnvelope, ShutdownDrainer, build_session_record, persist_session,
    spawn_runtime_tasks,
};

pub const DEFAULT_QUEUE_CAPACITY: usize = 128;
pub const DEFAULT_ADMIT_TIMEOUT: Duration = Duration::from_secs(5);
pub const DEFAULT_SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum RuntimeError {
    #[error("invalid runtime configuration: {detail}")]
    InvalidConfig { detail: String },
    #[error("failed to load saved session: {0}")]
    SessionLoad(#[from] SessionStoreError),
    #[error("gateway error: {0}")]
    Gateway(#[from] GatewayError),
    #[error("admission worker terminated unexpectedly")]
    WorkerPanicked,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShutdownReport {
    pub admitted: u64,
    pub already_accepted: u64,
    pub rejected: u64,
    pub failed: u64,
    pub overloaded: u64,
    pub drained_cleanly: bool,
}

pub type BuildResult<S, St, H> = Result<BotRuntime<S, St, H>, RuntimeError>;

#[derive(Debug)]
pub struct BotRuntimeBuilder<S, St = NoopSessionStore, H = NoopLifecycleHook> {
    token: BotToken,
    gateway_config: GatewayConfig,
    sink: Arc<S>,
    session_store: Arc<St>,
    hook: Arc<H>,
    clock: Arc<dyn Clock>,
    queue_capacity: usize,
    overflow_policy: OverflowPolicy,
    admit_timeout: Duration,
    shutdown_drain_timeout: Duration,
    bot_instance: Option<String>,
}

impl<S: EventSink + 'static> BotRuntimeBuilder<S, NoopSessionStore, NoopLifecycleHook> {
    pub fn new(token: BotToken, sink: Arc<S>) -> Self {
        Self {
            token,
            gateway_config: GatewayConfig::new(),
            sink,
            session_store: Arc::new(NoopSessionStore),
            hook: Arc::new(NoopLifecycleHook),
            clock: Arc::new(SystemClock),
            queue_capacity: DEFAULT_QUEUE_CAPACITY,
            overflow_policy: OverflowPolicy::Backpressure,
            admit_timeout: DEFAULT_ADMIT_TIMEOUT,
            shutdown_drain_timeout: DEFAULT_SHUTDOWN_DRAIN_TIMEOUT,
            bot_instance: None,
        }
    }
}

impl<S, St, H> BotRuntimeBuilder<S, St, H>
where
    S: EventSink + 'static,
    St: SessionStore + 'static,
    H: LifecycleHook + 'static,
{
    pub fn session_store<St2: SessionStore + 'static>(
        self,
        session_store: Arc<St2>,
    ) -> BotRuntimeBuilder<S, St2, H> {
        BotRuntimeBuilder {
            token: self.token,
            gateway_config: self.gateway_config,
            sink: self.sink,
            session_store,
            hook: self.hook,
            clock: self.clock,
            queue_capacity: self.queue_capacity,
            overflow_policy: self.overflow_policy,
            admit_timeout: self.admit_timeout,
            shutdown_drain_timeout: self.shutdown_drain_timeout,
            bot_instance: self.bot_instance,
        }
    }

    pub fn lifecycle_hook<H2: LifecycleHook + 'static>(
        self,
        hook: Arc<H2>,
    ) -> BotRuntimeBuilder<S, St, H2> {
        BotRuntimeBuilder {
            token: self.token,
            gateway_config: self.gateway_config,
            sink: self.sink,
            session_store: self.session_store,
            hook,
            clock: self.clock,
            queue_capacity: self.queue_capacity,
            overflow_policy: self.overflow_policy,
            admit_timeout: self.admit_timeout,
            shutdown_drain_timeout: self.shutdown_drain_timeout,
            bot_instance: self.bot_instance,
        }
    }

    #[must_use]
    pub fn gateway_config(mut self, config: GatewayConfig) -> Self {
        self.gateway_config = config;
        self
    }

    #[must_use]
    pub fn clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    #[must_use]
    pub const fn queue_capacity(mut self, capacity: usize) -> Self {
        self.queue_capacity = capacity;
        self
    }

    #[must_use]
    pub const fn overflow_policy(mut self, policy: OverflowPolicy) -> Self {
        self.overflow_policy = policy;
        self
    }

    #[must_use]
    pub const fn admit_timeout(mut self, timeout: Duration) -> Self {
        self.admit_timeout = timeout;
        self
    }

    #[must_use]
    pub const fn shutdown_drain_timeout(mut self, timeout: Duration) -> Self {
        self.shutdown_drain_timeout = timeout;
        self
    }

    #[must_use]
    pub fn bot_instance(mut self, bot_instance: impl Into<String>) -> Self {
        self.bot_instance = Some(bot_instance.into());
        self
    }

    pub fn build(self) -> BuildResult<S, St, H> {
        if !(1..=tokio::sync::Semaphore::MAX_PERMITS).contains(&self.queue_capacity) {
            return Err(RuntimeError::InvalidConfig {
                detail: "queue_capacity exceeds channel bounds".to_owned(),
            });
        }
        if Instant::now().checked_add(self.admit_timeout).is_none() {
            return Err(RuntimeError::InvalidConfig {
                detail: "admit_timeout exceeds timer range".to_owned(),
            });
        }
        if self.admit_timeout.is_zero() {
            return Err(RuntimeError::InvalidConfig {
                detail: "admit_timeout must be greater than zero".to_owned(),
            });
        }
        Ok(BotRuntime {
            token: self.token,
            gateway_config: self.gateway_config,
            sink: self.sink,
            session_store: self.session_store,
            hook: self.hook,
            clock: self.clock,
            queue_capacity: self.queue_capacity,
            overflow_policy: self.overflow_policy,
            admit_timeout: self.admit_timeout,
            shutdown_drain_timeout: self.shutdown_drain_timeout,
            bot_instance: self.bot_instance,
        })
    }
}

#[derive(Debug)]
pub struct BotRuntime<S, St = NoopSessionStore, H = NoopLifecycleHook> {
    token: BotToken,
    gateway_config: GatewayConfig,
    sink: Arc<S>,
    session_store: Arc<St>,
    hook: Arc<H>,
    clock: Arc<dyn Clock>,
    queue_capacity: usize,
    overflow_policy: OverflowPolicy,
    admit_timeout: Duration,
    shutdown_drain_timeout: Duration,
    bot_instance: Option<String>,
}

impl<S: EventSink + 'static> BotRuntime<S, NoopSessionStore, NoopLifecycleHook> {
    pub fn builder(
        token: BotToken,
        sink: Arc<S>,
    ) -> BotRuntimeBuilder<S, NoopSessionStore, NoopLifecycleHook> {
        BotRuntimeBuilder::new(token, sink)
    }
}

impl<S, St, H> BotRuntime<S, St, H>
where
    S: EventSink + 'static,
    St: SessionStore + 'static,
    H: LifecycleHook + 'static,
{
    #[cfg(feature = "client")]
    pub fn sender(&self) -> Result<crate::egress::Sender, kakaotalk_bot::ClientBuildError> {
        let client = kakaotalk_bot::Client::new(self.token.clone())?;
        Ok(crate::egress::Sender::from_client(client).with_clock(Arc::clone(&self.clock)))
    }

    pub async fn run_until<F>(self, shutdown: F) -> Result<ShutdownReport, RuntimeError>
    where
        F: Future<Output = ()>,
    {
        tokio::pin!(shutdown);
        let connect = Box::pin(connect_gateway(
            self.token,
            self.gateway_config,
            self.session_store.as_ref(),
            self.hook.as_ref(),
        ));
        let (mut gateway, mut tracker) = tokio::select! {
            result = connect => result?,
            () = &mut shutdown => {
                self.hook.on_signal(LifecycleSignal::ShutdownRequested);
                return Ok(ShutdownReport { drained_cleanly: true, ..ShutdownReport::default() });
            }
        };

        let (session_tx, saver, tx, mut ack_rx, stats, worker_handle) = spawn_runtime_tasks(
            self.sink,
            self.session_store,
            Arc::clone(&self.hook),
            (self.queue_capacity, self.admit_timeout),
        );

        let mut pump = PumpState {
            gateway: &mut gateway,
            tracker: &mut tracker,
            tx,
            ack_rx: &mut ack_rx,
            session_tx: &session_tx,
            hook: self.hook.as_ref(),
            clock: self.clock.as_ref(),
            overflow_policy: self.overflow_policy,
            admit_timeout: self.admit_timeout,
            bot_instance: self.bot_instance,
            pending: VecDeque::new(),
            pending_capacity: self.queue_capacity,
            overloaded: 0,
        };
        let pump_err = pump.run_loop(shutdown).await;
        let overloaded = pump.overloaded;
        drop(pump);

        let mut drainer = ShutdownDrainer {
            ack_rx: &mut ack_rx,
            gateway: &mut gateway,
            tracker: &mut tracker,
            session_tx,
            stats: &stats,
            drain_timeout: self.shutdown_drain_timeout,
        };
        let report = drainer.finish(worker_handle, saver, overloaded).await;
        pump_err.map_or(Ok(report), Err)
    }
}

async fn connect_gateway<St: SessionStore, H: LifecycleHook>(
    token: BotToken,
    gateway_config: GatewayConfig,
    session_store: &St,
    hook: &H,
) -> Result<(Gateway, SequenceTracker), RuntimeError> {
    let saved = session_store.load().await?;
    let (gw_config, generation) = prepare_gateway_session(gateway_config, saved);
    let gw_config = gw_config.with_resume_policy(ResumePolicy::ExplicitCheckpoint);
    let gateway = Gateway::connect(token, gw_config).await?;
    hook.on_signal(LifecycleSignal::Connected);
    let record = gateway.session().map(|session| SessionRecord {
        generation,
        session_id: session.session_id,
        committed_sequence: session.last_sequence,
    });
    let tracker = SequenceTracker::new(
        generation,
        record.as_ref().map_or(0, |r| r.committed_sequence),
    );
    persist_session(session_store, hook, record).await;
    Ok((gateway, tracker))
}

struct PendingDispatch {
    item: QueuedEnvelope,
    deadline: Instant,
}

struct PumpState<'a, H> {
    gateway: &'a mut Gateway,
    tracker: &'a mut SequenceTracker,
    tx: mpsc::Sender<QueuedEnvelope>,
    ack_rx: &'a mut mpsc::Receiver<AckOutcome>,
    session_tx: &'a watch::Sender<Option<SessionRecord>>,
    hook: &'a H,
    clock: &'a dyn Clock,
    overflow_policy: OverflowPolicy,
    admit_timeout: Duration,
    bot_instance: Option<String>,
    pending: VecDeque<PendingDispatch>,
    pending_capacity: usize,
    overloaded: u64,
}

enum LoopExit {
    Continue,
    Shutdown,
    Error(RuntimeError),
}

impl<H: LifecycleHook> PumpState<'_, H> {
    async fn run_loop<F: Future<Output = ()>>(&mut self, shutdown: F) -> Option<RuntimeError> {
        tokio::pin!(shutdown);
        loop {
            let outcome = self.poll_once(&mut shutdown).await;
            match outcome {
                LoopExit::Continue => {}
                LoopExit::Shutdown => return None,
                LoopExit::Error(err) => return Some(err),
            }
        }
    }

    async fn poll_once<F: Future<Output = ()>>(
        &mut self,
        shutdown: &mut std::pin::Pin<&mut F>,
    ) -> LoopExit {
        let has_pending = !self.pending.is_empty();
        let pending_deadline = self
            .pending
            .front()
            .map_or_else(Instant::now, |p| p.deadline);
        tokio::select! {
            () = shutdown.as_mut() => {
                self.hook.on_signal(LifecycleSignal::ShutdownRequested);
                LoopExit::Shutdown
            }
            ack = self.ack_rx.recv() => self.apply_opt_ack(ack),
            permit = self.tx.clone().reserve_owned(), if has_pending => {
                self.deliver_pending(permit)
            }
            () = tokio::time::sleep_until(pending_deadline), if has_pending => {
                self.expire_pending();
                LoopExit::Continue
            }
            step = self.gateway.next() => self.handle_gateway_step(step),
        }
    }

    fn apply_opt_ack(&mut self, ack: Option<AckOutcome>) -> LoopExit {
        let Some(item) = ack else {
            return LoopExit::Error(RuntimeError::WorkerPanicked);
        };
        self.apply_ack(&item);
        LoopExit::Continue
    }

    fn deliver_pending(
        &mut self,
        permit: Result<mpsc::OwnedPermit<QueuedEnvelope>, mpsc::error::SendError<()>>,
    ) -> LoopExit {
        let Ok(slot) = permit else {
            return LoopExit::Error(RuntimeError::WorkerPanicked);
        };
        if let Some(pending) = self.pending.pop_front() {
            let _ = slot.send(pending.item);
        }
        LoopExit::Continue
    }

    fn expire_pending(&mut self) {
        if let Some(pending) = self.pending.pop_front() {
            self.record_overload(
                (
                    pending.item.envelope.session_generation,
                    pending.item.epoch,
                    pending.item.envelope.dispatch.sequence,
                ),
                OverflowPolicy::Backpressure,
            );
        }
    }

    fn handle_gateway_step(&mut self, step: Option<Result<Signal, GatewayError>>) -> LoopExit {
        match step {
            Some(Ok(signal)) => self
                .handle_signal(signal)
                .map_or(LoopExit::Continue, LoopExit::Error),
            Some(Err(err)) => LoopExit::Error(RuntimeError::Gateway(err)),
            None => LoopExit::Shutdown,
        }
    }

    fn apply_ack(&mut self, ack: &AckOutcome) {
        let Some(seq) = ack.sequence else {
            return;
        };
        if !ack.committed {
            self.tracker
                .mark_failed_in_epoch(ack.generation, ack.epoch, seq);
            return;
        }
        if let (Some(committed), Some(session_id)) = (
            self.tracker
                .mark_admitted_in_epoch(ack.generation, ack.epoch, seq),
            ack.session_id.as_deref(),
        ) {
            self.gateway
                .acknowledge_session_sequence(session_id, committed);
            self.publish_session();
        }
    }

    fn handle_signal(&mut self, signal: Signal) -> Option<RuntimeError> {
        match signal {
            Signal::Dispatch(dispatch) => return self.enqueue_dispatch(dispatch),
            Signal::Disconnected { code, reason } => {
                self.hook
                    .on_signal(LifecycleSignal::Disconnected { code, reason });
            }
            Signal::Resumed => {
                self.tracker.on_resumed();
                self.publish_session();
                self.hook.on_signal(LifecycleSignal::Resumed);
            }
            Signal::SessionReset => self.handle_session_reset(),
            Signal::UnrecognizedFrame { op, raw } => {
                self.hook
                    .on_signal(LifecycleSignal::UnrecognizedFrame { op, raw });
            }
            _ => {}
        }
        None
    }

    fn handle_session_reset(&mut self) {
        let next_gen = self.tracker.generation().saturating_add(1);
        self.tracker.reset_generation(next_gen);
        self.publish_session();
        self.hook.on_signal(LifecycleSignal::SessionReset {
            generation: next_gen,
        });
    }

    fn enqueue_dispatch(&mut self, dispatch: kakaotalk_bot::Dispatch) -> Option<RuntimeError> {
        let seq = dispatch.sequence;
        let generation = self.tracker.generation();
        let epoch = self.tracker.epoch();
        let mut envelope = EventEnvelope::new(dispatch, IngressSource::Gateway, self.clock.now());
        envelope.bot_instance.clone_from(&self.bot_instance);
        envelope.session_id = self.gateway.session_id().map(str::to_owned);
        envelope.session_generation = generation;

        if let Some(sequence) = seq {
            self.tracker.register(sequence);
        }
        let item = QueuedEnvelope { envelope, epoch };
        if !self.pending.is_empty() {
            self.hold_pending(item);
            return None;
        }
        match self.tx.try_send(item) {
            Ok(()) => None,
            Err(TrySendError::Closed(_)) => Some(RuntimeError::WorkerPanicked),
            Err(TrySendError::Full(full_item)) => {
                self.hold_pending(full_item);
                None
            }
        }
    }

    fn hold_pending(&mut self, item: QueuedEnvelope) {
        let backpressure = self.overflow_policy == OverflowPolicy::Backpressure;
        if backpressure && self.pending.len() < self.pending_capacity {
            self.pending.push_back(PendingDispatch {
                item,
                deadline: Instant::now() + self.admit_timeout,
            });
            return;
        }
        let tag = (
            item.envelope.session_generation,
            item.epoch,
            item.envelope.dispatch.sequence,
        );
        self.record_overload(tag, self.overflow_policy);
    }

    fn record_overload(&mut self, tag: (u64, u64, Option<u64>), policy: OverflowPolicy) {
        let (generation, epoch, seq) = tag;
        if let Some(sequence) = seq {
            self.tracker
                .mark_failed_in_epoch(generation, epoch, sequence);
        }
        self.overloaded = self.overloaded.saturating_add(1);
        self.hook
            .on_signal(LifecycleSignal::QueueOverloaded { policy });
    }

    fn publish_session(&self) {
        if let Some(record) = build_session_record(self.gateway, self.tracker) {
            let _ = self.session_tx.send_replace(Some(record));
        }
    }
}

fn prepare_gateway_session(
    config: GatewayConfig,
    saved: Option<SessionRecord>,
) -> (GatewayConfig, u64) {
    match saved {
        Some(record) => {
            let updated = config.with_session(SessionState {
                session_id: record.session_id,
                last_sequence: record.committed_sequence,
            });
            (updated, record.generation)
        }
        None => (config, 1),
    }
}
