#[cfg(feature = "webhook")]
#[cfg(test)]
mod webhook_integration {
    use std::time::{Duration, UNIX_EPOCH};

    use bytes::Bytes;
    use http::{Method, Request, StatusCode};
    use http_body_util::Full;
    use kakaotalk_bot::event::Event;
    use kakaotalk_bot::webhook::{
        AdmitFailure, BadRequestReason, Handler, HeaderAuth, HeaderAuthError, Outcome,
    };

    const VALID_EVENT: &str = r#"{
        "op": 0,
        "t": "MESSAGE_CREATE",
        "d": {
            "id": 558185822630215770,
            "content": "안녕하세요",
            "isChannelChatroom": false,
            "botGroupKey": "bgk_xxx",
            "botUserKey": "buk_xxx",
            "timestamp": "2026-06-09T12:34:56.789Z",
            "callbackToken": "cb_token_xxx"
        }
    }"#;

    fn post_json(body: &'static str) -> Request<Full<Bytes>> {
        Request::builder()
            .method(Method::POST)
            .uri("/webhook")
            .header("content-type", "application/json; charset=utf-8")
            .header("x-secret-1", "alpha")
            .header("x-secret-2", "beta")
            .body(Full::new(Bytes::from_static(body.as_bytes())))
            .expect("request")
    }

    #[test]
    fn header_auth_enforces_one_to_three_headers() {
        assert!(matches!(
            HeaderAuth::required(Vec::<(&str, &str)>::new()),
            Err(HeaderAuthError::EmptyHeaders)
        ));
        let four = [("h1", "a"), ("h2", "b"), ("h3", "c"), ("h4", "d")];
        assert!(matches!(
            HeaderAuth::required(four),
            Err(HeaderAuthError::TooManyHeaders { max: 3, actual: 4 })
        ));
        let dup = [("X-Secret", "a"), ("x-secret", "b")];
        assert!(matches!(
            HeaderAuth::required(dup),
            Err(HeaderAuthError::DuplicateHeaderName(_))
        ));
        let valid = HeaderAuth::required([("x-secret", "secret-val")]).expect("valid");
        assert!(!format!("{valid:?}").contains("secret-val"));
    }

    fn assert_accepted_message(
        dispatch: kakaotalk_bot::event::Dispatch,
        expected_time: std::time::SystemTime,
    ) {
        assert_eq!(dispatch.sequence, None);
        let Event::MessageCreate(msg) = dispatch.event else {
            panic!("expected MessageCreate");
        };
        assert_eq!(
            msg.callback_token.expect("token").received_at(),
            expected_time
        );
    }

    #[tokio::test]
    async fn accepts_valid_request_and_passes_timestamp() {
        let auth =
            HeaderAuth::required([("x-secret-1", "alpha"), ("x-secret-2", "beta")]).expect("auth");
        let handler = Handler::new(auth);
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);

        let (resp, outcome) = handler
            .handle_at(post_json(VALID_EVENT), now, |dispatch| async move {
                assert_accepted_message(dispatch, now);
                Ok::<(), &'static str>(())
            })
            .await;
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        assert!(matches!(outcome, Outcome::Accepted));
    }

    #[tokio::test]
    async fn enforces_method_content_type_and_auth_order() {
        let auth =
            HeaderAuth::required([("x-secret-1", "alpha"), ("x-secret-2", "beta")]).expect("auth");
        let handler = Handler::new(auth);

        let get_req = Request::builder()
            .method(Method::GET)
            .uri("/webhook")
            .body(Full::new(Bytes::new()))
            .expect("req");
        let (resp, outcome) = handler
            .handle(get_req, |_| async { Ok::<(), ()>(()) })
            .await;
        assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(resp.headers()["allow"], "POST");
        assert!(matches!(outcome, Outcome::MethodNotAllowed));

        let plain_req = Request::builder()
            .method(Method::POST)
            .uri("/webhook")
            .header("content-type", "text/plain")
            .body(Full::new(Bytes::new()))
            .expect("req");
        let (resp, outcome) = handler
            .handle(plain_req, |_| async { Ok::<(), ()>(()) })
            .await;
        assert_eq!(resp.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert!(matches!(outcome, Outcome::UnsupportedMediaType));

        let bad_auth = Request::builder()
            .method(Method::POST)
            .uri("/webhook")
            .header("content-type", "application/json")
            .header("x-secret-1", "alpha")
            .header("x-secret-2", "wrong")
            .body(Full::new(Bytes::from_static(VALID_EVENT.as_bytes())))
            .expect("req");
        let (resp, outcome) = handler
            .handle(bad_auth, |_| async { Ok::<(), ()>(()) })
            .await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        assert!(matches!(outcome, Outcome::Unauthorized));
    }

    #[tokio::test]
    async fn rejects_duplicate_content_type_and_duplicate_auth_header() {
        let auth = HeaderAuth::required([("x-secret-1", "alpha")]).expect("auth");
        let handler = Handler::new(auth);

        let dup_ct = Request::builder()
            .method(Method::POST)
            .uri("/webhook")
            .header("content-type", "application/json")
            .header("content-type", "text/plain")
            .header("x-secret-1", "alpha")
            .body(Full::new(Bytes::from_static(VALID_EVENT.as_bytes())))
            .expect("req");
        let (resp, outcome) = handler.handle(dup_ct, |_| async { Ok::<(), ()>(()) }).await;
        assert_eq!(resp.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert!(matches!(outcome, Outcome::UnsupportedMediaType));

        let dup_auth = Request::builder()
            .method(Method::POST)
            .uri("/webhook")
            .header("content-type", "application/json")
            .header("x-secret-1", "alpha")
            .header("x-secret-1", "alpha")
            .body(Full::new(Bytes::from_static(VALID_EVENT.as_bytes())))
            .expect("req");
        let (resp, outcome) = handler
            .handle(dup_auth, |_| async { Ok::<(), ()>(()) })
            .await;
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        assert!(matches!(outcome, Outcome::Unauthorized));
    }

    #[tokio::test]
    async fn rejects_oversized_and_malformed_bodies_with_400() {
        let handler = Handler::new(HeaderAuth::Disabled).with_max_body_bytes(32);

        let (resp, outcome) = handler
            .handle(post_json(VALID_EVENT), |_| async { Ok::<(), ()>(()) })
            .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(matches!(
            outcome,
            Outcome::BadRequest(BadRequestReason::BodyTooLarge { limit: 32 })
        ));

        let handler = Handler::new(HeaderAuth::Disabled);
        let (resp, outcome) = handler
            .handle(post_json(r#"{"op":0}"#), |_| async { Ok::<(), ()>(()) })
            .await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(matches!(
            outcome,
            Outcome::BadRequest(BadRequestReason::InvalidPayload(_))
        ));
    }

    #[tokio::test]
    async fn returns_503_on_admit_error_or_timeout() {
        let handler =
            Handler::new(HeaderAuth::Disabled).with_admit_timeout(Duration::from_millis(30));

        let (resp, outcome) = handler
            .handle(post_json(VALID_EVENT), |_| async {
                Err::<(), _>("queue full")
            })
            .await;
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(matches!(
            outcome,
            Outcome::AdmitFailed(AdmitFailure::Rejected("queue full"))
        ));

        let (resp, outcome) = handler
            .handle(post_json(VALID_EVENT), |_| async {
                tokio::time::sleep(Duration::from_millis(200)).await;
                Ok::<(), ()>(())
            })
            .await;
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(matches!(
            outcome,
            Outcome::AdmitFailed(AdmitFailure::TimedOut)
        ));
    }

    struct PendingBody;

    impl http_body::Body for PendingBody {
        type Data = Bytes;
        type Error = std::convert::Infallible;

        fn poll_frame(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
            std::task::Poll::Pending
        }
    }

    #[tokio::test]
    async fn returns_400_when_body_read_times_out() {
        let handler =
            Handler::new(HeaderAuth::Disabled).with_body_read_timeout(Duration::from_millis(20));
        let req = Request::builder()
            .method(Method::POST)
            .uri("/webhook")
            .header("content-type", "application/json")
            .body(PendingBody)
            .expect("req");
        let (resp, outcome) = handler.handle(req, |_| async { Ok::<(), ()>(()) }).await;
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(matches!(
            outcome,
            Outcome::BadRequest(BadRequestReason::BodyReadTimedOut)
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn body_and_admission_share_one_deadline() {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let delayed = DelayedBody {
            ready: rx,
            body: post_json(VALID_EVENT).into_body(),
        };
        let request = post_json(VALID_EVENT).map(|_| delayed);
        let handler = Handler::new(HeaderAuth::Disabled);
        let start = tokio::time::Instant::now();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(650)).await;
            tx.send(()).expect("body is being read");
        });
        let (response, _) = handler
            .handle(request, |_| async {
                tokio::time::sleep(Duration::from_millis(600)).await;
                Ok::<_, ()>(())
            })
            .await;
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(start.elapsed() <= Duration::from_secs(1));
    }

    struct DelayedBody<B> {
        ready: tokio::sync::oneshot::Receiver<()>,
        body: B,
    }

    impl<B: http_body::Body + Unpin> http_body::Body for DelayedBody<B> {
        type Data = B::Data;
        type Error = B::Error;

        fn poll_frame(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
            if !self.body.is_end_stream() {
                std::task::ready!(std::pin::Pin::new(&mut self.ready).poll(cx)).expect("ready");
            }
            std::pin::Pin::new(&mut self.body).poll_frame(cx)
        }
    }

    #[test]
    fn header_limit_stops_consuming_configuration_at_four() {
        let count = std::cell::Cell::new(0);
        let rules = (0..10).map(|i| {
            count.set(count.get() + 1);
            (format!("x-test-{i}"), "v")
        });
        assert!(matches!(
            HeaderAuth::required(rules),
            Err(HeaderAuthError::TooManyHeaders { actual: 10, .. })
        ));
        assert_eq!(count.get(), 4);
        let unknown_length = (0..10)
            .filter(|i| i % 2 == 0)
            .map(|i| (format!("x-{i}"), "v"));
        assert!(matches!(
            HeaderAuth::required(unknown_length),
            Err(HeaderAuthError::TooManyHeaders { actual: 4, .. })
        ));
    }

    #[test]
    fn body_error_diagnostics_omit_adapter_supplied_text() {
        let error = BadRequestReason::BodyReadFailed {
            detail: "fixture-secret".to_owned(),
        };
        assert!(!format!("{error} {error:?}").contains("fixture-secret"));
    }
}
