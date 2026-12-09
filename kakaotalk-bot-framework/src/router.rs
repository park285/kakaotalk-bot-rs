use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use kakaotalk_bot::event::Event;
use thiserror::Error;

use crate::command::{CommandParser, ParsedCommand};
use crate::context::Context;
use crate::middleware::{BoxFuture, Middleware};
use crate::response::{HandlerResult, IntoHandlerResult};

pub type HandlerFn<S> = Arc<dyn Fn(Context<S>) -> BoxFuture<'static, HandlerResult> + Send + Sync>;
pub(crate) type ResolvedHandler<S> = (HandlerFn<S>, Option<ParsedCommand>);
type MiddlewareList<S> = [Arc<dyn Middleware<S>>];

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum RouterError {
    #[error("command name must not be empty")]
    EmptyCommandName,
    #[error("command name must not contain whitespace: {name:?}")]
    InvalidCommandName { name: String },
    #[error("duplicate command handler registered: {name}")]
    DuplicateCommand { name: String },
    #[error("duplicate event handler registered: {kind}")]
    DuplicateHandler { kind: &'static str },
    #[error("conflicting command parsers in router merge: {left:?} vs {right:?}")]
    ConflictingCommandParser { left: String, right: String },
}

pub struct Router<S = ()> {
    parser: CommandParser,
    parser_configured: bool,
    commands: BTreeMap<String, HandlerFn<S>>,
    on_message: Option<HandlerFn<S>>,
    on_entrance: Option<HandlerFn<S>>,
    on_chat_join: Option<HandlerFn<S>>,
    on_leave: Option<HandlerFn<S>>,
    on_ad_reward: Option<HandlerFn<S>>,
    on_unrecognized: Option<HandlerFn<S>>,
    fallback: Option<HandlerFn<S>>,
    middlewares: Vec<Arc<dyn Middleware<S>>>,
}

impl<S> fmt::Debug for Router<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Router")
            .field("parser", &self.parser)
            .field("parser_configured", &self.parser_configured)
            .field("commands", &self.commands.keys().collect::<Vec<_>>())
            .field("has_on_message", &self.on_message.is_some())
            .field("has_on_entrance", &self.on_entrance.is_some())
            .field("has_on_chat_join", &self.on_chat_join.is_some())
            .field("has_on_leave", &self.on_leave.is_some())
            .field("has_on_ad_reward", &self.on_ad_reward.is_some())
            .field("has_on_unrecognized", &self.on_unrecognized.is_some())
            .field("has_fallback", &self.fallback.is_some())
            .field("middlewares", &self.middlewares)
            .finish()
    }
}

impl<S: Send + Sync + 'static> Default for Router<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S: Send + Sync + 'static> Router<S> {
    pub fn new() -> Self {
        Self {
            parser: CommandParser::default(),
            parser_configured: false,
            commands: BTreeMap::new(),
            on_message: None,
            on_entrance: None,
            on_chat_join: None,
            on_leave: None,
            on_ad_reward: None,
            on_unrecognized: None,
            fallback: None,
            middlewares: Vec::new(),
        }
    }

    #[must_use]
    pub fn command_parser(mut self, parser: CommandParser) -> Self {
        self.parser = parser;
        self.parser_configured = true;
        self
    }

    pub fn command<F, Fut, Out>(
        mut self,
        name: impl Into<String>,
        handler: F,
    ) -> Result<Self, RouterError>
    where
        F: Fn(Context<S>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Out> + Send + 'static,
        Out: IntoHandlerResult + 'static,
    {
        let raw = name.into();
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(RouterError::EmptyCommandName);
        }
        if trimmed.contains(char::is_whitespace) {
            return Err(RouterError::InvalidCommandName {
                name: trimmed.to_owned(),
            });
        }
        let key = trimmed.to_owned();
        if self.commands.contains_key(&key) {
            return Err(RouterError::DuplicateCommand { name: key });
        }
        self.commands.insert(key, wrap_handler(handler));
        Ok(self)
    }

