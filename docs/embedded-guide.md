# 임베디드 런타임 통합 가이드 (`kakaotalk-bot-runtime`)

기존 HTTP 서버, 데이터베이스, durable inbox/outbox 원장, 자체 워커 풀을 유지하면서 카카오톡 공식 봇 API만 연결하려는 서비스는 `kakaotalk-bot-runtime`을 사용합니다.

## 의존성 추가

필요한 수신 경로만 선택해 활성화할 수 있습니다.

```toml
[dependencies]
# 게이트웨이 + REST 클라이언트
kakaotalk-bot-runtime = { git = "https://github.com/park285/kakaotalk-bot-rs", default-features = false, features = ["client", "gateway", "rustls"] }

# 웹훅 + REST 클라이언트 (기존 axum/hyper 서버에 마운트)
kakaotalk-bot-runtime = { git = "https://github.com/park285/kakaotalk-bot-rs", default-features = false, features = ["client", "webhook", "rustls"] }
```

> 공식 계약상 웹훅 URL이 등록된 봇은 게이트웨이를 동시에 사용할 수 없습니다. 봇별로 두 경로 중 하나만 선택합니다.

## 1. `EventSink` 구현 (durable inbox 경계)

`EventSink::admit`은 이벤트를 서비스의 inbox/큐에 안전하게 인계하는 경계입니다.

- `Ok(AdmissionOutcome::Accepted)`: 영속 저장소 commit 완료(또는 인계 완료). 게이트웨이 체크포인트 전진 대상이며 웹훅은 `204 No Content`를 반환합니다.
- `Ok(AdmissionOutcome::AlreadyAccepted)`: 이미 접수된 중복 이벤트. 체크포인트 전진 대상이며 웹훅은 `204`를 반환합니다.
- `Ok(AdmissionOutcome::Rejected { reason })`: 과부하 등으로 거절. 체크포인트가 전진하지 않으며 웹훅은 `503 Service Unavailable`을 반환합니다.
- `Err(SinkError)`: 저장소 장애 또는 타임아웃. 체크포인트가 전진하지 않으며 웹훅은 `503`을 반환합니다.

중복 제거 키는 `EventEnvelope::identity()`로 구분합니다.

- `EventIdentity::MessageId(i64)`: `MESSAGE_CREATE`의 메시지 ID.
- `EventIdentity::SessionSequence { generation, sequence }`: 게이트웨이 세션 세대와 시퀀스.
- `EventIdentity::Unkeyed`: 웹훅 비메시지 이벤트 등 전역 키가 없는 경우.

## 2. 게이트웨이 임베딩 (`BotRuntime`)

```rust,ignore
use std::sync::Arc;
use std::time::Duration;

use kakaotalk_bot::model::BotToken;
use kakaotalk_bot_runtime::ingress::OverflowPolicy;
use kakaotalk_bot_runtime::runtime::BotRuntime;

let runtime = BotRuntime::builder(token, Arc::clone(&durable_inbox))
    .session_store(Arc::clone(&pg_or_sqlite_session_store))
    .lifecycle_hook(Arc::clone(&metrics_hook))
    .bot_instance("holo-bot-prod-1")
    .queue_capacity(128)
    .overflow_policy(OverflowPolicy::RejectNewest)
    .admit_timeout(Duration::from_secs(3))
    .shutdown_drain_timeout(Duration::from_secs(5))
    .build()?;

let sender = runtime.sender()?;
let report = runtime.run_until(shutdown_signal).await?;
```

- `SessionStore`는 프로세스 재시작 뒤 마지막 연속 체크포인트(`committed_sequence`, `session_id`, `generation`)로 `OP_RESUME`을 시도하는 선택 인터페이스입니다.
- `BotRuntime::run_until`은 종료 시 `ShutdownReport`(admitted, already_accepted, rejected, failed, overloaded, drained_cleanly)를 반환합니다.
- 다중 프로세스 환경에서 봇당 게이트웨이 1연결 소유권(리더 선출/락)은 호출자 서비스가 관리합니다.

## 3. 웹훅 임베딩 (`WebhookBridge`)

기존 `http::Request<B>` 서버(axum, hyper 등)에서 `WebhookBridge::handle`을 호출합니다.

```rust,ignore
use std::sync::Arc;
use std::time::Duration;

use kakaotalk_bot::webhook::HeaderAuth;
use kakaotalk_bot_runtime::webhook_bridge::WebhookBridge;

let auth = HeaderAuth::required([("x-bot-secret", secret)])?;
let bridge = WebhookBridge::new(auth, Arc::clone(&durable_inbox))
    .with_lifecycle_hook(Arc::clone(&metrics_hook))
    .with_bot_instance("holo-bot-prod-1")
    .with_admit_timeout(Duration::from_millis(800));

let (response, outcome) = bridge.handle(http_request).await;
```

- `WebhookBridge`는 카카오 웹훅 1초 응답 예산을 지키기 위해 `admit_timeout`을 최대 `900ms`로 제한합니다.
- 인증 실패(`401`), 메서드 오류(`405`), Content-Type 오류(`415`), 본문 초과/파싱 실패(`400`), 인계 실패/타임아웃(`503`), 인계 성공(`204`)을 일관되게 반환합니다.

## 4. 발송과 원장 정산 (`Sender`, `CallbackPermit`, `DeliveryOutcome`)

`Sender`는 `BotRuntime`과 독립적으로 클론해 outbox 워커나 능동 알림 워커에서 사용할 수 있습니다.

- **콜백 응답**: 이벤트에서 꺼낸 `CallbackToken`을 `CallbackPermit::from_token`으로 감싸 `sender.reply(permit, &response).await`를 호출합니다.
  - `DeliveryOutcome::AllSent(receipt)` / `PartialSuccess(receipt)` / `AllFailed(receipt)`: 서버 응답 수신 완료, 퍼밋 `Consumed`.
  - `DeliveryOutcome::NotSent { detail }`: 전송 전 실패, 반환된 `attempt.permit`으로 원장 정책에 따라 재시도 가능.
  - `DeliveryOutcome::Rejected(err)`: 서버 거절(`err.code`, `err.kind`, `err.extras` 보존), 퍼밋 `Rejected`(재사용 불가). `-881`은 만료 또는 이미 사용됨을 뜻하며 이전 성공의 증거가 아닙니다.
  - `DeliveryOutcome::OutcomeUnknown(err)`: 연결 이후 타임아웃·본문 초과·해석 불가 응답, 퍼밋 `Unknown`(자동 재전송 금지, 수동 정산 또는 격리).
  - `DeliveryOutcome::TokenExpired { expired_at }` / `TokenUnavailable { state }`: 만료되거나 이미 종료된 퍼밋. 능동 발송으로 자동 대체하지 않습니다.
- **능동 메시지 발송**: `sender.send_message(&group_key, &response).await`로 명시적 호출합니다.
- **외부 HTTP 클라이언트 주입**: `Client::with_http_client`로 커스텀 클라이언트를 넘길 때는 호출자가 리다이렉트 추적과 자동 재시도를 꺼야 단일 전송 보장이 유지됩니다.
