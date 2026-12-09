use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use kakaotalk_bot::gateway::Gateway;
use tokio::sync::{mpsc, watch};
use tokio::task::{JoinError, JoinHandle, JoinSet};

use crate::ingress::{
    AdmissionOutcome, Completion, EventEnvelope, EventSink, IngressSource, LifecycleHook,
    LifecycleSignal,
};
use crate::session::{SequenceTracker, SessionRecord, SessionStore};

use super::ShutdownReport;

pub(super) struct AbortOnDrop<T> {
    handle: Option<JoinHandle<T>>,
}

impl<T> AbortOnDrop<T> {
    pub(super) const fn new(handle: JoinHandle<T>) -> Self {
        Self {
            handle: Some(handle),
        }
    }

    pub(super) const fn handle_mut(&mut self) -> Option<&mut JoinHandle<T>> {
        self.handle.as_mut()
    }

    pub(super) fn disarm(&mut self) {
        self.handle = None;
    }
}

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }
}

pub(super) struct QueuedEnvelope {
    pub(super) envelope: EventEnvelope,
    pub(super) epoch: u64,
}

#[derive(Clone)]
pub(super) struct AckOutcome {
    pub(super) session_id: Option<String>,
    pub(super) generation: u64,
    pub(super) epoch: u64,
    pub(super) sequence: Option<u64>,
    pub(super) committed: bool,
}

#[derive(Default)]
pub(super) struct AtomicStats {
    admitted: AtomicU64,
    already_accepted: AtomicU64,
    rejected: AtomicU64,
    failed: AtomicU64,
}

impl AtomicStats {
    pub(super) fn snapshot(&self, overloaded: u64, drained_cleanly: bool) -> ShutdownReport {
        ShutdownReport {
            admitted: self.admitted.load(Ordering::Relaxed),
            already_accepted: self.already_accepted.load(Ordering::Relaxed),
            rejected: self.rejected.load(Ordering::Relaxed),
            failed: self.failed.load(Ordering::Relaxed),
            overloaded,
            drained_cleanly,
        }
    }
}

pub(super) type SpawnedTasks = (
    watch::Sender<Option<SessionRecord>>,
    AbortOnDrop<()>,
    mpsc::Sender<QueuedEnvelope>,
    mpsc::Receiver<AckOutcome>,
    Arc<AtomicStats>,
    AbortOnDrop<()>,
);

pub(super) fn spawn_runtime_tasks<S, St, H>(
    sink: Arc<S>,
    session_store: Arc<St>,
    hook: Arc<H>,
    limits: (usize, Duration),
) -> SpawnedTasks
where
    S: EventSink + 'static,
    St: SessionStore + 'static,
    H: LifecycleHook + 'static,
{
    let (queue_capacity, admit_timeout) = limits;
    let (session_tx, session_rx) = watch::channel(None::<SessionRecord>);
    let saver = AbortOnDrop::new(tokio::spawn(run_session_saver(
        session_rx,
        session_store,
        Arc::clone(&hook),
    )));
    let (tx, rx) = mpsc::channel::<QueuedEnvelope>(queue_capacity);
    let (ack_tx, ack_rx) = mpsc::channel::<AckOutcome>(queue_capacity);
    let stats = Arc::new(AtomicStats::default());
    let worker = AdmissionWorker {
        sink,
        hook,
        stats: Arc::clone(&stats),
        admit_timeout,
    };
    let worker_handle = AbortOnDrop::new(tokio::spawn(worker.run(rx, ack_tx)));
    (session_tx, saver, tx, ack_rx, stats, worker_handle)
}

pub(super) fn build_session_record(
    gateway: &Gateway,
    tracker: &SequenceTracker,
) -> Option<SessionRecord> {
    gateway.session_id().map(|session_id| SessionRecord {
        session_id: session_id.to_owned(),
        committed_sequence: tracker.committed_sequence(),
        generation: tracker.generation(),
    })
}

pub(super) async fn persist_session<St: SessionStore, H: LifecycleHook>(
    store: &St,
    hook: &H,
    record: Option<SessionRecord>,
) {
    let Some(record) = record else {
        return;
    };
    if let Err(err) = store.save(record).await {
        hook.on_signal(LifecycleSignal::SessionStoreFailed {
            detail: err.to_string(),
        });
    }
}

