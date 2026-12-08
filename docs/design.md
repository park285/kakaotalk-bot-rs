# kakaotalk-bot-rs 설계 결정

카카오톡 봇 API용 범용 Rust SDK의 설계 결정을 기록합니다. 2026-12-08 기준이며 구현은 이 문서를 따릅니다. 문서에서 확인한 사실, SDK가 정한 선택, 확인하지 못한 가정을 구분해 적습니다.

## 목표와 제약

- 카카오톡 봇 API의 발송(REST)과 수신(웹훅, 게이트웨이)을 모두 감싸는 범용 SDK입니다. 특정 봇 서비스에 묶이지 않습니다.
- 봇이 제휴 심사 중이라 실제 호출로 검증할 수 없습니다. 그래서 공식 문서의 예제만으로 오프라인 검증이 되는 구조를 우선합니다.
- 독립 저장소 `kakaotalk-bot-rs`에 둡니다. 패키지 이름은 `kakaotalk-bot`, 라이브러리 이름은 `kakaotalk_bot`입니다. 2026-12-08 기준 crates.io에 `kakaotalk-bot`은 없습니다.
- 로컬 구현을 먼저 합니다. GitHub 저장소 생성, iris-stack 서브모듈 등록, crates.io 배포는 구현 뒤에 합니다.
- iris-stack 관례를 따릅니다. edition 2024, rust-version 1.100.1, iris-client-rs와 같은 workspace lint 정책, `unsafe_code = "forbid"`입니다. 공개 crate에서 rust-version은 계약이므로 그보다 낮은 툴체인은 지원하지 않습니다.
- 주석과 doc 주석을 쓰지 않습니다. README와 `examples/`가 API 문서 역할을 합니다.

## 결정

### 1. 계층과 기능 플래그

I/O가 없는 순수 계층을 항상 제공하고, I/O 계층은 기능 플래그로 얹습니다.

| 모듈 | 기능 플래그 | 내용 | 의존성 |
|---|---|---|---|
| `model` | 항상 | `SkillResponse`, 말풍선 8종, 버튼, 퀵리플라이, 멘션, 식별자와 토큰 타입 | serde, zeroize |
| `wire` | 항상 | `http::Request<Bytes>` 생성, 상태 코드와 본문 해석 | http, bytes, serde_json, thiserror |
| `event` | 항상 | 웹훅과 게이트웨이가 함께 쓰는 `Dispatch`와 `Event` 해석 | serde_json |
| `client` | `client` | `reqwest::Client`로 REST 호출 | reqwest |
| `webhook` | `webhook` | 프레임워크에 묶이지 않는 웹훅 핸들러 | http-body, http-body-util, subtle, tokio |
| `gateway` | `gateway` | 웹소켓 접속, 하트비트, 재연결 | tokio, tokio-tungstenite, futures-util |
| 없음 | `rustls` | reqwest와 웹소켓 crate의 TLS 기능을 함께 켬 | 위 crate의 TLS 기능 |

- 기본 기능은 `client`, `webhook`, `gateway`, `rustls` 전부입니다. `cargo add kakaotalk-bot`만으로 TLS까지 포함해 동작하는 봇이 되는 것이 목표입니다.
- REST 쪽은 확인했습니다. reqwest 0.13.5의 `rustls` 기능은 aws-lc-rs 암호 공급자와 플랫폼 인증서 검증기를 함께 켜므로 애플리케이션이 따로 설정할 것이 없습니다.
- 게이트웨이 쪽은 확인하지 못했습니다. tokio-tungstenite 0.30.0의 TLS 기능은 `rustls-tls-native-roots`와 `rustls-tls-webpki-roots`입니다. 암호 공급자를 애플리케이션이 설치해야 하는지, 루트 인증서를 REST와 같은 출처로 맞출 수 있는지는 구현할 때 빌드로 확정합니다.
- TLS 설정을 직접 소유하는 사용자는 기본 기능을 끄고 `reqwest::Client`와 웹소켓 커넥터를 넘깁니다.
- transport trait은 두지 않습니다. 구현체가 하나뿐이고, 다른 HTTP 스택을 쓰는 사용자는 공개된 `wire` 계층을 직접 쓰면 됩니다.
- 기능 플래그는 더하기만 합니다. 어떤 조합으로 켜도 컴파일되고, 켠다고 기존 동작이 바뀌지 않습니다.
- 공개 항목은 경로 하나로만 내보내고, 주요 타입은 crate 루트에서 개별 re-export합니다.
- 로깅 의존성은 두지 않습니다. 상태 변화와 실패는 모두 반환값으로 드러냅니다. 발송은 결과와 오류, 게이트웨이는 `Signal`, 웹훅은 응답과 함께 돌려주는 `Outcome`이 그 통로입니다.

