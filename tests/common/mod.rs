//! Shared test-support fixtures for the integration test binaries.
//!
//! [`TempRepo`] is a process- and counter-unique temporary directory removed on
//! drop, used by the `init` and `session-start` integration tests as a throwaway
//! repo root so filesystem effects and config presence are exercised end to end
//! without touching the real repo. Centralizing it here keeps the two test
//! binaries from carrying divergent copies of the same fixture.
//!
//! Each integration test binary compiles this module independently and uses a
//! subset of its methods, so unused-method warnings here are expected and
//! silenced: a helper unused by one binary is still used by another.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;

/// Run `lgtm update` pinned to the running version. It takes the no-download
/// branch, which still re-executes this binary's `refresh` from `cwd`.
pub fn update_current(home: &Path, cwd: &Path) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lgtm"))
        .args([
            "update",
            "--version",
            concat!("v", env!("CARGO_PKG_VERSION")),
        ])
        .current_dir(cwd)
        .env("HOME", home)
        .env_remove("PI_CODING_AGENT_DIR")
        .env_remove("PI_SUBAGENT_EXTRA_AGENT_DIRS")
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("update starts");
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(status) = child.try_wait().expect("update status") {
            assert!(status.success(), "update failed: {status:?}");
            return;
        }
        if Instant::now() >= deadline {
            child.kill().expect("terminate stalled update");
            child.wait().expect("reap stalled update");
            panic!("update exceeded its sixty-second deadline");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Monotonic counter making concurrent temp directory names unique.
static COUNTER: AtomicU32 = AtomicU32::new(0);

/// Copy `source` to an executable `destination` through a `cp` child.
///
/// Tests run as threads, so a concurrent test's fork inherits any write
/// descriptor this process holds until it execs, and Linux refuses to exec a
/// file that is open for writing (ETXTBSY). The child's descriptor is never ours
/// to leak.
#[cfg(unix)]
pub fn copy_executable(source: &Path, destination: &Path) {
    use std::os::unix::fs::PermissionsExt;

    let status = std::process::Command::new("cp")
        .arg(source)
        .arg(destination)
        .status()
        .expect("cp should run");
    assert!(status.success(), "executable fixture copy failed: {status}");
    std::fs::set_permissions(destination, std::fs::Permissions::from_mode(0o755))
        .expect("fixture should become executable");
}

/// Write an executable script, creating parent directories, without this process
/// ever opening `path` for writing (see [`copy_executable`]).
#[cfg(unix)]
pub fn write_executable(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("parent dir should be creatable");
    }
    let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut source = path.as_os_str().to_owned();
    source.push(format!(".source-{unique}"));
    let source = PathBuf::from(source);
    std::fs::write(&source, contents).expect("fixture source should be writable");
    copy_executable(&source, path);
    std::fs::remove_file(source).expect("fixture source should be removable");
}

/// A uniquely named temporary directory that is removed when dropped.
pub struct TempRepo {
    path: PathBuf,
}

impl TempRepo {
    /// Create an empty temporary directory unique to this process and call.
    pub fn new() -> Self {
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let name = format!("lgtm-it-{}-{unique}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&path).expect("temp dir should be creatable");
        Self { path }
    }

    /// The root path a command runs against.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Write a file relative to the temp root, creating parent directories.
    pub fn write(&self, relative: &str, contents: &str) {
        let target = self.path.join(relative);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).expect("parent dir should be creatable");
        }
        std::fs::write(target, contents).expect("fixture file should be writable");
    }

    /// Write an executable script relative to the temp root (see [`write_executable`]).
    #[cfg(unix)]
    pub fn write_executable(&self, relative: &str, contents: &str) {
        write_executable(&self.path.join(relative), contents);
    }

    /// Read a file relative to the temp root as a string.
    pub fn read(&self, relative: &str) -> String {
        std::fs::read_to_string(self.path.join(relative)).expect("file should be readable")
    }

    /// Read and parse a JSON file relative to the temp root.
    pub fn read_json(&self, relative: &str) -> Value {
        serde_json::from_str(&self.read(relative)).expect("file should be valid JSON")
    }

    /// True when a path relative to the temp root exists.
    pub fn exists(&self, relative: &str) -> bool {
        self.path.join(relative).exists()
    }
}

impl Drop for TempRepo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}
