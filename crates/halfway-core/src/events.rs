//! ProgressSink trait, plain event structs, and CancelToken.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ProgressEvent {
    pub units_done: u64,
    pub units_total: u64,
    pub archive_remaining_bytes: u64,
    pub extracted_bytes: u64,
    pub total_uncompressed_bytes: u64,
    pub current_path: String,
    pub crossed_halfway: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EngineState {
    Planning,
    Verifying,
    Running,
    Paused,
    Restored,
    Completed,
    Failed,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StateEvent {
    pub state: EngineState,
    pub message: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WarningEvent {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ErrorEvent {
    pub message: String,
}

pub trait ProgressSink: Send + Sync {
    fn on_progress(&self, _event: ProgressEvent) {}
    fn on_state(&self, _event: StateEvent) {}
    fn on_warning(&self, _event: WarningEvent) {}
    fn on_error(&self, _event: ErrorEvent) {}
}

#[derive(Debug, Default)]
pub struct NoopSink;

impl ProgressSink for NoopSink {}
