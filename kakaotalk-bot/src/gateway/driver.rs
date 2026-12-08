use std::collections::VecDeque;
use std::fmt;
use std::future::poll_fn;
use std::pin::Pin;
use std::time::SystemTime;

use futures_util::{Sink, StreamExt};
use tokio::net::TcpStream;
use tokio::time::{Instant, Sleep};
#[cfg(not(feature = "rustls"))]
use tokio_tungstenite::connect_async_with_config;
use tokio_tungstenite::tungstenite::Message;
#[cfg(feature = "rustls")]
use tokio_tungstenite::{Connector, connect_async_tls_with_config};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::model::BotToken;

use super::guard::TokenLease;
use super::machine::{Action, GatewayError, ResumePolicy, Signal, StateMachine};
use super::protocol::{DEFAULT_GATEWAY_URL, SessionState};

type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;
type ConnectFuture = Pin<Box<dyn Future<Output = Result<WsStream, GatewayError>> + Send>>;

pub struct GatewayConfig {
    url: String,
    session: Option<SessionState>,
    resume_policy: ResumePolicy,
    #[cfg(feature = "rustls")]
    connector: Option<Connector>,
}

impl Default for GatewayConfig {
    fn default() -> Self {
        Self::new()
    }
}

impl GatewayConfig {
    pub fn new() -> Self {
        Self {
            url: DEFAULT_GATEWAY_URL.to_owned(),
            session: None,
            resume_policy: ResumePolicy::ReceivedSequence,
            #[cfg(feature = "rustls")]
            connector: None,
        }
    }

    #[must_use]
    pub fn with_url(mut self, url: impl Into<String>) -> Self {
        self.url = url.into();
        self
    }

    #[must_use]
    pub fn with_session(mut self, session: SessionState) -> Self {
        self.session = Some(session);
        self
    }

    #[must_use]
    pub const fn with_resume_policy(mut self, policy: ResumePolicy) -> Self {
        self.resume_policy = policy;
        self
    }

    #[cfg(feature = "rustls")]
    #[must_use]
    pub fn with_connector(mut self, connector: Connector) -> Self {
        self.connector = Some(connector);
        self
    }
}

impl fmt::Debug for GatewayConfig {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct("GatewayConfig");
        debug
            .field("url", &self.url)
            .field("session", &self.session);
        #[cfg(feature = "rustls")]
        debug.field("has_custom_connector", &self.connector.is_some());
        debug.finish_non_exhaustive()
    }
}

pub struct Gateway {
    lease: Option<TokenLease>,
    url: String,
    #[cfg(feature = "rustls")]
    connector: Option<Connector>,
    machine: StateMachine,
    ws: Option<WsStream>,
    pending_connect: Option<ConnectFuture>,
    pending_writes: VecDeque<Message>,
    needs_flush: bool,
    pending_signals: VecDeque<Signal>,
    pending_terminal: Option<GatewayError>,
    heartbeat_sleep: ReusableSleep,
    handshake_sleep: ReusableSleep,
    reconnect_sleep: ReusableSleep,
    terminated: bool,
}

impl fmt::Debug for Gateway {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Gateway")
            .field("url", &self.url)
            .field("connected", &self.ws.is_some())
            .field("reconnecting", &self.pending_connect.is_some())
            .field("session", &self.machine.session())
            .field("terminated", &self.terminated)
            .finish_non_exhaustive()
    }
}

impl Gateway {
    pub async fn connect(token: BotToken, config: GatewayConfig) -> Result<Self, GatewayError> {
        let lease = TokenLease::acquire(&token)?;
        #[cfg(feature = "rustls")]
        let connector = resolve_connector(&config.url, config.connector)?;
        #[cfg(feature = "rustls")]
        let ws = open_socket(config.url.clone(), connector.clone()).await?;
        #[cfg(not(feature = "rustls"))]
        let ws = open_socket(config.url.clone()).await?;
        let machine = StateMachine::with_resume_policy(token, config.session, config.resume_policy);
        let mut gateway = Self {
            lease: Some(lease),
            url: config.url,
            #[cfg(feature = "rustls")]
            connector,
            machine,
            ws: Some(ws),
            pending_connect: None,
            pending_writes: VecDeque::new(),
            needs_flush: false,
            pending_signals: VecDeque::new(),
            pending_terminal: None,
            heartbeat_sleep: ReusableSleep::new(),
            handshake_sleep: ReusableSleep::new(),
            reconnect_sleep: ReusableSleep::new(),
            terminated: false,
        };
        let connected_actions = gateway.machine.on_connected();
        gateway.apply_actions(connected_actions);
        gateway.complete_initial_handshake().await?;
        Ok(gateway)
    }

