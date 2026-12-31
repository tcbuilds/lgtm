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

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use serde_json::Value;

const CHILD_DEADLINE: Duration = Duration::from_secs(60);
/// How long a killed child may take to disappear.
const CLEANUP_DEADLINE: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_millis(10);
/// The most output kept from each stream.
const MAX_CAPTURE_BYTES: u64 = 1024 * 1024;

/// Run a noninteractive command, and return its output whatever its status. A
/// child that stalls or floods a stream is killed and reaped, and the test
/// fails; its own descendants are not killed, but cannot hold the test up.
///
/// The streams go to regular files, which cannot fill up as a pipe can. They are
/// outside the project and HOME that a test compares.
#[track_caller]
pub fn bounded_output(command: &mut Command) -> Output {
    run_bounded(command, Stdio::null(), &TempRepo::new())
}

/// [`bounded_output`] for a command that reads `stdin_bytes`. They are staged in
/// a file first, so a child that never reads them cannot block this process.
#[track_caller]
pub fn bounded_output_with_stdin(command: &mut Command, stdin_bytes: &[u8]) -> Output {
    let captures = TempRepo::new();
    let path = captures.path().join("stdin");
    std::fs::write(&path, stdin_bytes).expect("stdin file should be writable");
    let stdin = File::open(&path).expect("stdin file should open");
    run_bounded(command, Stdio::from(stdin), &captures)
}

#[track_caller]
fn run_bounded(command: &mut Command, stdin: Stdio, captures: &TempRepo) -> Output {
    let [stdout, stderr] = ["stdout", "stderr"].map(|name| captures.path().join(name));
    let create = |path: &Path| File::create(path).expect("capture file should be creatable");
    let program = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .stdin(stdin)
        .stdout(create(&stdout))
        .stderr(create(&stderr))
        .spawn()
        .unwrap_or_else(|error| panic!("{program} did not start: {error}"));
    let deadline = Instant::now() + CHILD_DEADLINE;
    let status = loop {
        let failure = match child.try_wait() {
            Ok(Some(status)) => break status,
            Err(error) => format!("status is unavailable ({error})"),
            Ok(None) if [&stdout, &stderr].into_iter().any(|path| is_flooded(path)) => {
                format!("a stream exceeded {MAX_CAPTURE_BYTES} bytes")
            }
            Ok(None) if Instant::now() >= deadline => format!("exceeded {CHILD_DEADLINE:?}"),
            Ok(None) => {
                std::thread::sleep(POLL_INTERVAL);
                continue;
            }
        };
        panic!("{program}: {failure}; {}", stop(&mut child));
    };
    Output {
        status,
        stdout: read_capture(&program, &stdout),
        stderr: read_capture(&program, &stderr),
    }
}

fn is_flooded(capture: &Path) -> bool {
    std::fs::metadata(capture).is_ok_and(|metadata| metadata.len() > MAX_CAPTURE_BYTES)
}

/// Kill and reap a child, which may exit first, and describe the result.
fn stop(child: &mut Child) -> String {
    let killed = child.kill();
    let deadline = Instant::now() + CLEANUP_DEADLINE;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return format!("reaped with {status}"),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(POLL_INTERVAL),
            unreaped => return format!("not reaped: kill={killed:?} wait={unreaped:?}"),
        }
    }
}

#[track_caller]
fn read_capture(program: &str, capture: &Path) -> Vec<u8> {
    let mut bytes = Vec::new();
    File::open(capture)
        .expect("capture file should open")
        .take(MAX_CAPTURE_BYTES + 1)
        .read_to_end(&mut bytes)
        .expect("capture file should be readable");
    assert!(
        bytes.len() as u64 <= MAX_CAPTURE_BYTES,
        "{program}: a stream exceeded {MAX_CAPTURE_BYTES} bytes"
    );
    bytes
}

/// Run `lgtm update` pinned to the running version. It takes the no-download
/// branch, which still re-executes this binary's `refresh` from `cwd`.
pub fn update_current(home: &Path, cwd: &Path) {
    let output = bounded_output(
        Command::new(env!("CARGO_BIN_EXE_lgtm"))
            .args([
                "update",
                "--version",
                concat!("v", env!("CARGO_PKG_VERSION")),
            ])
            .current_dir(cwd)
            .env("HOME", home)
            .env_remove("PI_CODING_AGENT_DIR")
            .env_remove("PI_SUBAGENT_EXTRA_AGENT_DIRS"),
    );
    assert!(output.status.success(), "update failed: {output:?}");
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

    let copied = bounded_output(Command::new("cp").arg(source).arg(destination));
    assert!(
        copied.status.success(),
        "executable fixture copy failed: {copied:?}"
    );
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
