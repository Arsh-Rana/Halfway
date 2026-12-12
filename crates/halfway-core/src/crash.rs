//! Crash injection hook controlled by `HALFWAY_CRASH_AT`.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrashPoint {
    BeforeWrite,
    AfterWrite,
    AfterFsync,
    AfterRename,
    BeforeTruncate,
    AfterTruncate,
    MidJournal,
}

impl CrashPoint {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BeforeWrite => "before_write",
            Self::AfterWrite => "after_write",
            Self::AfterFsync => "after_fsync",
            Self::AfterRename => "after_rename",
            Self::BeforeTruncate => "before_truncate",
            Self::AfterTruncate => "after_truncate",
            Self::MidJournal => "mid_journal",
        }
    }
}

pub fn maybe_crash(point: CrashPoint) {
    if let Ok(val) = std::env::var("HALFWAY_CRASH_AT") {
        if val == point.as_str() {
            std::process::abort();
        }
    }
}
