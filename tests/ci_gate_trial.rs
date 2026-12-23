//! Throwaway CI Gate trial. Never merge.

#[test]
fn trial_fails_only_on_github_actions() {
    assert!(
        std::env::var_os("GITHUB_ACTIONS").is_none(),
        "deliberate CI Gate trial failure"
    );
}
