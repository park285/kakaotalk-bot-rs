use std::sync::Arc;
use std::time::Duration;

use http::{Request, Response};
use http_body::Body;
use kakaotalk_bot::webhook::{AdmitFailure, DEFAULT_ADMIT_TIMEOUT, Handler, HeaderAuth, Outcome};

use crate::clock::{Clock, SystemClock};
use crate::ingress::{
    AdmissionOutcome, EventEnvelope, EventSink, IngressSource, LifecycleHook, LifecycleSignal,
    NoopLifecycleHook, SinkError,
};

pub const MAX_WEBHOOK_ADMIT_TIMEOUT: Duration = Duration::from_millis(900);

#[derive(Debug)]
#[non_exhaustive]
pub enum WebhookAdmitError {
    Rejected { reason: String },
    Sink(SinkError),
}

#[derive(Debug)]
pub struct WebhookBridge<S, H = NoopLifecycleHook> {
    handler: Handler,
    sink: Arc<S>,
    hook: Arc<H>,
    clock: Arc<dyn Clock>,
    bot_instance: Option<String>,
}

impl<S: EventSink> WebhookBridge<S, NoopLifecycleHook> {
    pub fn new(auth: HeaderAuth, sink: Arc<S>) -> Self {
        Self {
            handler: Handler::new(auth).with_admit_timeout(DEFAULT_ADMIT_TIMEOUT),
            sink,
            hook: Arc::new(NoopLifecycleHook),
            clock: Arc::new(SystemClock),
            bot_instance: None,
        }
    }
}

impl<S: EventSink, H: LifecycleHook> WebhookBridge<S, H> {
    pub fn with_lifecycle_hook<H2: LifecycleHook>(self, hook: Arc<H2>) -> WebhookBridge<S, H2> {
        WebhookBridge {
            handler: self.handler,
            sink: self.sink,
            hook,
            clock: self.clock,
            bot_instance: self.bot_instance,
        }
    }

    pub fn sink(&self) -> &S {
        &self.sink
    }

    #[must_use]
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    #[must_use]
    pub fn with_bot_instance(mut self, bot_instance: impl Into<String>) -> Self {
        self.bot_instance = Some(bot_instance.into());
        self
    }

    #[must_use]
    pub fn with_max_body_bytes(mut self, limit: usize) -> Self {
        self.handler = self.handler.with_max_body_bytes(limit);
        self
    }

    #[must_use]
    pub fn with_admit_timeout(mut self, timeout: Duration) -> Self {
        let clamped = timeout.min(MAX_WEBHOOK_ADMIT_TIMEOUT);
        self.handler = self.handler.with_admit_timeout(clamped);
        self
    }

    #[must_use]
    pub async fn handle<B>(&self, request: Request<B>) -> (Response<()>, Outcome<WebhookAdmitError>)
    where
        B: Body,
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
        let received_at = self.clock.now();
        let sink = Arc::clone(&self.sink);
        let bot_instance = self.bot_instance.clone();
        let (response, outcome) = self
            .handler
            .handle_at(request, received_at, |dispatch| async move {
                let mut envelope =
                    EventEnvelope::new(dispatch, IngressSource::Webhook, received_at);
                envelope.bot_instance = bot_instance;
                match sink.admit(envelope).await {
                    Ok(
                        AdmissionOutcome::Accepted
                        | AdmissionOutcome::AlreadyAccepted
                        | AdmissionOutcome::Deferred(_),
                    ) => Ok(()),
                    Ok(AdmissionOutcome::Rejected { reason }) => {
                        Err(WebhookAdmitError::Rejected { reason })
                    }
                    Err(err) => Err(WebhookAdmitError::Sink(err)),
                }
            })
            .await;
        self.report_outcome(&outcome);
        (response, outcome)
    }

    fn report_outcome(&self, outcome: &Outcome<WebhookAdmitError>) {
        let Outcome::AdmitFailed(failure) = outcome else {
            return;
        };
        let signal = match failure {
            AdmitFailure::Rejected(WebhookAdmitError::Rejected { reason }) => {
                LifecycleSignal::SinkRejected {
                    source: IngressSource::Webhook,
                    reason: reason.clone(),
                }
            }
            AdmitFailure::Rejected(WebhookAdmitError::Sink(err)) => LifecycleSignal::SinkFailed {
                source: IngressSource::Webhook,
                detail: err.to_string(),
            },
            AdmitFailure::TimedOut => LifecycleSignal::SinkFailed {
                source: IngressSource::Webhook,
                detail: SinkError::TimedOut.to_string(),
            },
            _ => return,
        };
        self.hook.on_signal(signal);
    }
}
