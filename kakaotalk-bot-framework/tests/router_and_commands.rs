#[cfg(test)]
mod router_and_commands {
    use std::sync::Arc;
    use std::time::SystemTime;

    use kakaotalk_bot::event::{Dispatch, parse_dispatch};
    use kakaotalk_bot::model::{CommandList, QuickReply, UtteranceRequest};
    use kakaotalk_bot_framework::command::{CommandParseError, CommandParser, sync_commands};
    use kakaotalk_bot_framework::context::Context;
    use kakaotalk_bot_framework::dispatcher::{DispatchOutcome, Dispatcher};
    use kakaotalk_bot_framework::response::{MessageBuildError, MessageBuilder};
    use kakaotalk_bot_framework::router::{Router, RouterError};
    use kakaotalk_bot_framework::state::{Dialogue, DialogueScope, MemoryDialogueStore};
    use kakaotalk_bot_runtime::egress::{MockSender, Sender};
    use kakaotalk_bot_runtime::ingress::{EventEnvelope, IngressSource};
    use serde::{Deserialize, Serialize};

    fn message_envelope(content: &str) -> EventEnvelope {
        let raw = serde_json::json!({
            "op": 0,
            "s": 1,
            "t": "MESSAGE_CREATE",
            "d": {
                "id": 101,
                "content": content,
                "timestamp": "2026-12-09T00:00:00Z",
                "isChannelChatroom": false,
                "botGroupKey": "grp-1",
                "botUserKey": "usr-1",
                "callbackToken": "cb-1"
            }
        })
        .to_string();
        let now = SystemTime::now();
        let dispatch: Dispatch = parse_dispatch(raw.as_bytes(), now).expect("dispatch");
        EventEnvelope::new(dispatch, IngressSource::Gateway, now)
    }

    fn chat_join_envelope() -> EventEnvelope {
        let raw = serde_json::json!({
            "op": 0,
            "s": 2,
            "t": "CHAT_JOIN",
            "d": {
                "botGroupKey": "grp-1",
                "user": { "botUserKey": "usr-new" },
                "timestamp": "2026-12-09T00:00:00Z",
                "callbackToken": "cb-join"
            }
        })
        .to_string();
        let now = SystemTime::now();
        let dispatch = parse_dispatch(raw.as_bytes(), now).expect("dispatch");
        EventEnvelope::new(dispatch, IngressSource::Gateway, now)
    }

    #[test]
    fn message_builder_enforces_output_limits_and_builds_response() {
        assert!(matches!(
            MessageBuilder::new().build(),
            Err(MessageBuildError::Limit(_))
        ));
        assert!(matches!(
            MessageBuilder::new()
                .text("1")
                .text("2")
                .text("3")
                .text("4")
                .build(),
            Err(MessageBuildError::Limit(_))
        ));

        let built = MessageBuilder::new()
            .text("hello")
            .image("https://example.com/a.png", "preview")
            .quick_reply(QuickReply::message("more", "more"))
            .build()
            .expect("valid response");
        assert_eq!(built.template.outputs.len(), 2);
        assert!(built.template.quick_replies.is_some());
    }

