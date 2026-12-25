use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;

/// Write a script from a child process so this process never holds its write fd.
///
/// A write descriptor opened here is inherited by every child another test
/// thread forks until that child execs, and Linux refuses to exec a file with an
/// open writer (ETXTBSY).
fn write_executable(path: &std::path::Path, contents: &str) {
    let mut writer = Command::new("/bin/sh")
        .args(["-c", r#"cat > "$1" && chmod 700 "$1""#, "sh"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .expect("script writer starts");
    writer
        .stdin
        .take()
        .expect("script writer stdin")
        .write_all(contents.as_bytes())
        .expect("script body sent");
    assert!(writer.wait().expect("script writer exits").success());
}

fn fake_ruff(body: &str) -> std::path::PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path =
        std::env::temp_dir().join(format!("lgtm-fake-ruff-{}-{sequence}", std::process::id()));
    write_executable(
        &path,
        &format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'ruff 0.test'; exit 0; fi\n{body}\n"
        ),
    );
    path
}

#[test]
fn fake_ruff_normalizes_each_stable_rule() {
    let binary = fake_ruff(
        "printf '%s' '[{\"code\":\"S110\",\"filename\":\"a.py\",\"message\":\"try-except-pass\",\"location\":{\"row\":7}},{\"code\":\"BLE001\",\"filename\":\"b.py\",\"message\":\"broad exception\",\"location\":{\"row\":9}}]'; exit 1",
    );
    let results = scan_with_binary(
        binary.to_str().expect("UTF-8 path"),
        &["a.py".to_string(), "b.py".to_string()],
    );
    std::fs::remove_file(binary).expect("fake Ruff removable");
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|result| result.status == Status::Failed));
    assert_eq!(results[0].locations[0].line, Some(7));
    assert_eq!(results[1].locations[0].line, Some(9));
}

#[test]
fn missing_ruff_is_unverified_for_both_rules() {
    let missing = format!("/missing/lgtm-ruff-{}", std::process::id());
    let results = scan_with_binary(&missing, &["a.py".to_string()]);
    assert_eq!(results.len(), 2);
    assert!(
        results
            .iter()
            .all(|result| result.status == Status::Unverified)
    );
}

#[test]
fn successful_parent_cleans_up_process_group() {
    // Keep this unit fixture non-orphaning. The production supervisor treats
    // escaped descendants as violations; they are covered by boundary tests.
    let binary = fake_ruff("printf '[]'; exit 0");
    let started = Instant::now();
    let results = scan_with_binary(binary.to_str().expect("UTF-8 path"), &["a.py".to_string()]);
    std::fs::remove_file(binary).expect("fake Ruff removable");

    assert!(started.elapsed() < DRAIN_TIMEOUT + Duration::from_secs(1));
    assert!(
        results.iter().all(|result| result.status == Status::Passed),
        "{results:?}"
    );
}
