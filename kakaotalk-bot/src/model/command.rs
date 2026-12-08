use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::limits::MAX_COMMANDS;
use super::message::LimitError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UtteranceRequest {
    pub button_name: String,
    pub description: Option<String>,
}

impl UtteranceRequest {
    pub fn new(button_name: impl Into<String>, description: Option<String>) -> Self {
        Self {
            button_name: button_name.into(),
            description,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct CommandList(Vec<UtteranceRequest>);

impl CommandList {
    pub const fn new() -> Self {
        Self(Vec::new())
    }

    pub fn try_from_vec(items: Vec<UtteranceRequest>) -> Result<Self, LimitError> {
        if items.len() > MAX_COMMANDS {
            return Err(LimitError::TooMany {
                field: "utterances",
                max: MAX_COMMANDS,
                actual: items.len(),
            });
        }
        Ok(Self(items))
    }

    pub fn push(&mut self, item: UtteranceRequest) -> Result<(), LimitError> {
        if self.0.len() >= MAX_COMMANDS {
            return Err(LimitError::TooMany {
                field: "utterances",
                max: MAX_COMMANDS,
                actual: self.0.len() + 1,
            });
        }
        self.0.push(item);
        Ok(())
    }

    pub const fn len(&self) -> usize {
        self.0.len()
    }

    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub const fn as_slice(&self) -> &[UtteranceRequest] {
        self.0.as_slice()
    }
}

impl<'de> Deserialize<'de> for CommandList {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let items = Vec::<UtteranceRequest>::deserialize(deserializer)?;
        Self::try_from_vec(items).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum UtteranceType {
    Text,
    Other(String),
}

impl Serialize for UtteranceType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Text => serializer.serialize_str("TEXT"),
            Self::Other(other) => serializer.serialize_str(other),
        }
    }
}

impl<'de> Deserialize<'de> for UtteranceType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        if raw == "TEXT" {
            Ok(Self::Text)
        } else {
            Ok(Self::Other(raw))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UtteranceResponse {
    pub id: String,
    #[serde(rename = "type")]
    pub utterance_type: UtteranceType,
    pub value: String,
    pub button_name: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Guide {
    pub contents: String,
    pub created_at: String,
    pub updated_at: Option<String>,
}
