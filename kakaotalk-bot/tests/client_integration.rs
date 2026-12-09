#[cfg(feature = "client")]
#[cfg(test)]
mod client_integration {
    use std::convert::Infallible;
    use std::net::SocketAddr;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, UNIX_EPOCH};

    use bytes::Bytes;
    use http::{Request, Response, StatusCode};
    use http_body_util::Full;
    use hyper::body::Incoming;
    use hyper::server::conn::http1;
    use hyper::service::service_fn;
    use hyper_util::rt::TokioIo;
    use kakaotalk_bot::client::{ApiError, Client};
    use kakaotalk_bot::model::{
        BotGroupKey, BotToken, CallbackToken, CommandList, SkillResponse, UtteranceRequest,
    };
    use kakaotalk_bot::wire::{RejectionKind, UnknownOutcome};
    use tokio::net::{TcpListener, TcpStream};

    async fn serve_http_conn<F, Fut>(stream: TcpStream, handler: Arc<F>)
    where
        F: Fn(Request<Incoming>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Response<Full<Bytes>>> + Send + 'static,
    {
        let io = TokioIo::new(stream);
        let svc = service_fn(move |req| {
            let handler = Arc::clone(&handler);
            async move { Ok::<_, Infallible>(handler(req).await) }
        });
        let _ = http1::Builder::new().serve_connection(io, svc).await;
    }

    async fn spawn_server<F, Fut>(handler: F) -> (SocketAddr, tokio::task::JoinHandle<()>)
    where
        F: Fn(Request<Incoming>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Response<Full<Bytes>>> + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handler = Arc::new(handler);
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve_http_conn(stream, Arc::clone(&handler)));
            }
        });
        (addr, task)
    }

    fn json_response(status: StatusCode, body: &'static str) -> Response<Full<Bytes>> {
        Response::builder()
            .status(status)
            .header("content-type", "application/json")
            .body(Full::new(Bytes::from_static(body.as_bytes())))
            .expect("response")
    }

    fn handle_callback_retry(hits: &AtomicUsize, req: &Request<Incoming>) -> Response<Full<Bytes>> {
        let count = hits.fetch_add(1, Ordering::SeqCst);
        assert_eq!(req.uri().path(), "/v1/bot/callback");
        assert_eq!(req.headers()["authorization"], "KakaoAK test-token");
        assert_eq!(req.headers()["x-bot-callback-token"], "cb-123");
        if count == 0 {
            json_response(
                StatusCode::BAD_REQUEST,
                r#"{"code":-1,"msg":"temporary internal error"}"#,
            )
        } else {
            json_response(
                StatusCode::OK,
                r#"{"totalCount":1,"sendCount":1,"errorCount":0}"#,
            )
        }
    }

    fn handle_redirect(hits: &AtomicUsize) -> Response<Full<Bytes>> {
        hits.fetch_add(1, Ordering::SeqCst);
        Response::builder()
            .status(StatusCode::TEMPORARY_REDIRECT)
            .header("location", "/v1/bot/send_message")
            .body(Full::new(Bytes::new()))
            .expect("redirect")
    }

    async fn handle_slow_or_oversized(req: Request<Incoming>) -> Response<Full<Bytes>> {
        if req.uri().path() == "/v1/bot/guide" {
            tokio::time::sleep(Duration::from_millis(200)).await;
            return json_response(
                StatusCode::OK,
                r#"{"contents":"late","createdAt":"2026-01-01T00:00:00Z","updatedAt":null}"#,
            );
        }
        Response::builder()
            .status(StatusCode::OK)
            .body(Full::new(Bytes::from(vec![b'a'; 128])))
            .expect("big")
    }

    #[tokio::test]
    async fn callback_consumes_token_on_success_and_returns_on_failure() {
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = Arc::clone(&hits);
        let (addr, handle) = spawn_server(move |req| {
            let resp = handle_callback_retry(&hits_srv, &req);
            std::future::ready(resp)
        })
        .await;

        let client = Client::new(BotToken::new("test-token").expect("token"))
            .expect("client")
            .with_base_url(format!("http://{addr}"));
        let cb = CallbackToken::restore("cb-123", UNIX_EPOCH).expect("cb");
        let msg = SkillResponse::simple_text("hi");

        let err = client.callback(cb, &msg).await.expect_err("first fails");
        assert!(matches!(
            err.error(),
            ApiError::Rejected(r) if r.kind == RejectionKind::Internal
        ));
        let receipt = client
            .callback(err.into_token(), &msg)
            .await
            .expect("second succeeds");
        assert!(receipt.is_complete());
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        handle.abort();
    }

    #[tokio::test]
    async fn default_client_does_not_follow_redirects() {
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = Arc::clone(&hits);
        let (addr, handle) = spawn_server(move |_| {
            let resp = handle_redirect(&hits_srv);
            std::future::ready(resp)
        })
        .await;

        let client = Client::new(BotToken::new("test-token").expect("token"))
            .expect("client")
            .with_base_url(format!("http://{addr}"));
        let group = BotGroupKey::new("grp-1").expect("group");
        let err = client
            .send_message(&group, &SkillResponse::simple_text("once"))
            .await
            .expect_err("redirect is not followed");
        assert!(matches!(
            err,
            ApiError::OutcomeUnknown(UnknownOutcome::UnexpectedResponse {
                status: StatusCode::TEMPORARY_REDIRECT,
                ..
            })
        ));
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        handle.abort();
    }

    #[tokio::test]
    async fn connection_refused_is_classified_as_not_sent() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        drop(listener);

        let client = Client::new(BotToken::new("test-token").expect("token"))
            .expect("client")
            .with_base_url(format!("http://{addr}/fixture-secret"));
        let group = BotGroupKey::new("grp-1").expect("group");
        let err = client
            .send_message(&group, &SkillResponse::simple_text("hi"))
            .await
            .expect_err("connect fails");
        assert!(!format!("{err} {err:?}").contains("fixture-secret"));
        assert!(matches!(err, ApiError::NotSent(_)));
    }

    #[tokio::test]
    async fn oversized_body_and_timeout_are_outcome_unknown() {
        let (addr, handle) = spawn_server(handle_slow_or_oversized).await;

        let fast_http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_millis(50))
            .build()
            .expect("http");
        let token = BotToken::new("test-token").expect("token");
        let bounded = Client::new(token.clone())
            .expect("client")
            .with_base_url(format!("http://{addr}"))
            .with_max_response_bytes(64);
        let impatient =
            Client::with_http_client(token, fast_http).with_base_url(format!("http://{addr}"));

        let group = BotGroupKey::new("grp-1").expect("group");
        let big_err = bounded
            .send_message(&group, &SkillResponse::simple_text("hi"))
            .await
            .expect_err("oversized");
        assert!(matches!(
            big_err,
            ApiError::OutcomeUnknown(UnknownOutcome::BodyTooLarge { limit: 64 })
        ));

        let timeout_err = impatient.guide().await.expect_err("timeout");
        assert!(matches!(
            timeout_err,
            ApiError::OutcomeUnknown(UnknownOutcome::Transport { .. })
        ));
        handle.abort();
    }

    #[tokio::test]
    async fn commands_and_guide_endpoints_work_over_http() {
        let (addr, handle) = spawn_server(|req| async move {
            match req.uri().path() {
                "/v1/bot/commands" | "/v1/bot/commands/update" => json_response(
                    StatusCode::OK,
                    r#"{"utterances":[{"id":"1","type":"TEXT","value":"v","buttonName":"b","description":null}]}"#,
                ),
                "/v1/bot/guide" | "/v1/bot/guide/update" => json_response(
                    StatusCode::OK,
                    r#"{"contents":"help","createdAt":"2026-01-01T00:00:00Z","updatedAt":null}"#,
                ),
                _ => json_response(StatusCode::NOT_FOUND, "{}"),
            }
        })
        .await;

        let client = Client::new(BotToken::new("test-token").expect("token"))
            .expect("client")
            .with_base_url(format!("http://{addr}"));
        let cmds = client.commands().await.expect("get commands");
        assert_eq!(cmds.len(), 1);
        let list = CommandList::try_from_vec(vec![UtteranceRequest::new("b", None)]).expect("list");
        let updated = client
            .update_commands(&list)
            .await
            .expect("update commands");
        assert_eq!(updated.len(), 1);
        let guide = client.guide().await.expect("get guide");
        assert_eq!(guide.contents, "help");
        let guide_updated = client.update_guide("help").await.expect("update guide");
        assert_eq!(guide_updated.contents, "help");
        handle.abort();
    }

    #[tokio::test]
    async fn raised_max_response_bytes_allows_over_one_mib_body() {
        let large_contents = "x".repeat(1_200_000);
        let payload = format!(
            r#"{{"contents":"{large_contents}","createdAt":"2026-01-01T00:00:00Z","updatedAt":null}}"#
        );
        let payload_bytes = Bytes::from(payload);
        let (addr, handle) = spawn_server(move |_| {
            let body = payload_bytes.clone();
            std::future::ready(
                Response::builder()
                    .status(StatusCode::OK)
                    .header("content-type", "application/json")
                    .body(Full::new(body))
                    .expect("resp"),
            )
        })
        .await;

        let client = Client::new(BotToken::new("test-token").expect("token"))
            .expect("client")
            .with_base_url(format!("http://{addr}"))
            .with_max_response_bytes(2 * 1024 * 1024);
        let guide = client.guide().await.expect("decode >1 MiB guide");
        assert_eq!(guide.contents.len(), 1_200_000);
        handle.abort();
    }
}
