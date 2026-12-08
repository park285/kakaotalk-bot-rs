#![cfg(feature = "macros")]

#[cfg(test)]
mod macros_feature_tests {
    use kakaotalk_bot_framework::prelude::*;

    #[derive(Debug, PartialEq, Eq, BotCommand)]
    enum FrameworkCli {
        #[command(name = "help", description = "show help")]
        Help,
        Say(String),
    }

    #[bot_command("ping")]
    async fn handle_ping(_ctx: Context) -> &'static str {
        "pong"
    }

    #[test]
    fn framework_macros_reexport_compiles_and_registers() {
        let parser = CommandParser::new("/");
        assert_eq!(
            FrameworkCli::parse_with(&parser, "/help"),
            Ok(FrameworkCli::Help)
        );
        assert_eq!(
            FrameworkCli::parse_with(&parser, "/say hello"),
            Ok(FrameworkCli::Say("hello".to_owned()))
        );
        assert_eq!(FrameworkCli::command_list().expect("list").len(), 2);
        assert_eq!(handle_ping_command_name(), "ping");
        let _router = register_handle_ping(Router::new()).expect("register");
    }
}
