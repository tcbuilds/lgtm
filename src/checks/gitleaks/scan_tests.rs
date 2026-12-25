//! Aggregation across files under shared time limits: a failed scan hides no
//! finding, and later files are still scanned while time remains.

use super::*;
use crate::checks::Status;

const CRASH: &str = "gitleaks exited with status 1";

fn finding() -> ScanOutcome {
    let report = r#"[{"RuleID":"r","Description":"d","File":"/a.py","StartLine":1}]"#;
    ScanOutcome::Findings(serde_json::from_str(report).expect("representative report parses"))
}

fn crash() -> ScanOutcome {
    ScanOutcome::Unverified(CRASH.to_string())
}

fn clean() -> ScanOutcome {
    ScanOutcome::Findings(Vec::new())
}

fn combine(outcomes: Vec<ScanOutcome>) -> crate::checks::EnforcementResult {
    conclude(outcomes.into_iter(), Some("gitleaks test".to_string()))
}

#[test]
fn findings_outrank_an_unscanned_file_in_either_order() {
    for outcomes in [vec![crash(), finding()], vec![finding(), crash()]] {
        let result = combine(outcomes);
        assert_eq!(result.status, Status::Failed);
        assert_eq!(result.locations.len(), 1);
        assert!(result.message.contains("could not be scanned"));
        assert!(result.message.contains(CRASH));
    }
}

#[test]
fn findings_beside_a_rule_free_file_say_the_list_is_incomplete() {
    let result = combine(vec![ScanOutcome::NoRules, finding()]);
    assert_eq!(result.status, Status::Failed);
    assert!(result.message.contains("loads no detection rules"));
}

#[test]
fn a_complete_scan_does_not_claim_to_be_incomplete() {
    let result = combine(vec![finding(), clean()]);
    assert!(!result.message.contains("could not be scanned"));
}

#[test]
fn an_unscanned_file_outranks_clean_and_rule_free_files() {
    for outcomes in [
        vec![crash(), ScanOutcome::NoRules],
        vec![ScanOutcome::NoRules, crash()],
        vec![clean(), crash()],
        vec![crash(), clean()],
    ] {
        let result = combine(outcomes);
        assert_eq!(result.status, Status::Unverified);
        assert_eq!(
            result.message,
            format!("Secret scan could not run ({CRASH}).")
        );
        assert!(
            result
                .remediation
                .is_some_and(|text| text.contains("install gitleaks"))
        );
    }
}

#[test]
fn the_first_reason_is_reported_without_control_characters() {
    let first = ScanOutcome::Unverified("first\nreason".to_string());
    let result = combine(vec![finding(), first, crash()]);
    assert!(result.message.contains("firstreason"));
    assert!(!result.message.contains('\n'));
    assert!(!result.message.contains(CRASH));
}

/// A scanner that crashes on `crash` files and reports a finding on any other.
#[cfg(unix)]
#[test]
fn the_scan_continues_past_a_crashing_file() {
    let root = std::env::temp_dir().join(format!("lgtm-scan-loop-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("fixture directory");
    let binary = root.join("gitleaks");
    crate::test_executable::write_executable(&binary, FAKE_GITLEAKS);
    let files: Vec<String> = ["crash.py", "leak.py"]
        .map(|name| {
            std::fs::write(root.join(name), "value = 1\n").expect("fixture writable");
            root.join(name).to_string_lossy().into_owned()
        })
        .to_vec();
    let binary = binary.to_string_lossy();
    for deadline in [None, Some(deadline_after(Duration::from_secs(60)))] {
        let result = scan_files(&binary, &root, &files, ScanBudget::new(deadline));
        assert_eq!(result.status, Status::Failed, "{}", result.message);
        assert!(result.message.contains(CRASH), "{}", result.message);
    }
    std::fs::remove_dir_all(root).ok();
}

#[cfg(unix)]
const FAKE_GITLEAKS: &str = r#"#!/bin/sh
[ "$1" = version ] && { echo 8.0.0; exit 0; }
while [ $# -gt 0 ]; do
  case "$1" in
    --report-path) report=$2; shift ;;
    --source) source=$2; shift ;;
  esac
  shift
done
case "$source" in *crash*) exit 1 ;; esac
printf '[{"RuleID":"r","Description":"d","File":"%s","StartLine":1}]' "$source" > "$report"
exit 2
"#;

fn short_budget(enclosing: Option<Instant>) -> ScanBudget {
    ScanBudget {
        enclosing,
        per_file: Duration::from_millis(100),
        after_hang: Duration::from_millis(100),
        version_probe: Duration::from_millis(100),
        failure_allowance: Duration::from_millis(200),
        hung: false,
    }
}

/// Limits far apart, so that which one was granted does not depend on timing.
fn roomy_budget() -> ScanBudget {
    ScanBudget {
        per_file: Duration::from_secs(60),
        after_hang: Duration::from_secs(5),
        failure_allowance: Duration::from_secs(120),
        ..short_budget(None)
    }
}

/// Time the budget grants the next file, measured from just before asking.
fn next_grant(budget: &mut ScanBudget) -> Duration {
    let asked = Instant::now();
    let mut granted = Duration::ZERO;
    budget.run(|deadline| {
        granted = deadline.saturating_duration_since(asked);
        clean()
    });
    granted
}

/// Between `after_hang` and `per_file` of `roomy_budget`, far from both.
const BETWEEN_LIMITS: Duration = Duration::from_secs(30);

/// A scan that hangs until it is killed at its deadline.
fn hang(deadline: Instant) -> ScanOutcome {
    std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
    crash()
}

