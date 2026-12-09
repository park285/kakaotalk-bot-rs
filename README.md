# kakaotalk-bot-rs

카카오톡 공식 봇 API(REST, 웹훅, 게이트웨이)를 감싸는 범용 Rust SDK 워크스페이스입니다.

> 현재 모든 구현과 검증은 공식 문서 계약과 로컬 HTTP/WebSocket 서버 및 mock 기반으로 수행되었습니다. 실제 카카오 공식 봇 API 서버를 통한 실발송·`RESUME`·쿼터 검증은 봇 심사 승인 이후 진행합니다.

## 문서

- [아키텍처 및 계층 계약](docs/architecture.md)
- [임베디드 런타임 통합 가이드](docs/embedded-guide.md) (`kakaotalk-bot-runtime`)
- [단독 실행 프레임워크 가이드](docs/framework-guide.md) (`kakaotalk-bot-framework` + `kakaotalk-bot-macros`)
- [오프라인 테스트 가이드](docs/testing-guide.md) (`kakaotalk-bot-test`)
- [저수준 프로토콜 설계](docs/design.md) / [고수준 SDK 설계 제안(RFC)](docs/high-level-sdk.md)

## 워크스페이스 구성

| 크레이트 | 라이브러리 이름 | 역할 |
|---|---|---|
| `kakaotalk-bot` | `kakaotalk_bot` | 프로토콜 모델, 요청·응답 코덱, 이벤트 파서, 단일 전송 REST `Client`, 프레임워크 비종속 웹훅 `Handler`, 순수 상태 기계 및 취소 안전 `Gateway` |
| `kakaotalk-bot-runtime` | `kakaotalk_bot_runtime` | 임베디드용 조합 가능 런타임(`BotRuntime`, `WebhookBridge`, `EventSink`, `SessionStore`, `SequenceTracker`, `CallbackPermit`, `Sender`/`MockSender`, `Clock`, `LifecycleHook`) |
| `kakaotalk-bot-framework` | `kakaotalk_bot_framework` | 단독 실행형 선언적 프레임워크(`Bot`, `Router`, `Context`, `Responder`, `MessageBuilder`, `IntoResponse`, `CommandParser`, `Middleware`, `Dispatcher`, `DialogueStore`) |
| `kakaotalk-bot-macros` | `kakaotalk_bot_macros` | 선택적 proc macro(`#[derive(BotCommand)]`, `#[bot_command]`) — `kakaotalk-bot-framework`의 `macros` 기능으로도 활성화 가능 |
| `kakaotalk-bot-test` | `kakaotalk_bot_test` | 오프라인 테스트용 fixture·하네스·모의 서버(`EventBuilder`, `TestBotHarness`, `WebhookRequestBuilder`, `TestGatewayServer`) |

상위 계층은 하위 계층에만 의존하며, 기존 HTTP 서버·저장소·발송 원장을 유지하는 서비스는 `kakaotalk-bot-runtime` 또는 `kakaotalk-bot`만 선택해 도입할 수 있습니다.

## 설치

```toml
[dependencies]
kakaotalk-bot = { git = "https://github.com/park285/kakaotalk-bot-rs", tag = "v0.1.1" }
```

고수준 임베디드 런타임이나 단독 실행 프레임워크를 사용할 때는 필요한 크레이트를 선택합니다.

```toml
[dependencies]
kakaotalk-bot-runtime = { git = "https://github.com/park285/kakaotalk-bot-rs", tag = "v0.1.1" }
kakaotalk-bot-framework = { git = "https://github.com/park285/kakaotalk-bot-rs", tag = "v0.1.1" }
```

선택 매크로(`macros` 기능)와 오프라인 테스트 하네스(`kakaotalk-bot-test`)는 `main` 브랜치(다음 릴리스 예정)에서 사용할 수 있습니다.

```toml
[dependencies]
kakaotalk-bot-framework = { git = "https://github.com/park285/kakaotalk-bot-rs", branch = "main", features = ["macros"] }

[dev-dependencies]
kakaotalk-bot-test = { git = "https://github.com/park285/kakaotalk-bot-rs", branch = "main" }
```

I/O 계층을 선택하거나 TLS 설정을 직접 소유하려면 기본 기능을 끄고 필요한 기능만 켭니다.

```toml
[dependencies]
kakaotalk-bot = { git = "https://github.com/park285/kakaotalk-bot-rs", tag = "v0.1.1", default-features = false, features = ["client", "rustls"] }
```

## 저수준 모듈과 기능 플래그 (`kakaotalk-bot`)

