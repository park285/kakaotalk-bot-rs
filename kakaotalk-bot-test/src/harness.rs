use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use kakaotalk_bot::model::{Component, SkillResponse};
use kakaotalk_bot_framework::bot::{Bot, BotError};
use kakaotalk_bot_framework::dispatcher::{DispatchOutcome, Dispatcher};
use kakaotalk_bot_framework::router::Router;
use kakaotalk_bot_runtime::clock::{Clock, FixedClock};
use kakaotalk_bot_runtime::egress::{MockSender, Sender};
use kakaotalk_bot_runtime::ingress::{AdmissionOutcome, EventEnvelope, EventSink, SinkError};

use crate::fixture::{EventBuilder, default_test_epoch};

#[derive(Debug)]
pub struct TestBotHarness<S = ()> {
    dispatcher: Dispatcher<S>,
    mock_sender: Arc<MockSender>,
    clock: Arc<FixedClock>,
    next_seq: AtomicU64,
    next_msg_id: AtomicI64,
}

impl<S: Send + Sync + 'static> TestBotHarness<S> {
    pub fn from_router(router: Router<S>, state: S) -> Self {
        let clock = Arc::new(FixedClock::new(default_test_epoch()));
        let mock_sender = MockSender::new();
        let sender = Sender::from_mock(Arc::clone(&mock_sender))
            .with_clock(Arc::clone(&clock) as Arc<dyn Clock>);
        let dispatcher = Dispatcher::new(router, Arc::new(state), sender)
            .with_clock(Arc::clone(&clock) as Arc<dyn Clock>);
        Self {
            dispatcher,
            mock_sender,
            clock,
            next_seq: AtomicU64::new(1),
            next_msg_id: AtomicI64::new(1),
        }
    }

    pub fn from_bot<St, H>(bot: Bot<S, St, H>) -> Result<Self, BotError> {
        let clock = Arc::new(FixedClock::new(default_test_epoch()));
        let mock_sender = MockSender::new();
        let sender = Sender::from_mock(Arc::clone(&mock_sender))
            .with_clock(Arc::clone(&clock) as Arc<dyn Clock>);
        let dispatcher = bot
            .clock(Arc::clone(&clock) as Arc<dyn Clock>)
            .build_dispatcher(sender)?;
        Ok(Self {
            dispatcher,
            mock_sender,
            clock,
            next_seq: AtomicU64::new(1),
            next_msg_id: AtomicI64::new(1),
        })
    }

    pub const fn dispatcher(&self) -> &Dispatcher<S> {
        &self.dispatcher
    }

    pub const fn mock_sender(&self) -> &Arc<MockSender> {
        &self.mock_sender
    }

    pub const fn clock(&self) -> &Arc<FixedClock> {
        &self.clock
    }

    pub fn now(&self) -> SystemTime {
        self.clock.now()
    }

    pub fn advance_clock(&self, delta: Duration) {
        self.clock.advance(delta);
    }

    pub fn event_builder(&self) -> EventBuilder {
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        let msg_id = self.next_msg_id.fetch_add(1, Ordering::Relaxed);
        EventBuilder::new()
            .sequence(Some(seq))
            .message_id(msg_id)
            .received_at(self.clock.now())
    }

    pub async fn send_message(
        &self,
        group_key: &str,
        user_key: &str,
        content: &str,
    ) -> DispatchOutcome {
        let envelope = self
            .event_builder()
            .message_create(group_key, user_key, content);
        self.dispatcher.dispatch_now(envelope).await
    }

    pub async fn send_envelope(&self, envelope: EventEnvelope) -> DispatchOutcome {
        self.dispatcher.dispatch_now(envelope).await
    }

    pub async fn admit_envelope(
        &self,
        envelope: EventEnvelope,
    ) -> Result<AdmissionOutcome, SinkError> {
        self.dispatcher.admit(envelope).await
    }

    pub async fn wait_idle(&self, timeout: Duration) -> bool {
        self.dispatcher.wait_idle(timeout).await
    }

    pub fn recorded_callbacks(&self) -> Vec<SkillResponse> {
        self.mock_sender.recorded_callbacks()
    }

    pub fn recorded_callback_texts(&self) -> Vec<String> {
        self.mock_sender
            .recorded_callbacks()
            .into_iter()
            .flat_map(extract_simple_texts)
            .collect()
    }

    pub fn assert_callback_count(&self, expected: usize) {
        let actual = self.mock_sender.recorded_callbacks().len();
        assert_eq!(actual, expected, "unexpected callback count");
    }

    pub fn assert_last_callback_contains(&self, needle: &str) {
        let callbacks = self.mock_sender.recorded_callbacks();
        let last = callbacks
            .last()
            .expect("expected at least one recorded callback");
        let serialized = serde_json::to_string(last).expect("serialize SkillResponse");
        assert!(
            serialized.contains(needle),
            "last callback did not contain `{needle}`: {serialized}"
        );
    }
}

fn extract_simple_texts(response: SkillResponse) -> Vec<String> {
    response
        .template
        .outputs
        .into_vec()
        .into_iter()
        .filter_map(|component| match component {
            Component::SimpleText(text) => Some(text.text),
            _ => None,
        })
        .collect()
}
