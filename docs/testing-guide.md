# 오프라인 테스트 가이드 (`kakaotalk-bot-test`)

공식 봇 심사 승인 전이나 CI 환경에서 실제 카카오 서버에 연결하지 않고 봇 로직, 웹훅 인계, 게이트웨이 재연결을 검증할 때 `kakaotalk-bot-test`를 사용합니다.

## 의존성 추가

```toml
[dev-dependencies]
kakaotalk-bot-test = { git = "https://github.com/park285/kakaotalk-bot-rs" }
```

## 1. 프레임워크 봇 테스트 (`TestBotHarness`)

`TestBotHarness`는 `Dispatcher`, `MockSender`, `FixedClock`을 묶어 네트워크 없이 명령어·이벤트·시간 만료를 결정적으로 테스트합니다.

```rust,ignore
use std::time::Duration;

use kakaotalk_bot_framework::prelude::*;
use kakaotalk_bot_test::TestBotHarness;

#[tokio::test]
async fn ping_command_replies_pong() {
    let bot = Bot::builder(BotToken::new("test-token").unwrap())
        .command("ping", |_ctx: Context| async { "pong" });

    let harness = TestBotHarness::from_bot(bot).unwrap();
    let outcome = harness.send_message("room-1", "user-1", "/ping").await;
    assert!(matches!(outcome, DispatchOutcome::Handled { .. }));
    harness.assert_callback_count(1);
    harness.assert_last_callback_contains("pong");

    harness.advance_clock(Duration::from_secs(301));
}
```

## 2. 이벤트 Fixture 생성 (`EventBuilder`)

직접 JSON 문자열을 작성하지 않고 모든 공식 이벤트(`MESSAGE_CREATE`, `ENTRANCE`, `CHAT_JOIN`, `LEAVE`, `AD_REWARD`, `Unrecognized`)의 `EventEnvelope`을 생성할 수 있습니다.

```rust,ignore
use kakaotalk_bot_test::EventBuilder;

let env = EventBuilder::new()
    .sequence(Some(5))
    .bot_instance("bot-a")
    .session("sess-1", 1)
    .chat_join("room-1", "user-new");
```

## 3. 웹훅 테스트 (`WebhookRequestBuilder`)

`webhook` feature가 켜져 있으면 `WebhookBridge`나 저수준 `webhook::Handler`에 넘길 `http::Request<Full<Bytes>>`를 간단히 조립할 수 있습니다.

```rust,ignore
use kakaotalk_bot_test::{WebhookRequestBuilder, message_webhook_payload};

let req = WebhookRequestBuilder::post_json(message_webhook_payload("room-1", "user-1", "/ping"))
    .header("x-bot-secret", "secret")
    .build();
let (resp, outcome) = bridge.handle(req).await;
```

## 4. 모의 게이트웨이 서버 (`TestGatewayServer`)

`gateway` feature가 켜져 있으면 루프백 `tokio-tungstenite` 서버로 `BotRuntime`이나 `Gateway`의 핸드셰이크, 하트비트, `RESUME`, 과부하, 종료 drain을 검증합니다.

```rust,ignore
use kakaotalk_bot_test::TestGatewayServer;

let server = TestGatewayServer::bind().await;
let url = server.url();
let mut conn = server.accept().await;
conn.send_hello(10_000).await;
let _identify = conn.expect_identify().await;
conn.send_ready("sess-1", "bot-1").await;
conn.send_message_dispatch(1, "room-1", "/ping").await;
```

## 오프라인 테스트의 한계와 실서버 검증 체크리스트

로컬 모의 테스트는 SDK 내부 계약의 회귀를 검증하지만 실제 카카오 서버 호환성을 대체하지 않습니다. 공식 봇 승인 이후 아래 항목을 실서버에서 확인해야 합니다.

1. REST 인증 헤더 형식, `callback` 5분 만료 및 `-881` 실제 응답 형태.
2. `send_message` 능동 발송의 실제 일간 쿼터 계산 단위 및 `-10` 거절 동작.
3. 부분 성공(`SendReceipt.failed > 0`) 실제 발생 조건과 `extras.code` 타입.
4. `SimpleImage` URL 접근 제한 및 말풍선 8종의 채널채팅·그룹채팅별 지원 차이.
5. 게이트웨이 `OP_RESUME` 성공·실패 시 실제 프레임 순서(`OP_READY` 반환 여부 포함)와 최근 100건 재전송 경계.
6. 웹훅 1초 초과 또는 `503` 반환 시 카카오 측 실제 재전송 여부.