### 2. 발송 결과 모델

SDK는 호출 한 번에 HTTP 요청을 한 번만 보내고 스스로 재시도하지 않습니다. 메시지 전송 API에는 중복 방지 키가 없어, 결과를 모르는 상태에서 다시 보내면 같은 메시지가 두 번 갈 수 있기 때문입니다.

- SDK가 직접 만든 HTTP 클라이언트는 리다이렉트 추적과 reqwest 내장 재시도를 끕니다. reqwest 0.13.5의 기본값은 리다이렉트를 10번까지 따라가고, 프로토콜 수준 거절(NACK)을 요청당 2번까지 다시 보내는 것입니다.
- 호출자가 넘긴 클라이언트는 그 설정대로 동작합니다. 한 번만 보낸다는 보장은 호출자가 두 기능을 꺼 두었을 때만 성립하고, README에 이 조건을 적습니다.

| 결과 | 조건 | 뜻 |
|---|---|---|
| `Ok(SendReceipt)` | HTTP 200이고 세 개의 수치가 해석됨 | `total`, `sent`, `failed`를 돌려줍니다. 말풍선 일부만 실패할 수 있어 `#[must_use]`로 둡니다. |
| `NotSent` | reqwest 오류가 `is_builder()` 또는 `is_connect()` | 요청이 나가지 않았습니다. 다시 보내도 중복되지 않습니다. |
| `Rejected` | 정수 `code`가 든 에러 본문 | 카카오가 거절했습니다. 원본 `code`, `msg`, `extras`를 보존합니다. |
| `OutcomeUnknown` | 그 밖의 전부 | 연결 뒤의 타임아웃이나 끊김, 해석할 수 없는 본문, `code` 없는 오류 응답입니다. 전달 여부를 알 수 없습니다. |

`Rejected`는 알려진 코드를 `#[non_exhaustive]` 분류 enum으로도 제공합니다. 모르는 코드는 `Unclassified`로 두고 원본 값을 유지합니다.

| 코드 | 분류 | 출처의 설명 |
|---|---|---|
| `-1` | `Internal` | 봇 메타 서버 내부 오류, 잠시 후 재시도 |
| `-2` | `InvalidRequest` | 도움말·명령어 요청 본문 형식 오류 |
| `-10` | `QuotaExceeded` | 공통 에러: 허용된 요청 횟수 초과 |
| `-401` | `Unauthorized` | 공통 에러: 유효하지 않은 앱 키 |
| `-870`, `-871`, `-872` | `ApiFailure` | 메시지·도움말·명령어 API 오류, 상세는 `extras` |
| `-873` | `InvalidBot` | 유효하지 않은 봇 |
| `-874` | `TooManyCommands` | 명령어 30개 초과 |
| `-875` | `DuplicateCommand` | 중복된 명령어 |
| `-876` | `InvalidGroupKey` | `botGroupKey`가 유효하지 않음 |
| `-877` | `NotChannelFriend` | 채널채팅에서 채널 친구가 아닌 사용자 |
| `-878` | `InvalidBubble` | 말풍선 형식 오류 |
| `-879` | `NotificationsOff` | 채팅방이 알림메시지 받기를 끔 |
| `-880` | `BotNotInRoom` | 봇이 초대되지 않은 채팅방 |
| `-881` | `CallbackTokenSpent` | 콜백 토큰이 만료되었거나 이미 사용됨 |