| 모듈 | 기능 플래그 | 역할 |
|---|---|---|
| `model` | 항상 | `SkillResponse`, 말풍선 8종, `Button`/`ButtonAction`, `QuickReplies`, `Mentions`, `CommandList`, `Guide`, `BotToken`, `CallbackToken`, `BotGroupKey`, `BotUserKey`, 글자 수 상수(`model::limits`) |
| `wire` | 항상 | `http::Request<Bytes>` 생성, 응답·에러 디코딩, `SendReceipt`, `RejectionKind` 분류 |
| `event` | 항상 | 웹훅·게이트웨이 공용 `Dispatch`와 `Event` 해석(호출자가 `received_at` 시각 전달) |
| `client` | `client` | `reqwest::Client` 기반 REST 호출(`callback`, `send_message`, `commands`, `update_commands`, `guide`, `update_guide`) |
| `webhook` | `webhook` | `http::Request<B>`를 받아 `(http::Response<()>, Outcome<E>)`를 돌려주는 프레임워크 비종속 핸들러 |
| `gateway` | `gateway` | 순수 상태 기계(`StateMachine`, `ResumePolicy`)와 취소 안전한 `Gateway::next()` 드라이버 |
| 없음 | `rustls` | `client`와 `gateway`의 `rustls` + `aws-lc-rs` + 플랫폼 인증서 검증 활성화 |

## 주요 계약

- **단일 전송 보장**: `Client::new`가 만든 HTTP 클라이언트는 리다이렉트 추적(`Policy::none()`)과 `reqwest` 내장 재시도(`retry::never()`)를 끄고 요청 제한 시간 10초, 응답 본문 상한 1 MiB를 적용합니다. `Client::with_http_client`로 외부 클라이언트를 넘길 때는 호출자가 리다이렉트 추적과 자동 재시도를 직접 꺼야 합니다.
- **발송 결과 분류**: `Ok(SendReceipt)`(`#[must_use]`), `ApiError::NotSent`(전송 전 오류), `ApiError::Rejected(RejectedError)`(카카오 정수 에러 `code`·`RejectionKind`·`extras` 보존), `ApiError::OutcomeUnknown(UnknownOutcome)`으로 나뉘며, `kakaotalk-bot-runtime`의 `DeliveryOutcome`은 전부 성공·부분 성공·전부 실패와 토큰 만료·재사용 불가를 추가로 구분합니다.
- **토큰 및 세션 보안**: `BotToken`, `CallbackToken`, `SessionState`, `SessionRecord`, `EventEnvelope`, `UnrecognizedFrame`은 `Debug` 출력에서 민감 값을 가립니다. `CallbackPermit`은 move 전용 권한으로 `NotSent`일 때만 토큰을 보존하고 `Consumed`/`Rejected`/`Unknown`/`Expired` 상태에서는 재사용을 차단합니다.
- **명시적 체크포인트와 하트비트 분리**: `BotRuntime`은 `ResumePolicy::ExplicitCheckpoint`와 유한 인계 큐(`OverflowPolicy::Backpressure` / `RejectNewest`), `watch` 기반 비차단 세션 저장을 사용해 느린 `EventSink`·`SessionStore`가 게이트웨이 하트비트를 막지 않도록 분리하고, 연속 인계 구간만 `SessionStore`에 기록합니다.
- **웹훅 1초 예산과 프레임워크 실행 정책**: `WebhookBridge`는 인계 제한 시간을 최대 900ms로 제한하고 `Accepted`/`AlreadyAccepted`를 `204`, 거절·실패·시간 초과를 `503`으로 매핑합니다. `Dispatcher`는 `Sequential`·`PerRoom`·`Concurrent` 정책을 제공하며 핸들러 제한 시간을 남은 콜백 수명 안으로 제한합니다.
- **로깅 비의존**: 워크스페이스 전체가 로깅 크레이트에 의존하지 않으며 상태 변화는 반환값과 `LifecycleHook`으로 드러냅니다.

## 예제

- 저수준 게이트웨이 에코봇: [kakaotalk-bot/examples/gateway_echo_bot.rs](kakaotalk-bot/examples/gateway_echo_bot.rs)
- 저수준 웹훅 에코봇: [kakaotalk-bot/examples/webhook_echo_bot.rs](kakaotalk-bot/examples/webhook_echo_bot.rs)
- 임베디드 런타임: [kakaotalk-bot-runtime/examples/embedded_runtime.rs](kakaotalk-bot-runtime/examples/embedded_runtime.rs)
- 단독 실행 프레임워크 봇: [kakaotalk-bot-framework/examples/standalone_bot.rs](kakaotalk-bot-framework/examples/standalone_bot.rs)

```sh
BOT_TOKEN="..." cargo run -p kakaotalk-bot --example gateway_echo_bot
BOT_TOKEN="..." WEBHOOK_ADDR="127.0.0.1:8000" cargo run -p kakaotalk-bot --example webhook_echo_bot
KAKAO_BOT_TOKEN="..." cargo run -p kakaotalk-bot-runtime --example embedded_runtime
BOT_TOKEN="..." cargo run -p kakaotalk-bot-framework --example standalone_bot
```

## 빌드와 검사

```sh
make rust
make rust-features
make rust-audit
bash scripts/ci/verify-tools.sh scan
```

## 라이선스

Apache-2.0 ([LICENSE](LICENSE), [NOTICE](NOTICE), [kakaotalk-bot/LICENSE](kakaotalk-bot/LICENSE), [kakaotalk-bot-runtime/LICENSE](kakaotalk-bot-runtime/LICENSE), [kakaotalk-bot-framework/LICENSE](kakaotalk-bot-framework/LICENSE), [kakaotalk-bot-macros/LICENSE](kakaotalk-bot-macros/LICENSE), [kakaotalk-bot-test/LICENSE](kakaotalk-bot-test/LICENSE)).