    pub fn session(&self) -> Option<SessionState> {
        self.machine.session()
    }

    pub fn session_id(&self) -> Option<&str> {
        self.machine.session_id()
    }

    pub fn bot_id(&self) -> Option<&str> {
        self.machine.bot_id()
    }

    pub fn acknowledge_sequence(&mut self, sequence: u64) {
        self.machine.acknowledge_sequence(sequence);
    }

    pub async fn next(&mut self) -> Option<Result<Signal, GatewayError>> {
        loop {
            if let Some(signal) = self.pending_signals.pop_front() {
                return Some(Ok(signal));
            }
            if let Some(err) = self.pending_terminal.take() {
                self.terminated = true;
                self.lease = None;
                return Some(Err(err));
            }
            if self.terminated {
                return None;
            }
            self.step().await;
        }
    }

    async fn complete_initial_handshake(&mut self) -> Result<(), GatewayError> {
        while !self.machine.is_active_or_resuming() {
            self.flush_writes().await?;
            let item = self.next_handshake_frame().await?;
            self.handle_initial_frame(item)?;
        }
        self.flush_writes().await
    }

    async fn next_handshake_frame(
        &mut self,
    ) -> Result<Option<Result<Message, tokio_tungstenite::tungstenite::Error>>, GatewayError> {
        let Some(ws) = self.ws.as_mut() else {
            return Err(GatewayError::HandshakeClosed {
                code: None,
                reason: "connection closed during handshake".to_owned(),
            });
        };
        tokio::select! {
            item = ws.next() => Ok(item),
            () = self.handshake_sleep.wait() => {
                self.handshake_sleep.disarm();
                Err(GatewayError::HandshakeClosed {
                    code: None,
                    reason: "gateway handshake timed out".to_owned(),
                })
            }
        }
    }

    fn handle_initial_frame(
        &mut self,
        item: Option<Result<Message, tokio_tungstenite::tungstenite::Error>>,
    ) -> Result<(), GatewayError> {
        match item {
            Some(Ok(Message::Text(text))) => {
                let actions = self.machine.on_text_frame(text.as_str(), SystemTime::now());
                self.apply_actions(actions);
                Ok(())
            }
            Some(Ok(Message::Ping(_))) => {
                self.needs_flush = true;
                Ok(())
            }
            Some(Ok(Message::Close(frame))) => {
                let (code, reason) = extract_close(frame);
                Err(handshake_close_error(code, reason))
            }
            Some(Ok(_)) => Ok(()),
            Some(Err(err)) => Err(ws_connect_error(&err)),
            None => Err(GatewayError::HandshakeClosed {
                code: None,
                reason: "socket closed before READY".to_owned(),
            }),
        }
    }

    async fn step(&mut self) {
        if self.ws.is_some() {
            self.poll_connected().await;
            return;
        }
        self.poll_reconnect().await;
    }

    async fn poll_connected(&mut self) {
        let has_writes = self.needs_flush || !self.pending_writes.is_empty();
        if has_writes {
            self.poll_write_with_timers().await;
            return;
        }
        self.poll_read_with_timers().await;
    }

    async fn poll_write_with_timers(&mut self) {
        let Some(ws) = self.ws.as_mut() else {
            return;
        };
        let event = tokio::select! {
            result = flush_ws_writes(ws, &mut self.pending_writes, &mut self.needs_flush) => {
                ConnectedEvent::Flushed(result)
            }
            () = self.heartbeat_sleep.wait() => ConnectedEvent::HeartbeatTick,
            () = self.handshake_sleep.wait() => ConnectedEvent::HandshakeTimeout,
        };
        self.dispatch_connected_event(event);
    }

    async fn poll_read_with_timers(&mut self) {
        let Some(ws) = self.ws.as_mut() else {
            return;
        };
        let event = tokio::select! {
            frame = ws.next() => ConnectedEvent::Frame(frame),
            () = self.heartbeat_sleep.wait() => ConnectedEvent::HeartbeatTick,
            () = self.handshake_sleep.wait() => ConnectedEvent::HandshakeTimeout,
        };
        self.dispatch_connected_event(event);
    }