- 목록의 봇 에러는 모두 HTTP 400이므로 분류는 상태 코드가 아니라 `code`로 합니다.
- SDK가 직접 만든 HTTP 클라이언트의 요청 제한 시간은 10초입니다(SDK 선택값). 호출자가 넘긴 클라이언트는 그 설정을 그대로 씁니다.
- 응답 본문은 1 MiB까지만 읽습니다(SDK 선택값). 넘으면 `OutcomeUnknown`입니다.

### 3. 토큰과 식별자

- `BotToken`: zeroize 기반 자체 타입입니다. `Debug`는 값을 가리고, 값은 `expose()`로만 꺼냅니다.
- `CallbackToken`: `Clone`이 없는 move 전용 값입니다. `Client::callback(token, &response)`가 토큰을 소비하므로 성공한 토큰의 재사용은 컴파일 오류가 됩니다. 실패하면 오류에 토큰을 담아 돌려줍니다.
- `CallbackToken::restore(value, received_at)`로 저장소에서 되살릴 수 있습니다. 만료 시각(수신 후 5분)은 조회만 제공하고, 만료 여부로 호출을 막지 않습니다.
- 순수 계층은 시계를 읽지 않고 수신 시각을 인자로 받습니다. 직접 수신하는 게이트웨이와 웹훅 핸들러는 이벤트를 받은 시점의 시각을 찍어 넘깁니다.
- `BotGroupKey`, `BotUserKey`: 서로 섞이지 않도록 newtype으로 둡니다. 비어 있는 값은 생성 시 거부합니다.
- 메시지 ID는 `i64`로 받습니다. 문서 예제 값이 2^53을 넘습니다.
- 이벤트의 `timestamp`는 원문 문자열로 보존합니다. 날짜 crate 의존성을 두지 않습니다.

### 4. 메시지 모델

- 개수 제한은 타입으로 강제합니다. 말풍선 1~3개, 퀵리플라이 10개, 멘션 15명, 명령어 30개입니다.
- 버튼 액션은 enum이 필수 필드를 직접 들고 있습니다. `message`는 발화 텍스트, `webLink`는 URL, `phone`은 전화번호를 가집니다.
- 글자 수 제한은 상수로만 공개하고 거부하지 않습니다. 문서가 글자를 세는 단위를 정의하지 않습니다.
- `SimpleImage`는 URL만 받습니다. 카카오가 URL을 스크랩하는 방식이라 바이트 업로드 API는 없습니다.
- 채널채팅 전용 요소(`Carousel`, 퀵리플라이)와 그룹채팅 전용 요소(멘션, 일부 버튼 액션)를 타입으로 나누지 않습니다. 서버가 판단하고 SDK는 `Rejected`로 전달합니다.

### 5. 이벤트 모델

- `Dispatch { sequence: Option<u64>, event: Event }`입니다. 게이트웨이는 `s`를 주고 웹훅은 주지 않습니다.
- `#[non_exhaustive] enum Event`는 `MessageCreate`, `Entrance`, `ChatJoin`, `Leave`, `AdReward`, `Unrecognized { kind, data }`입니다. 모르는 이벤트 종류도 버리지 않습니다.
- `params`처럼 형식이 정해지지 않은 필드는 `serde_json::Map`으로 보존합니다.

### 6. 게이트웨이

- `Gateway::next()`를 당겨 쓰는 구조입니다. 하트비트와 재연결은 `next()` 안에서 돌고, 숨은 백그라운드 태스크나 콜백 trait은 두지 않습니다. `next()`는 취소해도 상태를 잃지 않아야 합니다.
- 프레임, 종료 코드, 타이머를 입력으로 받는 순수 상태 기계와, 그것을 웹소켓에 연결하는 드라이버로 나눕니다.
- `#[non_exhaustive] enum Signal`은 `Dispatch`, `Disconnected`, `Resumed`, `SessionReset`, `UnrecognizedFrame`입니다.
- 연결이 끊기면 재연결을 시도하기 전에 `Disconnected`를 한 번 올립니다. 그 뒤 연결이 복구되면 `Resumed`나 `SessionReset`이 옵니다. 백오프 중인 게이트웨이가 호출자에게 조용히 멈춘 것처럼 보이지 않게 하기 위함입니다.
- 이전 세션을 버리고 새로 IDENTIFY하면 `SessionReset`을 올립니다. 그 사이 이벤트가 빠졌을 수 있음을 호출자가 알아야 합니다.
- 첫 접속 실패는 `Gateway::connect()`의 오류로 돌려줍니다.
- 재연결은 문서의 표를 따릅니다.

