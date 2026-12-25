//! The pre-edit diff baseline shared by the PostToolUse and Stop hooks.

use std::collections::BTreeSet;
use std::path::Path;

/// What the recorded baseline says to one session.
pub(super) enum DiffBaseline {
    /// Files already changed before this session's first edit.
    Recorded(BTreeSet<String>),
    /// A well-formed baseline that another session recorded.
    OtherSession,
    /// Missing, unreadable, or malformed.
    Unavailable,
}

impl DiffBaseline {
    /// This session's files; `None` leaves comparisons unverified.
    pub(super) fn recorded(self) -> Option<BTreeSet<String>> {
        match self {
            Self::Recorded(files) => Some(files),
            Self::OtherSession | Self::Unavailable => None,
        }
    }
}

pub(super) fn read_diff_baseline(root: &Path, session_id: Option<&str>) -> DiffBaseline {
    let path = root.join(".lgtm/evidence/current-task.baseline.json");
    let raw = crate::fsutil::read_optional_bounded(&path, 256 * 1_024);
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return DiffBaseline::Unavailable;
    };
    let files = value
        .get("diff_files_before")
        .and_then(serde_json::Value::as_array)
        .and_then(|files| {
            files
                .iter()
                .map(|file| file.as_str().map(str::to_string))
                .collect::<Option<BTreeSet<_>>>()
        });
    let (Some(recorded), Some(files)) = (value.get("session_id"), files) else {
        return DiffBaseline::Unavailable;
    };
    if recorded.as_str() == session_id {
        DiffBaseline::Recorded(files)
    } else if recorded.is_string() || recorded.is_null() {
        DiffBaseline::OtherSession
    } else {
        DiffBaseline::Unavailable
    }
}
