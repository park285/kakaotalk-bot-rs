# 워크스페이스 아키텍처

`kakaotalk-bot-rs`는 카카오톡 공식 봇 API를 단계별 책임으로 나눈 5개 크레이트 워크스페이스입니다.

## 크레이트 계층과 의존 방향

```text
           +-------------------------+
           |   kakaotalk-bot-test    |  (오프라인 fixture / 하네스 / 모의 서버)
           +------------+------------+
                        |
                        v
+----------------------------------------------+
|           kakaotalk-bot-framework            |  <-- optional: kakaotalk-bot-macros
|  Bot / Router / Context / Dispatcher / State |
+----------------------+-----------------------+
                       |
                       v
+----------------------------------------------+
|            kakaotalk-bot-runtime             |
| BotRuntime / WebhookBridge / Sender / Permit |
+----------------------+-----------------------+
                       |
                       v
+----------------------------------------------+
|                kakaotalk-bot                 |
|  model / wire / event / client / webhook /   |
|  gateway (StateMachine + Driver)             |
+----------------------------------------------+
```

- 하위 크레이트는 상위 크레이트에 의존하지 않습니다.
- 기존 서비스(자체 HTTP 서버, 영속 원장, 별도 디스패처 보유)는 `kakaotalk-bot-runtime` 또는 `kakaotalk-bot`만 선택해 도입할 수 있습니다.
- `kakaotalk-bot-macros`는 일반 빌더·라우터 API를 감싸는 얇은 proc macro로만 동작하며 런타임 의존성을 추가하지 않습니다.

## 크레이트별 역할

| 크레이트 | 주요 공개 API | 용도 |
|---|---|---|
| `kakaotalk-bot` | `model::*`, `wire::*`, `event::*`, `Client`, `webhook::Handler`, `Gateway`, `StateMachine` | 프로토콜 계약, 단일 전송 REST, 웹훅 검증, 게이트웨이 상태 기계·드라이버 |
| `kakaotalk-bot-runtime` | `BotRuntime`, `WebhookBridge`, `EventSink`, `EventEnvelope`, `SessionStore`, `SequenceTracker`, `CallbackPermit`, `DeliveryOutcome`, `Sender`, `MockSender`, `Clock`, `LifecycleHook` | 기존 서비스 임베딩용 수신 인계·단일 발송·체크포인트·생명주기 계층 |
| `kakaotalk-bot-framework` | `Bot`, `Router`, `Context`, `Responder`, `MessageBuilder`, `IntoResponse`, `CommandParser`, `sync_commands`, `Middleware`, `Dispatcher`, `DialogueStore` | 단독 실행형 선언적 봇 프레임워크 |
| `kakaotalk-bot-macros` | `#[derive(BotCommand)]`, `#[bot_command(...)]` | 타입 안전 명령어 enum 파싱, `CommandList` 생성, 라우터 등록 헬퍼 |
| `kakaotalk-bot-test` | `EventBuilder`, `TestBotHarness`, `WebhookRequestBuilder`, `TestGatewayServer` | 네트워크 없는 오프라인 단위·통합 테스트 |

## 기능 플래그 조합

| 크레이트 | 기본 feature | 선택 feature |
|---|---|---|
| `kakaotalk-bot` | `client`, `webhook`, `gateway`, `rustls` | 각 I/O 계층 독립 조합 가능 (`--no-default-features`는 순수 `model`/`wire`/`event`) |
| `kakaotalk-bot-runtime` | `client`, `webhook`, `gateway`, `rustls` | `--no-default-features`는 `tokio` 없이 순수 `clock`/`session`/`ingress`/`egress`만 포함 |
| `kakaotalk-bot-framework` | `client`, `webhook`, `gateway`, `rustls` | `macros` 선택 활성화로 `BotCommand`, `bot_command` 재노출 |
| `kakaotalk-bot-macros` | 없음 | proc-macro 전용 |
| `kakaotalk-bot-test` | `webhook`, `gateway` | `client`, `rustls` 추가 선택 가능 |

## 핵심 불변식

### 1. 단일 전송과 콜백 권한
- `Client::new`는 리다이렉트 추적(`Policy::none()`)과 `reqwest` 자동 재시도(`retry::never()`)를 끕니다.
- `CallbackToken`과 `CallbackPermit`은 `Clone`이 없는 move 전용 값입니다. `NotSent`로 실패한 경우에만 토큰을 복구해 호출자가 재시도할 수 있으며, `Consumed`, `Rejected`, `Unknown`, `Expired` 상태에서는 재사용이 차단됩니다.
- 프레임워크의 `Context`와 `PermitSlot`은 핸들러가 `ctx.reply()` 또는 `ctx.take_responder()`를 호출하면 반환값이나 `ErrorReplyPolicy`가 같은 토큰을 중복 소비하지 못하도록 막습니다.

### 2. 하트비트 분리와 연속 체크포인트
- `BotRuntime`은 `Gateway::next()` 수신 루프와 유한 `mpsc` 인계 워커, `watch` 기반 비차단 세션 저장 워커를 분리합니다.
- `OverflowPolicy::Backpressure`에서도 `reserve_owned()`와 제한 시간 타이머를 `select!`로 병렬 대기해 느린 `EventSink`나 느린 `SessionStore`가 게이트웨이 하트비트와 `shutdown` 신호를 막지 않습니다.
- `SequenceTracker`는 연속으로 인계 완료된 구간만 `Gateway::acknowledge_sequence` 및 `SessionStore`에 기록하며, 실패 갭이 발생하면 `blocked_at`으로 메모리를 상한으로 제한하고 `Signal::Resumed` 시 새 `epoch`로 복구합니다.
- 모든 백그라운드 태스크는 `AbortOnDrop`으로 보호되어 상위 Future가 취소되어도 태스크가 분리 누수되지 않습니다.

### 3. 디스패처 격리와 종료 정리
- `Dispatcher`는 `Sequential`, `PerRoom`(방별 FIFO·방당 큐 상한·전체 활성 방 수 상한·유휴 방 자동 회수), `Concurrent`(전체 동시성 상한) 정책을 제공합니다.
- 개별 이벤트 실행을 자식 태스크와 `DropGuard`로 격리해 핸들러 패닉 시 방 큐가 마비되지 않고, `Dispatcher::shutdown()` 타임아웃 시 자식 태스크까지 함께 중단됩니다.
- 순차 Gateway 인계는 호출자가 세마포어 대기 순서를 확보하고 완료까지 추적하며, 완료 후 `Accepted`를 반환합니다. `shutdown()`은 신규 인계를 닫고 기존 작업의 drain을 기다립니다. 작업 생성과 취소 핸들 등록은 같은 잠금에서 처리하며, 강제 종료 후에는 중첩 자식을 포함한 새 작업 생성을 거절하고 대기 중인 세마포어도 닫습니다.
- 핸들러 제한 시간은 `min(handler_timeout, remaining_callback_ttl)`로 제한됩니다.

### 4. 민감 정보 보호와 안전성
- 워크스페이스 전체에 `unsafe_code = "forbid"`가 적용됩니다.
- `BotToken`, `CallbackToken`, `SessionState`, `SessionRecord`, `EventEnvelope`, `Signal::UnrecognizedFrame`, `LifecycleSignal::UnrecognizedFrame`, `Action::SendFrame`은 `Debug` 출력에서 민감 값을 마스킹합니다.
- 로깅 크레이트 의존성을 두지 않고 모든 상태 변화를 반환값과 `LifecycleHook`으로 노출합니다.
