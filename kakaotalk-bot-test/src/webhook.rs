use bytes::Bytes;
use http::{Method, Request};
use http_body_util::Full;
use serde_json::json;

#[derive(Clone)]
pub struct WebhookRequestBuilder {
    method: Method,
    uri: String,
    content_type: Option<String>,
    headers: Vec<(String, String)>,
    body: Bytes,
}

impl std::fmt::Debug for WebhookRequestBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebhookRequestBuilder")
            .field("method", &self.method)
            .field("body_len", &self.body.len())
            .finish_non_exhaustive()
    }
}

impl WebhookRequestBuilder {
    pub fn post_json(body: impl Into<Bytes>) -> Self {
        Self {
            method: Method::POST,
            uri: "/webhook".to_owned(),
            content_type: Some("application/json; charset=utf-8".to_owned()),
            headers: Vec::new(),
            body: body.into(),
        }
    }

    #[must_use]
    pub fn method(mut self, method: Method) -> Self {
        self.method = method;
        self
    }

    #[must_use]
    pub fn uri(mut self, uri: impl Into<String>) -> Self {
        self.uri = uri.into();
        self
    }

    #[must_use]
    pub fn content_type(mut self, content_type: Option<String>) -> Self {
        self.content_type = content_type;
        self
    }

    #[must_use]
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub fn build(self) -> Request<Full<Bytes>> {
        let mut builder = Request::builder().method(self.method).uri(self.uri);
        let has_explicit_ct = self
            .headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("content-type"));
        if !has_explicit_ct && let Some(ct) = self.content_type {
            builder = builder.header("content-type", ct);
        }
        for (name, value) in self.headers {
            let mut value = http::HeaderValue::try_from(value).expect("valid fixture header value");
            value.set_sensitive(true);
            builder = builder.header(name, value);
        }
        builder
            .body(Full::new(self.body))
            .expect("valid test webhook request")
    }
}

pub fn message_webhook_payload(group_key: &str, user_key: &str, content: &str) -> String {
    json!({
        "op": 0,
        "t": "MESSAGE_CREATE",
        "d": {
            "id": 1001,
            "content": content,
            "timestamp": "2026-12-09T00:00:00Z",
            "isChannelChatroom": false,
            "botGroupKey": group_key,
            "botUserKey": user_key,
            "callbackToken": "cb-webhook-token"
        }
    })
    .to_string()
}
