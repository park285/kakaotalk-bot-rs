# 변경 이력

## 미출시

- [MedeiaBeliar/kakaotalk-bot-rs](https://github.com/MedeiaBeliar/kakaotalk-bot-rs) `5d7afc0`의 감사 수정 반영(Apache-2.0, [NOTICE](NOTICE)): 웹훅 1초 통합 마감과 순차 웹훅 유한 FIFO, 게이트웨이 시퀀스 갭·재개 확인·`READY` 이전 `DISPATCH` 차단, 첫 체크포인트 초기화, REST·이벤트·종료 사유의 `Debug`/`Display` 마스킹, WebSocket 업그레이드·핸드셰이크·쓰기 시간 제한과 1 MiB 프레임 상한, SHA-256 고정 폭 상수 시간 비교, `SendReceipt` 총계 검증, `SkillResponse::validate`, 유한 ACK 채널, `MemoryDialogueStore::bounded`, 빈 `callbackToken` 정규화.
## v0.1.2 - 2026-12-09

- 배포 철회(yanked)된 `serde`, `serde_core`, `serde_derive` `1.0.229` → `1.0.230` 갱신, `kakaotalk-bot-macros` 테스트 전용 의존성을 경로 의존성으로 바꿔 crates.io 배포 시 순환 의존 해소.
- `kakaotalk-bot-macros` 선택 크레이트 추가: `#[derive(BotCommand)]`(단위·나머지 인자·이름 있는 `FromStr` 필드 및 `Option<T>` 지원, `CommandList` 생성)와 `#[bot_command(...)]` 라우터 등록 헬퍼 매크로 구현 (`kakaotalk-bot-framework`의 선택 기능 `macros`로 재노출).
- `kakaotalk-bot-test` 선택 크레이트 추가: `EventBuilder`, `TestBotHarness`, `WebhookRequestBuilder`, `TestGatewayServer` 오프라인 테스트 도구 구현.
- 구현 최적화: `Client` 단일 청크 무복사 본문 수신 및 `Content-Length` 조기 초과 차단, `Gateway` 핀 `Sleep` 타이머 재사용 및 `session_id(&self)` 참조 조회, `Dispatcher` 이벤트당 더미 `Context` 할당 제거·`Arc<str>` 방 키 공유·`TaskTracker` 핸들 정리 분할 상환, `CommandParser` 빈 인자 고속 경로 적용.
- 추가 문서화: [docs/architecture.md](docs/architecture.md), [docs/embedded-guide.md](docs/embedded-guide.md), [docs/framework-guide.md](docs/framework-guide.md), [docs/testing-guide.md](docs/testing-guide.md) 작성 및 `README.md`·`Makefile` feature matrix 갱신.

## v0.1.1 - 2026-12-09

- `kakaotalk-bot`: `CallbackToken::remaining_ttl_at`, `RejectedError::new`, 게이트웨이 `ResumePolicy::{ReceivedSequence, ExplicitCheckpoint}` 및 `Gateway::acknowledge_sequence` 추가, `Phase::Resuming` 중 `OP_READY` 세션 처리 정리 및 `SessionState`/`Signal::UnrecognizedFrame` `Debug` 민감 정보 마스킹 적용.
- `kakaotalk-bot-runtime` 신규 크레이트 추가: 임베디드 소비자용 `BotRuntime`(비차단 백프레셔·`watch` 세션 저장·`AbortOnDrop` 취소 안전·워커 패닉 감지), `WebhookBridge`, `EventSink`/`EventEnvelope`/`EventIdentity`, `SessionStore`/`MemorySessionStore`/`SequenceTracker`(실패 갭 메모리 상한 및 `RESUME` epoch 복구), `CallbackPermit`/`DeliveryOutcome`/`Sender`/`MockSender`, `Clock`/`FixedClock`, `LifecycleHook` 및 `embedded_runtime` 예제 구현.
- `kakaotalk-bot-framework` 신규 크레이트 추가: 단독 실행형 `Bot`(`with_state`/`run_with_sender_until`/`build_webhook_bridge`), `Router`(중복·파서 충돌 검출 및 `merge`), `Context`/`EventMeta`, 일회성 `Responder`, `MessageBuilder`/`IntoResponse`, `CommandParser`/`sync_commands`, `Middleware`, `Dispatcher`(`Sequential`·`PerRoom`·`Concurrent`·핸들러 패닉 복구·활성 방 수 상한·콜백 TTL 제한 시간·`ErrorReplyPolicy`), `DialogueStore`/`MemoryDialogueStore` 및 `standalone_bot` 예제 구현.

## v0.1.0 - 2026-12-08

- 카카오톡 봇 API(REST, 웹훅, 게이트웨이)용 범용 Rust SDK(`kakaotalk-bot` / `kakaotalk_bot`) 초기 릴리스.
- 순수 계층(`model`, `wire`, `event`): 말풍선 8종, 개수 제한 타입(`Outputs`·`QuickReplies`·`Mentions`·`CommandList`), `zeroize` 기반 `BotToken`과 move 전용 `CallbackToken`, 6개 REST 요청 빌더 및 응답·에러 분류(`RejectionKind`), 이벤트 파서(`Dispatch`·`Event`) 구현.
- 선택 기능 계층(`client`, `webhook`, `gateway`, `rustls`): 단일 전송 보장 `Client`(`Policy::none()`·`retry::never()`·10초 제한 시간·1 MiB 본문 상한), 프레임워크 비종속 `WebhookHandler`(상수 시간 커스텀 헤더 인증·제한 시간 인계), 순수 상태 기계(`StateMachine`)와 취소 안전한 `Gateway::next()` 드라이버(`aws-lc-rs` + `rustls-platform-verifier`), 공식 문서 계약 벡터(`testdata/`) 및 에코봇 예제 2종 추가.
