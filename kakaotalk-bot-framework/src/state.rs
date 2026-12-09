use std::collections::HashMap;
use std::sync::Mutex;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DialogueScope {
    pub bot_instance: Option<String>,
    pub group_key: Option<String>,
    pub user_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum DialogueStoreError {
    #[error("dialogue store failed: {detail}")]
    Storage { detail: String },
    #[error("dialogue value codec failed: {detail}")]
    Codec { detail: String },
}

pub trait DialogueStore: Send + Sync {
    fn load_raw(
        &self,
        scope: &DialogueScope,
    ) -> impl Future<Output = Result<Option<Value>, DialogueStoreError>> + Send;

    fn save_raw(
        &self,
        scope: &DialogueScope,
        value: Value,
    ) -> impl Future<Output = Result<(), DialogueStoreError>> + Send;

    fn clear(
        &self,
        scope: &DialogueScope,
    ) -> impl Future<Output = Result<(), DialogueStoreError>> + Send;
}

#[derive(Debug, Default)]
pub struct MemoryDialogueStore {
    entries: Mutex<HashMap<DialogueScope, Value>>,
    max_entries: Option<usize>,
}

impl MemoryDialogueStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn bounded(max_entries: usize) -> Self {
        Self {
            max_entries: Some(max_entries),
            ..Self::default()
        }
    }

    pub fn len(&self) -> usize {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl DialogueStore for MemoryDialogueStore {
    fn load_raw(
        &self,
        scope: &DialogueScope,
    ) -> impl Future<Output = Result<Option<Value>, DialogueStoreError>> + Send {
        let value = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(scope)
            .cloned();
        std::future::ready(Ok(value))
    }

    fn save_raw(
        &self,
        scope: &DialogueScope,
        value: Value,
    ) -> impl Future<Output = Result<(), DialogueStoreError>> + Send {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.max_entries.is_some_and(|max| entries.len() >= max) && !entries.contains_key(scope)
        {
            return std::future::ready(Err(DialogueStoreError::Storage {
                detail: "dialogue store capacity reached".to_owned(),
            }));
        }
        entries.insert(scope.clone(), value);
        std::future::ready(Ok(()))
    }

    fn clear(
        &self,
        scope: &DialogueScope,
    ) -> impl Future<Output = Result<(), DialogueStoreError>> + Send {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(scope);
        std::future::ready(Ok(()))
    }
}

#[derive(Debug)]
pub struct Dialogue<'a, D> {
    store: &'a D,
    scope: DialogueScope,
}

impl<'a, D: DialogueStore> Dialogue<'a, D> {
    pub const fn new(store: &'a D, scope: DialogueScope) -> Self {
        Self { store, scope }
    }

    pub const fn scope(&self) -> &DialogueScope {
        &self.scope
    }

    pub async fn get<T: DeserializeOwned>(&self) -> Result<Option<T>, DialogueStoreError> {
        let Some(raw) = self.store.load_raw(&self.scope).await? else {
            return Ok(None);
        };
        serde_json::from_value(raw)
            .map(Some)
            .map_err(|err| DialogueStoreError::Codec {
                detail: err.to_string(),
            })
    }

    pub async fn set<T: Serialize + Sync>(&self, value: &T) -> Result<(), DialogueStoreError> {
        let raw = serde_json::to_value(value).map_err(|err| DialogueStoreError::Codec {
            detail: err.to_string(),
        })?;
        self.store.save_raw(&self.scope, raw).await
    }

    pub async fn clear(&self) -> Result<(), DialogueStoreError> {
        self.store.clear(&self.scope).await
    }
}
