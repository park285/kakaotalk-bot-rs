# 리뷰 결과 수정 계획 (2026-12-09)

## 목표

클라우드 리뷰(v0.1.1 `2f4ea67` 기준 26건)와 v0.2.0 포크 감사(`0ab9b92` 기준 17건)에서 확인된 결함을 `main`에서 해소한다. 줄 번호는 포크 커밋을 반영한 뒤의 트리(v0.2.0, `5d7afc0`) 기준이다.

## 기준 결정

- **권장: 포크 커밋 `5d7afc0`을 선별 반영한 뒤 남은 결함을 고친다.**
  - 포크의 부모가 현재 `main` HEAD(`0ab9b92`)라 충돌 없이 적용된다.
  - 감사 17건의 수정과 테스트(약 +600줄)가 함께 들어 있다.
  - 추가된 Rust 코드에 주석이 없어 주석 금지 규칙과 맞는다.
  - main에서 직접 고치면 같은 파일과 같은 결함을 다시 구현하게 되고, 포크 diff를 참고하게 되므로 결과가 거의 같다.
- 포크에서 가져오지 않거나 고칠 부분:
  - `Cargo.toml` `repository` URL 변경, 버전 0.2.0 상향. 릴리스 규칙상 버전은 배포할 때만 올리고, 변경 내용은 `CHANGELOG.md`의 `미출시`에 쌓는다.
  - `CHANGELOG.md`의 포크 문구.
  - `docs/audit-2026-12-09.md`. 감사 이력은 커밋 메시지에 남긴다.
  - `NOTICE`는 유지한다. 포크 작성자가 타인이므로 Apache-2.0 4(d)에 따라 귀속 문구를 남긴다. 원본 저장소 기준에 맞게 첫 줄과 문구만 다듬는다.
  - `kakaotalk-bot/src/secret.rs`는 SHA-256을 rustls의 aws-lc 제공자로 계산한다(`TLS13_AES_128_GCM_SHA256`의 `hash_provider`). 암호 구현을 rustls aws-lc 하나로 통일한다는 결정에 따라 이 방식을 유지한다. 그 결과 `webhook`, `gateway` feature가 `rustls`에 의존하게 된다.

## 제약

- 저장소 규칙: 주석 금지(`bash scripts/ci/verify-tools.sh scan`), 재시도·폴백은 계약과 근거가 있을 때만 둔다, 실패·불명 결과는 그대로 드러낸다.
- `scripts/ci/verify-tools.sh`, `lexical-no-comments.py`, `.ast-grep/rules/no-comments.yml`은 iris-stack `tools/lint`에서 복사해 온 파일이다. 하지만 이 저장소는 iris-stack의 submodule이 아니어서 `sync-lint-assets.sh`의 동기화 대상이 아니다. 따라서 이 저장소에서 직접 고친다.
- 작업은 전용 worktree에서 한다. 커밋, push, 태그는 요청이 있을 때만 한다.
- 버그는 실패하는 테스트로 먼저 재현한 뒤 고친다.

## 작업 순서

### 0. 준비
- [ ] `main`에서 전용 worktree와 브랜치를 만든다.
- [ ] 기준선 측정: `make rust rust-features rust-audit`, `bash scripts/ci/verify-tools.sh scan`. serde 1.0.229 배포 철회로 audit가 실패할 것으로 예상된다.

### 1. 포크 반영 (다른 단계 모두의 선행 조건)
- [ ] `5d7afc0`을 `cherry-pick -n`으로 가져오고, 위의 제외 항목을 되돌린다. `Cargo.lock`은 버전을 0.1.1로 되돌린 상태에 맞추고, serde 계열 세 패키지의 1.0.230 상향만 남긴다. 그렇지 않으면 `--locked` 게이트가 실패한다.
- [ ] 파일 단위로 diff를 검토한다. 특히 웹훅 통합 마감(`webhook.rs`), sequence 갭 처리(`machine.rs:387-396`), 체크포인트 초기화(`runtime.rs:302`), 시작 단계 종료 신호 취소(`runtime.rs:256`)를 본다.
- [ ] 암호 구현을 aws-lc로 통일한다. `deny.toml` `[bans]`에 `ring`을 추가한다. 현재 `ring`은 `Cargo.lock`에 선택적 의존성(`quinn-proto`, `rustls-webpki`)으로만 있다. `cargo tree --target all -i ring --all-features` 결과가 비어 있어 실제로 빌드되지는 않는다. ban을 추가하면 앞으로 ring이 들어올 때 `cargo deny`가 막는다.
- [ ] `--no-default-features --features webhook` 빌드가 rustls aws-lc로 통과하는지 확인한다. `Makefile` `rust-features`에 이미 들어 있다.
- [ ] 게이트 전체를 통과시킨다.

### 2. 포크가 만들었을 수 있는 회귀 (의심 단계, 우선)
- [ ] **미들웨어 `after` 처리** (`dispatcher.rs:205-215`):
  - 의심되는 문제: `after` 훅이 남은 예산만 받는다. 그래서 핸들러가 시간 제한까지 다 쓰면 `after`가 건너뛰어질 수 있다. 먼저 테스트로 재현해 확인한다.
  - 함께 고칠 v0.1.1 결함: `before`가 실행되지 않은 미들웨어에도 `after`가 실행된다.
  - 수정 방향: `before`를 실행한 미들웨어만 역순으로 `after`를 실행하고, 시간 제한 안내 응답처럼 별도의 유한 예산을 준다.