| 상황 | 동작 |
|---|---|
| 종료 코드 `1001`, 네트워크 끊김 | RESUME을 먼저 시도하고, 실패하면 세션을 버리고 IDENTIFY |
| 종료 코드 `4009` | 세션을 버리고 IDENTIFY |
| 종료 코드 `4001`, `4003`, `4004` | 종료. `next()`가 오류를 한 번 돌려준 뒤 끝남 |

- 하트비트는 HELLO가 알려 준 주기의 90%마다 보냅니다(SDK 선택값, 문서는 "약간 짧게"). 다음 하트비트 시점까지 ACK가 없으면 연결을 끊고 재연결합니다.
- 백오프는 1초에서 시작해 두 배씩 늘리고 30초를 넘지 않습니다. 연결이 성립하면 1초로 되돌립니다.
- RESUME을 보낸 연결이 DISPATCH나 HEARTBEAT_ACK를 하나도 받지 못하고 닫히면 RESUME 실패로 봅니다(SDK 선택값).
- RESUME 뒤에는 응답을 기다리지 않고 수신 상태로 들어갑니다. READY가 오면 세션 ID를 갱신합니다.
- 봇당 연결은 하나입니다. SDK는 같은 토큰으로 연결을 두 개 열지 않습니다.
- 세션 상태(`session_id`, 마지막 `s`)를 꺼내고 넣을 수 있게 해, 프로세스를 다시 띄운 뒤에도 RESUME을 시도할 수 있습니다.

### 7. 웹훅 핸들러

- `Handler::handle(http::Request<B>)`는 `http::Response`와 `Outcome`을 함께 돌려줍니다. `http` 타입만 쓰므로 hyper나 axum에 그대로 연결됩니다. HTTP 서버는 SDK가 띄우지 않습니다.
- `#[non_exhaustive] enum Outcome`은 아래 표의 각 상황에 하나씩 대응합니다. 카카오에는 상태 코드만 가므로, 거절과 인계 실패를 애플리케이션이 기록할 수 있는 통로는 이 값뿐입니다.
- 처리 순서는 메서드와 Content-Type 확인, 커스텀 헤더 상수 시간 비교, 크기 제한을 둔 본문 읽기, 해석, 호출자의 `admit` 함수로 인계, 본문 없는 응답입니다.
- 응답 코드는 SDK 선택값입니다.

| 상황 | 응답 |
|---|---|
| 인계 성공 | `204` |
| POST가 아님 | `405` |
| Content-Type이 JSON이 아님 | `415` |
| 커스텀 헤더 불일치 | `401` |
| 본문이 크기 제한을 넘거나 해석되지 않음 | `400` |
| `admit`이 실패하거나 제한 시간을 넘김 | `503` |

- 카카오는 1초 안에 `2xx`를 요구합니다. `admit`에는 그보다 짧은 제한 시간을 겁니다. 실제 처리는 응답 뒤에 호출자가 합니다.
- 커스텀 헤더는 최대 3개이고 등록한 헤더가 모두 일치해야 통과합니다. 카카오는 헤더를 선택 사항으로 두지만, SDK에서는 `HeaderAuth::Disabled`를 명시적으로 골라야만 검증 없이 받습니다.

### 8. 검증

