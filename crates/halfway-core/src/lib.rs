//! Halfway core extraction engine.
//!
//! Exposes `Engine::plan()`, `Engine::run()`, `Engine::resume()`, and `Engine::restore()`.
//! No UI, no Tauri, no stdout prints.

pub mod crash;
pub mod events;
pub mod executor;
pub mod journal;
pub mod planner;
pub mod restore;
pub mod safety;

pub use events::{
    CancelToken, EngineState, ErrorEvent, NoopSink, ProgressEvent, ProgressSink, StateEvent,
    WarningEvent,
};
pub use executor::{execute_resume, execute_run, ExecutorError, RunRequest, RunSummary};
pub use planner::{build_plan, CollisionPolicy, ExtractMode, Plan, PlanRequest, PlannerError};
pub use restore::{restore_archive, RestoreError, RestoreSummary};

use halfway_formats::open_format;
use halfway_platform::Fs;
use std::path::Path;
use std::sync::Arc;

pub struct Engine {
    fs: Arc<dyn Fs>,
}

impl Engine {
    pub fn new(fs: Arc<dyn Fs>) -> Self {
        Self { fs }
    }

    pub fn plan(&self, req: &PlanRequest) -> Result<Plan, PlannerError> {
        let fmt = open_format(&req.archive_path)?;
        build_plan(fmt.as_ref(), self.fs.as_ref(), req)
    }

    pub fn run(
        &self,
        req: &RunRequest,
        sink: &dyn ProgressSink,
        cancel: &CancelToken,
    ) -> Result<RunSummary, ExecutorError> {
        execute_run(self.fs.as_ref(), req, sink, cancel)
    }

    pub fn resume(
        &self,
        archive_path: &Path,
        password: Option<&[u8]>,
        sink: &dyn ProgressSink,
        cancel: &CancelToken,
    ) -> Result<RunSummary, ExecutorError> {
        execute_resume(self.fs.as_ref(), archive_path, password, sink, cancel)
    }

    pub fn restore(
        &self,
        archive_path: &Path,
        sink: &dyn ProgressSink,
    ) -> Result<RestoreSummary, RestoreError> {
        restore_archive(self.fs.as_ref(), archive_path, sink)
    }
}
