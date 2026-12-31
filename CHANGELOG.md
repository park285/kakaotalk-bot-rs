# 변경 이력

## 미출시

- `Dispatcher` 내부 정리: `before`를 마친 미들웨어 수를 `AtomicUsize` 대신 이벤트 실행마다 단독으로 쓰는 `usize` 지역 변수로 집계. `after`를 `before`가 끝난 미들웨어(`ShortCircuit`을 반환한 미들웨어 포함)에만 역순으로 실행하고 `before` 도중 제한 시간을 넘긴 미들웨어에는 실행하지 않는 동작과 공개 API는 그대로이며, 이 역순 실행과 제한 시간 동작을 고정하는 테스트 추가.
- `rustls` 0.23.49로 갱신: 0.23.45부터 TLS 1.3 서버가 HelloRetryRequest 뒤 `pre_shared_key`가 빠진 두 번째 ClientHello를 거부하던 회귀(rustls/rustls#3520) 수정판. 이 판부터 TLS 1.3 클라이언트 키 공유는 `X25519MLKEM768`·`SECP384R1`, 서버는 클라이언트가 지원하는 가장 안전한 그룹을 고름(`Cargo.lock`, 작업공간 `Cargo.toml` 하한 변경).
- 호환 범위 의존성 갱신: `hyper-util` 0.1.22, `rand` 0.10.5, `cpufeatures` 0.3.2, `cc` 1.14 등(`Cargo.lock`만 변경).
- 툴체인과 `rust-version`을 1.101.0으로 올려 iris-stack과 정렬. 이보다 낮은 툴체인은 지원하지 않음. `Mentions::is_empty`·`Mentions::len`·`SequenceTracker::in_flight_count`는 `const fn`.

## v0.1.3 - 2026-12-10

- [MedeiaBeliar/kakaotalk-bot-rs](https://github.com/MedeiaBeliar/kakaotalk-bot-rs) `5d7afc0`의 감사 수정 반영(Apache-2.0, [NOTICE](NOTICE)): 웹훅 1초 통합 마감과 순차 웹훅 유한 FIFO, 게이트웨이 시퀀스 갭·재개 확인·`READY` 이전 `DISPATCH` 차단, 첫 체크포인트 초기화, REST·이벤트·종료 사유의 `Debug`/`Display` 마스킹, WebSocket 업그레이드·핸드셰이크·쓰기 시간 제한과 1 MiB 프레임 상한, SHA-256 고정 폭 상수 시간 비교, `SendReceipt` 총계 검증, `SkillResponse::validate`, 유한 ACK 채널, `MemoryDialogueStore::bounded`, 빈 `callbackToken` 정규화.
- 처리 완료 기준 체크포인트: `AdmissionOutcome::Deferred`와 `Completion`/`CompletionNotifier` 추가, `Dispatcher`의 `PerRoom`·`Concurrent` 정책은 핸들러가 끝난 뒤에만 게이트웨이 시퀀스를 커밋하고, 종료로 중단된 이벤트는 커밋하지 않아 재개 때 다시 받음. 동작 변경: 이 두 정책에서 `Dispatcher::admit`은 `Accepted` 대신 `Deferred`를 돌려주므로, 결과를 `Accepted`와 비교하던 코드는 `Deferred`도 성공으로 처리해야 함.
- `Sequential` 게이트웨이 경로의 핸들러 panic 격리, 미들웨어 `after`는 `before`가 실행된 미들웨어에만 역순으로 최대 5초 안에서 실행, 콜백 TTL이 제한 시간을 정할 때 오류 응답용 1초 확보, `Sequential` 정책의 admit 제한 시간을 핸들러·오류 응답·`after` 예산의 합으로 계산, 종료 시 런타임 drain이 끝난 뒤 남은 핸들러는 기다리지 않고 중단.
- `OverflowPolicy::Backpressure`가 대기 중 도착한 이벤트를 버리지 않고 `queue_capacity`개까지 보관.
- 게이트웨이: 하트비트·핸드셰이크 타이머를 수신 프레임보다 먼저 확인하되 판정 직전 이미 도착한 프레임을 먼저 처리, 해석할 수 없는 `DISPATCH`도 시퀀스를 소비하고 `Event::Unrecognized`로 전달, 세션을 확인하는 `Gateway::acknowledge_session_sequence` 추가와 런타임 적용, `acknowledge_sequence`는 아직 받지 않은 시퀀스를 무시, 핸드셰이크 종료 코드 분류를 상태 기계와 통합.
- 빈 따옴표 명령 인자 보존, 공백이 든 명령 이름 등록 거부(`RouterError::InvalidCommandName`), `extra.mentions` 예약 키 우회 거부(`ValidationError::ReservedExtraField`), `WebhookBridge::sink`로 웹훅 `Dispatcher` 종료 drain 지원.
- crates.io 설치 안내로 문서 갱신, `cargo deny`에서 `ring` 금지(암호 구현을 rustls aws-lc-rs로 통일), CI·pre-push 문서 전용 변경 판정을 `scripts/ci/docs-only-change.sh`로 통합(이름 변경 감지 해제, 잘못된 기준 커밋이면 전체 검사), clippy 게이트 실패 진단 출력, 도구 다운로드 시간 제한과 HTTPS 강제, 저장소에 없는 언어의 ast-grep 규칙 제거.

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