- 공식 문서의 예제(요청 본문, 응답 본문, 에러 본문, 이벤트 페이로드, 게이트웨이 프레임)를 `testdata/` 벡터로 만들어 직렬화와 해석을 대조합니다.
- 게이트웨이 상태 기계는 프레임과 종료 코드 시퀀스로 네트워크 없이 검증합니다. 드라이버는 로컬 웹소켓 서버와 멈춘 시계로 검증합니다.
- `client`와 웹훅 핸들러는 로컬 HTTP 서버로 검증합니다.
- `examples/`의 에코봇 두 종(게이트웨이, 웹훅)은 공개 API가 컴파일되는지 확인하는 역할도 합니다.

### 9. SDK가 하지 않는 일

라이브러리는 상태를 저장하지 않고 스스로 재전송하지 않습니다. 아래는 사용자 몫입니다.

- 일간 쿼터 예산 관리
- `botGroupKey`와 서비스 내부 방 식별자의 매핑
- 수신 이벤트의 중복 제거
- 재시도 정책과 발송 대기열
- 이미지 호스팅

## 카카오 계약 요약

2026-12-08에 확인한 공식 문서 내용입니다.

- 이해하기: https://developers.kakao.com/docs/ko/bot/common
- 설정하기: https://developers.kakao.com/docs/ko/bot/prerequisite
- REST API: https://developers.kakao.com/docs/ko/bot/rest-api
- 게이트웨이: https://developers.kakao.com/docs/ko/bot/gateway
- 웹훅: https://developers.kakao.com/docs/ko/bot/webhook
- 에러 코드: https://developers.kakao.com/docs/ko/bot/trouble-shooting
- 공통 에러 코드: https://developers.kakao.com/docs/ko/rest-api/error-code
- 튜토리얼: https://developers.kakao.com/docs/ko/bot/tutorial

### REST

모든 호출에 `Authorization: KakaoAK ${BOT_TOKEN}` 헤더를 붙입니다. 봇 인증 토큰은 봇 API만 호출할 수 있는 봇 전용 어드민 키이고, 호출할 서버의 IP를 호출 허용 IP에 등록해야 합니다.

| API | 메서드와 경로 | 쿼터 |
|---|---|---|
| 메시지 콜백 | `POST https://kapi.kakao.com/v1/bot/callback` | 초당 200건, 일 18,000,000건 |
| 메시지 전송 | `POST https://kapi.kakao.com/v1/bot/send_message` | 초당 200건, 일 1,000건 |
| 명령어 전체 조회 | `GET https://kapi.kakao.com/v1/bot/commands` | 초당 20건 |
| 명령어 전체 수정 | `POST https://kapi.kakao.com/v1/bot/commands/update` | 초당 20건 |
| 도움말 조회 | `GET https://kapi.kakao.com/v1/bot/guide` | 초당 20건 |
| 도움말 수정 | `POST https://kapi.kakao.com/v1/bot/guide/update` | 초당 20건 |

- 콜백은 `X-Bot-Callback-Token` 헤더가 더 필요합니다. 토큰은 `MESSAGE_CREATE`, `ENTRANCE`, `CHAT_JOIN`, `AD_REWARD` 이벤트의 `d.callbackToken`으로 받고, 받은 뒤 5분이 지나면 만료됩니다.
- 콜백 본문은 `{"skillResponse": {"version": "2.0", "template": {"outputs": [...]}}}`입니다. 전송은 여기에 `botGroupKey`를 더합니다.
- 전송은 봇이 초대된 그룹채팅방에만 보낼 수 있습니다.
- 발송 응답은 `{"totalCount", "sendCount", "errorCount"}`이고 말풍선 단위입니다.
- 멘션은 `SimpleText`의 `{{#mentions.KEY}}` 자리 표시와 `extra.mentions.KEY = {"type": "botUserKey", "id": ...}`로 표현합니다.
- 명령어 수정 요청은 `{"utterances": [{"buttonName", "description"}]}`이고, 응답 항목은 `id`, `type`, `value`, `buttonName`, `description`입니다.
- 도움말은 `{"contents"}`를 보내고 `contents`, `createdAt`, `updatedAt`을 받습니다.
- 에러 본문은 `{"code": -873, "msg": "..."}`이고, 일부는 `"extras": {"code": "10001", "message": "..."}`가 붙습니다. 상세 `code`는 문자열입니다.
- 광고 메시지는 보낼 수 없습니다. 같은 사용자가 여러 방에서 같은 메시지를 받지 않도록 걸러 보내라고 권장합니다.

