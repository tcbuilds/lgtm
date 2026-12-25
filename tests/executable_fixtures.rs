//! Executable fixtures must be runnable while other threads are spawning.

#![cfg(target_os = "linux")]

mod common;

use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use common::TempRepo;

const SPAWNING_THREADS: usize = 3;
const SCRIPTS: usize = 300;

/// Raises the stop flag when dropped, so a panicking assertion still ends the
/// spawning threads and the scope can join them.
struct StopOnDrop<'a>(&'a AtomicBool);

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Every spawn forks this process; a fork that inherits a fixture's write
/// descriptor makes running that fixture fail with "Text file busy".
#[test]
fn fresh_executables_run_while_other_threads_fork() {
    let repo = TempRepo::new();
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let _stop_on_exit = StopOnDrop(&stop);
        for _ in 0..SPAWNING_THREADS {
            scope.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    let status = Command::new("/bin/true").status().expect("true spawns");
                    assert!(status.success());
                }
            });
        }
        for index in 0..SCRIPTS {
            let name = format!("script-{index}");
            repo.write_executable(&name, "#!/bin/sh\nexit 0\n");
            let status = Command::new(repo.path().join(&name))
                .status()
                .unwrap_or_else(|error| panic!("{name} failed to spawn: {error}"));
            assert!(status.success(), "{name}: {status}");
        }
    });
}
