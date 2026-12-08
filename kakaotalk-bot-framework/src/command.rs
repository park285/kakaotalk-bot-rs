use kakaotalk_bot::model::{CommandList, UtteranceResponse};
use kakaotalk_bot_runtime::egress::{DeliveryOutcome, Sender};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum CommandParseError {
    #[error("command input is empty")]
    Empty,
    #[error("command input does not start with expected prefix")]
    MissingPrefix,
    #[error("command input has an unterminated quoted argument")]
    UnterminatedQuote,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum CommandDecodeError {
    #[error(transparent)]
    Parse(#[from] CommandParseError),
    #[error("unknown command: {name}")]
    UnknownCommand { name: String },
    #[error("command `{command}` missing required argument `{field}`")]
    MissingArgument {
        command: &'static str,
        field: &'static str,
    },
    #[error("command `{command}` invalid argument `{field}`: {detail}")]
    InvalidArgument {
        command: &'static str,
        field: &'static str,
        detail: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCommand {
    pub name: String,
    pub args: Vec<String>,
    pub raw_args: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandParser {
    prefix: String,
}

impl Default for CommandParser {
    fn default() -> Self {
        Self::new("/")
    }
}

impl CommandParser {
    pub fn new(prefix: impl Into<String>) -> Self {
        Self {
            prefix: prefix.into(),
        }
    }

    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    pub fn parse(&self, input: &str) -> Result<ParsedCommand, CommandParseError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(CommandParseError::Empty);
        }
        let body = trimmed
            .strip_prefix(self.prefix.as_str())
            .ok_or(CommandParseError::MissingPrefix)?;
        let body = body.trim_start();
        if body.is_empty() {
            return Err(CommandParseError::Empty);
        }

        let (name, rest) = split_command_name(body);
        let raw_args = rest.trim().to_owned();
        let args = tokenize_args(&raw_args)?;
        Ok(ParsedCommand {
            name: name.to_owned(),
            args,
            raw_args,
        })
    }
}

fn split_command_name(body: &str) -> (&str, &str) {
    match body.find(char::is_whitespace) {
        Some(idx) => (&body[..idx], &body[idx..]),
        None => (body, ""),
    }
}

fn tokenize_args(raw: &str) -> Result<Vec<String>, CommandParseError> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = Vec::with_capacity(4);
    let mut current = String::new();
    let mut in_quotes = false;
    let mut chars = raw.chars();

    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
            }
            '\\' if in_quotes => {
                let Some(escaped) = chars.next() else {
                    return Err(CommandParseError::UnterminatedQuote);
                };
                current.push(escaped);
            }
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    args.push(std::mem::take(&mut current));
                }
            }
            other => current.push(other),
        }
    }

    if in_quotes {
        return Err(CommandParseError::UnterminatedQuote);
    }
    if !current.is_empty() {
        args.push(current);
    }
    Ok(args)
}

pub async fn sync_commands(
    sender: &Sender,
    commands: &CommandList,
) -> Result<Vec<UtteranceResponse>, DeliveryOutcome> {
    sender.update_commands(commands).await
}