### 이벤트

웹훅과 게이트웨이의 페이로드는 같고 `{"op": 0, "t": ..., "d": {...}}` 형태입니다. 게이트웨이는 `s`가 더 붙습니다.

| 이벤트 | 시점 | `d`의 필드 |
|---|---|---|
| `MESSAGE_CREATE` | 사용자가 봇에게 메시지를 보냄 | `id`, `content`, `timestamp`, `isChannelChatroom`, `botGroupKey`, `botUserKey`, `callbackToken`(선택) |
| `ENTRANCE` | 봇이 채팅방에 입장 | `botGroupKey`, `inviter.botUserKey`, `params`, `timestamp`, `callbackToken`(선택) |
| `CHAT_JOIN` | 사용자가 채팅방에 입장 | `botGroupKey`, `user.botUserKey`, `timestamp`, `callbackToken`(선택) |
| `LEAVE` | 봇이 채팅방에서 퇴장 | `botGroupKey`, `timestamp` |
| `AD_REWARD` | 사용자가 광고를 보고 리워드를 받음 | `botGroupKey`, `viewer.botUserKey`, `params`, `timestamp`, `callbackToken`(선택) |

### 게이트웨이

접속 주소는 `wss://bot-gateway.kakao.com/gateway`이고 모든 프레임은 JSON입니다.

| op | 이름 | 방향 | `d` |
|---|---|---|---|
| 0 | DISPATCH | 서버 → 봇 | 이벤트 페이로드, `s`와 `t` 포함 |
| 1 | HEARTBEAT | 봇 → 서버 | 없음 |
| 2 | IDENTIFY | 봇 → 서버 | `token` |
| 3 | READY | 서버 → 봇 | `session_id`, `bot.id` |
| 6 | RESUME | 봇 → 서버 | `token`, `session_id`, `seq` |
| 10 | HELLO | 서버 → 봇 | `heartbeat_interval`(ms, 기본 41250) |
| 11 | HEARTBEAT_ACK | 서버 → 봇 | 없음 |

- 흐름은 접속, HELLO 수신, IDENTIFY 또는 RESUME 전송, READY 수신, 하트비트와 DISPATCH 수신의 병행입니다. READY 전에는 DISPATCH가 오지 않습니다.
- `s`는 연결마다 1부터 늘고, 새 IDENTIFY 연결에서는 1부터 다시 시작합니다.
- 서버는 마지막 하트비트 뒤 90초가 지나면 `4009`로 끊습니다.
- 서버는 연결별로 최근 100개 이벤트만 보관합니다. 오래 끊긴 뒤의 RESUME은 그 사이 이벤트를 복구하지 못할 수 있습니다.
- 재시도 간격은 1초, 2초, 4초로 늘려 최대 30초까지 적용하라고 안내합니다.
- 웹훅 URL을 등록한 봇은 게이트웨이를 쓸 수 없습니다.

| 종료 코드 | 뜻 |
|---|---|
| 1001 | 서버 재시작 |
| 4001 | 인증 실패 |
| 4003 | 유효하지 않은 페이로드 |
| 4004 | 다른 연결로 대체됨 |
| 4009 | 세션 만료 |

### 웹훅

- 카카오가 등록된 URL로 `POST`합니다. HTTPS 공개 URL만 등록할 수 있습니다.
- 봇 서버는 처리를 시작하기 전에 1초 안에 `2xx`로 응답해야 하고 본문은 넣지 않습니다.
- 인증은 등록한 커스텀 헤더(최대 3개)뿐입니다. 서명이나 타임스탬프는 없습니다.

## 가정

문서에 없지만 설계가 기대는 내용입니다. 실제 봇으로 확인해야 합니다.

