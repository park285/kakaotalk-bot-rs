use bytes::Bytes;
use http::header::{AUTHORIZATION, CONTENT_TYPE, HeaderName, HeaderValue};
use http::{Method, Request, Uri};
use serde::Serialize;
use zeroize::Zeroizing;

use crate::model::{BotGroupKey, BotToken, CallbackToken, CommandList, SkillResponse};

use super::error::WireBuildError;

pub const DEFAULT_API_BASE_URL: &str = "https://kapi.kakao.com";
pub const PATH_CALLBACK: &str = "/v1/bot/callback";
pub const PATH_SEND_MESSAGE: &str = "/v1/bot/send_message";
pub const PATH_COMMANDS: &str = "/v1/bot/commands";
pub const PATH_COMMANDS_UPDATE: &str = "/v1/bot/commands/update";
pub const PATH_GUIDE: &str = "/v1/bot/guide";
pub const PATH_GUIDE_UPDATE: &str = "/v1/bot/guide/update";
pub const HEADER_CALLBACK_TOKEN: &str = "X-Bot-Callback-Token";

const CONTENT_TYPE_JSON: &str = "application/json";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CallbackBody<'a> {
    skill_response: &'a SkillResponse,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SendMessageBody<'a> {
    bot_group_key: &'a BotGroupKey,
    skill_response: &'a SkillResponse,
}

#[derive(Serialize)]
struct UpdateCommandsBody<'a> {
    utterances: &'a CommandList,
}

#[derive(Serialize)]
struct UpdateGuideBody<'a> {
    contents: &'a str,
}

fn endpoint_url(base_url: &str, path: &str) -> Result<String, WireBuildError> {
    let trimmed = base_url.trim_end_matches('/');
    let uri: Uri = trimmed
        .parse()
        .map_err(|_| WireBuildError::InvalidBaseUrl(base_url.to_owned()))?;
    let valid_scheme = uri.scheme_str().is_some_and(|scheme| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    });
    let valid_authority = uri
        .authority()
        .is_some_and(|a| !a.host().is_empty() && !a.as_str().contains('@'));
    if !valid_scheme || !valid_authority || uri.query().is_some() || base_url.contains(['#', '\\'])
    {
        return Err(WireBuildError::InvalidBaseUrl(base_url.to_owned()));
    }
    Ok(format!("{trimmed}{path}"))
}

fn auth_header(token: &BotToken) -> Result<HeaderValue, WireBuildError> {
    let raw = Zeroizing::new(format!("KakaoAK {}", token.expose()));
    let mut value = HeaderValue::from_maybe_shared(Bytes::from_owner(raw))?;
    value.set_sensitive(true);
    Ok(value)
}

fn build_json_post<T: Serialize>(
    url: &str,
    bot_token: &BotToken,
    extra_header: Option<(HeaderName, HeaderValue)>,
    payload: &T,
) -> Result<Request<Bytes>, WireBuildError> {
    let body = Bytes::from(serde_json::to_vec(payload)?);
    let mut builder = Request::builder()
        .method(Method::POST)
        .uri(url)
        .header(AUTHORIZATION, auth_header(bot_token)?)
        .header(CONTENT_TYPE, HeaderValue::from_static(CONTENT_TYPE_JSON));
    if let Some((name, value)) = extra_header {
        builder = builder.header(name, value);
    }
    Ok(builder.body(body)?)
}

fn build_get(url: &str, bot_token: &BotToken) -> Result<Request<Bytes>, WireBuildError> {
    Ok(Request::builder()
        .method(Method::GET)
        .uri(url)
        .header(AUTHORIZATION, auth_header(bot_token)?)
        .body(Bytes::new())?)
}

pub fn build_callback_request(
    base_url: &str,
    bot_token: &BotToken,
    callback_token: &CallbackToken,
    response: &SkillResponse,
) -> Result<Request<Bytes>, WireBuildError> {
    let url = endpoint_url(base_url, PATH_CALLBACK)?;
    let header_name = HeaderName::from_static("x-bot-callback-token");
    let bytes = Bytes::from_owner(Zeroizing::new(callback_token.expose().to_owned()));
    let mut header_value = HeaderValue::from_maybe_shared(bytes)?;
    header_value.set_sensitive(true);
    build_json_post(
        &url,
        bot_token,
        Some((header_name, header_value)),
        &CallbackBody {
            skill_response: response,
        },
    )
}

pub fn build_send_message_request(
    base_url: &str,
    bot_token: &BotToken,
    group_key: &BotGroupKey,
    response: &SkillResponse,
) -> Result<Request<Bytes>, WireBuildError> {
    let url = endpoint_url(base_url, PATH_SEND_MESSAGE)?;
    build_json_post(
        &url,
        bot_token,
        None,
        &SendMessageBody {
            bot_group_key: group_key,
            skill_response: response,
        },
    )
}

pub fn build_get_commands_request(
    base_url: &str,
    bot_token: &BotToken,
) -> Result<Request<Bytes>, WireBuildError> {
    let url = endpoint_url(base_url, PATH_COMMANDS)?;
    build_get(&url, bot_token)
}

pub fn build_update_commands_request(
    base_url: &str,
    bot_token: &BotToken,
    commands: &CommandList,
) -> Result<Request<Bytes>, WireBuildError> {
    let url = endpoint_url(base_url, PATH_COMMANDS_UPDATE)?;
    build_json_post(
        &url,
        bot_token,
        None,
        &UpdateCommandsBody {
            utterances: commands,
        },
    )
}

pub fn build_get_guide_request(
    base_url: &str,
    bot_token: &BotToken,
) -> Result<Request<Bytes>, WireBuildError> {
    let url = endpoint_url(base_url, PATH_GUIDE)?;
    build_get(&url, bot_token)
}

pub fn build_update_guide_request(
    base_url: &str,
    bot_token: &BotToken,
    contents: &str,
) -> Result<Request<Bytes>, WireBuildError> {
    let url = endpoint_url(base_url, PATH_GUIDE_UPDATE)?;
    build_json_post(&url, bot_token, None, &UpdateGuideBody { contents })
}