    #[test]
    fn command_parser_parses_prefixes_and_quotes() {
        let parser = CommandParser::new("!");
        let parsed = parser
            .parse(r#"!echo "hello world" plain "a\"b""#)
            .expect("parse");
        assert_eq!(parsed.name, "echo");
        assert_eq!(parsed.args, vec!["hello world", "plain", r#"a"b"#]);
        let empty = parser.parse(r#"!set key "" "" last"#).expect("empty args");
        assert_eq!(empty.args, vec!["key", "", "", "last"]);

        let no_prefix = CommandParser::new("");
        let bare = no_prefix.parse("ping 123").expect("bare");
        assert_eq!(bare.name, "ping");
        assert_eq!(bare.args, vec!["123"]);
    }

    #[test]
    fn command_parser_reports_errors() {
        let parser = CommandParser::new("!");
        assert_eq!(parser.parse("   "), Err(CommandParseError::Empty));
        assert_eq!(parser.parse("!"), Err(CommandParseError::Empty));
        assert_eq!(
            parser.parse("echo hi"),
            Err(CommandParseError::MissingPrefix)
        );
        assert_eq!(
            parser.parse(r#"!echo "unclosed"#),
            Err(CommandParseError::UnterminatedQuote)
        );
    }

    #[tokio::test]
    async fn sync_commands_records_explicit_update() {
        let mock = MockSender::new();
        let sender = Sender::from_mock(Arc::clone(&mock));
        let list = CommandList::try_from_vec(vec![UtteranceRequest::new(
            "ping",
            Some("check bot".to_owned()),
        )])
        .expect("list");
        let _ = sync_commands(&sender, &list).await.expect("sync ok");
        assert_eq!(mock.recorded_command_updates().len(), 1);
    }

    #[test]
    fn router_rejects_duplicate_and_empty_commands() {
        let router_a = Router::<()>::new()
            .command("ping", |_ctx: Context| async { "pong" })
            .expect("cmd");
        assert!(matches!(
            router_a.command("ping", |_ctx: Context| async { "dup" }),
            Err(RouterError::DuplicateCommand { .. })
        ));
        assert!(matches!(
            Router::<()>::new().command("  ", |_ctx: Context| async { "x" }),
            Err(RouterError::EmptyCommandName)
        ));
        assert!(matches!(
            Router::<()>::new().command("say hi", |_ctx: Context| async { "x" }),
            Err(RouterError::InvalidCommandName { .. })
        ));
    }

    #[test]
    fn router_merge_detects_handler_and_parser_conflicts() {
        let left = Router::<()>::new()
            .command("ping", |_ctx: Context| async { "pong" })
            .expect("cmd")
            .on_message(|_ctx: Context| async { "msg" });
        let right = Router::<()>::new().on_message(|_ctx: Context| async { "dup" });
        assert!(matches!(
            left.merge(right),
            Err(RouterError::DuplicateHandler { kind: "on_message" })
        ));

        let custom = Router::<()>::new()
            .command_parser(CommandParser::new("!"))
            .command("hi", |_ctx: Context| async { "hello" })
            .expect("hi");
        let merged = Router::<()>::new().merge(custom).expect("adopts parser");
        let conflict = merged.merge(Router::<()>::new().command_parser(CommandParser::new("?")));
        assert!(matches!(
            conflict,
            Err(RouterError::ConflictingCommandParser { .. })
        ));
    }

    #[tokio::test]
    async fn router_dispatch_precedence() {
        let router = Router::<()>::new()
            .command("ping", |_ctx: Context| async { "pong" })
            .expect("cmd")
            .on_message(|_ctx: Context| async { "general" })
            .fallback(|_ctx: Context| async { "fallback" });

        let mock = MockSender::new();
        let dispatcher =
            Dispatcher::new(router, Arc::new(()), Sender::from_mock(Arc::clone(&mock)));

        let out1 = dispatcher.dispatch_now(message_envelope("/ping")).await;
        assert!(matches!(out1, DispatchOutcome::Handled { .. }));
        let out2 = dispatcher.dispatch_now(message_envelope("hello")).await;
        assert!(matches!(out2, DispatchOutcome::Handled { .. }));
        let out3 = dispatcher.dispatch_now(chat_join_envelope()).await;
        assert!(matches!(out3, DispatchOutcome::Handled { .. }));

        let recorded = mock.recorded_callbacks();
        assert_eq!(recorded.len(), 3);
        let texts: Vec<String> = recorded
            .iter()
            .map(|r| serde_json::to_string(r).expect("json"))
            .collect();
        assert!(texts[0].contains("pong"));
        assert!(texts[1].contains("general"));
        assert!(texts[2].contains("fallback"));
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    struct StepState {
        step: u32,
    }

    #[tokio::test]
    async fn memory_dialogue_store_isolates_scopes() {
        let store = MemoryDialogueStore::new();
        let scope_a = DialogueScope {
            bot_instance: Some("b1".to_owned()),
            group_key: Some("g1".to_owned()),
            user_key: Some("u1".to_owned()),
        };
        let scope_b = DialogueScope {
            bot_instance: Some("b1".to_owned()),
            group_key: Some("g1".to_owned()),
            user_key: Some("u2".to_owned()),
        };

        let dlg_a = Dialogue::new(&store, scope_a);
        let dlg_b = Dialogue::new(&store, scope_b);
        dlg_a.set(&StepState { step: 2 }).await.expect("set");
        assert_eq!(
            dlg_a.get::<StepState>().await.expect("get"),
            Some(StepState { step: 2 })
        );
        assert_eq!(dlg_b.get::<StepState>().await.expect("get"), None);

        dlg_a.clear().await.expect("clear");
        assert!(store.is_empty());
    }

    #[tokio::test]
    async fn bounded_dialogue_store_preserves_existing_scopes() {
        let store = MemoryDialogueStore::bounded(1);
        let scope = DialogueScope {
            bot_instance: None,
            group_key: None,
            user_key: None,
        };
        let first = Dialogue::new(&store, scope.clone());
        let second = Dialogue::new(
            &store,
            DialogueScope {
                user_key: Some("u".to_owned()),
                ..scope
            },
        );
        first.set(&1).await.expect("first");
        assert!(second.set(&2).await.is_err());
        first.set(&3).await.expect("replace");
        assert_eq!(first.get::<i32>().await.expect("get"), Some(3));
        first.clear().await.expect("clear");
        second.set(&2).await.expect("reclaim");
    }
}
