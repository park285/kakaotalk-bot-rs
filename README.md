# kakaotalk-bot-rs

카카오톡 봇 API(REST, 웹훅, 게이트웨이)를 감싸는 범용 Rust SDK 저장소입니다. 크레이트 패키지 이름은 `kakaotalk-bot`, 라이브러리 이름은 `kakaotalk_bot`입니다. 설계 배경과 확인 대상 항목은 [docs/design.md](docs/design.md)에 있습니다.

고수준 SDK 및 독립 릴리스 이후 홀로봇 통합 계획은 [고수준 SDK 설계 제안(RFC)](docs/high-level-sdk.md)에서 확인할 수 있습니다. 아직 구현된 기능은 아닙니다.

## 설치

```toml
[dependencies]
kakaotalk-bot = { git = "https://github.com/park285/kakaotalk-bot-rs", tag = "v0.1.0" }
```

기본 기능 플래그(`client`, `webhook`, `gateway`, `rustls`)가 모두 켜지므로 별도 TLS 공급자 설치 없이 REST와 게이트웨이를 바로 사용할 수 있습니다. REST와 게이트웨이 모두 `aws-lc-rs` 암호 공급자와 `rustls-platform-verifier`를 사용합니다.

I/O 계층을 선택하거나 TLS 설정을 직접 소유하려면 기본 기능을 끄고 필요한 기능만 켭니다. 커스텀 `tokio_tungstenite::Connector`를 넘길 때는 `gateway`와 `rustls` 기능을 함께 켠 뒤 `GatewayConfig::with_connector`를 사용합니다.

```toml
[dependencies]
kakaotalk-bot = { git = "https://github.com/park285/kakaotalk-bot-rs", tag = "v0.1.0", default-features = false, features = ["client", "rustls"] }
```

## 모듈과 기능 플래그

| 모듈 | 기능 플래그 | 역할 |
|---|---|---|
| `model` | 항상 | `SkillResponse`, 말풍선 8종, `Button`/`ButtonAction`, `QuickReplies`, `Mentions`, `CommandList`, `Guide`, `BotToken`, `CallbackToken`, `BotGroupKey`, `BotUserKey`, 글자 수 상수(`model::limits`) |
| `wire` | 항상 | `http::Request<Bytes>` 생성, 응답·에러 디코딩, `SendReceipt`, `RejectionKind` 분류 |
| `event` | 항상 | 웹훅·게이트웨이 공용 `Dispatch`와 `Event` 해석(호출자가 `received_at` 시각 전달) |
| `client` | `client` | `reqwest::Client` 기반 REST 호출(`callback`, `send_message`, `commands`, `update_commands`, `guide`, `update_guide`) |
| `webhook` | `webhook` | `http::Request<B>`를 받아 `(http::Response<()>, Outcome<E>)`를 돌려주는 프레임워크 비종속 핸들러 |
| `gateway` | `gateway` | 순수 상태 기계(`StateMachine`)와 취소 안전한 `Gateway::next()` 드라이버 |
| 없음 | `rustls` | `client`와 `gateway`의 `rustls` + `aws-lc-rs` + 플랫폼 인증서 검증 활성화 |

## 주요 계약

- **단일 전송 보장**: `Client::new`가 만든 HTTP 클라이언트는 리다이렉트 추적(`Policy::none()`)과 `reqwest` 내장 재시도(`retry::never()`)를 끄고 요청 제한 시간 10초, 응답 본문 상한 1 MiB를 적용합니다. `Client::with_http_client`로 외부 클라이언트를 넘길 때는 호출자가 리다이렉트 추적과 자동 재시도를 직접 꺼야 단일 전송 보장이 성립합니다.
- **발송 결과 분류**: `Ok(SendReceipt)`(`#[must_use]`), `ApiError::NotSent`(전송 전 오류), `ApiError::Rejected(RejectedError)`(카카오 정수 에러 `code`와 `RejectionKind`·`extras` 보존), `ApiError::OutcomeUnknown(UnknownOutcome)`(연결 이후 오류, 1 MiB 초과, 해석 불가 응답)로 나뉩니다.
- **토큰 소유권**: `BotToken`과 `CallbackToken`은 `zeroize` 기반으로 `Debug` 출력에서 값을 가립니다. `CallbackToken`은 `Clone`이 없는 move 전용 값이며, `Client::callback` 성공 시 소비되고 실패 시 `CallbackError`에 담아 돌려줍니다.
- **개수 제한과 글자 수 상수**: 말풍선(1~3개), 퀵리플라이(최대 10개), 멘션(최대 15명), 명령어(최대 30개)는 타입 생성 시 강제합니다. 글자 수와 줄 수 제한은 `model::limits` 상수로만 제공합니다.
- **웹훅 핸들러**: `POST` 여부(`405`), `Content-Type: application/json`(`415`), 커스텀 헤더 1~3개 상수 시간 비교(`401`, 생략 시 `HeaderAuth::Disabled` 명시), 크기 제한 본문 읽기·파싱(`400`), `admit` 제한 시간(기본 800ms) 인계(`503`/`204`) 순으로 처리합니다.
- **게이트웨이**: `HELLO` 주기의 90%마다 `HEARTBEAT`를 보내며 다음 주기까지 `HEARTBEAT_ACK`가 없으면 재연결합니다. `1001`·네트워크 끊김은 `RESUME`을 먼저 시도하고 `DISPATCH`/`HEARTBEAT_ACK`/`READY` 없이 닫히면 세션을 버리고 `IDENTIFY`(`Signal::SessionReset`)합니다. `4009`는 세션을 버리고 `IDENTIFY`, `4001`/`4003`/`4004`는 오류를 한 번 반환한 뒤 종료합니다. 같은 `BotToken`으로 중복 연결을 열면 `GatewayError::AlreadyConnected`를 반환합니다. `Gateway::session()`과 `GatewayConfig::with_session`으로 프로세스 재시작 뒤 `RESUME`을 시도할 수 있습니다.
- **로깅 비의존**: SDK는 로깅 크레이트에 의존하지 않으며 모든 상태 변화와 실패를 반환값(`ApiError`, `Signal`, `WebhookOutcome`)으로 드러냅니다.

## 예제

- 게이트웨이 에코봇: [kakaotalk-bot/examples/gateway_echo_bot.rs](kakaotalk-bot/examples/gateway_echo_bot.rs)
- 웹훅 에코봇: [kakaotalk-bot/examples/webhook_echo_bot.rs](kakaotalk-bot/examples/webhook_echo_bot.rs)

```sh
BOT_TOKEN="..." cargo run --example gateway_echo_bot
BOT_TOKEN="..." WEBHOOK_ADDR="127.0.0.1:8000" cargo run --example webhook_echo_bot
```

## 빌드와 검사

```sh
make rust
make rust-features
make rust-audit
bash scripts/ci/verify-tools.sh scan
```

## 라이선스

Apache-2.0 ([LICENSE](LICENSE), [kakaotalk-bot/LICENSE](kakaotalk-bot/LICENSE)).
