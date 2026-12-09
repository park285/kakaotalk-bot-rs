use std::sync::Arc;
use std::time::Duration;

use kakaotalk_bot::model::{BotToken, TokenError};
use kakaotalk_bot_runtime::clock::{Clock, SystemClock};
use kakaotalk_bot_runtime::egress::Sender;
#[cfg(any(feature = "gateway", feature = "webhook"))]
use kakaotalk_bot_runtime::ingress::LifecycleHook;
use kakaotalk_bot_runtime::ingress::NoopLifecycleHook;
#[cfg(feature = "gateway")]
use kakaotalk_bot_runtime::ingress::OverflowPolicy;
use kakaotalk_bot_runtime::session::NoopSessionStore;
#[cfg(feature = "gateway")]
use kakaotalk_bot_runtime::session::SessionStore;
use thiserror::Error;

use crate::command::CommandParser;
use crate::context::Context;
use crate::dispatcher::{
    DEFAULT_HANDLER_TIMEOUT, DEFAULT_MAX_ACTIVE_ROOMS, DispatchPolicy, Dispatcher, ErrorReplyPolicy,
};
use crate::middleware::Middleware;
use crate::response::IntoHandlerResult;
use crate::router::{Router, RouterError};

#[cfg(feature = "gateway")]
const SEQUENTIAL_ADMIT_SLACK: Duration = Duration::from_secs(5);