async fn run_session_saver<St: SessionStore, H: LifecycleHook>(
    mut rx: watch::Receiver<Option<SessionRecord>>,
    store: Arc<St>,
    hook: Arc<H>,
) {
    while rx.changed().await.is_ok() {
        let record = rx.borrow_and_update().clone();
        persist_session(store.as_ref(), hook.as_ref(), record).await;
    }
    let final_record = rx.borrow().clone();
    if final_record.is_some() {
        persist_session(store.as_ref(), hook.as_ref(), final_record).await;
    }
}

struct AdmissionWorker<S, H> {
    sink: Arc<S>,
    hook: Arc<H>,
    stats: Arc<AtomicStats>,
    admit_timeout: Duration,
}

enum Admission {
    Settled(bool),
    Deferred(Completion),
}

impl<S: EventSink, H: LifecycleHook + 'static> AdmissionWorker<S, H> {
    async fn run(self, mut rx: mpsc::Receiver<QueuedEnvelope>, ack_tx: mpsc::Sender<AckOutcome>) {
        let mut deferred = JoinSet::new();
        while let Some(ack) = self.next_ack(&mut rx, &mut deferred).await {
            if let Some(ack) = ack
                && ack_tx.send(ack).await.is_err()
            {
                return;
            }
        }
        while let Some(joined) = deferred.join_next().await {
            if let Some(ack) = self.record_deferred(joined)
                && ack_tx.send(ack).await.is_err()
            {
                return;
            }
        }
    }

    async fn next_ack(
        &self,
        rx: &mut mpsc::Receiver<QueuedEnvelope>,
        deferred: &mut JoinSet<AckOutcome>,
    ) -> Option<Option<AckOutcome>> {
        tokio::select! {
            item = rx.recv() => match item {
                Some(item) => Some(self.admit_item(item, deferred).await),
                None => None,
            },
            Some(joined) = deferred.join_next(), if !deferred.is_empty() => {
                Some(self.record_deferred(joined))
            }
        }
    }

    async fn admit_item(
        &self,
        item: QueuedEnvelope,
        deferred: &mut JoinSet<AckOutcome>,
    ) -> Option<AckOutcome> {
        let mut ack = AckOutcome {
            session_id: item.envelope.session_id.clone(),
            generation: item.envelope.session_generation,
            epoch: item.epoch,
            sequence: item.envelope.dispatch.sequence,
            committed: false,
        };
        match self.admit_one(item.envelope).await {
            Admission::Settled(committed) => {
                ack.committed = committed;
                Some(ack)
            }
            Admission::Deferred(completion) => {
                deferred.spawn(async move {
                    ack.committed = completion.wait().await;
                    ack
                });
                None
            }
        }
    }

    fn record_deferred(&self, joined: Result<AckOutcome, JoinError>) -> Option<AckOutcome> {
        let ack = match joined {
            Ok(ack) => ack,
            Err(err) if err.is_panic() => std::panic::resume_unwind(err.into_panic()),
            Err(_) => return None,
        };
        if ack.committed {
            self.stats.admitted.fetch_add(1, Ordering::Relaxed);
        } else {
            self.stats.failed.fetch_add(1, Ordering::Relaxed);
            self.hook.on_signal(LifecycleSignal::SinkFailed {
                source: IngressSource::Gateway,
                detail: "deferred processing abandoned".to_owned(),
            });
        }
        Some(ack)
    }

    async fn admit_one(&self, envelope: EventEnvelope) -> Admission {
        Admission::Settled(
            match tokio::time::timeout(self.admit_timeout, self.sink.admit(envelope)).await {
                Ok(Ok(AdmissionOutcome::Deferred(completion))) => {
                    return Admission::Deferred(completion);
                }
                Ok(Ok(AdmissionOutcome::Accepted)) => {
                    self.stats.admitted.fetch_add(1, Ordering::Relaxed);
                    true
                }
                Ok(Ok(AdmissionOutcome::AlreadyAccepted)) => {
                    self.stats.already_accepted.fetch_add(1, Ordering::Relaxed);
                    true
                }
                Ok(Ok(AdmissionOutcome::Rejected { reason })) => {
                    self.stats.rejected.fetch_add(1, Ordering::Relaxed);
                    self.hook.on_signal(LifecycleSignal::SinkRejected {
                        source: IngressSource::Gateway,
                        reason,
                    });
                    false
                }
                Ok(Err(err)) => {
                    self.stats.failed.fetch_add(1, Ordering::Relaxed);
                    self.hook.on_signal(LifecycleSignal::SinkFailed {
                        source: IngressSource::Gateway,
                        detail: err.to_string(),
                    });
                    false
                }
                Err(_) => {
                    self.stats.failed.fetch_add(1, Ordering::Relaxed);
                    self.hook.on_signal(LifecycleSignal::SinkFailed {
                        source: IngressSource::Gateway,
                        detail: "admission timed out".to_owned(),
                    });
                    false
                }
            },
        )
    }
}