    #[must_use]
    pub fn on_message<F, Fut, Out>(mut self, handler: F) -> Self
    where
        F: Fn(Context<S>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Out> + Send + 'static,
        Out: IntoHandlerResult + 'static,
    {
        self.on_message = Some(wrap_handler(handler));
        self
    }

    #[must_use]
    pub fn on_entrance<F, Fut, Out>(mut self, handler: F) -> Self
    where
        F: Fn(Context<S>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Out> + Send + 'static,
        Out: IntoHandlerResult + 'static,
    {
        self.on_entrance = Some(wrap_handler(handler));
        self
    }

    #[must_use]
    pub fn on_chat_join<F, Fut, Out>(mut self, handler: F) -> Self
    where
        F: Fn(Context<S>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Out> + Send + 'static,
        Out: IntoHandlerResult + 'static,
    {
        self.on_chat_join = Some(wrap_handler(handler));
        self
    }

    #[must_use]
    pub fn on_leave<F, Fut, Out>(mut self, handler: F) -> Self
    where
        F: Fn(Context<S>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Out> + Send + 'static,
        Out: IntoHandlerResult + 'static,
    {
        self.on_leave = Some(wrap_handler(handler));
        self
    }

    #[must_use]
    pub fn on_ad_reward<F, Fut, Out>(mut self, handler: F) -> Self
    where
        F: Fn(Context<S>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Out> + Send + 'static,
        Out: IntoHandlerResult + 'static,
    {
        self.on_ad_reward = Some(wrap_handler(handler));
        self
    }

    #[must_use]
    pub fn on_unrecognized<F, Fut, Out>(mut self, handler: F) -> Self
    where
        F: Fn(Context<S>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Out> + Send + 'static,
        Out: IntoHandlerResult + 'static,
    {
        self.on_unrecognized = Some(wrap_handler(handler));
        self
    }

    #[must_use]
    pub fn fallback<F, Fut, Out>(mut self, handler: F) -> Self
    where
        F: Fn(Context<S>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Out> + Send + 'static,
        Out: IntoHandlerResult + 'static,
    {
        self.fallback = Some(wrap_handler(handler));
        self
    }

    #[must_use]
    pub fn middleware(mut self, middleware: Arc<dyn Middleware<S>>) -> Self {
        self.middlewares.push(middleware);
        self
    }

    pub fn merge(mut self, other: Self) -> Result<Self, RouterError> {
        self.merge_parser(other.parser, other.parser_configured)?;
        for (name, handler) in other.commands {
            if self.commands.contains_key(&name) {
                return Err(RouterError::DuplicateCommand { name });
            }
            self.commands.insert(name, handler);
        }
        merge_slot(&mut self.on_message, other.on_message, "on_message")?;
        merge_slot(&mut self.on_entrance, other.on_entrance, "on_entrance")?;
        merge_slot(&mut self.on_chat_join, other.on_chat_join, "on_chat_join")?;
        merge_slot(&mut self.on_leave, other.on_leave, "on_leave")?;
        merge_slot(&mut self.on_ad_reward, other.on_ad_reward, "on_ad_reward")?;
        merge_slot(
            &mut self.on_unrecognized,
            other.on_unrecognized,
            "on_unrecognized",
        )?;
        merge_slot(&mut self.fallback, other.fallback, "fallback")?;
        self.middlewares.extend(other.middlewares);
        Ok(self)
    }

    fn merge_parser(
        &mut self,
        incoming: CommandParser,
        incoming_configured: bool,
    ) -> Result<(), RouterError> {
        if !incoming_configured {
            return Ok(());
        }
        if !self.parser_configured {
            self.parser = incoming;
            self.parser_configured = true;
            return Ok(());
        }
        if self.parser != incoming {
            return Err(RouterError::ConflictingCommandParser {
                left: self.parser.prefix().to_owned(),
                right: incoming.prefix().to_owned(),
            });
        }
        Ok(())
    }

    pub(crate) fn middlewares(&self) -> &MiddlewareList<S> {
        &self.middlewares
    }

    pub(crate) fn resolve(&self, event: &Event) -> Option<ResolvedHandler<S>> {
        match event {
            Event::MessageCreate(msg) => self.resolve_message(&msg.content),
            Event::Entrance(_) => self.pick_or_fallback(self.on_entrance.as_ref()),
            Event::ChatJoin(_) => self.pick_or_fallback(self.on_chat_join.as_ref()),
            Event::Leave(_) => self.pick_or_fallback(self.on_leave.as_ref()),
            Event::AdReward(_) => self.pick_or_fallback(self.on_ad_reward.as_ref()),
            Event::Unrecognized { .. } => self.pick_or_fallback(self.on_unrecognized.as_ref()),
            _ => self.fallback.as_ref().map(|h| (Arc::clone(h), None)),
        }
    }

    fn resolve_message(&self, content: &str) -> Option<ResolvedHandler<S>> {
        if let Ok(parsed) = self.parser.parse(content)
            && let Some(handler) = self.commands.get(&parsed.name)
        {
            return Some((Arc::clone(handler), Some(parsed)));
        }
        self.pick_or_fallback(self.on_message.as_ref())
    }

    fn pick_or_fallback(&self, specific: Option<&HandlerFn<S>>) -> Option<ResolvedHandler<S>> {
        specific
            .or(self.fallback.as_ref())
            .map(|h| (Arc::clone(h), None))
    }
}

fn wrap_handler<S, F, Fut, Out>(handler: F) -> HandlerFn<S>
where
    S: Send + Sync + 'static,
    F: Fn(Context<S>) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Out> + Send + 'static,
    Out: IntoHandlerResult + 'static,
{
    Arc::new(move |ctx| {
        let fut = handler(ctx);
        Box::pin(async move { fut.await.into_handler_result() })
    })
}

fn merge_slot<S>(
    target: &mut Option<HandlerFn<S>>,
    incoming: Option<HandlerFn<S>>,
    kind: &'static str,
) -> Result<(), RouterError> {
    let Some(handler) = incoming else {
        return Ok(());
    };
    if target.is_some() {
        return Err(RouterError::DuplicateHandler { kind });
    }
    *target = Some(handler);
    Ok(())
}