- 에러 응답을 받았다면 말풍선은 하나도 전달되지 않았습니다.
- 프로세스를 다시 띄운 뒤에도 세션이 유효한 동안은 저장해 둔 `session_id`와 `s`로 RESUME할 수 있습니다.
- RESUME이 실패하면 서버가 연결을 닫습니다.

## 실제 봇으로 확인할 점

- 글자 수 제한에서 글자를 세는 단위
- 일 1,000건을 호출 단위로 세는지 말풍선 단위로 세는지, 증설 절차가 있는지
- 쿼터를 넘었을 때의 응답(공통 `-10`인지 봇 전용 코드인지), 초당 한도와 일 한도를 구분할 수 있는지
- 결과 불명 뒤 같은 콜백 토큰으로 다시 보냈을 때 `-881`이 "이미 전달됨"을 뜻하는지
- 호출 허용 IP에 없는 서버에서 호출했을 때의 응답
- `extras`의 상세 에러 코드 목록(문서에는 예시 `10001`뿐)
- RESUME에 서버가 무엇을 응답하는지, RESUME 실패가 어떤 신호로 오는지
- RESUME이 성공했을 때 버퍼 100개를 넘겨 빠진 이벤트를 알아낼 방법
- RESUME 뒤에 `s`가 이어지는지 1부터 다시 시작하는지
- 웹훅이 `2xx`가 아니거나 1초를 넘겼을 때 카카오가 다시 보내는지

## 의존성

버전은 구현을 시작할 때 최신 안정판으로 확정합니다. 승인 상태는 다음과 같습니다.

- 원격 작업은 구현 뒤로 미루기로 2026-12-08에 정했습니다.
- 의존성 목록은 같은 날 제시했지만 승인 기록은 없습니다. 구현을 시작하기 전에 확인합니다.
- futures-util과 게이트웨이 TLS에 필요할 수 있는 rustls 계열 직접 의존성은 제시한 목록에 없던 항목입니다.

- 항상: serde, serde_json, http, bytes, thiserror, zeroize
- `client`: reqwest(기본 기능 끔). iris-stack의 두 앱이 0.13.5를 씁니다.
- `webhook`: http-body, http-body-util, subtle, tokio
- `gateway`: tokio, tokio-tungstenite, futures-util. tokio-tungstenite는 2026-12-08 기준 0.30.0이고 iris-stack에 처음 들어옵니다. futures-util은 tokio-tungstenite의 스트림을 쓰는 데 필요합니다.

검토하고 채택하지 않은 것은 다음과 같습니다.

- `iris-shared-envutil`의 `SecretString`: 토큰 타입 하나를 위해 범용 SDK에 스택 전용 crate를 들이지 않습니다.
- `iris-shared-httputil`의 `constant_time_eq`: 같은 이유로 `subtle`을 직접 씁니다.
- `iris-shared-jsonv`: Iris 계약용 엄격 검증기이고 카카오 페이로드는 serde_json으로 충분합니다.
- crates.io의 `kakao-rs` 0.3.7: 오픈빌더 스킬 JSON 헬퍼로 2024년 이후 갱신이 없습니다. 코드는 검토하지 않았습니다.

## 구현 순서

1. 저장소 골격: iris-client-rs의 workspace 설정, lint 정책, `clippy.toml`, `rustfmt.toml`, `deny.toml`, `rust-toolchain.toml`, `scripts/ci`를 따릅니다.
2. `model`: 타입과 개수 제한
3. `wire`와 `testdata/` 벡터: 요청 생성, 응답과 에러 해석, 결과 분류
4. `event`: 이벤트 해석
5. `client`: 콜백, 전송, 명령어, 도움말
6. `webhook`: 핸들러
7. `gateway`: 상태 기계, 그다음 드라이버
8. README와 `examples/` 에코봇 두 종

## 구현 뒤에 할 일

모두 승인이 필요한 원격 작업입니다.

- GitHub 저장소 `kakaotalk-bot-rs` 생성과 첫 push
- iris-stack 메타 저장소에 서브모듈로 등록
- CI 워크플로 연결
- crates.io 배포
