use std::convert::Infallible;
use std::env;
use std::error::Error;
use std::net::SocketAddr;
use std::sync::Arc;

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
use tokio::sync::mpsc;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let token = BotToken::new(env::var("BOT_TOKEN")?)?;
    let bind_addr: SocketAddr = env::var("WEBHOOK_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:8000".to_owned())
        .parse()?;
    let auth = match (
        env::var("WEBHOOK_HEADER_NAME"),
        env::var("WEBHOOK_HEADER_VALUE"),
    ) {
        (Ok(name), Ok(value)) => HeaderAuth::required([(name, value)])?,
        _ => HeaderAuth::Disabled,
    };

    let client = Arc::new(Client::new(token)?);
    let handler = Arc::new(WebhookHandler::new(auth));
    let (tx, rx) = mpsc::channel::<Dispatch>(128);
    tokio::spawn(run_worker(client, rx));

    let listener = TcpListener::bind(bind_addr).await?;
    loop {
        let (stream, _) = listener.accept().await?;
        let handler = Arc::clone(&handler);
        let tx = tx.clone();
        tokio::spawn(async move {
            let io = TokioIo::new(stream);
            let svc = service_fn(move |req| serve_webhook(Arc::clone(&handler), tx.clone(), req));
            let _ = http1::Builder::new().serve_connection(io, svc).await;
        });
    }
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
