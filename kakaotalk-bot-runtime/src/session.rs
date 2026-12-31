use std::collections::BTreeMap;
use std::fmt;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecord {
    pub session_id: String,
    pub committed_sequence: u64,
    pub generation: u64,
}

impl fmt::Debug for SessionRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionRecord")
            .field("session_id", &"[REDACTED]")
            .field("committed_sequence", &self.committed_sequence)
            .field("generation", &self.generation)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum SessionStoreError {
    #[error("session store error: {detail}")]
    Storage { detail: String },
}

pub trait SessionStore: Send + Sync {
    fn load(&self)
    -> impl Future<Output = Result<Option<SessionRecord>, SessionStoreError>> + Send;

    fn save(
        &self,
        record: SessionRecord,
    ) -> impl Future<Output = Result<(), SessionStoreError>> + Send;

    fn clear(&self) -> impl Future<Output = Result<(), SessionStoreError>> + Send;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct NoopSessionStore;

impl SessionStore for NoopSessionStore {
    fn load(
        &self,
    ) -> impl Future<Output = Result<Option<SessionRecord>, SessionStoreError>> + Send {
        std::future::ready(Ok(None))
    }

    fn save(
        &self,
        _record: SessionRecord,
    ) -> impl Future<Output = Result<(), SessionStoreError>> + Send {
        std::future::ready(Ok(()))
    }

    fn clear(&self) -> impl Future<Output = Result<(), SessionStoreError>> + Send {
        std::future::ready(Ok(()))
    }
}

#[derive(Debug, Default)]
pub struct MemorySessionStore {
    state: Mutex<Option<SessionRecord>>,
}

impl MemorySessionStore {
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(None),
        }
    }

    pub const fn with_initial(record: SessionRecord) -> Self {
        Self {
            state: Mutex::new(Some(record)),
        }
    }

    pub fn snapshot(&self) -> Option<SessionRecord> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl SessionStore for MemorySessionStore {
    fn load(
        &self,
    ) -> impl Future<Output = Result<Option<SessionRecord>, SessionStoreError>> + Send {
        std::future::ready(Ok(self.snapshot()))
    }

    fn save(
        &self,
        record: SessionRecord,
    ) -> impl Future<Output = Result<(), SessionStoreError>> + Send {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = Some(record);
        std::future::ready(Ok(()))
    }

    fn clear(&self) -> impl Future<Output = Result<(), SessionStoreError>> + Send {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = None;
        std::future::ready(Ok(()))
    }
}

#[derive(Debug, Clone)]
pub struct SequenceTracker {
    generation: u64,
    epoch: u64,
    committed: u64,
    blocked_at: Option<u64>,
    slots: BTreeMap<u64, bool>,
}

impl SequenceTracker {
    pub const fn new(generation: u64, committed: u64) -> Self {
        Self {
            generation,
            epoch: 0,
            committed,
            blocked_at: None,
            slots: BTreeMap::new(),
        }
    }

    pub const fn generation(&self) -> u64 {
        self.generation
    }

    pub const fn epoch(&self) -> u64 {
        self.epoch
    }

    pub const fn committed_sequence(&self) -> u64 {
        self.committed
    }

    pub const fn blocked_at(&self) -> Option<u64> {
        self.blocked_at
    }

    pub const fn in_flight_count(&self) -> usize {
        self.slots.len()
    }

    pub fn on_resumed(&mut self) {
        self.epoch = self.epoch.saturating_add(1);
        self.blocked_at = None;
        self.slots.clear();
    }

    pub fn reset_generation(&mut self, generation: u64) {
        self.generation = generation;
        self.epoch = 0;
        self.committed = 0;
        self.blocked_at = None;
        self.slots.clear();
    }

    pub fn register(&mut self, sequence: u64) {
        if sequence > self.committed && self.blocked_at.is_none_or(|b| sequence < b) {
            self.slots.entry(sequence).or_insert(false);
        }
    }

    pub fn mark_failed(&mut self, generation: u64, sequence: u64) {
        self.mark_failed_in_epoch(generation, self.epoch, sequence);
    }

    pub fn mark_failed_in_epoch(&mut self, generation: u64, epoch: u64, sequence: u64) {
        if generation != self.generation || epoch != self.epoch || sequence <= self.committed {
            return;
        }
        let next_blocked = self.blocked_at.map_or(sequence, |b| b.min(sequence));
        self.blocked_at = Some(next_blocked);
        self.slots.retain(|&seq, _| seq < next_blocked);
    }

    pub fn mark_admitted(&mut self, generation: u64, sequence: u64) -> Option<u64> {
        self.mark_admitted_in_epoch(generation, self.epoch, sequence)
    }

    pub fn mark_admitted_in_epoch(
        &mut self,
        generation: u64,
        epoch: u64,
        sequence: u64,
    ) -> Option<u64> {
        if generation != self.generation
            || epoch != self.epoch
            || sequence <= self.committed
            || self.blocked_at.is_some_and(|b| sequence >= b)
        {
            return None;
        }
        self.slots.insert(sequence, true);
        let mut advanced = None;
        while let Some((&first_seq, &done)) = self.slots.first_key_value() {
            if self.committed.checked_add(1) != Some(first_seq) {
                self.blocked_at = self.committed.checked_add(1);
                self.slots.clear();
                break;
            }
            if !done {
                break;
            }
            self.slots.pop_first();
            self.committed = first_seq;
            advanced = Some(first_seq);
        }
        advanced
    }
}
