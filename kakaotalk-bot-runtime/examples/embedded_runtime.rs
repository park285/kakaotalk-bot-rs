use std::sync::Arc;
use std::time::Duration;

use kakaotalk_bot::model::BotToken;
use kakaotalk_bot_runtime::ingress::{
    AdmissionOutcome, EventEnvelope, EventSink, LifecycleHook, LifecycleSignal, OverflowPolicy,
    SinkError,
};
use kakaotalk_bot_runtime::runtime::BotRuntime;
use kakaotalk_bot_runtime::session::MemorySessionStore;

struct InboxSink;

impl EventSink for InboxSink {
    fn admit(
        &self,
        envelope: EventEnvelope,
    ) -> impl Future<Output = Result<AdmissionOutcome, SinkError>> + Send {
        println!(
            "admitted source={:?} identity={:?}",
            envelope.source,
            envelope.identity()
        );
        std::future::ready(Ok(AdmissionOutcome::Accepted))
    }
}

struct StdoutHook;

impl LifecycleHook for StdoutHook {
    fn on_signal(&self, signal: LifecycleSignal) {
        println!("lifecycle: {signal:?}");
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let raw_token = std::env::var("KAKAO_BOT_TOKEN")?;
    let token = BotToken::new(raw_token)?;
    let sessions = Arc::new(MemorySessionStore::new());
    let runtime = BotRuntime::builder(token, Arc::new(InboxSink))
        .session_store(sessions)
        .lifecycle_hook(Arc::new(StdoutHook))
        .queue_capacity(64)
        .overflow_policy(OverflowPolicy::RejectNewest)
        .shutdown_drain_timeout(Duration::from_secs(3))
        .build()?;

    let _sender = runtime.sender()?;
    let report = runtime.run_until(std::future::pending::<()>()).await?;
    println!("shutdown report: {report:?}");
    Ok(())
}
