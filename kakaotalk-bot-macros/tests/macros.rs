#[cfg(test)]
mod macro_tests {
    use std::assert_matches;
    use std::sync::Arc;
    use std::time::SystemTime;

    use kakaotalk_bot_framework::command::{CommandDecodeError, CommandParser};
    use kakaotalk_bot_framework::context::Context;
    use kakaotalk_bot_framework::dispatcher::{DispatchOutcome, Dispatcher};
    use kakaotalk_bot_framework::kakaotalk_bot::event::parse_dispatch;
    use kakaotalk_bot_framework::router::Router;
    use kakaotalk_bot_macros::{BotCommand, bot_command};
    use kakaotalk_bot_runtime::egress::{MockSender, Sender};
    use kakaotalk_bot_runtime::ingress::{EventEnvelope, IngressSource};

    #[derive(Debug, PartialEq, Eq, BotCommand)]
    enum SampleCommand {
        #[command(name = "ping", description = "check bot health")]
        Ping,
        #[command(name = "echo", description = "repeat text")]
        Echo(String),
        Note(Option<String>),
        #[command(name = "roll")]
        Roll {
            count: u32,
            sides: Option<u32>,
        },
    }

    #[derive(Debug)]
    struct AppState {
        tag: &'static str,
    }

    type AliasedCtx = Context<Arc<AppState>>;

    #[bot_command("hello")]
    async fn greet(_ctx: Context) -> &'static str {
        "hi there"
    }

    #[bot_command]
    async fn status(ctx: Context<AppState>) -> String {
        format!("ok:{}", ctx.state().tag)
    }

    #[bot_command(name = "info")]
    async fn show_info(ctx: AliasedCtx) -> String {
        format!("info:{}", ctx.state().tag)
    }

    fn message_envelope(content: &str) -> EventEnvelope {
        let now = SystemTime::now();
        let raw = serde_json::json!({
            "op": 0,
            "s": 1,
            "t": "MESSAGE_CREATE",
            "d": {
                "id": 1,
                "content": content,
                "timestamp": "2026-12-09T00:00:00Z",
                "isChannelChatroom": false,
                "botGroupKey": "grp-1",
                "botUserKey": "usr-1",
                "callbackToken": "cb-1"
            }
        })
        .to_string();
        let dispatch = parse_dispatch(raw.as_bytes(), now).expect("dispatch");
        EventEnvelope::new(dispatch, IngressSource::Gateway, now)
    }

    #[test]
    fn bot_command_derive_builds_command_list() {
        assert_eq!(
            SampleCommand::command_names(),
            &["ping", "echo", "note", "roll"]
        );

        let list = SampleCommand::command_list().expect("valid command list");
        assert_eq!(list.len(), 4);
        assert_eq!(list.as_slice()[0].button_name, "ping");
        assert_eq!(
            list.as_slice()[0].description.as_deref(),
            Some("check bot health")
        );
    }

    #[test]
    fn bot_command_derive_parses_all_variant_kinds() {
        let parser = CommandParser::new("/");
        assert_eq!(
            SampleCommand::parse_with(&parser, "/ping"),
            Ok(SampleCommand::Ping)
        );
        assert_eq!(
            SampleCommand::parse_with(&parser, "/echo hello world"),
            Ok(SampleCommand::Echo("hello world".to_owned()))
        );
        assert_eq!(
            SampleCommand::parse_with(&parser, "/note"),
            Ok(SampleCommand::Note(None))
        );
        assert_eq!(
            SampleCommand::parse_with(&parser, "/note memo text"),
            Ok(SampleCommand::Note(Some("memo text".to_owned())))
        );
    }

    #[test]
    fn bot_command_derive_parses_named_positional_variants() {
        let parser = CommandParser::new("/");
        assert_eq!(
            SampleCommand::parse_with(&parser, "/roll 2 6"),
            Ok(SampleCommand::Roll {
                count: 2,
                sides: Some(6)
            })
        );
        assert_eq!(
            SampleCommand::parse_with(&parser, "/roll 3"),
            Ok(SampleCommand::Roll {
                count: 3,
                sides: None
            })
        );
    }

    #[test]
    fn bot_command_derive_reports_structured_decode_errors() {
        let parser = CommandParser::new("/");
        assert_matches!(
            SampleCommand::parse_with(&parser, "/unknown"),
            Err(CommandDecodeError::UnknownCommand { name }) if name == "unknown",
        );
        assert_matches!(
            SampleCommand::parse_with(&parser, "/echo"),
            Err(CommandDecodeError::MissingArgument {
                command: "echo",
                field: "0"
            }),
        );
        assert_matches!(
            SampleCommand::parse_with(&parser, "/roll nope"),
            Err(CommandDecodeError::InvalidArgument {
                command: "roll",
                field: "count",
                ..
            }),
        );
    }

    #[tokio::test]
    async fn bot_command_attribute_supports_unit_concrete_and_aliased_state() {
        assert_eq!(greet_command_name(), "hello");
        assert_eq!(status_command_name(), "status");
        assert_eq!(show_info_command_name(), "info");

        let unit_router = register_greet(Router::new()).expect("register greet");
        let mock = MockSender::new();
        let unit_dispatcher = Dispatcher::new(
            unit_router,
            Arc::new(()),
            Sender::from_mock(Arc::clone(&mock)),
        );
        let out = unit_dispatcher
            .dispatch_now(message_envelope("/hello"))
            .await;
        assert_matches!(out, DispatchOutcome::Handled { .. });

        let app_router = register_status(Router::new()).expect("register status");
        let app_dispatcher = Dispatcher::new(
            app_router,
            Arc::new(AppState { tag: "v2" }),
            Sender::from_mock(Arc::clone(&mock)),
        );
        let out = app_dispatcher
            .dispatch_now(message_envelope("/status"))
            .await;
        assert_matches!(out, DispatchOutcome::Handled { .. });

        let alias_router = register_show_info(Router::new()).expect("register info");
        let alias_dispatcher = Dispatcher::new(
            alias_router,
            Arc::new(Arc::new(AppState { tag: "v3" })),
            Sender::from_mock(Arc::clone(&mock)),
        );
        let out = alias_dispatcher
            .dispatch_now(message_envelope("/info"))
            .await;
        assert_matches!(out, DispatchOutcome::Handled { .. });
        assert_eq!(mock.recorded_callbacks().len(), 3);
    }
}