#[derive(Debug, Error)]
#[non_exhaustive]
pub enum BotError {
    #[error("missing bot token environment variable (BOT_TOKEN or KAKAO_BOT_TOKEN)")]
    MissingEnvToken,
    #[error("invalid bot token: {0}")]
    Token(#[from] TokenError),
    #[error("router configuration failed: {0}")]
    Router(#[from] RouterError),
    #[error("invalid bot configuration: {detail}")]
    InvalidConfig { detail: String },
    #[cfg(feature = "client")]
    #[error("failed to build HTTP client: {0}")]
    Client(#[from] kakaotalk_bot::ClientBuildError),
    #[cfg(feature = "gateway")]
    #[error("runtime error: {0}")]
    Runtime(#[from] kakaotalk_bot_runtime::runtime::RuntimeError),
}

#[derive(Debug)]
pub struct Bot<S = (), St = NoopSessionStore, H = NoopLifecycleHook> {
    token: BotToken,
    state: Arc<S>,
    router: Router<S>,
    router_err: Option<RouterError>,
    dispatch_policy: DispatchPolicy,
    max_active_rooms: usize,
    handler_timeout: Duration,
    error_reply_policy: ErrorReplyPolicy,
    clock: Arc<dyn Clock>,
    #[cfg(feature = "gateway")]
    session_store: Arc<St>,
    #[cfg(not(feature = "gateway"))]
    _session_store: std::marker::PhantomData<St>,
    #[cfg(any(feature = "gateway", feature = "webhook"))]
    hook: Arc<H>,
    #[cfg(not(any(feature = "gateway", feature = "webhook")))]
    _hook: std::marker::PhantomData<H>,
    #[cfg(feature = "gateway")]
    queue_capacity: usize,
    #[cfg(feature = "gateway")]
    overflow_policy: OverflowPolicy,
    #[cfg(feature = "gateway")]
    shutdown_drain_timeout: Duration,
    #[cfg(any(feature = "gateway", feature = "webhook"))]
    instance_id: Option<String>,
    #[cfg(feature = "gateway")]
    gateway_config: kakaotalk_bot::gateway::GatewayConfig,
}

impl Bot<(), NoopSessionStore, NoopLifecycleHook> {
    pub fn builder(token: BotToken) -> Self {
        Self::with_state(token, ())
    }

    pub fn from_env() -> Result<Self, BotError> {
        Self::from_env_with_state(())
    }
}

impl<S: Send + Sync + 'static> Bot<S, NoopSessionStore, NoopLifecycleHook> {
    pub fn with_state(token: BotToken, state: S) -> Self {
        Self {
            token,
            state: Arc::new(state),
            router: Router::new(),
            router_err: None,
            dispatch_policy: DispatchPolicy::default(),
            max_active_rooms: DEFAULT_MAX_ACTIVE_ROOMS,
            handler_timeout: DEFAULT_HANDLER_TIMEOUT,
            error_reply_policy: ErrorReplyPolicy::Silent,
            clock: Arc::new(SystemClock),
            #[cfg(feature = "gateway")]
            session_store: Arc::new(NoopSessionStore),
            #[cfg(not(feature = "gateway"))]
            _session_store: std::marker::PhantomData,
            #[cfg(any(feature = "gateway", feature = "webhook"))]
            hook: Arc::new(NoopLifecycleHook),
            #[cfg(not(any(feature = "gateway", feature = "webhook")))]
            _hook: std::marker::PhantomData,
            #[cfg(feature = "gateway")]
            queue_capacity: kakaotalk_bot_runtime::runtime::DEFAULT_QUEUE_CAPACITY,
            #[cfg(feature = "gateway")]
            overflow_policy: OverflowPolicy::Backpressure,
            #[cfg(feature = "gateway")]
            shutdown_drain_timeout: kakaotalk_bot_runtime::runtime::DEFAULT_SHUTDOWN_DRAIN_TIMEOUT,
            #[cfg(any(feature = "gateway", feature = "webhook"))]
            instance_id: None,
            #[cfg(feature = "gateway")]
            gateway_config: kakaotalk_bot::gateway::GatewayConfig::new(),
        }
    }

    pub fn from_env_with_state(state: S) -> Result<Self, BotError> {
        let raw = std::env::var("BOT_TOKEN")
            .or_else(|_| std::env::var("KAKAO_BOT_TOKEN"))
            .map_err(|_| BotError::MissingEnvToken)?;
        let token = BotToken::new(raw)?;
        Ok(Self::with_state(token, state))
    }
}

impl<S, St, H> Bot<S, St, H>
where
    S: Send + Sync + 'static,
{
    pub const fn token(&self) -> &BotToken {
        &self.token
    }

    #[must_use]
    pub fn command_parser(mut self, parser: CommandParser) -> Self {
        self.router = self.router.command_parser(parser);
        self
    }

    #[must_use]
    pub fn command<F, Fut, Out>(mut self, name: impl Into<String>, handler: F) -> Self
    where
        F: Fn(Context<S>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Out> + Send + 'static,
        Out: IntoHandlerResult + 'static,
    {
        if self.router_err.is_none() {
            match self.router.command(name, handler) {
                Ok(router) => self.router = router,
                Err(err) => {
                    self.router = Router::new();
                    self.router_err = Some(err);
                }
            }
        }
        self
    }

    #[must_use]
    pub fn on_message<F, Fut, Out>(mut self, handler: F) -> Self
    where
        F: Fn(Context<S>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Out> + Send + 'static,
        Out: IntoHandlerResult + 'static,
    {
        self.router = self.router.on_message(handler);
        self
    }

    #[must_use]
    pub fn on_entrance<F, Fut, Out>(mut self, handler: F) -> Self
    where
        F: Fn(Context<S>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Out> + Send + 'static,
        Out: IntoHandlerResult + 'static,
    {
        self.router = self.router.on_entrance(handler);
        self
    }

    #[must_use]
    pub fn on_chat_join<F, Fut, Out>(mut self, handler: F) -> Self
    where
        F: Fn(Context<S>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Out> + Send + 'static,
        Out: IntoHandlerResult + 'static,
    {
        self.router = self.router.on_chat_join(handler);
        self
    }

    #[must_use]
    pub fn on_leave<F, Fut, Out>(mut self, handler: F) -> Self
    where
        F: Fn(Context<S>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Out> + Send + 'static,
        Out: IntoHandlerResult + 'static,
    {
        self.router = self.router.on_leave(handler);
        self
    }

    #[must_use]
    pub fn on_ad_reward<F, Fut, Out>(mut self, handler: F) -> Self
    where
        F: Fn(Context<S>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Out> + Send + 'static,
        Out: IntoHandlerResult + 'static,
    {
        self.router = self.router.on_ad_reward(handler);
        self
    }

    #[must_use]
    pub fn on_unrecognized<F, Fut, Out>(mut self, handler: F) -> Self
    where
        F: Fn(Context<S>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Out> + Send + 'static,
        Out: IntoHandlerResult + 'static,
    {
        self.router = self.router.on_unrecognized(handler);
        self
    }

    #[must_use]
    pub fn fallback<F, Fut, Out>(mut self, handler: F) -> Self
    where
        F: Fn(Context<S>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Out> + Send + 'static,
        Out: IntoHandlerResult + 'static,
    {
        self.router = self.router.fallback(handler);
        self
    }

    #[must_use]
    pub fn middleware(mut self, middleware: Arc<dyn Middleware<S>>) -> Self {
        self.router = self.router.middleware(middleware);
        self
    }

    #[must_use]
    pub fn router(mut self, router: Router<S>) -> Self {
        if self.router_err.is_none() {
            match self.router.merge(router) {
                Ok(merged) => self.router = merged,
                Err(err) => {
                    self.router = Router::new();
                    self.router_err = Some(err);
                }
            }
        }
        self
    }

    #[must_use]
    pub const fn dispatch_policy(mut self, policy: DispatchPolicy) -> Self {
        self.dispatch_policy = policy;
        self
    }

    #[must_use]
    pub fn max_active_rooms(mut self, limit: usize) -> Self {
        self.max_active_rooms = limit.max(1);
        self
    }

    #[must_use]
    pub const fn handler_timeout(mut self, timeout: Duration) -> Self {
        self.handler_timeout = timeout;
        self
    }

    #[must_use]
    pub fn error_reply_policy(mut self, policy: ErrorReplyPolicy) -> Self {
        self.error_reply_policy = policy;
        self
    }

    #[must_use]
    pub fn clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    #[cfg(any(feature = "gateway", feature = "webhook"))]
    #[must_use]
    pub fn bot_instance(mut self, instance: impl Into<String>) -> Self {
        self.instance_id = Some(instance.into());
        self
    }

    #[cfg(any(feature = "gateway", feature = "webhook"))]
    pub fn lifecycle_hook<H2: LifecycleHook + 'static>(self, hook: Arc<H2>) -> Bot<S, St, H2> {
        Bot {
            token: self.token,
            state: self.state,
            router: self.router,
            router_err: self.router_err,
            dispatch_policy: self.dispatch_policy,
            max_active_rooms: self.max_active_rooms,
            handler_timeout: self.handler_timeout,
            error_reply_policy: self.error_reply_policy,
            clock: self.clock,
            #[cfg(feature = "gateway")]
            session_store: self.session_store,
            #[cfg(not(feature = "gateway"))]
            _session_store: std::marker::PhantomData,
            hook,
            #[cfg(feature = "gateway")]
            queue_capacity: self.queue_capacity,
            #[cfg(feature = "gateway")]
            overflow_policy: self.overflow_policy,
            #[cfg(feature = "gateway")]
            shutdown_drain_timeout: self.shutdown_drain_timeout,
            instance_id: self.instance_id,
            #[cfg(feature = "gateway")]
            gateway_config: self.gateway_config,
        }
    }

    pub fn build_dispatcher(self, sender: Sender) -> Result<Dispatcher<S>, BotError> {
        self.validate()?;
        let config = self.dispatcher_config();
        Ok(config.build(self.router, self.state, sender))
    }

    fn dispatcher_config(&self) -> DispatcherConfig {
        DispatcherConfig {
            policy: self.dispatch_policy,
            max_active_rooms: self.max_active_rooms,
            clock: Arc::clone(&self.clock),
            handler_timeout: self.handler_timeout,
            error_reply_policy: self.error_reply_policy.clone(),
        }
    }

    fn validate(&self) -> Result<(), BotError> {
        if let Some(ref err) = self.router_err {
            return Err(BotError::Router(err.clone()));
        }
        if self.handler_timeout.is_zero() {
            return Err(BotError::InvalidConfig {
                detail: "handler_timeout must be greater than zero".to_owned(),
            });
        }
        #[cfg(feature = "gateway")]
        if self.queue_capacity == 0 {
            return Err(BotError::InvalidConfig {
                detail: "queue_capacity must be greater than 0".to_owned(),
            });
        }
        Ok(())
    }
}

struct DispatcherConfig {
    policy: DispatchPolicy,
    max_active_rooms: usize,
    clock: Arc<dyn Clock>,
    handler_timeout: Duration,
    error_reply_policy: ErrorReplyPolicy,
}

impl DispatcherConfig {
    fn build<S: Send + Sync + 'static>(
        self,
        router: Router<S>,
        state: Arc<S>,
        sender: Sender,
    ) -> Dispatcher<S> {
        Dispatcher::new(router, state, sender)
            .with_policy(self.policy)
            .with_max_active_rooms(self.max_active_rooms)
            .with_clock(self.clock)
            .with_handler_timeout(self.handler_timeout)
            .with_error_reply_policy(self.error_reply_policy)
    }
}

#[cfg(feature = "webhook")]
pub type BotWebhookBridge<S, H> =
    kakaotalk_bot_runtime::webhook_bridge::WebhookBridge<Dispatcher<S>, H>;

#[cfg(feature = "webhook")]
impl<S, St, H> Bot<S, St, H>
where
    S: Send + Sync + 'static,
    H: LifecycleHook + 'static,
{
    pub fn build_webhook_bridge(
        self,
        auth: kakaotalk_bot::webhook::HeaderAuth,
        sender: Sender,
    ) -> Result<BotWebhookBridge<S, H>, BotError> {
        self.validate()?;
        let config = self.dispatcher_config();
        let dispatcher = Arc::new(config.build(self.router, self.state, sender));
        let mut bridge =
            kakaotalk_bot_runtime::webhook_bridge::WebhookBridge::new(auth, dispatcher)
                .with_lifecycle_hook(self.hook)
                .with_clock(self.clock);
        if let Some(instance) = self.instance_id {
            bridge = bridge.with_bot_instance(instance);
        }
        Ok(bridge)
    }
}

#[cfg(feature = "gateway")]
impl<S, St, H> Bot<S, St, H>
where
    S: Send + Sync + 'static,
    St: SessionStore + 'static,
    H: LifecycleHook + 'static,
{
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
    pub const fn shutdown_drain_timeout(mut self, timeout: Duration) -> Self {
        self.shutdown_drain_timeout = timeout;
        self
    }

    #[must_use]
    pub fn gateway_config(mut self, config: kakaotalk_bot::gateway::GatewayConfig) -> Self {
        self.gateway_config = config;
        self
    }

    pub fn session_store<St2: SessionStore + 'static>(
        self,
        session_store: Arc<St2>,
    ) -> Bot<S, St2, H> {
        Bot {
            token: self.token,
            state: self.state,
            router: self.router,
            router_err: self.router_err,
            dispatch_policy: self.dispatch_policy,
            max_active_rooms: self.max_active_rooms,
            handler_timeout: self.handler_timeout,
            error_reply_policy: self.error_reply_policy,
            clock: self.clock,
            session_store,
            hook: self.hook,
            queue_capacity: self.queue_capacity,
            overflow_policy: self.overflow_policy,
            shutdown_drain_timeout: self.shutdown_drain_timeout,
            instance_id: self.instance_id,
            gateway_config: self.gateway_config,
        }
    }

    pub async fn run_with_sender_until<F>(
        self,
        sender: Sender,
        shutdown: F,
    ) -> Result<kakaotalk_bot_runtime::runtime::ShutdownReport, BotError>
    where
        F: Future<Output = ()>,
    {
        self.validate()?;
        let drain_timeout = self.shutdown_drain_timeout;
        let config = self.dispatcher_config();
        let dispatcher = Arc::new(config.build(self.router, self.state, sender));
        let admit_timeout = match self.dispatch_policy {
            DispatchPolicy::Sequential => dispatcher
                .execution_budget()
                .saturating_add(SEQUENTIAL_ADMIT_SLACK),
            _ => kakaotalk_bot_runtime::runtime::DEFAULT_ADMIT_TIMEOUT,
        };
        let mut builder = kakaotalk_bot_runtime::runtime::BotRuntime::builder(
            self.token,
            Arc::clone(&dispatcher),
        )
        .gateway_config(self.gateway_config)
        .session_store(self.session_store)
        .lifecycle_hook(self.hook)
        .clock(self.clock)
        .queue_capacity(self.queue_capacity)
        .overflow_policy(self.overflow_policy)
        .admit_timeout(admit_timeout)
        .shutdown_drain_timeout(drain_timeout);
        if let Some(instance) = self.instance_id {
            builder = builder.bot_instance(instance);
        }
        let runtime = builder.build()?;
        let runtime_result = runtime.run_until(shutdown).await;
        let grace = match &runtime_result {
            Ok(report) if report.drained_cleanly => drain_timeout,
            _ => Duration::ZERO,
        };
        let dispatcher_drained = dispatcher.shutdown(grace).await;
        let mut report = runtime_result?;
        report.drained_cleanly &= dispatcher_drained;
        Ok(report)
    }

    #[cfg(feature = "client")]
    pub async fn run_until<F>(
        self,
        shutdown: F,
    ) -> Result<kakaotalk_bot_runtime::runtime::ShutdownReport, BotError>
    where
        F: Future<Output = ()>,
    {
        let client = kakaotalk_bot::Client::new(self.token.clone())?;
        let sender = Sender::from_client(client).with_clock(Arc::clone(&self.clock));
        self.run_with_sender_until(sender, shutdown).await
    }

    #[cfg(feature = "client")]
    pub async fn run(self) -> Result<kakaotalk_bot_runtime::runtime::ShutdownReport, BotError> {
        self.run_until(std::future::pending::<()>()).await
    }
}
