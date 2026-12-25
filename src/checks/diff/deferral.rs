//! Rules that one edit cannot judge, deferred out of PostToolUse.

use super::super::{EnforcementResult, Status};

const PRESERVE_RULE: &str = "preserve-unrelated-user-changes";

const DEFERRED_SUFFIX: &str = " Not judged on a single edit.";

pub(super) fn defer_slice_completion(results: &mut [EnforcementResult]) {
    for result in results {
        if result.status == Status::Failed && result.rule_id == PRESERVE_RULE {
            // One edit cannot attribute the session's other edits to anyone.
            result.status = Status::Skipped;
            result.remediation = None;
            result.message.push_str(DEFERRED_SUFFIX);
        }
    }
}

/// Skip the preserve rule when the only baseline belongs to another session.
///
/// Failed git collection stays unverified.
pub fn skip_foreign_baseline(results: &mut [EnforcementResult]) {
    for result in results {
        if result.status == Status::Unverified
            && result.rule_id == PRESERVE_RULE
            && result.message == super::preserve_message(None)
        {
            result.status = Status::Skipped;
            result.message = format!(
                "Another session's pre-edit baseline was found, so this edit was not compared against it.{DEFERRED_SUFFIX}"
            );
        }
    }
}

/// Defer a missing test association until the slice is complete.
///
/// Associations that could not be classified, and failed git collection, stay
/// unverified.
pub fn defer_missing_association(results: &mut [EnforcementResult]) {
    for result in results {
        let findings = &result.evidence.finding_descriptions;
        let missing = findings.iter().any(|finding| {
            finding
                .strip_prefix("missing_test_source_paths=")
                .is_some_and(|paths| !paths.is_empty())
        });
        let unclassified = findings
            .iter()
            .any(|finding| finding.starts_with("unverified_paths="));
        if result.status == Status::Unverified
            && matches!(
                result.rule_id.as_str(),
                "regression-test-required" | "new-behavior-tests-required"
            )
            && missing
            && !unclassified
        {
            result.status = Status::Skipped;
            result.message.push_str(DEFERRED_SUFFIX);
        }
    }
}
