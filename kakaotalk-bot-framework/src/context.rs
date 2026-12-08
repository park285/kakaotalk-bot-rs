use std::fmt;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use kakaotalk_bot::event::{Event, MessageCreateEvent};
use kakaotalk_bot::model::{BotGroupKey, SkillResponse};
use kakaotalk_bot_runtime::clock::Clock;
use kakaotalk_bot_runtime::egress::{CallbackPermit, DeliveryOutcome, Sender};
use kakaotalk_bot_runtime::ingress::{EventEnvelope, EventIdentity, IngressSource};
use tokio::sync::Mutex;

use crate::command::ParsedCommand;
use crate::response::{IntoResponse, Responder};
use crate::state::{Dialogue, DialogueScope, DialogueStore};

#[derive(Debug, Clone)]
pub(crate) struct PermitSlot {
    inner: Arc<Mutex<Option<Responder>>>,
}

impl PermitSlot {
    pub(crate) fn new(responder: Option<Responder>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(responder)),
        }
    }

    pub(crate) async fn take_if_fresh(&self) -> Option<Responder> {
        let mut guard = self.inner.lock().await;
        let fresh = guard.as_ref().is_some_and(Responder::is_fresh_available);
        if fresh { guard.take() } else { None }
    }

    pub(crate) async fn remaining_ttl(&self, now: SystemTime) -> Option<Duration> {
        let guard = self.inner.lock().await;
        guard.as_ref().and_then(|r| r.remaining_ttl(now))
    }

    pub(crate) async fn take(&self) -> Option<Responder> {
        self.inner.lock().await.take()
    }

    pub(crate) async fn reply(
        &self,
        response: impl IntoResponse + Send,
    ) -> Option<DeliveryOutcome> {
        let mut guard = self.inner.lock().await;
        let responder = guard.as_mut()?;
        responder.reply(response).await
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct EventMeta {
    pub source: IngressSource,
    pub received_at: SystemTime,
    pub bot_instance: Option<String>,
    pub session_generation: u64,
    pub sequence: Option<u64>,
    pub identity: EventIdentity,
    pub group_key: Option<String>,
    pub user_key: Option<String>,
}

impl fmt::Debug for EventMeta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventMeta")
            .field("source", &self.source)
            .field("received_at", &self.received_at)
            .field("bot_instance", &self.bot_instance)
            .field("session_generation", &self.session_generation)
            .field("sequence", &self.sequence)
            .field("identity", &self.identity)
            .field("group_key", &self.group_key)
            .field("user_key", &self.user_key)
            .finish()
    }
}

pub trait ContextState {
    type State;
}

impl<S> ContextState for Context<S> {
    type State = S;
}

#[derive(Debug)]
pub struct Context<S = ()> {
    meta: EventMeta,
    event: Event,
    state: Arc<S>,
    sender: Sender,
    clock: Arc<dyn Clock>,
    permit_slot: PermitSlot,
    command: Option<ParsedCommand>,
}

impl<S> Context<S> {
    pub(crate) fn from_envelope(
        mut envelope: EventEnvelope,
        state: Arc<S>,
        sender: Sender,
        clock: Arc<dyn Clock>,
    ) -> (Self, PermitSlot) {
        let identity = envelope.identity();
        let group_key = envelope
            .dispatch
            .event
            .bot_group_key()
            .map(|k| k.as_str().to_owned());
        let user_key = extract_user_key(&envelope.dispatch.event);
        let permit = envelope
            .dispatch
            .event
            .take_callback_token()
            .map(CallbackPermit::from_token);
        let responder = permit.map(|p| Responder::new(p, sender.clone()));
        let permit_slot = PermitSlot::new(responder);

        let meta = EventMeta {
            source: envelope.source,
            received_at: envelope.received_at,
            bot_instance: envelope.bot_instance,
            session_generation: envelope.session_generation,
            sequence: envelope.dispatch.sequence,
            identity,
            group_key,
            user_key,
        };
        let ctx = Self {
            meta,
            event: envelope.dispatch.event,
            state,
            sender,
            clock,
            permit_slot: permit_slot.clone(),
            command: None,
        };
        (ctx, permit_slot)
    }

    pub(crate) fn set_command(&mut self, command: ParsedCommand) {
        self.command = Some(command);
    }

    pub const fn meta(&self) -> &EventMeta {
        &self.meta
    }

    pub const fn event(&self) -> &Event {
        &self.event
    }

    pub const fn state(&self) -> &Arc<S> {
        &self.state
    }

    pub const fn sender(&self) -> &Sender {
        &self.sender
    }

    pub const fn command(&self) -> Option<&ParsedCommand> {
        self.command.as_ref()
    }

    pub const fn message(&self) -> Option<&MessageCreateEvent> {
        match &self.event {
            Event::MessageCreate(msg) => Some(msg),
            _ => None,
        }
    }

    pub fn group_key(&self) -> Option<&str> {
        self.meta.group_key.as_deref()
    }

    pub fn user_key(&self) -> Option<&str> {
        self.meta.user_key.as_deref()
    }

    pub fn dialogue_scope(&self) -> DialogueScope {
        DialogueScope {
            bot_instance: self.meta.bot_instance.clone(),
            group_key: self.meta.group_key.clone(),
            user_key: self.meta.user_key.clone(),
        }
    }

    pub fn dialogue<'a, D: DialogueStore>(&self, store: &'a D) -> Dialogue<'a, D> {
        Dialogue::new(store, self.dialogue_scope())
    }
}

impl<S: Send + Sync> Context<S> {
    pub async fn remaining_callback_ttl(&self) -> Option<Duration> {
        self.permit_slot.remaining_ttl(self.clock.now()).await
    }

    pub async fn take_responder(&mut self) -> Option<Responder> {
        self.permit_slot.take().await
    }

    pub async fn reply(&mut self, response: impl IntoResponse + Send) -> Option<DeliveryOutcome> {
        self.permit_slot.reply(response).await
    }

    pub async fn send_message(
        &self,
        group_key: &BotGroupKey,
        response: &SkillResponse,
    ) -> DeliveryOutcome {
        self.sender.send_message(group_key, response).await
    }
}

fn extract_user_key(event: &Event) -> Option<String> {
    match event {
        Event::MessageCreate(ev) => Some(ev.bot_user_key.as_str().to_owned()),
        Event::Entrance(ev) => Some(ev.inviter.as_str().to_owned()),
        Event::ChatJoin(ev) => Some(ev.user.as_str().to_owned()),
        Event::AdReward(ev) => Some(ev.viewer.as_str().to_owned()),
        _ => None,
    }
}
