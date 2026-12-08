# 고수준 카카오톡 봇 SDK 설계 제안

- 상태: 구현 완료 (SDK 5개 크레이트 로컬·오프라인 검증 완료, 실서버 검증 및 홀로봇 이식은 승인 후 진행)
- 대상: `kakaotalk-bot-rs`의 독립적인 범용 SDK
- 첫 실서비스 통합 대상: [hololive-bot](https://github.com/park285/hololive-bot)
- 기반 계약: [기존 저수준 SDK 설계](design.md)
- 구현 문서: [아키텍처](architecture.md), [임베디드 가이드](embedded-guide.md), [프레임워크 가이드](framework-guide.md), [테스트 가이드](testing-guide.md)

이 문서는 고수준 SDK 계층 도입 당시 작성한 초기 설계 제안(RFC)이다. 실제 구현된 공개 API와 사용법은 [아키텍처](architecture.md), [임베디드 가이드](embedded-guide.md), [프레임워크 가이드](framework-guide.md), [테스트 가이드](testing-guide.md)를 기준으로 한다. 공식 API의 실제 서버 동작은 기존 설계 문서에 명시한 검증 대상과 구분하며, 크레이트 공개(`crates.io`) 및 실서비스 운영 전환은 별도 승인 후 진행한다.

## 1. 목표와 비목표

목표는 카카오톡 공식 봇 API를 사용하는 범용 Rust SDK를 개발하고 독립적으로 릴리스한 뒤, 홀로봇을 첫 실서비스 소비자로 이식하는 것이다. SDK는 홀로봇의 존재, Iris, 방송 도메인, 데이터베이스 및 배포 환경을 몰라야 한다. 홀로봇은 공개 SDK 계약만 사용한다.

- 처음 봇을 만드는 개발자는 인증, 연결, 라우팅 및 응답 처리를 직접 작성하지 않아도 된다.
- 기존 서비스를 개발하는 사용자는 자체 HTTP 서버, 저장소, 디스패처, 발송 원장 및 종료 정책을 유지할 수 있다.
- 저수준 API의 단일 요청, 오류 분류, 토큰 소유권 및 feature 조합 계약을 약화하지 않는다.
- 고수준 API는 저수준 기능의 escape hatch를 제공하되, 동일 발송을 두 계층에서 동시에 소유하지 않는다.
- 서버가 제공하지 않는 전달 보장, 메시지 기능, 방 목록 및 상태 조회를 SDK가 제공하는 것처럼 추상화하지 않는다.

SDK의 필수 범위에는 특정 DB, 영속 outbox, 이미지 호스팅, 일간 공유 쿼터 저장소, Iris 연동, 자동 재발송, 채팅방 매핑이 들어가지 않는다. 선택적인 저장소 인터페이스나 메모리 기본 구현은 고수준 계층에서 명시적으로 제공할 수 있다. 범용 미들웨어, 명령어, 테스트 도구 등은 홀로봇 사용 여부와 관계없이 가치가 있으면 구현한다.

## 2. 계층 및 패키지 구성

```text
Application (Hololive Bot / 다른 봇)
       |                      |
       v                      v
Framework (선언적 API)        Embedded Runtime API
       |                      |
       +----------+-----------+
                  v
Runtime (ingress / egress / lifecycle)
                  |
                  v
kakaotalk-bot (기존 model / wire / event / client / webhook / gateway)
                  |
                  v
KakaoTalk Official Bot API
```

| 패키지 후보 | 책임 |
| --- | --- |
| `kakaotalk-bot` | 기존 프로토콜, 타입, 네트워크 I/O 및 오류 분류 |
| `kakaotalk-bot-runtime` | 수신 인계, 단일 발송, 세션, 실행 및 생명주기의 조합 가능한 기반 |
| `kakaotalk-bot-framework` | Bot builder, Router, Handler, Context, 응답 변환 및 선택적 실행 정책 |
| `kakaotalk-bot-macros` | 선택적인 derive/proc macro |
| `kakaotalk-bot-test` | 공개 계약을 대상으로 한 mock, fixture 및 테스트 harness |

패키지 이름과 분리 시점은 제안이다. 처음에는 runtime을 독립 모듈/크레이트로 검증한 뒤 framework를 추가한다. macros와 test는 공개 계약과 별도 릴리스 필요성이 확인될 때 분리한다. 저수준 크레이트에서 상위 계층으로의 의존은 금지한다.

기존 workspace의 edition, MSRV, lint 정책, unsafe 금지, 선택적 feature 및 공개 타입 경로 관례를 유지한다. 저수준 SDK에 새 로깅 의존성이나 범용 HTTP transport trait을 강제하지 않는다. runtime의 테스트 seam은 프로토콜보다 상위의 이벤트 인계 및 발송 경계에 둔다. Tower 등의 외부 의존성은 API와 비용을 검토하고 승인한 후 도입한다.

## 3. 개발자 경험

다음 코드는 목표 API를 설명하는 의사 코드이며, 현재 컴파일 가능한 API 또는 확정된 시그니처가 아니다.

### 3.1 저수준 사용

기존 `Client`, `Gateway::next()`, 웹훅 Handler와 모델을 그대로 사용한다.

### 3.2 Embedded Runtime

```rust,ignore
let runtime = BotRuntime::builder()
    .token(token)
    .event_sink(inbox)
    .session_store(sessions)
    .build()?;

let sender = runtime.sender();
runtime.run_until(shutdown).await?;
```

호출자는 이벤트 인계 대상과 저장소, 실행 주체, 처리 기한을 선택한다. sender는 runtime과 독립적으로 명령어 응답 원장이나 알림 작업에서 사용할 수 있어야 한다. runtime이 별도 HTTP 서버 또는 DB를 강제로 생성하지 않는다.

### 3.3 Standalone Framework

```rust,ignore
use kakaotalk_bot_framework::prelude::*;

#[tokio::main]
async fn main() -> Result<()> {
    Bot::from_env()?
        .command("핑", ping)
        .on_chat_join(welcome)
        .run()
        .await
}

async fn ping() -> &'static str {
    "퐁!"
}
```

기본 설정과 메모리 기반 실행은 소규모 봇의 편의를 위한 것이다. 내구성 또는 무손실 처리의 보장으로 설명하지 않는다. 외부 런타임을 사용하는 개발자는 standalone 실행기를 설치하지 않고도 runtime과 메시지 builder를 사용할 수 있다.

## 4. Runtime 계약

### 4.1 수신과 이벤트 인계

- Gateway와 Webhook은 기존 `Dispatch` 모델을 재사용한다. 상위 envelope에는 필요한 경우 수신 경로, 수신 시각, 봇 인스턴스 식별자 및 세션 메타데이터를 보존한다.
- lifecycle 신호(연결 종료, 복구, 세션 초기화, 알 수 없는 프레임)는 일반 명령어와 구분한다. 알 수 없는 이벤트 및 원본 종류를 손실시키지 않는다.
- Gateway와 Webhook은 봇별 설정에 따라 배타적으로 선택한다(공식 계약상 웹훅 URL 등록 봇은 Gateway 사용 불가).
- `EventSink`의 인계 결과는 최소한 Accepted, AlreadyAccepted, Rejected/Failed를 구별한다. durable sink의 Accepted는 해당 저장소의 commit 완료를 의미한다. 메모리 sink에는 동일한 내구성을 주장하지 않는다.
- 웹훅은 기존 인증·크기 제한을 보존하고 전체 1초 응답 예산 내에서 인계한다. 기본 admission 제한 800ms와 호출자의 더 짧은 deadline을 고려한다. commit 여부가 불명확한 timeout에는 성공을 단정하지 않는다. 동일 이벤트의 재수신 처리 방식은 sink의 계약으로 정의한다. 카카오의 재전송 보장은 실서버 검증 전 가정하지 않는다.
- 이벤트 중복 제거는 sink/application의 책임이다. MESSAGE_CREATE의 id, 세션별 sequence 및 기타 이벤트의 식별 가능 여부를 분리한다. 모든 이벤트에 전역 고유 키가 있다고 가정하지 않는다.

### 4.2 Gateway 진행 및 세션

기존 `Gateway::next()`는 pull 기반이고 그 호출에서 하트비트와 재연결을 진행한다. 상위 runtime의 핸들러 또는 느린 저장 작업이 이를 무기한 막아서는 안 된다.

- 전담 수신 루프, 유한 큐, 제한된 인계 작업으로 네트워크 진행과 처리 지연을 분리한다.
- 큐 포화 및 sink 실패는 명시적인 신호와 정책을 가진다. 조용한 drop, 무한 메모리 증가, 무기한 대기 모두 금지한다. 운영자는 손실 가능성 및 장애를 관측할 수 있어야 한다.
- 읽은 sequence와 durable admission이 끝난 checkpoint를 구분한다. 영속 checkpoint는 성공적으로 인계된 연속 구간을 넘어 전진하면 안 된다. 세션 변경은 별도 세대에서 다룬다.
- `SessionStore`는 선택적 인터페이스다. 세션 정보의 보관, 삭제 및 원자적 갱신 계약을 정의한다. 봇당 연결 1개 및 다중 프로세스 소유권은 별개이며, 분산 배포의 연결 소유권은 호출자가 관리한다.
- 기존 Gateway가 자동 RESUME에서 수신 sequence를 사용하는 경우, 인계 전 장애에서 손실 없는 resume를 보장하지 않는다. admission checkpoint에 기반한 복구가 필요하면 저수준 API의 명시적 checkpoint/driver 제어 확장을 별도 검토한다.
- 서버의 최근 100개 이벤트 보관 범위 및 미검증된 RESUME 동작 때문에 무손실, 전역 순서, exactly-once를 약속하지 않는다.

### 4.3 실행 및 종료

standalone dispatcher는 유한 큐, 최대 동시성, 핸들러 제한 시간, 명시적인 과부하 정책을 제공한다. 기본 후보는 방별 순차 처리와 방 사이 병렬 처리다. Sequential/PerRoom/Concurrent 등 실제로 지원하는 정책을 명시한다. 큐가 비어 있는 방의 자원을 회수하고 대기열과 공정성을 제한한다. 방별 순서는 해당 dispatcher 내 실행 순서만 보장하며 DB 트랜잭션의 일관성을 대신하지 않는다.

embedded 모드에서는 호출자가 dispatcher를 소유할 수 있어야 한다. SDK의 종료는 ingress 중단, 인계 작업의 제한된 drain, 소유한 태스크 join/abort 및 결과 보고를 구분한다. 공유 자원은 소유자만 닫는다. cancellation은 이미 시작된 네트워크 요청 또는 DB 변경을 되돌리지 않는다.

## 5. 응답 및 발송 계약

### 5.1 Message builder와 응답 방식

기존 `SkillResponse`와 말풍선 모델을 단일 정본으로 사용한다. 텍스트, 이미지 URL, 카드, 버튼, 멘션 등을 조합하는 builder와 `IntoResponse`를 제공하되 기존 제한을 유지한다. 글자 수 단위는 확인되기 전 임의로 강제하지 않는다. 채널채팅/그룹채팅 및 기능별 지원 여부는 실제 API 계약에 맞춘다.

기본 핸들러는 응답을 반환하고 framework가 이를 발송한다. 명시적 `Responder`는 고급 사용을 위한 일회성 권한이다. 반환 응답과 직접 응답이 같은 토큰을 중복 소비하지 않도록 한다. 능동적 `send_message`는 callback과 다른 명시적 작업이다.

### 5.2 콜백 권한

- 기존 move-only `CallbackToken`을 유지한다. 읽기 전용 Context는 복제할 수 있어도 응답 권한을 복제하지 않는다.
- 수신 시각과 만료 시각을 보존하고, queue 및 handler 처리 예산은 남은 콜백 수명 안에서 제한한다. 저장 후 복원할 때 새 수신 시각으로 만료를 연장하지 않는다.
- 토큰이 없거나 만료된 경우와 발송 결과 불명은 서로 다른 오류다. 능동 메시지 전송으로 자동 대체하지 않는다.
- Available → InFlight → Consumed / NotSent / Unknown 등 상태를 명시한다. 재사용 허용 여부는 발송 결과와 실제 서버 계약을 근거로 판단한다. `-881`은 만료 또는 사용됨이라는 분류이며 기존 발송 성공의 증거가 아니다.
- 토큰, 세션 식별자 등 민감 정보의 Debug/로그 노출을 방지한다. 영속 저장을 선택한 경우 접근 통제, 보호된 저장 및 삭제 정책은 저장소 소유자의 계약이다.

### 5.3 단일 요청 및 결과

| 저수준 결과 | 상위 계층 의미 |
| --- | --- |
| `SendReceipt` | total/sent/failed 보존. 전부 성공, 부분 성공, 전부 실패를 구분 |
| `ApiError::NotSent` | 요청이 전송되지 않았다는 분류. 호출자가 재시도 여부 결정 |
| `ApiError::Rejected` | 서버 거절 및 원본 code/extras 보존. 거절이 무부수효과라는 가정에 의존하지 않음 |
| `ApiError::OutcomeUnknown` | 전달 여부 불명. 자동 재전송하지 않음 |

sender는 한 논리 시도에 HTTP 요청을 한 번만 수행한다(외부 HTTP 클라이언트 주입 시 기존 계약의 조건 적용). 요청 시작 후 timeout/cancel/crash는 미전송 증거가 없으면 불명 상태로 보수적으로 처리한다. 부분 성공에서 개별 말풍선의 성공 위치가 알려지지 않는다면 추정 재전송하지 않는다. SDK는 전달 정산 결과를 반환하며 durable 원장의 상태 변경, 재시도, 격리 및 수동 정산은 호출자가 소유한다.

### 5.4 쿼터와 미디어

SDK는 문서화된 제한, quota 오류와 선택적인 로컬 제한 인터페이스를 제공할 수 있다. 일간 쿼터 계산 단위 및 증설 가능성은 공식 봇 검증 대상이다. 프로세스 간 공유 예산은 외부 정책이다.

이미지 모델은 URL을 받는다. 원본 바이트 저장, 이미지 URL 제공, 만료 및 삭제는 호출자가 관리한다. 범용 미디어 게시 인터페이스는 실제 소비자 요구가 있을 때 별도 검토한다. 직접 업로드, 앨범 및 파일 전송을 미지원 상태에서 모방하지 않는다.

## 6. Framework 계약

- Bot builder: 인증/수신 방식/상태/라우터/실행 정책을 조립하고 오류를 조기에 검증한다.
- Router: 명령어, 이벤트별 핸들러, fallback, route merge를 제공한다. 매칭 우선순위, 중복 등록, 일반 메시지 핸들러와의 관계를 명시한다.
- Command parser: 발화 내용과 인자를 분리하고 오류를 구조화한다. 카카오에 등록된 명령어 동기화는 명시적 작업이며 기동 시 원격 설정을 무조건 덮어쓰지 않는다.
- Context/Extractor: 원본 이벤트, 사용자/방, 읽기 전용 상태, 인자, 응답 권한을 구분한다. 소비형 extractor는 일반 참조형과 구별한다.
- Middleware: 실행 전후의 권한 검사, rate limit, timeout, 관측을 조합한다. 에러 또는 timeout에 대한 응답은 응답 권한이 남아 있고 발송 불명 상태가 아닐 때만 명시적 정책으로 보낸다.
- Dialogue/StateStore: 선택적 대화 상태 기능이다. 기본 메모리 구현과 외부 저장소 인터페이스를 구별한다. 봇/방/사용자 범위, 동시성 및 저장 실패 의미를 정의한다.
- Rust 공개 trait은 async future의 Send 제약 및 dyn 호환성을 명시한다. 정적 조합을 기본으로 검토하고 실제 런타임 다형성이 필요한 경계에만 boxed future/enum 등을 사용한다.
- 매크로와 편의 API는 일반 함수/빌더 기반 API를 감싸는 역할로 제한한다.

Axum의 Router/Extractor/IntoResponse, Tower의 Service/Layer, Teloxide의 Dispatcher/Dialogue, Serenity/Poise의 이벤트 및 명령어 설계를 참고할 수 있다. 특정 라이브러리의 API 복제 또는 의존성 추가를 확정하는 것은 아니다.

## 7. 검증 및 릴리스 수용 기준

| 영역 | 최소 검증 |
| --- | --- |
| 저수준 회귀 | 기존 fixture, 로컬 HTTP/WS 및 feature 조합 테스트 유지 |
| Ingress | 인증, deadline, durable commit 전후 장애, 중복, 큐 포화 및 unknown 이벤트 |
| Gateway | 느린 sink/handler와 하트비트 병행, reconnect, checkpoint gap, 세션 초기화 및 shutdown |
| Egress | 단일 요청, 부분 성공, NotSent/Rejected/Unknown, timeout/cancel 및 콜백 중복 사용 방지 |
| Framework | 명령어 파싱/충돌, routing 순서, extractor, 응답 권한, 미들웨어 실패 |
| 실행 | 방별 순서, 전체 동시성 제한, 과부하, 태스크 정리, 외부 런타임 조립 |
| 공개 API | 컴파일되는 standalone/embedded 예제, mock 기반 테스트, 의존성/feature matrix |
| 실서버 | 제휴 승인 후 인증, callback, 능동 발송, quota, image URL, resume 및 webhook 실패 동작 |

테스트 seam은 실제 카카오에 연결하지 않고 event fixture 및 발송 결과를 주입할 수 있도록 한다. 로컬 mock 테스트는 실제 카카오 호환성 검증을 대신하지 않는다. SDK 문서는 현재 기능과 미검증 동작을 분리한다. 릴리스 전 기존 workspace 품질 게이트, 린트, audit 및 feature matrix를 통과하도록 한다.

## 8. 홀로봇 통합 계획 (SDK 독립 릴리스 이후)

이 절은 소비자 통합의 예시이며 SDK의 필수 도메인 요구사항이 아니다. 변경은 `hololive-bot` 저장소에서 별도로 검토한다.

현재 홀로봇은 [README](https://github.com/park285/hololive-bot/blob/main/README.md), [SERVICE_OWNERSHIP](https://github.com/park285/hololive-bot/blob/main/docs/current/SERVICE_OWNERSHIP.md), [CONTRACT_MAP](https://github.com/park285/hololive-bot/blob/main/docs/current/CONTRACT_MAP.md)에 따라 bot/admin/YouTube plane, alarm-worker, collector를 운영한다. 확인한 코드에서 bot plane의 inbox/command/reply 원장은 SQLite, proactive alarm 및 YouTube 발송 원장은 PostgreSQL이며 Valkey는 wakeup 등에 사용한다. 기존 원장을 SDK로 옮기지 않는다.

```text
hololive-api (bot plane) / alarm-worker
       |
       v
Hololive messaging ports (identity / ingress / egress / settlement)
       |
       +-- Iris adapter --> iris-client-rs
       |
       +-- Official adapter --> kakaotalk-bot-runtime
                                --> kakaotalk-bot
```

- 먼저 기존 Iris 의존을 어댑터 경계로 이동하고 기존 동작의 회귀 테스트를 확보한다. 기존 명령어 파싱 및 실행은 보존한다. framework로 재작성하는 것이 이식의 필수 조건은 아니다.
- official ingress는 기존 durable inbox에 연결한다. 공급자/봇 인스턴스/이벤트 정체성을 구분하고 기존 Iris의 긴 admission 예산을 공식 웹훅에 그대로 쓰지 않는다.
- official egress는 기존 reply outbox 및 alarm-worker의 delivery 원장에 연결한다. Iris의 accepted/request id/status poll과 공식 API의 즉시 receipt/부분 성공/불명 상태를 각각 모델링한다. Iris 상태 조회를 공식 API의 가짜 상태 조회로 구현하지 않는다.
- 내부 방 식별자와 외부 식별자(`chat_id`, `BotGroupKey`) 및 사용자 권한을 분리한다. 공식 봇의 방 입장 관측 또는 명시적으로 검증된 관리자 매핑을 사용하며 이름만으로 자동 연결하지 않는다. 실제 스키마와 마이그레이션은 홀로봇에서 검토한다.
- 선택한 provider, bot instance, 목적지, 발송 내용 및 시도 정체성은 원장에 고정한다. 발송이 시작된 뒤 설정 변경으로 공급자가 바뀌지 않는다. 결과 불명 뒤 Iris로 자동 failover하지 않는다.
- 기존 알림 도메인 payload와 `hololive-render`를 재사용하고 공급자별 표현을 분리한다. 일정표 앨범/파일/리치 텍스트, 방 목록, 관리 UI 및 권한 확인은 지원 차이에 맞춰 별도 전환 기준을 정한다.
- 능동 메시지 쿼터는 `hololive-api`와 `alarm-worker`가 공유하는 운영 정책으로 관리한다. 공식 API에 의존하는 기능은 실제 승인 봇의 계약 검증 후 활성화한다.
- SDK는 버전으로 릴리스하고 홀로봇은 Cargo.lock과 --locked 빌드 정책으로 고정한다. 형제 저장소 path dependency를 운영에 강제하지 않는다.
- 테스트 방 단위로 점진적 전환하고 이전 발송 원장의 drain/정산, 라우팅 전환과 롤백을 명시한다. 동일 이벤트의 양쪽 발송 및 권한의 잘못된 승계를 방지한다.

Iris를 완전히 제거할지, 두 공급자를 장기간 병행할지는 공식 API 기능과 운영 수용 결과를 보고 별도로 결정한다.

## 9. 구현 순서 및 완료 기준

| 단계 | 산출물 및 완료 기준 |
| --- | --- |
| 1. 저수준 안정화 | 기존 공개 계약 회귀 검증, 실서버 미검증 목록 유지 |
| 2. Runtime | 조합 가능한 ingress/sender, deadline, 세션/종료 및 mock; embedded 예제 작동 |
| 3. Framework | standalone Bot/Router/Handler/Context/IntoResponse 및 제한된 dispatcher |
| 4. 개발 편의 | 메시지 builder, extractor, 선택적 middleware/명령어 도구, 테스트 harness; 매크로/대화 기능은 필요성에 따라 |
| 5. 독립 릴리스 | 공개 API/feature/오류 계약 문서, 품질 게이트, SemVer 및 버전 고정 |
| 6. 홀로봇 이식 | 별도 소비자 PR에서 Iris 경계 추출 및 공식 adapter, 영속성/정산/권한 검증 |
| 7. 운영 수용 | 실제 공식 API 검증, 테스트 방 점진 전환, 운영 문제의 범용 개선 환류 |

SDK의 완료 기준을 홀로봇 도메인 기능의 완전한 이식과 동일시하지 않는다. 실제 봇 승인이 없는 상태에서도 offline 구현과 테스트, 독립 API 설계는 진행할 수 있으나 운영 준비 완료를 선언하지 않는다.

## 10. 후속 결정 사항

- 초기 runtime 크레이트 분리 여부, 최종 패키지 명칭 및 공개 API 시그니처
- Gateway의 수신 sequence와 durable admission checkpoint를 연결할 수 있는 제어 지점
- bounded queue 과부하/복구 정책, non-message 이벤트 중복 판정 및 clock/deadline API
- 응답 권한을 취소 안전하게 소비하는 공개 인터페이스와 부분 성공 정책
- Tower/매크로/미디어/상태 저장 인터페이스의 도입 범위 및 의존성 승인
- 실제 카카오 봇 승인 후 기존 design.md의 가정 검증 및 운영 전환 기준

위 결정은 구현 PR에서 테스트 및 공개 계약과 함께 확정한다. 이 RFC는 기존 저수준 설계의 변경을 자동 승인하지 않는다.