    fn dispatch_connected_event(&mut self, event: ConnectedEvent) {
        match event {
            ConnectedEvent::Flushed(Ok(())) => {}
            ConnectedEvent::Flushed(Err(err)) => {
                self.handle_transport_drop(None, err.to_string());
            }
            ConnectedEvent::HeartbeatTick => {
                self.heartbeat_sleep.disarm();
                let actions = self.machine.on_heartbeat_tick();
                self.apply_actions(actions);
            }
            ConnectedEvent::HandshakeTimeout => {
                self.handshake_sleep.disarm();
                let actions = self.machine.on_handshake_timeout();
                self.apply_actions(actions);
            }
            ConnectedEvent::Frame(frame) => self.handle_ws_item(frame),
        }
    }

    async fn poll_reconnect(&mut self) {
        if self.pending_connect.is_none() {
            self.reconnect_sleep.wait_if_armed().await;
            self.pending_connect = Some(self.start_connect_future());
        }
        let Some(connect_fut) = self.pending_connect.as_mut() else {
            return;
        };
        let opened = connect_fut.as_mut().await;
        self.pending_connect = None;
        match opened {
            Ok(ws) => {
                self.ws = Some(ws);
                self.pending_writes.clear();
                self.needs_flush = false;
                let actions = self.machine.on_connected();
                self.apply_actions(actions);
            }
            Err(err) => {
                let actions = self.machine.on_disconnected(None, err.to_string());
                self.apply_actions(actions);
            }
        }
    }

    fn start_connect_future(&self) -> ConnectFuture {
        let url = self.url.clone();
        #[cfg(feature = "rustls")]
        {
            let connector = self.connector.clone();
            Box::pin(open_socket(url, connector))
        }
        #[cfg(not(feature = "rustls"))]
        {
            Box::pin(open_socket(url))
        }
    }

    fn handle_ws_item(
        &mut self,
        item: Option<Result<Message, tokio_tungstenite::tungstenite::Error>>,
    ) {
        match item {
            Some(Ok(Message::Text(text))) => {
                let actions = self.machine.on_text_frame(text.as_str(), SystemTime::now());
                self.apply_actions(actions);
            }
            Some(Ok(Message::Ping(_))) => {
                self.needs_flush = true;
            }
            Some(Ok(Message::Close(frame))) => {
                let (code, reason) = extract_close(frame);
                self.handle_transport_drop(code, reason);
            }
            Some(Ok(_)) => {}
            Some(Err(err)) => self.handle_transport_drop(None, err.to_string()),
            None => self.handle_transport_drop(None, "connection closed".to_owned()),
        }
    }

    fn handle_transport_drop(&mut self, code: Option<u16>, reason: String) {
        self.ws = None;
        self.pending_writes.clear();
        self.needs_flush = false;
        let actions = self.machine.on_disconnected(code, reason);
        self.apply_actions(actions);
    }

    fn apply_actions(&mut self, actions: Vec<Action>) {
        for action in actions {
            self.apply_action(action);
        }
    }

    fn apply_action(&mut self, action: Action) {
        match action {
            Action::SendFrame(frame) => {
                self.pending_writes.push_back(Message::Text(frame.into()));
                self.needs_flush = true;
            }
            Action::ScheduleHeartbeat(delay) => {
                self.heartbeat_sleep.schedule(Instant::now() + delay);
            }
            Action::CancelHeartbeat => self.heartbeat_sleep.disarm(),
            Action::ScheduleHandshakeTimeout(delay) => {
                self.handshake_sleep.schedule(Instant::now() + delay);
            }
            Action::CancelHandshakeTimeout => self.handshake_sleep.disarm(),
            Action::CloseConnection => {
                self.handle_transport_drop(None, "gateway timer expired".to_owned());
            }
            Action::ReconnectAfter(delay) => {
                self.reconnect_sleep.schedule(Instant::now() + delay);
            }
            Action::Emit(signal) => self.pending_signals.push_back(signal),
            Action::Terminate(err) => self.enter_terminal(err),
        }
    }

    fn enter_terminal(&mut self, err: GatewayError) {
        self.ws = None;
        self.pending_connect = None;
        self.pending_writes.clear();
        self.needs_flush = false;
        self.heartbeat_sleep.clear();
        self.handshake_sleep.clear();
        self.reconnect_sleep.clear();
        self.lease = None;
        self.pending_terminal = Some(err);
    }

    async fn flush_writes(&mut self) -> Result<(), GatewayError> {
        let Some(ws) = self.ws.as_mut() else {
            return Ok(());
        };
        flush_ws_writes(ws, &mut self.pending_writes, &mut self.needs_flush).await
    }
}

