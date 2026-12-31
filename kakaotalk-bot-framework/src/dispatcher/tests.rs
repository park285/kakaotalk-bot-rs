use super::*;
use std::assert_matches;

fn event(content: &str) -> EventEnvelope {
    let now = std::time::SystemTime::now();
    let raw = serde_json::json!({
        "op": 0, "s": 1, "t": "MESSAGE_CREATE",
        "d": {
            "id": 77, "content": content, "timestamp": "2026-12-09T00:00:00Z",
            "isChannelChatroom": false, "botGroupKey": "room", "botUserKey": "user",
            "callbackToken": "token"
        }
    })
    .to_string();
    let dispatch = kakaotalk_bot::event::parse_dispatch(raw.as_bytes(), now).expect("dispatch");
    EventEnvelope::new(dispatch, IngressSource::Gateway, now)
}

fn dispatcher(policy: DispatchPolicy) -> Dispatcher<()> {
    Dispatcher::new(
        Router::new().on_message(|_ctx: Context| std::future::pending::<()>()),
        Arc::new(()),
        Sender::from_mock(kakaotalk_bot_runtime::egress::MockSender::new()),
    )
    .with_policy(policy)
}

#[tokio::test(start_paused = true)]
async fn shutdown_cannot_leave_a_room_created_by_a_preaccepted_admission() {
    let dispatcher = dispatcher(DispatchPolicy::default());
    let active = dispatcher.tracker.enter().expect("open tracker");
    assert!(!dispatcher.shutdown(Duration::ZERO).await);
    let admitted = dispatcher.submit_per_room(event("hello"), 1, active).await;
    assert_matches!(admitted, AdmissionOutcome::Rejected { .. });
    assert_eq!(dispatcher.active_room_count().await, 0);
    assert!(dispatcher.wait_idle(Duration::from_secs(1)).await);
}

#[tokio::test]
async fn sequential_admission_reserves_its_semaphore_position_before_spawning() {
    let dispatcher = dispatcher(DispatchPolicy::Sequential);
    let mut admission = std::pin::pin!(dispatcher.admit(event("hello")));
    let polled =
        std::future::poll_fn(|cx| std::task::Poll::Ready(admission.as_mut().poll(cx))).await;
    assert!(polled.is_pending());
    assert_eq!(dispatcher.semaphore.available_permits(), 0);
}

#[tokio::test]
async fn sequential_waiters_keep_their_admission_order() {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let observed = Arc::clone(&seen);
    let router = Router::new().on_message(move |ctx: Context| {
        let observed = Arc::clone(&observed);
        async move {
            tokio::task::yield_now().await;
            observed
                .lock()
                .expect("seen")
                .push(ctx.message().expect("message").content.clone());
        }
    });
    let dispatcher = Dispatcher::new(
        router,
        Arc::new(()),
        Sender::from_mock(kakaotalk_bot_runtime::egress::MockSender::new()),
    )
    .with_policy(DispatchPolicy::Sequential);
    let permit = dispatcher.semaphore.acquire().await.expect("permit");
    let mut first = std::pin::pin!(dispatcher.admit(event("first")));
    let mut second = std::pin::pin!(dispatcher.admit(event("second")));
    let polled = std::future::poll_fn(|cx| std::task::Poll::Ready(first.as_mut().poll(cx))).await;
    assert!(polled.is_pending());
    let polled = std::future::poll_fn(|cx| std::task::Poll::Ready(second.as_mut().poll(cx))).await;
    assert!(polled.is_pending());
    drop(permit);
    let (first, second) = tokio::join!(first, second);
    assert_eq!(first.expect("first"), AdmissionOutcome::Accepted);
    assert_eq!(second.expect("second"), AdmissionOutcome::Accepted);
    assert_eq!(*seen.lock().expect("seen"), ["first", "second"]);
    assert!(dispatcher.wait_idle(Duration::ZERO).await);
}

#[tokio::test]
async fn force_shutdown_rejects_preaccepted_work_before_it_can_be_spawned() {
    let tracker = Arc::new(TaskTracker::new());
    let active = tracker.enter().expect("open tracker");
    tracker.close();
    assert!(tracker.enter().is_none());
    tracker.abort_all();
    let started = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&started);
    let task = tracker.spawn(async move {
        let _active = active;
        observed.fetch_add(1, Ordering::SeqCst);
    });
    assert!(task.is_none());
    assert_eq!(started.load(Ordering::SeqCst), 0);
    assert!(tracker.is_idle());
}

#[tokio::test]
async fn force_shutdown_prevents_nested_handler_creation() {
    let dispatcher = dispatcher(DispatchPolicy::default());
    dispatcher.tracker.close();
    dispatcher.tracker.abort_all();
    assert!(!execute_isolated(&dispatcher.core, event("hello"), &dispatcher.tracker).await);
    assert!(dispatcher.tracker.is_idle());
}

#[derive(Debug)]
struct BeforeProbe {
    name: &'static str,
    stall: bool,
    after_order: Arc<std::sync::Mutex<Vec<&'static str>>>,
}

impl crate::middleware::Middleware for BeforeProbe {
    fn before<'a>(
        &'a self,
        _ctx: &'a mut Context,
    ) -> crate::middleware::BoxFuture<'a, MiddlewareOutcome> {
        if self.stall {
            Box::pin(std::future::pending())
        } else {
            Box::pin(std::future::ready(MiddlewareOutcome::Continue))
        }
    }

    fn after<'a>(
        &'a self,
        _meta: &'a EventMeta,
        _outcome: &'a DispatchOutcome,
    ) -> crate::middleware::BoxFuture<'a, ()> {
        self.after_order
            .lock()
            .expect("after order")
            .push(self.name);
        Box::pin(std::future::ready(()))
    }
}

#[tokio::test(start_paused = true)]
async fn timeout_during_before_skips_only_the_stalled_after_hook() {
    let after_order = Arc::new(std::sync::Mutex::new(Vec::new()));
    let [completed, stalled] = [("completed", false), ("stalled", true)].map(|(name, stall)| {
        Arc::new(BeforeProbe {
            name,
            stall,
            after_order: Arc::clone(&after_order),
        })
    });
    let dispatcher = Dispatcher::new(
        Router::new().middleware(completed).middleware(stalled),
        Arc::new(()),
        Sender::from_mock(kakaotalk_bot_runtime::egress::MockSender::new()),
    )
    .with_handler_timeout(Duration::from_millis(100));
    let outcome = dispatcher.dispatch_now(event("hello")).await;
    assert_eq!(outcome, DispatchOutcome::TimedOut { error_reply: None });
    assert_eq!(*after_order.lock().expect("after order"), ["completed"]);
}

#[tokio::test]
async fn after_hooks_run_in_reverse_registration_order() {
    let after_order = Arc::new(std::sync::Mutex::new(Vec::new()));
    let [first, second] = ["first", "second"].map(|name| {
        Arc::new(BeforeProbe {
            name,
            stall: false,
            after_order: Arc::clone(&after_order),
        })
    });
    let dispatcher = Dispatcher::new(
        Router::new().middleware(first).middleware(second),
        Arc::new(()),
        Sender::from_mock(kakaotalk_bot_runtime::egress::MockSender::new()),
    );
    let outcome = dispatcher.dispatch_now(event("hello")).await;
    assert_eq!(outcome, DispatchOutcome::Unhandled);
    assert_eq!(
        *after_order.lock().expect("after order"),
        ["second", "first"]
    );
}
