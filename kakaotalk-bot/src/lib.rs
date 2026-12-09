#[cfg(feature = "client")]
pub mod client;
pub mod event;
#[cfg(feature = "gateway")]
pub mod gateway;
pub mod model;
#[cfg(any(feature = "gateway", feature = "webhook"))]
mod secret;
#[cfg(feature = "webhook")]
pub mod webhook;
pub mod wire;

#[cfg(feature = "client")]
pub use client::{ApiError, CallbackError, Client, ClientBuildError, NotSentError};
pub use event::{Dispatch, Event, EventError};
#[cfg(feature = "gateway")]
pub use gateway::{Gateway, GatewayConfig, GatewayError, ResumePolicy, SessionState, Signal};
pub use model::{
    BotGroupKey, BotToken, BotUserKey, Button, ButtonAction, CallbackToken, CommandList, Component,
    Guide, Mentions, Outputs, QuickReplies, QuickReply, SimpleImage, SimpleText, SkillResponse,
    UtteranceRequest, UtteranceResponse, ValidationError,
};
#[cfg(feature = "webhook")]
pub use webhook::{
    AdmitFailure, BadRequestReason, Handler as WebhookHandler, HeaderAuth, HeaderAuthError,
    HeaderRules, Outcome as WebhookOutcome,
};
pub use wire::{
    DecodeError, ErrorExtras, RejectedError, RejectionKind, SendReceipt, UnknownOutcome,
};
