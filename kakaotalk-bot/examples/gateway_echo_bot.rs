use std::env;
use std::error::Error;

use kakaotalk_bot::{BotToken, Client, Event, Gateway, GatewayConfig, Signal, SkillResponse};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let raw_token = env::var("BOT_TOKEN")?;
    let token = BotToken::new(raw_token)?;
    let client = Client::new(token.clone())?;
    let mut gateway = Gateway::connect(token, GatewayConfig::new()).await?;

    while let Some(step) = gateway.next().await {
        match step {
            Ok(Signal::Dispatch(dispatch)) => handle_event(&client, dispatch.event).await,
            Ok(Signal::Disconnected { code, reason }) => {
                eprintln!("gateway disconnected (code={code:?}, reason={reason})");
            }
            Ok(Signal::Resumed) => eprintln!("gateway resumed"),
            Ok(Signal::SessionReset) => eprintln!("gateway session reset"),
            Ok(Signal::UnrecognizedFrame { op, .. }) => {
                eprintln!("unrecognized gateway frame op={op:?}");
            }
            Ok(_) => {}
            Err(err) => {
                eprintln!("fatal gateway error: {err}");
                break;
            }
        }
    }
    Ok(())
}

async fn handle_event(client: &Client, event: Event) {
    let Event::MessageCreate(message) = event else {
        return;
    };
    let Some(token) = message.callback_token else {
        return;
    };
    let reply = SkillResponse::simple_text(format!("echo: {}", message.content));
    match client.callback(token, &reply).await {
        Ok(receipt) if receipt.has_failures() => {
            eprintln!(
                "partial callback delivery: sent={}/{}",
                receipt.sent, receipt.total
            );
        }
        Ok(_) => {}
        Err(err) => eprintln!("callback failed: {}", err.error()),
    }
}
