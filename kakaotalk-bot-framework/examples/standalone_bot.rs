use kakaotalk_bot_framework::prelude::*;

async fn ping(_ctx: Context) -> &'static str {
    "pong"
}

async fn welcome(_ctx: Context) -> &'static str {
    "welcome!"
}

async fn echo(ctx: Context) -> Option<String> {
    let msg = ctx.message()?;
    Some(format!("echo: {}", msg.content))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    Bot::from_env()?
        .command("ping", ping)
        .on_chat_join(welcome)
        .on_message(echo)
        .run()
        .await?;
    Ok(())
}