### 3. 이벤트 유실과 체크포인트 (normal)
- [ ] **`Backpressure`가 이벤트를 버리는 문제** (`runtime.rs:387`, `497-499`):
  - 하트비트 때문에 게이트웨이 읽기를 멈출 수는 없다.
  - 대기 슬롯 1개를 유한 대기열(기본값 `queue_capacity`)로 바꾸고, 이 대기열이 넘칠 때만 `record_overload`를 호출한다.
- [ ] **PerRoom과 Concurrent에서 처리 전 이벤트가 체크포인트에 기록되는 문제** (`dispatcher.rs:390-391`, `submit_concurrent`):
  - 권장: 런타임이 핸들러 완료 시점에 체크포인트를 기록하도록 `EventSink` 계약에 완료 통지를 추가한다.
  - 대안: 체크포인트가 메모리 큐 인계까지만 보장한다고 문서에 명시한다.
  - 계약 결정이 필요하다(아래 승인 항목).
- [ ] **Sequential 정책의 게이트웨이 경로 panic 격리** (`dispatcher.rs:447-454`):
  - `execute`를 spawn한 task에서 실행하고, permit을 쥔 채 그 task를 기다린다.
  - task가 `JoinError`로 끝나면 `HandlerFailed`로 바꾼다.

### 4. 게이트웨이 연결 수명
- [ ] **하트비트 판정 순서** (`driver.rs:305-309`): `biased;`를 추가하고 `ws.next()`를 첫 분기에 둔다. 이미 도착한 ACK가 있을 때 tick이 이기는 경우를 테스트로 재현한다.
- [ ] **`acknowledge_sequence`의 세션 확인** (`machine.rs:165-169`): 세션 id나 세대를 함께 받아, 현재 세션과 다르면 무시한다. 공개 API를 깨는 변경이다(아래 승인 항목).
- [ ] **RESUME 실패 처리** (`machine.rs:248-263`):
  - 4003/4004로 거절되면 영구 종료하는 문제, Resuming 중 연결이 끊기면 세션을 버리는 문제, 런타임의 `SessionStore::clear()` 호출 누락을 함께 다룬다.
  - `SessionStore::clear()`는 trait에 정의되어 있지만(`session.rs:41`) 런타임에서 호출하는 곳이 없다.
  - 선행 조건: 실제 봇으로 RESUME 실패가 어떤 신호로 오는지 확인한다(`docs/design.md:258`). 확인 전에는 재시도 횟수 같은 폴백을 넣지 않는다.
- [ ] **종료 코드 분류 중복**: `handshake_close_error`가 `classify_fatal_close`를 재사용하게 한다.

### 5. 프레임워크와 모델 (nit)
- [ ] 응답 토큰 TTL로 정해진 처리 예산에서 오류 응답 전송 여유만큼 뺀다(`dispatcher.rs:234-238`).
- [ ] 빈 따옴표 인자를 보존한다(`command.rs:96-131`).
- [ ] 명령 이름에 공백이나 파서 접두사가 있으면 등록을 거부한다(`router.rs:102-112`, `Bot::validate`).
- [ ] webhook bridge에서 Dispatcher drain과 shutdown을 할 수 있게 한다(`bot.rs:363-385`).
- [ ] Dispatcher 생성 코드 세 곳을 helper 하나로 합친다(`bot.rs`).
- [ ] `with_extra_field`에서 `mentions` 키를 예약어로 거부한다(`message.rs:385-389`). 먼저 `SkillResponse::validate`가 이 경우를 잡는지 확인한다.

### 6. CI와 도구
- 이 저장소에서 고칠 것:
  - [ ] `scripts/ci/pre-push-gate.sh`: `BASE_SHA`가 비었거나, 0으로 채워졌거나, 커밋이 아니면 전체 게이트를 실행한다.
  - [ ] `.github/workflows/ci.yml`: `git diff --no-renames`로 바꾼다.
  - [ ] 문서만 바뀐 변경을 판정하는 규칙을 스크립트 하나로 모아 CI와 pre-push가 함께 쓴다.
  - [ ] `scripts/ci/cargo-clippy-gate.py`: 0이 아닌 코드로 끝나도 `rendered` 진단을 출력한다.
  - [ ] `scripts/ci/verify-tools.sh`: `fetch_verified`에 `--max-time`, `--connect-timeout`, `--proto =https`를 추가하고, `lexical-no-comments.py`를 `-I`로 실행한다. 같은 문제가 iris-stack 원본에도 있다면 따로 알린다.
  - [ ] `.ast-grep`에서 이 저장소에 없는 언어(Go, Kotlin, Java, JS, TS)의 규칙을 뺀다(`no-real-sleep-in-go-tests.yml` 포함).

## 검증

- 단계마다 실행: `make rust rust-features`, `bash scripts/ci/verify-tools.sh scan`.
- 마지막에 실행: `make rust-audit`(네트워크 필요), `cargo check --workspace --examples --locked`.
- 결함마다 수정 전에 실패하는 테스트를 추가한다. 가상 시계(`FixedClock`, `tokio::time::pause`)와 `kakaotalk-bot-test`의 `TestGatewayServer`를 활용한다.
- RESUME 실패 신호는 실제 봇으로만 확인할 수 있다. 확인 전까지 해당 항목은 미완료로 둔다.

## 승인과 미해결 질문

- 결정됨: 포크를 반영하고 `NOTICE` 귀속 문구를 유지한다(포크 작성자는 타인).
- 결정됨: 암호 구현은 rustls aws-lc로 통일한다. SHA-256은 포크 방식을 유지하고, `ring`은 ban한다.
- [ ] `acknowledge_sequence` 시그니처 변경(공개 API를 깨는 변경).
- [ ] PerRoom 체크포인트 계약: 핸들러 완료 시점에 기록할지, 문서에 명시할지 정한다.