#[test]
fn hanging_files_share_one_time_allowance() {
    let mut budget = short_budget(None);
    let mut started = 0;
    let result = conclude(
        (0..20).map(|_| {
            budget.run(|deadline| {
                started += 1;
                hang(deadline)
            })
        }),
        None,
    );
    assert_eq!(result.status, Status::Unverified);
    // Twenty files would otherwise cost twenty timeouts.
    assert!((1..=2).contains(&started), "{started}");
}

#[test]
fn a_file_after_one_hang_is_still_scanned() {
    // An allowance far above the hang, so that oversleeping cannot empty it.
    let mut budget = ScanBudget {
        failure_allowance: Duration::from_secs(30),
        ..short_budget(None)
    };
    let outcomes = vec![budget.run(hang), budget.run(|_| finding())];
    assert_eq!(combine(outcomes).status, Status::Failed);
}

#[test]
fn healthy_files_do_not_use_the_failure_allowance() {
    let mut budget = short_budget(None);
    for _ in 0..3 {
        budget.run(|deadline| {
            hang(deadline);
            clean()
        });
    }
    assert_eq!(budget.failure_allowance, Duration::from_millis(200));
}

#[test]
fn the_enclosing_deadline_bounds_every_file() {
    let deadline = Instant::now();
    let mut budget = short_budget(Some(deadline));
    let outcome = budget.run(|_| panic!("nothing starts after the deadline"));
    assert!(matches!(outcome, ScanOutcome::Unverified(_)));

    // Sooner than the file's own limit, yet too far off to pass before `run`.
    let soon = deadline_after(Duration::from_secs(30));
    let mut budget = ScanBudget {
        per_file: Duration::from_secs(60),
        failure_allowance: Duration::from_secs(60),
        ..short_budget(Some(soon))
    };
    let mut granted = None;
    budget.run(|own| {
        granted = Some(own);
        clean()
    });
    assert_eq!(granted, Some(soon));
}

#[test]
fn a_missing_binary_is_not_retried_for_later_files() {
    let mut started = 0;
    let outcomes = (0..3).map(|_| {
        started += 1;
        ScanOutcome::MissingBinary
    });
    let result = conclude(outcomes, None);
    assert_eq!(started, 1);
    assert_eq!(result.status, Status::Unverified);
    assert!(result.message.contains("binary not found"));

    let missing = format!("/lgtm-missing-gitleaks-{}", std::process::id());
    let deadline = deadline_after(Duration::from_secs(5));
    let repository = Repository::resolve(&std::env::temp_dir()).expect("temp dir resolves");
    let outcome = run_gitleaks(&missing, &repository, "/a.py", deadline);
    assert!(matches!(outcome, ScanOutcome::MissingBinary));
}

#[test]
fn a_timeout_shortens_the_limit_for_later_files() {
    let mut budget = ScanBudget {
        per_file: Duration::from_millis(100),
        ..roomy_budget()
    };
    budget.run(hang);
    budget.per_file = Duration::from_secs(60);
    assert!(next_grant(&mut budget) < BETWEEN_LIMITS);
}

#[test]
fn a_quick_crash_keeps_the_full_limit() {
    let mut budget = roomy_budget();
    budget.run(|_| crash());
    assert!(next_grant(&mut budget) > BETWEEN_LIMITS);
}

#[cfg(unix)]
#[test]
fn a_hung_version_probe_is_charged_but_keeps_the_full_limit() {
    let root = std::env::temp_dir().join(format!("lgtm-hung-version-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("fixture directory");
    let binary = root.join("gitleaks");
    crate::test_executable::write_executable(&binary, "#!/bin/sh\nexec /bin/sleep 30\n");
    let mut budget = roomy_budget();
    let version = budget.probe_version(&binary.to_string_lossy());
    std::fs::remove_dir_all(root).ok();
    assert_eq!(version, None);
    assert!(budget.failure_allowance <= Duration::from_millis(119_900));
    // The probe has its own limit, far below a file's 60 seconds.
    assert!(budget.failure_allowance >= Duration::from_secs(105));
    assert!(next_grant(&mut budget) > BETWEEN_LIMITS);
}

#[test]
fn files_skipped_for_lack_of_time_are_announced() {
    let note = "Remaining files were skipped";
    for (outcomes, status) in [
        (vec![crash(), ScanOutcome::Skipped], Status::Unverified),
        (
            vec![finding(), crash(), ScanOutcome::Skipped],
            Status::Failed,
        ),
        (vec![ScanOutcome::Skipped], Status::Unverified),
    ] {
        let result = combine(outcomes);
        assert_eq!(result.status, status);
        assert!(result.message.contains(note), "{}", result.message);
    }
    assert!(!combine(vec![finding(), crash()]).message.contains(note));

    let mut budget = roomy_budget();
    budget.failure_allowance = Duration::ZERO;
    let outcome = budget.run(|_| panic!("nothing starts without time"));
    assert!(matches!(outcome, ScanOutcome::Skipped));
}

#[test]
fn text_planted_in_a_bad_report_never_reaches_the_message() {
    let planted = "PLANTED-INSTRUCTION";
    let path = std::env::temp_dir().join(format!("lgtm-planted-{}.json", std::process::id()));
    let report =
        format!(r#"[{{"RuleID":"r","Description":"d","File":"/a","StartLine":"{planted}"}}]"#);
    std::fs::write(&path, report).expect("fixture writable");
    let outcome = super::report::classify_exit(Some(2), &path);
    std::fs::remove_file(path).ok();
    let result = combine(vec![finding(), outcome]);
    assert!(
        result
            .message
            .contains("could not parse gitleaks report (line 1")
    );
    assert!(!result.message.contains(planted), "{}", result.message);
}
