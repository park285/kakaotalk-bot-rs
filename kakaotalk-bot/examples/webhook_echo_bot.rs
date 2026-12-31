use std::convert::Infallible;
use std::env;
use std::error::Error;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http::{Request, Response};
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use kakaotalk_bot::{
    BotToken, Client, Dispatch, Event, HeaderAuth, SkillResponse, WebhookHandler, WebhookOutcome,
};
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, mpsc};

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let token = BotToken::new(env::var("BOT_TOKEN")?)?;
    let bind_addr: SocketAddr = env::var("WEBHOOK_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:8000".to_owned())
        .parse()?;
    let auth = configured_auth(
        env::var("WEBHOOK_HEADER_NAME"),
        env::var("WEBHOOK_HEADER_VALUE"),
    )?;

    let client = Arc::new(Client::new(token)?);
    let handler = Arc::new(WebhookHandler::new(auth));
    let (tx, rx) = mpsc::channel::<Dispatch>(128);
    tokio::spawn(run_worker(client, rx));

    let listener = TcpListener::bind(bind_addr).await?;
    let connections = Arc::new(Semaphore::new(128));
    loop {
        let permit = Arc::clone(&connections).acquire_owned().await?;
        let (stream, _) = listener.accept().await?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        let handler = Arc::clone(&handler);
        let tx = tx.clone();
        tokio::spawn(async move {
            let _permit = permit;
            serve_connection(stream, handler, tx, deadline).await;
        });
    }
}

fn configured_auth(
    name: Result<String, env::VarError>,
    value: Result<String, env::VarError>,
) -> Result<HeaderAuth, Box<dyn Error>> {
    match (name, value) {
        (Ok(name), Ok(value)) => Ok(HeaderAuth::required([(name, value)])?),
        (Err(env::VarError::NotPresent), Err(env::VarError::NotPresent)) => {
            Ok(HeaderAuth::Disabled)
        }
        _ => Err("set both WEBHOOK_HEADER_NAME and WEBHOOK_HEADER_VALUE".into()),
    }
}

async fn serve_connection<I>(
    stream: I,
    handler: Arc<WebhookHandler>,
    tx: mpsc::Sender<Dispatch>,
    deadline: tokio::time::Instant,
) where
    I: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let service = service_fn(move |req| serve_webhook(Arc::clone(&handler), tx.clone(), req));
    let mut builder = http1::Builder::new();
    builder.keep_alive(false);
    let _ = tokio::time::timeout_at(
        deadline,
        builder.serve_connection(TokioIo::new(stream), service),
    )
    .await;
}

async fn serve_webhook(
    handler: Arc<WebhookHandler>,
    tx: mpsc::Sender<Dispatch>,
    req: Request<Incoming>,
) -> Result<Response<Full<Bytes>>, Infallible> {
    let (resp, outcome) = handler
        .handle(req, |dispatch| async move {
            tx.try_send(dispatch).map_err(|err| err.to_string())
        })
        .await;
    if !matches!(outcome, WebhookOutcome::Accepted) {
        eprintln!("webhook outcome: {outcome:?}");
    }
    Ok(resp.map(|()| Full::new(Bytes::new())))
}

async fn run_worker(client: Arc<Client>, mut rx: mpsc::Receiver<Dispatch>) {
    while let Some(dispatch) = rx.recv().await {
        let Event::MessageCreate(message) = dispatch.event else {
            continue;
        };
        let Some(token) = message.callback_token else {
            continue;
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::assert_matches;

    #[test]
    fn partial_auth_configuration_fails_closed() {
        assert!(configured_auth(Ok("x-hook".to_owned()), Err(env::VarError::NotPresent)).is_err());
        assert!(configured_auth(Err(env::VarError::NotPresent), Ok("fixture".to_owned())).is_err());
        assert_matches!(
            configured_auth(
                Err(env::VarError::NotPresent),
                Err(env::VarError::NotPresent)
            ),
            Ok(HeaderAuth::Disabled),
        );
    }

    #[tokio::test(start_paused = true)]
    async fn connection_lifetime_includes_request_headers() {
        let (_client, server) = tokio::io::duplex(128);
        let (tx, _rx) = mpsc::channel(1);
        let start = tokio::time::Instant::now();
        tokio::time::advance(Duration::from_millis(300)).await;
        let connection = serve_connection(
            server,
            Arc::new(WebhookHandler::new(HeaderAuth::Disabled)),
            tx,
            start + Duration::from_secs(1),
        );
        tokio::time::timeout(Duration::from_secs(2), connection)
            .await
            .expect("connection deadline");
        assert!(start.elapsed() <= Duration::from_secs(1));
    }
}