struct ReusableSleep {
    sleep: Option<Pin<Box<Sleep>>>,
    armed: bool,
}

impl ReusableSleep {
    const fn new() -> Self {
        Self {
            sleep: None,
            armed: false,
        }
    }

    fn schedule(&mut self, deadline: Instant) {
        if let Some(existing) = self.sleep.as_mut() {
            existing.as_mut().reset(deadline);
        } else {
            self.sleep = Some(Box::pin(tokio::time::sleep_until(deadline)));
        }
        self.armed = true;
    }

    const fn disarm(&mut self) {
        self.armed = false;
    }

    fn clear(&mut self) {
        self.armed = false;
        self.sleep = None;
    }

    async fn wait(&mut self) {
        if self.armed
            && let Some(timer) = self.sleep.as_mut()
        {
            timer.as_mut().await;
        } else {
            std::future::pending::<()>().await;
        }
    }

    async fn wait_if_armed(&mut self) {
        if self.armed
            && let Some(timer) = self.sleep.as_mut()
        {
            timer.as_mut().await;
            self.armed = false;
        }
    }
}

async fn flush_ws_writes(
    ws: &mut WsStream,
    pending_writes: &mut VecDeque<Message>,
    needs_flush: &mut bool,
) -> Result<(), GatewayError> {
    while !pending_writes.is_empty() {
        poll_fn(|cx| Pin::new(&mut *ws).poll_ready(cx))
            .await
            .map_err(|err| ws_connect_error(&err))?;
        let Some(msg) = pending_writes.pop_front() else {
            break;
        };
        Pin::new(&mut *ws)
            .start_send(msg)
            .map_err(|err| ws_connect_error(&err))?;
    }
    poll_fn(|cx| Pin::new(&mut *ws).poll_flush(cx))
        .await
        .map_err(|err| ws_connect_error(&err))?;
    *needs_flush = false;
    Ok(())
}

fn ws_connect_error(err: &tokio_tungstenite::tungstenite::Error) -> GatewayError {
    GatewayError::Connect {
        detail: err.to_string(),
    }
}

enum ConnectedEvent {
    Flushed(Result<(), GatewayError>),
    Frame(Option<Result<Message, tokio_tungstenite::tungstenite::Error>>),
    HeartbeatTick,
    HandshakeTimeout,
}

fn extract_close(
    frame: Option<tokio_tungstenite::tungstenite::protocol::CloseFrame>,
) -> (Option<u16>, String) {
    frame.map_or((None, String::new()), |close| {
        (Some(u16::from(close.code)), close.reason.to_string())
    })
}

const fn handshake_close_error(code: Option<u16>, reason: String) -> GatewayError {
    match code {
        Some(4001) => GatewayError::AuthFailed { reason },
        Some(4003) => GatewayError::InvalidPayload { reason },
        Some(4004) => GatewayError::SessionReplaced { reason },
        _ => GatewayError::HandshakeClosed { code, reason },
    }
}

#[cfg(feature = "rustls")]
async fn open_socket(url: String, connector: Option<Connector>) -> Result<WsStream, GatewayError> {
    let (stream, _) = connect_async_tls_with_config(url, None, false, connector)
        .await
        .map_err(|err| GatewayError::Connect {
            detail: err.to_string(),
        })?;
    Ok(stream)
}

#[cfg(not(feature = "rustls"))]
async fn open_socket(url: String) -> Result<WsStream, GatewayError> {
    let (stream, _) = connect_async_with_config(url, None, false)
        .await
        .map_err(|err| GatewayError::Connect {
            detail: err.to_string(),
        })?;
    Ok(stream)
}

#[cfg(feature = "rustls")]
fn resolve_connector(
    url: &str,
    custom: Option<Connector>,
) -> Result<Option<Connector>, GatewayError> {
    let is_wss = url
        .get(..6)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("wss://"));
    if custom.is_some() || !is_wss {
        return Ok(custom);
    }
    let config = build_rustls_client_config()?;
    Ok(Some(Connector::Rustls(std::sync::Arc::new(config))))
}

#[cfg(feature = "rustls")]
fn build_rustls_client_config() -> Result<rustls::ClientConfig, GatewayError> {
    use rustls_platform_verifier::BuilderVerifierExt;

    let provider = std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|err| GatewayError::TlsConfig {
            detail: err.to_string(),
        })?
        .with_platform_verifier()
        .map_err(|err| GatewayError::TlsConfig {
            detail: err.to_string(),
        })?;
    Ok(builder.with_no_client_auth())
}
