# 단독 실행 프레임워크 가이드 (`kakaotalk-bot-framework` + `kakaotalk-bot-macros`)

별도 서버나 원장을 직접 구축하지 않고 빠르게 봇을 작성할 때는 `kakaotalk-bot-framework`를 사용합니다. 선택적 proc macro(`#[derive(BotCommand)]`, `#[bot_command]`)는 `macros` 기능으로 켤 수 있습니다.

## 의존성 추가

```toml
[dependencies]
kakaotalk-bot-framework = { git = "https://github.com/park285/kakaotalk-bot-rs", features = ["macros"] }
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

## 1. 최소 봇 작성

```rust,ignore
use kakaotalk_bot_framework::prelude::*;

#[bot_command("ping")]
async fn ping(_ctx: Context) -> &'static str {
    "퐁!"
}

async fn welcome(_ctx: Context) -> &'static str {
    "환영합니다!"
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let router = register_ping(Router::new())?.on_chat_join(welcome);
    Bot::from_env()?
        .router(router)
        .run()
        .await?;
    Ok(())
}
```

- `Bot::from_env()`는 `BOT_TOKEN`을 먼저 읽고 없으면 `KAKAO_BOT_TOKEN`을 읽습니다.
- 공유 상태가 필요하면 `Bot::with_state(token, state)` 또는 `Bot::from_env_with_state(state)`를 사용합니다.
- 커스텀 HTTP 클라이언트나 모의 발송기로 실행할 때는 `Bot::run_with_sender_until(sender, shutdown)`을, 웹훅 서버에 연결할 때는 `Bot::build_webhook_bridge(auth, sender)`를 사용합니다.

## 2. 라우팅 우선순위와 충돌 검출

`Router`는 결정적인 매칭 순서를 따릅니다.

1. `MESSAGE_CREATE`: `CommandParser`로 파싱된 이름이 등록된 `.command(...)`와 일치하면 명령어 핸들러 실행 -> 아니면 `.on_message(...)` -> 아니면 `.fallback(...)`.
2. `ENTRANCE`, `CHAT_JOIN`, `LEAVE`, `AD_REWARD`, `UNRECOGNIZED`: 각 이벤트 전용 핸들러 -> 없으면 `.fallback(...)`.

중복 명령어, 빈 명령어 이름, `Router::merge` 시 중복 이벤트 핸들러 및 서로 다른 `CommandParser` 충돌은 기동 전 `RouterError`로 조기 검출합니다.

## 3. 타입 안전 명령어 매크로 (`#[derive(BotCommand)]`)

```rust,ignore
use kakaotalk_bot_framework::prelude::*;

#[derive(Debug, BotCommand)]
enum MyCommand {
    #[command(name = "핑", description = "봇 상태 확인")]
    Ping,
    #[command(name = "따라하기", description = "문장 반복")]
    Echo(String),
    #[command(name = "주사위", description = "주사위 굴리기")]
    Roll { count: u32, sides: Option<u32> },
}
```

- `MyCommand::parse_with(&parser, content)` / `MyCommand::from_parsed(parsed)`: 인자를 `FromStr`로 파싱하고 누락·형식 오류를 `CommandDecodeError`로 반환합니다.
- `MyCommand::command_list()?`: `sync_commands(&sender, &list).await`에 넘길 `CommandList`를 생성합니다. 원격 명령어 동기화는 기동 시 자동으로 실행되지 않으며 항상 명시적으로 호출합니다.

## 4. 응답 작성 (`MessageBuilder`, `IntoResponse`, `Responder`)

- 핸들러는 `()`, `&'static str`, `String`, `SimpleText`, `Component`, `SkillResponse`, `Option<T>`, `Result<T, E>`를 바로 반환할 수 있습니다.
- 복합 메시지는 `MessageBuilder`로 조합합니다(말풍선 1~3개, 퀵리플라이 최대 10개, 멘션 최대 15명 검증).
- 고급 흐름에서 직접 응답해야 하면 `ctx.reply(...).await` 또는 `ctx.take_responder().await`를 사용합니다. 한 번 소비하거나 소유권을 가져간 토큰은 핸들러 반환값이나 `ErrorReplyPolicy`에서 절대 재사용되지 않습니다.
- 능동 메시지 전송은 콜백과 분리된 `ctx.send_message(&group_key, &response).await`를 사용합니다.

## 5. 실행 정책, 미들웨어, 대화 상태

- **실행 정책 (`DispatchPolicy`)**:
  - `DispatchPolicy::PerRoom { max_concurrency, room_queue_capacity }` (기본값): 같은 방은 FIFO 순차 처리, 다른 방은 최대 동시성까지 병렬 처리합니다. `.max_active_rooms(n)`으로 전체 활성 방 수를 제한하며 비어 있는 방은 자동 회수합니다.
  - `DispatchPolicy::Sequential`: 모든 이벤트를 순차 처리합니다.
  - `DispatchPolicy::Concurrent { max_concurrency }`: 방 구분 없이 최대 동시성까지 병렬 처리합니다.
- **제한 시간과 오류 응답**: 핸들러 제한 시간은 `min(handler_timeout, remaining_callback_ttl)`로 제한됩니다. `ErrorReplyPolicy::Text("...")`는 콜백 권한이 아직 `Available`일 때만 오류·타임아웃 안내를 보냅니다.
- **미들웨어 (`Middleware<S>`)**: `before(&mut ctx)`에서 `MiddlewareOutcome::Continue` 또는 `ShortCircuit(Option<SkillResponse>)`를 반환하고, `after(&meta, &outcome)`에서 실행·발송 결과를 역순으로 관측합니다.
- **대화 상태 (`DialogueStore`)**: `ctx.dialogue(&store)`로 `(bot_instance, group_key, user_key)` 범위의 직렬화 상태를 읽고 씁니다. 기본 제공 `MemoryDialogueStore`는 단일 프로세스 테스트·소규모 봇용이며 영속성이 필요하면 외부 저장소로 `DialogueStore`를 구현합니다.
