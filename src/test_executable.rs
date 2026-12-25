//! Executable fixtures for unit tests.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use crate::checks::gitleaks::runner::run_captured;

/// Write an executable fixture without this process ever holding its write
/// descriptor. A concurrent test's fork inherits such a descriptor until it
/// execs, and Linux refuses to exec a file that is open for writing (ETXTBSY).
pub(crate) fn write_executable(path: &Path, contents: &str) {
    let source = path.with_extension("source");
    std::fs::write(&source, contents).expect("fixture source writable");
    let mut copy = Command::new("cp");
    copy.arg(&source).arg(path);
    let code = run_captured(copy).and_then(|(code, _)| code);
    assert_eq!(code, Some(0), "fixture copy failed");
    std::fs::remove_file(source).expect("fixture source removable");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
        .expect("fixture executable");
}
