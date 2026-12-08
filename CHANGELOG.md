# 변경 이력

## 미출시

## v0.1.0 - 2026-12-08

- 카카오톡 봇 API(REST, 웹훅, 게이트웨이)용 범용 Rust SDK(`kakaotalk-bot` / `kakaotalk_bot`) 초기 릴리스.
- 순수 계층(`model`, `wire`, `event`): 말풍선 8종, 개수 제한 타입(`Outputs`·`QuickReplies`·`Mentions`·`CommandList`), `zeroize` 기반 `BotToken`과 move 전용 `CallbackToken`, 6개 REST 요청 빌더 및 응답·에러 분류(`RejectionKind`), 이벤트 파서(`Dispatch`·`Event`) 구현.
- 선택 기능 계층(`client`, `webhook`, `gateway`, `rustls`): 단일 전송 보장 `Client`(`Policy::none()`·`retry::never()`·10초 제한 시간·1 MiB 본문 상한), 프레임워크 비종속 `WebhookHandler`(상수 시간 커스텀 헤더 인증·제한 시간 인계), 순수 상태 기계(`StateMachine`)와 취소 안전한 `Gateway::next()` 드라이버(`aws-lc-rs` + `rustls-platform-verifier`), 공식 문서 계약 벡터(`testdata/`) 및 에코봇 예제 2종 추가.
