use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};
use thiserror::Error;

use super::component::{Component, SimpleText};
use super::limits::{MAX_MENTIONS, MAX_OUTPUTS, MAX_QUICK_REPLIES, MIN_OUTPUTS};
use super::tokens::BotUserKey;

pub const SKILL_RESPONSE_VERSION: &str = "2.0";

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum LimitError {
    #[error("{field} requires at least {min} item(s), got {actual}")]
    TooFew {
        field: &'static str,
        min: usize,
        actual: usize,
    },
    #[error("{field} allows at most {max} item(s), got {actual}")]
    TooMany {
        field: &'static str,
        max: usize,
        actual: usize,
    },
    #[error("mention key must not be empty")]
    EmptyMentionKey,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Outputs(Vec<Component>);

impl Outputs {
    pub fn single(component: Component) -> Self {
        Self(vec![component])
    }

    pub fn try_from_vec(items: Vec<Component>) -> Result<Self, LimitError> {
        let len = items.len();
        if len < MIN_OUTPUTS {
            return Err(LimitError::TooFew {
                field: "outputs",
                min: MIN_OUTPUTS,
                actual: len,
            });
        }
        if len > MAX_OUTPUTS {
            return Err(LimitError::TooMany {
                field: "outputs",
                max: MAX_OUTPUTS,
                actual: len,
            });
        }
        Ok(Self(items))
    }

    pub fn push(&mut self, component: Component) -> Result<(), LimitError> {
        if self.0.len() >= MAX_OUTPUTS {
            return Err(LimitError::TooMany {
                field: "outputs",
                max: MAX_OUTPUTS,
                actual: self.0.len() + 1,
            });
        }
        self.0.push(component);
        Ok(())
    }

    pub const fn len(&self) -> usize {
        self.0.len()
    }

    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub const fn as_slice(&self) -> &[Component] {
        self.0.as_slice()
    }

    pub fn into_vec(self) -> Vec<Component> {
        self.0
    }
}

impl<'de> Deserialize<'de> for Outputs {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let items = Vec::<Component>::deserialize(deserializer)?;
        Self::try_from_vec(items).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum QuickReplyAction {
    Message,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickReply {
    pub label: String,
    pub action: QuickReplyAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<Map<String, Value>>,
}

impl QuickReply {
    pub fn message(label: impl Into<String>, message_text: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            action: QuickReplyAction::Message,
            message_text: Some(message_text.into()),
            extra: None,
        }
    }

    pub fn label_only(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            action: QuickReplyAction::Message,
            message_text: None,
            extra: None,
        }
    }

    #[must_use]
    pub fn with_extra(mut self, extra: Map<String, Value>) -> Self {
        self.extra = Some(extra);
        self
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct QuickReplies(Vec<QuickReply>);

impl QuickReplies {
    pub const fn new() -> Self {
        Self(Vec::new())
    }

    pub fn try_from_vec(items: Vec<QuickReply>) -> Result<Self, LimitError> {
        if items.len() > MAX_QUICK_REPLIES {
            return Err(LimitError::TooMany {
                field: "quickReplies",
                max: MAX_QUICK_REPLIES,
                actual: items.len(),
            });
        }
        Ok(Self(items))
    }

    pub fn push(&mut self, item: QuickReply) -> Result<(), LimitError> {
        if self.0.len() >= MAX_QUICK_REPLIES {
            return Err(LimitError::TooMany {
                field: "quickReplies",
                max: MAX_QUICK_REPLIES,
                actual: self.0.len() + 1,
            });
        }
        self.0.push(item);
        Ok(())
    }

    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub const fn len(&self) -> usize {
        self.0.len()
    }

    pub const fn as_slice(&self) -> &[QuickReply] {
        self.0.as_slice()
    }
}

impl<'de> Deserialize<'de> for QuickReplies {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let items = Vec::<QuickReply>::deserialize(deserializer)?;
        Self::try_from_vec(items).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionTarget {
    pub id: BotUserKey,
}

impl MentionTarget {
    pub const TYPE_BOT_USER_KEY: &'static str = "botUserKey";

    pub const fn bot_user_key(id: BotUserKey) -> Self {
        Self { id }
    }

    pub fn placeholder(key: &str) -> String {
        format!("{{{{#mentions.{key}}}}}")
    }
}

#[derive(Serialize, Deserialize)]
struct MentionTargetWire {
    #[serde(rename = "type")]
    kind: String,
    id: BotUserKey,
}

impl Serialize for MentionTarget {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        MentionTargetWire {
            kind: Self::TYPE_BOT_USER_KEY.to_owned(),
            id: self.id.clone(),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for MentionTarget {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = MentionTargetWire::deserialize(deserializer)?;
        if wire.kind != Self::TYPE_BOT_USER_KEY {
            return Err(serde::de::Error::custom(format!(
                "unsupported mention target type: {}",
                wire.kind
            )));
        }
        Ok(Self { id: wire.id })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Mentions(BTreeMap<String, MentionTarget>);

impl Mentions {
    pub const fn new() -> Self {
        Self(BTreeMap::new())
    }

    pub fn insert(
        &mut self,
        key: impl Into<String>,
        target: MentionTarget,
    ) -> Result<(), LimitError> {
        let key = key.into();
        if key.trim().is_empty() {
            return Err(LimitError::EmptyMentionKey);
        }
        if !self.0.contains_key(&key) && self.0.len() >= MAX_MENTIONS {
            return Err(LimitError::TooMany {
                field: "mentions",
                max: MAX_MENTIONS,
                actual: self.0.len() + 1,
            });
        }
        self.0.insert(key, target);
        Ok(())
    }

    pub fn try_from_map(map: BTreeMap<String, MentionTarget>) -> Result<Self, LimitError> {
        if map.len() > MAX_MENTIONS {
            return Err(LimitError::TooMany {
                field: "mentions",
                max: MAX_MENTIONS,
                actual: map.len(),
            });
        }
        if map.keys().any(|key| key.trim().is_empty()) {
            return Err(LimitError::EmptyMentionKey);
        }
        Ok(Self(map))
    }

    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub const fn len(&self) -> usize {
        self.0.len()
    }

    pub const fn entries(&self) -> &BTreeMap<String, MentionTarget> {
        &self.0
    }
}

impl<'de> Deserialize<'de> for Mentions {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let map = BTreeMap::<String, MentionTarget>::deserialize(deserializer)?;
        Self::try_from_map(map).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillExtra {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mentions: Option<Mentions>,
    #[serde(flatten)]
    pub fields: Map<String, Value>,
}

impl SkillExtra {
    pub fn is_empty(&self) -> bool {
        self.mentions.as_ref().is_none_or(Mentions::is_empty) && self.fields.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillTemplate {
    pub outputs: Outputs,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick_replies: Option<QuickReplies>,
}

#[allow(
    clippy::ref_option,
    reason = "serde skip_serializing_if passes &Option<T>"
)]
fn skip_empty_extra(extra: &Option<SkillExtra>) -> bool {
    extra.as_ref().is_none_or(SkillExtra::is_empty)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillResponse {
    pub version: String,
    pub template: SkillTemplate,
    #[serde(default, skip_serializing_if = "skip_empty_extra")]
    pub extra: Option<SkillExtra>,
}

impl SkillResponse {
    pub fn new(outputs: Outputs) -> Self {
        Self {
            version: SKILL_RESPONSE_VERSION.to_owned(),
            template: SkillTemplate {
                outputs,
                quick_replies: None,
            },
            extra: None,
        }
    }

    pub fn simple_text(text: impl Into<String>) -> Self {
        Self::new(Outputs::single(Component::SimpleText(SimpleText::new(
            text,
        ))))
    }

    #[must_use]
    pub fn with_quick_replies(mut self, quick_replies: QuickReplies) -> Self {
        self.template.quick_replies = (!quick_replies.is_empty()).then_some(quick_replies);
        self
    }

    #[must_use]
    pub fn with_mentions(mut self, mentions: Mentions) -> Self {
        if mentions.is_empty() {
            self.clear_mentions();
            return self;
        }
        let extra = self.extra.get_or_insert_with(SkillExtra::default);
        extra.mentions = Some(mentions);
        self
    }

    fn clear_mentions(&mut self) {
        if let Some(extra) = self.extra.as_mut() {
            extra.mentions = None;
            if extra.is_empty() {
                self.extra = None;
            }
        }
    }

    #[must_use]
    pub fn with_extra_field(mut self, key: impl Into<String>, value: Value) -> Self {
        let extra = self.extra.get_or_insert_with(SkillExtra::default);
        extra.fields.insert(key.into(), value);
        self
    }
}