pub(super) struct ShutdownDrainer<'a> {
    pub(super) ack_rx: &'a mut mpsc::Receiver<AckOutcome>,
    pub(super) gateway: &'a mut Gateway,
    pub(super) tracker: &'a mut SequenceTracker,
    pub(super) session_tx: watch::Sender<Option<SessionRecord>>,
    pub(super) stats: &'a AtomicStats,
    pub(super) drain_timeout: Duration,
}

impl ShutdownDrainer<'_> {
    pub(super) async fn finish(
        &mut self,
        worker: AbortOnDrop<()>,
        saver: AbortOnDrop<()>,
        overloaded: u64,
    ) -> ShutdownReport {
        let worker_clean = self.join_and_drain(worker).await;
        while let Ok(ack) = self.ack_rx.try_recv() {
            self.apply_ack(&ack);
        }
        if let Some(record) = build_session_record(self.gateway, self.tracker) {
            let _ = self.session_tx.send_replace(Some(record));
        }
        let dummy_tx = watch::channel(None).0;
        let old_tx = std::mem::replace(&mut self.session_tx, dummy_tx);
        drop(old_tx);
        let saver_clean = join_or_abort(saver, self.drain_timeout).await;
        self.stats.snapshot(overloaded, worker_clean && saver_clean)
    }

    async fn join_and_drain(&mut self, worker: AbortOnDrop<()>) -> bool {
        let join = join_or_abort(worker, self.drain_timeout);
        tokio::pin!(join);
        loop {
            tokio::select! {
                clean = &mut join => break clean,
                ack = self.ack_rx.recv() => match ack {
                    Some(ack) => self.apply_ack(&ack),
                    None => break join.await,
                },
            }
        }
    }

    fn apply_ack(&mut self, ack: &AckOutcome) {
        let Some(seq) = ack.sequence else { return };
        if !ack.committed {
            self.tracker
                .mark_failed_in_epoch(ack.generation, ack.epoch, seq);
        } else if let (Some(committed), Some(session_id)) = (
            self.tracker
                .mark_admitted_in_epoch(ack.generation, ack.epoch, seq),
            ack.session_id.as_deref(),
        ) {
            self.gateway
                .acknowledge_session_sequence(session_id, committed);
        }
    }
}

