use std::collections::BTreeMap;
use std::fmt;
use std::time::{Duration, SystemTime};

use kakaotalk_bot::model::{
    Component, LimitError, MentionTarget, Mentions, Outputs, QuickReplies, QuickReply, SimpleImage,
    SimpleText, SkillResponse,
};
use kakaotalk_bot_runtime::egress::{CallbackPermit, CallbackPermitState, DeliveryOutcome, Sender};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum MessageBuildError {
    #[error("message output validation failed: {0}")]
    Limit(#[from] LimitError),
}

#[derive(Debug, Default, Clone)]
pub struct MessageBuilder {
    outputs: Vec<Component>,
    quick_replies: Vec<QuickReply>,
    mentions: BTreeMap<String, MentionTarget>,
}

impl MessageBuilder {
    pub const fn new() -> Self {
        Self {
            outputs: Vec::new(),
            quick_replies: Vec::new(),
            mentions: BTreeMap::new(),
        }
    }

    #[must_use]
    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.outputs
            .push(Component::SimpleText(SimpleText::new(text)));
        self
    }

    #[must_use]
    pub fn image(mut self, image_url: impl Into<String>, alt_text: impl Into<String>) -> Self {
        self.outputs.push(Component::SimpleImage(
            SimpleImage::new(image_url).with_alt_text(alt_text),
        ));
        self
    }

    #[must_use]
    pub fn component(mut self, component: Component) -> Self {
        self.outputs.push(component);
        self
    }

    #[must_use]
    pub fn quick_reply(mut self, quick_reply: QuickReply) -> Self {
        self.quick_replies.push(quick_reply);
        self
    }

    #[must_use]
    pub fn mention(mut self, key: impl Into<String>, target: MentionTarget) -> Self {
        self.mentions.insert(key.into(), target);
        self
    }

    pub fn build(self) -> Result<SkillResponse, MessageBuildError> {
        let outputs = Outputs::try_from_vec(self.outputs)?;
        let mut response = SkillResponse::new(outputs);
        if !self.quick_replies.is_empty() {
            response = response.with_quick_replies(QuickReplies::try_from_vec(self.quick_replies)?);
        }
        if !self.mentions.is_empty() {
            response = response.with_mentions(Mentions::try_from_map(self.mentions)?);
        }
        Ok(response)
    }
}

pub trait IntoResponse {
    fn into_response(self) -> Option<SkillResponse>;
}

impl IntoResponse for () {
    fn into_response(self) -> Option<SkillResponse> {
        None
    }
}

impl IntoResponse for &'static str {
    fn into_response(self) -> Option<SkillResponse> {
        Some(SkillResponse::simple_text(self))
    }
}

impl IntoResponse for String {
    fn into_response(self) -> Option<SkillResponse> {
        Some(SkillResponse::simple_text(self))
    }
}

impl IntoResponse for SimpleText {
    fn into_response(self) -> Option<SkillResponse> {
        Some(SkillResponse::simple_text(self.text))
    }
}

impl IntoResponse for Component {
    fn into_response(self) -> Option<SkillResponse> {
        Some(SkillResponse::new(Outputs::single(self)))
    }
}

impl IntoResponse for SkillResponse {
    fn into_response(self) -> Option<SkillResponse> {
        Some(self)
    }
}

impl<T: IntoResponse> IntoResponse for Option<T> {
    fn into_response(self) -> Option<SkillResponse> {
        self.and_then(IntoResponse::into_response)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("handler error: {detail}")]
pub struct HandlerError {
    pub detail: String,
}

impl HandlerError {
    pub fn new(detail: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
        }
    }
}

pub type HandlerResult = Result<Option<SkillResponse>, HandlerError>;

pub trait IntoHandlerResult {
    fn into_handler_result(self) -> HandlerResult;
}

impl IntoHandlerResult for () {
    fn into_handler_result(self) -> HandlerResult {
        Ok(None)
    }
}

impl IntoHandlerResult for &'static str {
    fn into_handler_result(self) -> HandlerResult {
        Ok(self.into_response())
    }
}

impl IntoHandlerResult for String {
    fn into_handler_result(self) -> HandlerResult {
        Ok(self.into_response())
    }
}

impl IntoHandlerResult for SimpleText {
    fn into_handler_result(self) -> HandlerResult {
        Ok(self.into_response())
    }
}

impl IntoHandlerResult for Component {
    fn into_handler_result(self) -> HandlerResult {
        Ok(self.into_response())
    }
}

impl IntoHandlerResult for SkillResponse {
    fn into_handler_result(self) -> HandlerResult {
        Ok(Some(self))
    }
}

impl<T: IntoResponse> IntoHandlerResult for Option<T> {
    fn into_handler_result(self) -> HandlerResult {
        Ok(self.into_response())
    }
}

impl<T: IntoResponse, E: fmt::Display> IntoHandlerResult for Result<T, E> {
    fn into_handler_result(self) -> HandlerResult {
        match self {
            Ok(resp) => Ok(resp.into_response()),
            Err(err) => Err(HandlerError::new(err.to_string())),
        }
    }
}

#[derive(Debug)]
pub struct Responder {
    permit: Option<CallbackPermit>,
    sender: Sender,
}

impl Responder {
    pub(crate) const fn new(permit: CallbackPermit, sender: Sender) -> Self {
        Self {
            permit: Some(permit),
            sender,
        }
    }

    pub fn state(&self) -> Option<CallbackPermitState> {
        self.permit.as_ref().map(CallbackPermit::state)
    }

    pub fn is_fresh_available(&self) -> bool {
        self.state() == Some(CallbackPermitState::Available)
    }

    pub fn remaining_ttl(&self, now: SystemTime) -> Option<Duration> {
        self.permit
            .as_ref()
            .and_then(|permit| permit.remaining_ttl(now))
    }

    pub async fn reply(&mut self, response: impl IntoResponse + Send) -> Option<DeliveryOutcome> {
        let skill_response = response.into_response()?;
        let permit = self.permit.take()?;
        let attempt = self.sender.reply(permit, &skill_response).await;
        let outcome = attempt.outcome;
        self.permit = Some(attempt.permit);
        Some(outcome)
    }
}
