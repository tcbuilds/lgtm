//! Turning reported findings into bounded results that echo no document text.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::RULE_ID;
use crate::checks::{EnforcementResult, Location, ResultEvidence, Status};
use crate::policy::Severity;

const CHECK_ID: &str = "markdownlint.cli";
const MAX_RULE_RESULTS: usize = 20;
const MAX_LOCATIONS: usize = 50;
// Shared by all rules so long paths cannot overflow the evidence record.
const MAX_LOCATION_BYTES: usize = 256 * 1024;
// Few and short enough for the counts to survive the summary's message bound.
const MAX_MESSAGE_PLACES: usize = 4;
const MAX_NAME_CHARS: usize = 72;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Finding {
    pub(super) file_name: String,
    line_number: u64,
    rule_names: Vec<String>,
}

/// Findings of one rule; `places` is capped while `count` is exact.
#[derive(Default)]
pub(super) struct Tally {
    count: usize,
    places: Vec<(String, u64)>,
}

pub(super) fn add_findings(tallies: &mut BTreeMap<String, Tally>, findings: Vec<Finding>) {
    for finding in findings {
        let label = rule_label(finding.rule_names.first().map(String::as_str));
        let tally = tallies.entry(label).or_default();
        tally.count += 1;
        if tally.places.len() < MAX_LOCATIONS {
            tally.places.push((finding.file_name, finding.line_number));
        }
    }
}

/// Custom rule names are repository-controlled text, so only MD ids are echoed.
fn rule_label(name: Option<&str>) -> String {
    name.filter(|name| {
        name.len() <= 8
            && name.strip_prefix("MD").is_some_and(|digits| {
                !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
            })
    })
    .unwrap_or("custom rule")
    .to_string()
}

pub(super) fn finding_results(
    tallies: &BTreeMap<String, Tally>,
    version: Option<&str>,
) -> Vec<EnforcementResult> {
    let version = version.map(str::to_string);
    let mut budget = MAX_LOCATION_BYTES;
    let mut results: Vec<_> = tallies
        .iter()
        .take(MAX_RULE_RESULTS)
        .map(|(rule, tally)| rule_result(rule, tally, &mut budget, version.clone()))
        .collect();
    let hidden: Vec<_> = tallies.values().skip(MAX_RULE_RESULTS).collect();
    if !hidden.is_empty() {
        let findings: usize = hidden.iter().map(|tally| tally.count).sum();
        let message = format!(
            "markdownlint: {} more rules with {findings} findings are not listed.",
            hidden.len()
        );
        results.push(result(Status::Warning, message, version));
    }
    results
}

fn rule_result(
    rule: &str,
    tally: &Tally,
    budget: &mut usize,
    version: Option<String>,
) -> EnforcementResult {
    let places: Vec<_> = tally
        .places
        .iter()
        .take(MAX_MESSAGE_PLACES)
        .map(|(file, line)| format!("{:?}:{line}", display_name(file)))
        .collect();
    let mut message = format!(
        "markdownlint {rule}: {} finding(s): {}",
        tally.count,
        places.join(", ")
    );
    if tally.count > places.len() {
        message.push_str(&format!(" and {} more", tally.count - places.len()));
    }
    let (locations, over_budget) = locations(tally, budget);
    if over_budget {
        message.push_str(&format!(
            " ({} locations recorded; byte limit reached)",
            locations.len()
        ));
    } else if tally.count > locations.len() {
        message.push_str(&format!(" ({} locations recorded)", locations.len()));
    }
    let mut result = result(Status::Warning, message, version);
    result.locations = locations;
    result
}

/// The locations that fit the remaining budget, and whether any did not.
fn locations(tally: &Tally, budget: &mut usize) -> (Vec<Location>, bool) {
    let mut recorded = Vec::new();
    for (file, line) in &tally.places {
        let location = Location {
            file: file.chars().filter(|c| !c.is_control()).collect(),
            line: (*line > 0).then_some(*line),
        };
        // An unserializable location is treated as too large to record.
        let size = serde_json::to_string(&location).map_or(usize::MAX, |json| json.len());
        let Some(remaining) = budget.checked_sub(size) else {
            *budget = 0;
            return (recorded, true);
        };
        *budget = remaining;
        recorded.push(location);
    }
    (recorded, false)
}

/// A path safe to print in a message: nothing invisible, and never over-long.
fn display_name(path: &str) -> String {
    let visible: Vec<char> = path
        .chars()
        .filter(|c| !c.is_control() && !is_invisible(*c))
        .collect();
    if visible.len() <= MAX_NAME_CHARS {
        return visible.into_iter().collect();
    }
    // The end of a path says the most about which file it is.
    let tail: String = visible[visible.len() + 3 - MAX_NAME_CHARS..]
        .iter()
        .collect();
    format!("...{tail}")
}

/// Bidirectional controls, zero-width characters and line separators.
fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{061c}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}'
            | '\u{feff}'
    )
}

pub(super) fn unverified(reason: &str, version: Option<String>) -> EnforcementResult {
    let message = format!("Markdown lint unverified: {reason}");
    result(Status::Unverified, message, version)
}

pub(super) fn result(
    status: Status,
    message: String,
    version: Option<String>,
) -> EnforcementResult {
    EnforcementResult {
        rule_id: RULE_ID.to_string(),
        status,
        severity: Severity::Warning,
        message,
        locations: Vec::new(),
        remediation: None,
        evidence: ResultEvidence {
            check: CHECK_ID.to_string(),
            tool_version: version,
            finding_descriptions: Vec::new(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_lose_invisible_characters_and_are_shortened_visibly() {
        assert_eq!(display_name("a\u{202e}\u{200b}\u{2028}\n.md"), "a.md");
        let long = format!("{}/end.md", "d".repeat(400));
        let shown = display_name(&long);
        assert_eq!(shown.chars().count(), MAX_NAME_CHARS);
        assert!(shown.starts_with("...") && shown.ends_with("/end.md"));
    }
}
