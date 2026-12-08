use std::fmt;
use std::pin::Pin;

use kakaotalk_bot::model::SkillResponse;

use crate::context::{Context, EventMeta};
use crate::dispatcher::DispatchOutcome;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug)]
#[non_exhaustive]
pub enum MiddlewareOutcome {
    Continue,
    ShortCircuit(Option<SkillResponse>),
}

pub trait Middleware<S = ()>: Send + Sync + fmt::Debug {
    fn before<'a>(&'a self, _ctx: &'a mut Context<S>) -> BoxFuture<'a, MiddlewareOutcome> {
        Box::pin(std::future::ready(MiddlewareOutcome::Continue))
    }

    fn after<'a>(
        &'a self,
        _meta: &'a EventMeta,
        _outcome: &'a DispatchOutcome,
    ) -> BoxFuture<'a, ()> {
        Box::pin(std::future::ready(()))
    }
}
