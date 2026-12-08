# 변경 이력

## 미출시

## v0.1.1 - 2026-12-09

- `kakaotalk-bot`: `CallbackToken::remaining_ttl_at`, `RejectedError::new`, 게이트웨이 `ResumePolicy::{ReceivedSequence, ExplicitCheckpoint}` 및 `Gateway::acknowledge_sequence` 추가, `Phase::Resuming` 중 `OP_READY` 세션 처리 정리 및 `SessionState`/`Signal::UnrecognizedFrame` `Debug` 민감 정보 마스킹 적용.
- `kakaotalk-bot-runtime` 신규 크레이트 추가: 임베디드 소비자용 `BotRuntime`(비차단 백프레셔·`watch` 세션 저장·`AbortOnDrop` 취소 안전·워커 패닉 감지), `WebhookBridge`, `EventSink`/`EventEnvelope`/`EventIdentity`, `SessionStore`/`MemorySessionStore`/`SequenceTracker`(실패 갭 메모리 상한 및 `RESUME` epoch 복구), `CallbackPermit`/`DeliveryOutcome`/`Sender`/`MockSender`, `Clock`/`FixedClock`, `LifecycleHook` 및 `embedded_runtime` 예제 구현.
- `kakaotalk-bot-framework` 신규 크레이트 추가: 단독 실행형 `Bot`(`with_state`/`run_with_sender_until`/`build_webhook_bridge`), `Router`(중복·파서 충돌 검출 및 `merge`), `Context`/`EventMeta`, 일회성 `Responder`, `MessageBuilder`/`IntoResponse`, `CommandParser`/`sync_commands`, `Middleware`, `Dispatcher`(`Sequential`·`PerRoom`·`Concurrent`·핸들러 패닉 복구·활성 방 수 상한·콜백 TTL 제한 시간·`ErrorReplyPolicy`), `DialogueStore`/`MemoryDialogueStore` 및 `standalone_bot` 예제 구현.

## v0.1.0 - 2026-12-08

- 카카오톡 봇 API(REST, 웹훅, 게이트웨이)용 범용 Rust SDK(`kakaotalk-bot` / `kakaotalk_bot`) 초기 릴리스.
- 순수 계층(`model`, `wire`, `event`): 말풍선 8종, 개수 제한 타입(`Outputs`·`QuickReplies`·`Mentions`·`CommandList`), `zeroize` 기반 `BotToken`과 move 전용 `CallbackToken`, 6개 REST 요청 빌더 및 응답·에러 분류(`RejectionKind`), 이벤트 파서(`Dispatch`·`Event`) 구현.
- 선택 기능 계층(`client`, `webhook`, `gateway`, `rustls`): 단일 전송 보장 `Client`(`Policy::none()`·`retry::never()`·10초 제한 시간·1 MiB 본문 상한), 프레임워크 비종속 `WebhookHandler`(상수 시간 커스텀 헤더 인증·제한 시간 인계), 순수 상태 기계(`StateMachine`)와 취소 안전한 `Gateway::next()` 드라이버(`aws-lc-rs` + `rustls-platform-verifier`), 공식 문서 계약 벡터(`testdata/`) 및 에코봇 예제 2종 추가.