async fn join_or_abort(mut task: AbortOnDrop<()>, timeout: Duration) -> bool {
    let Some(handle) = task.handle_mut() else {
        return true;
    };
    let clean = match tokio::time::timeout(timeout, &mut *handle).await {
        Ok(Ok(())) => true,
        Ok(Err(_)) => false,
        Err(_) => {
            handle.abort();
            let _ = handle.await;
            false
        }
    };
    task.disarm();
    clean
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingress::NoopLifecycleHook;
    use crate::session::NoopSessionStore;

    #[derive(Debug)]
    struct Accept;

    impl EventSink for Accept {
        fn admit(
            &self,
            _: EventEnvelope,
        ) -> impl Future<Output = Result<AdmissionOutcome, crate::ingress::SinkError>> + Send
        {
            std::future::ready(Ok(AdmissionOutcome::Accepted))
        }
    }

    #[derive(Debug, Default)]
    struct Defer(std::sync::Mutex<Vec<crate::ingress::CompletionNotifier>>);

    impl EventSink for Defer {
        fn admit(
            &self,
            _: EventEnvelope,
        ) -> impl Future<Output = Result<AdmissionOutcome, crate::ingress::SinkError>> + Send
        {
            let (notifier, completion) = Completion::channel();
            self.0.lock().expect("lock").push(notifier);
            std::future::ready(Ok(AdmissionOutcome::Deferred(completion)))
        }
    }

    fn queued(sequence: u64) -> QueuedEnvelope {
        let dispatch = kakaotalk_bot::Dispatch {
            sequence: Some(sequence),
            event: kakaotalk_bot::Event::Unrecognized {
                kind: "fixture".to_owned(),
                data: serde_json::Value::Null,
            },
        };
        QueuedEnvelope {
            envelope: EventEnvelope::new(
                dispatch,
                IngressSource::Gateway,
                std::time::SystemTime::UNIX_EPOCH,
            ),
            epoch: 0,
        }
    }

    #[tokio::test]
    async fn deferred_admission_acks_only_after_processing_settles() {
        let sink = Arc::new(Defer::default());
        let (_session, _saver, tx, mut rx, _stats, _worker) = spawn_runtime_tasks(
            Arc::clone(&sink),
            Arc::new(NoopSessionStore),
            Arc::new(NoopLifecycleHook),
            (4, Duration::from_secs(1)),
        );
        for sequence in 1..=2 {
            assert!(tx.send(queued(sequence)).await.is_ok());
        }
        while sink.0.lock().expect("lock").len() < 2 {
            tokio::task::yield_now().await;
        }
        assert!(rx.try_recv().is_err());
        let mut notifiers = std::mem::take(&mut *sink.0.lock().expect("lock"));
        let second = notifiers.pop().expect("second");
        notifiers.pop().expect("first").complete();
        let first_ack = rx.recv().await.expect("first ack");
        assert_eq!((first_ack.sequence, first_ack.committed), (Some(1), true));
        drop(second);
        let second_ack = rx.recv().await.expect("second ack");
        assert_eq!(
            (second_ack.sequence, second_ack.committed),
            (Some(2), false)
        );
    }

    #[derive(Debug)]
    struct PanickingHook;

    impl LifecycleHook for PanickingHook {
        fn on_signal(&self, signal: LifecycleSignal) {
            assert!(
                !matches!(signal, LifecycleSignal::SinkFailed { .. }),
                "hook failure"
            );
        }
    }

    #[tokio::test]
    async fn hook_panic_while_settling_deferred_work_stops_the_worker() {
        let sink = Arc::new(Defer::default());
        let (_session, _saver, tx, _rx, _stats, mut worker) = spawn_runtime_tasks(
            Arc::clone(&sink),
            Arc::new(NoopSessionStore),
            Arc::new(PanickingHook),
            (4, Duration::from_secs(1)),
        );
        assert!(tx.send(queued(1)).await.is_ok());
        while sink.0.lock().expect("lock").is_empty() {
            tokio::task::yield_now().await;
        }
        sink.0.lock().expect("lock").clear();
        let handle = worker.handle_mut().expect("worker handle");
        let joined = tokio::time::timeout(Duration::from_secs(1), handle)
            .await
            .expect("worker stops");
        assert!(joined.is_err_and(|err| err.is_panic()));
    }

    #[tokio::test]
    async fn outstanding_acks_are_bounded_by_queue_capacity() {
        let (_session, _saver, tx, rx, stats, _worker) = spawn_runtime_tasks(
            Arc::new(Accept),
            Arc::new(NoopSessionStore),
            Arc::new(NoopLifecycleHook),
            (1, Duration::from_secs(1)),
        );
        for sequence in 1..=2 {
            let dispatch = kakaotalk_bot::Dispatch {
                sequence: Some(sequence),
                event: kakaotalk_bot::Event::Unrecognized {
                    kind: "fixture".to_owned(),
                    data: serde_json::Value::Null,
                },
            };
            assert!(
                tx.send(QueuedEnvelope {
                    envelope: EventEnvelope::new(
                        dispatch,
                        IngressSource::Gateway,
                        std::time::SystemTime::UNIX_EPOCH
                    ),
                    epoch: 0
                })
                .await
                .is_ok()
            );
        }
        while stats.admitted.load(Ordering::Relaxed) < 2 {
            tokio::task::yield_now().await;
        }
        assert_eq!(rx.len(), 1);
    }
}
