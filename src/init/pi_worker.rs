//! The project default that lets the bundled `pi-subagents` worker inherit tools.
//! Only the bundled worker is widened: one that the owner defined or limited, or
//! might have, is left alone.

use std::fs;
use std::io::{ErrorKind, Read};
use std::path::Path;

use serde_json::{Map, Value};

use crate::fsutil::open_regular_file;

const MAX_DIRECTORY_ENTRIES: usize = 256;
const MAX_AGENT_HEAD_BYTES: u64 = 64 * 1024;
/// The bundled worker's built-in tools, which `inherit` takes from `defaultTools`.
const WORKER_TOOLS: [&str; 7] = ["read", "grep", "find", "ls", "bash", "edit", "write"];
/// Global override keys that cannot change the worker's tools or permissions.
const HARMLESS_KEYS: [&str; 5] = [
    "description",
    "model",
    "defaultProvider",
    "fast",
    "thinking",
];

/// Whether the environment moves Pi's global settings or agents, or adds agent
/// directories, to places LGTM does not inspect.
pub(super) fn agents_relocated() -> bool {
    ["PI_CODING_AGENT_DIR", "PI_SUBAGENT_EXTRA_AGENT_DIRS"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
}

/// Adds `worker` to the project's `subagents.agentOverrides` unless either
/// settings file or an agent file says the worker may be the owner's. A project
/// value overrides a global one, so global limits are respected here too. A
/// non-object parent is left as it is.
pub(super) fn add_default(
    settings: &mut Map<String, Value>,
    global: &Map<String, Value>,
    root: &Path,
    home: &Path,
    worker: &Value,
) {
    if [&*settings, global].into_iter().any(limits_default_tools)
        || settings_claim_worker(settings, global)
        || custom_worker_may_exist(root, home)
    {
        return;
    }
    let Some(subagents) = settings
        .entry("subagents")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
    else {
        return;
    };
    let Some(overrides) = subagents
        .entry("agentOverrides")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
    else {
        return;
    };
    overrides.entry("worker").or_insert_with(|| worker.clone());
}

// An inheriting worker gets what `defaultTools` selects, so a list that narrows
// that selection would take tools away from it. LGTM's own `+name` additions
// never narrow it.
fn limits_default_tools(settings: &Map<String, Value>) -> bool {
    let Some(tools) = settings.get("defaultTools") else {
        return false;
    };
    let Some(tools) = tools.as_array() else {
        return true;
    };
    tools.is_empty()
        || tools.iter().any(|tool| {
            tool.as_str()
                .is_none_or(|tool| match tool.strip_prefix('-') {
                    Some(name) => WORKER_TOOLS.contains(&name),
                    None => !tool.starts_with('+'),
                })
        })
}

// An existing project `agentOverrides.worker` entry is kept by the caller.
fn settings_claim_worker(project: &Map<String, Value>, global: &Map<String, Value>) -> bool {
    let subagents = [project, global].map(|file| file.get("subagents"));
    let builtins_disabled_or_scanned = subagents.into_iter().flatten().any(|subagents| {
        subagents.get("disableBuiltins") == Some(&Value::Bool(true))
            || subagents
                .get("agentScanDirs")
                .and_then(Value::as_array)
                .is_some_and(|directories| !directories.is_empty())
    });
    let [project, global] = subagents;
    builtins_disabled_or_scanned
        || global.is_some_and(has_non_object_overrides)
        || provider_workers(project).next().is_some()
        || provider_workers(global).any(limits_worker)
        || global
            .and_then(|subagents| subagents.get("agentOverrides"))
            .and_then(|overrides| overrides.get("worker"))
            .is_some_and(limits_worker)
}

// What the owner wrote there cannot be inspected, so it may limit the worker.
fn has_non_object_overrides(subagents: &Value) -> bool {
    !subagents.is_object()
        || ["agentOverrides", "agentOverridesByProvider"]
            .iter()
            .any(|key| subagents.get(key).is_some_and(|value| !value.is_object()))
}

fn provider_workers(subagents: Option<&Value>) -> impl Iterator<Item = &Value> {
    subagents
        .and_then(|subagents| subagents.get("agentOverridesByProvider"))
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(Map::values)
        .filter_map(|overrides| overrides.get("worker"))
}

// Only known harmless keys and `tools: "inherit"` leave a global entry unlimited.
fn limits_worker(worker: &Value) -> bool {
    let Some(entry) = worker.as_object() else {
        return true;
    };
    entry.iter().any(|(key, value)| match key.as_str() {
        "tools" => value.as_str().map(str::trim) != Some("inherit"),
        key => !HARMLESS_KEYS.contains(&key),
    })
}

// Looks only at the direct files of the fixed agent directories. Package agents,
// nested directories, and environment-supplied directories are not inspected.
fn custom_worker_may_exist(root: &Path, home: &Path) -> bool {
    [
        (root.join(".pi/agents"), false),
        (root.join(".agents"), true),
        (home.join(".pi/agent/agents"), false),
        (home.join(".agents"), false),
    ]
    .iter()
    .any(|(directory, ignore_bridge)| directory_may_hold_worker(directory, *ignore_bridge))
}

// A missing directory is normal. One that cannot be fully inspected may hold a
// worker, so the answer is then yes. `ignore_bridge` leaves out the regular
// `rules.json` that LGTM installs in the project's `.agents`: it cannot define a
// worker, and must not take a place from the owner's files.
fn directory_may_hold_worker(directory: &Path, ignore_bridge: bool) -> bool {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) => {
            return !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory);
        }
    };
    let mut inspected = 0usize;
    for entry in entries {
        let Ok(entry) = entry else {
            return true;
        };
        if ignore_bridge
            && entry.file_name() == "rules.json"
            && entry.file_type().is_ok_and(|kind| kind.is_file())
        {
            continue;
        }
        if inspected >= MAX_DIRECTORY_ENTRIES || file_may_define_worker(&entry.path()) {
            return true;
        }
        inspected += 1;
    }
    false
}

fn file_may_define_worker(path: &Path) -> bool {
    let Some(name) = path.file_name().map(|name| name.to_string_lossy()) else {
        return false;
    };
    if !name.ends_with(".md") || name.ends_with(".chain.md") || path.is_dir() {
        return false;
    }
    if name == "worker.md" {
        return true;
    }
    // Resolve a linked agent file first: the bounded opener does not follow links.
    let file = match fs::canonicalize(path).and_then(|target| open_regular_file(&target)) {
        Ok(Some(file)) => file,
        Ok(None) => return false,
        Err(error) => return error.kind() != ErrorKind::NotFound,
    };
    let mut head = Vec::new();
    if file
        .take(MAX_AGENT_HEAD_BYTES + 1)
        .read_to_end(&mut head)
        .is_err()
    {
        return true;
    }
    let truncated = head.len() as u64 > MAX_AGENT_HEAD_BYTES;
    frontmatter_may_name_worker(&String::from_utf8_lossy(&head), truncated)
}

// Follows `pi-subagents`: frontmatter runs from a leading `---` to the next line
// starting with `---`, and top-level values may be quoted or on indented lines.
fn frontmatter_may_name_worker(head: &str, truncated: bool) -> bool {
    let head = head.replace("\r\n", "\n");
    if !head.starts_with("---") {
        return false;
    }
    let Some(end) = head[3..].find("\n---") else {
        return truncated;
    };
    let mut lines = head[..end + 3].lines().skip(1);
    while let Some(line) = lines.next() {
        let Some(value) = line.strip_prefix("name:").map(str::trim) else {
            continue;
        };
        let value = if matches!(value, "" | ">" | ">-" | "|" | "|-") {
            lines
                .clone()
                .find(|next| !matches!(next.trim().chars().next(), None | Some('#')))
                .filter(|next| next.starts_with(char::is_whitespace))
                .map_or("", str::trim)
        } else {
            value
        };
        if ["worker", "\"worker\"", "'worker'"].contains(&value) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(std::path::PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn agents(name: &str, owner_files: usize) -> Scratch {
        let path = std::env::temp_dir().join(format!("lgtm-worker-{name}-{}", std::process::id()));
        fs::create_dir(&path).expect("agent directory");
        for index in 0..owner_files {
            fs::write(path.join(format!("owner-{index}.txt")), "").expect("owner file");
        }
        Scratch(path)
    }

    #[test]
    fn only_a_regular_manifest_in_the_project_is_free_of_the_entry_limit() {
        let directory = agents("bridge", MAX_DIRECTORY_ENTRIES);
        let may_hold = |ignore_bridge| directory_may_hold_worker(&directory.0, ignore_bridge);
        assert!(!may_hold(true) && !may_hold(false), "exactly at the limit");

        let manifest = directory.0.join("rules.json");
        fs::write(&manifest, "{}").expect("manifest");
        assert!(!may_hold(true));
        assert!(may_hold(false), "counted in every other directory");

        fs::remove_file(&manifest).expect("remove manifest");
        fs::create_dir(&manifest).expect("directory of that name");
        assert!(may_hold(true), "a directory is an owner entry");
        fs::remove_dir(&manifest).expect("remove directory");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/lgtm-absent", &manifest).expect("link");
            assert!(may_hold(true), "a link is an owner entry");
            fs::remove_file(&manifest).expect("remove link");
        }

        fs::write(&manifest, "{}").expect("manifest");
        fs::write(directory.0.join("one-more.txt"), "").expect("owner file");
        assert!(may_hold(true), "one owner entry over the limit");
    }

    #[test]
    fn an_owner_worker_beside_the_manifest_is_detected() {
        let directory = agents("owner", 1);
        fs::write(directory.0.join("rules.json"), "{}").expect("manifest");
        assert!(!directory_may_hold_worker(&directory.0, true));
        fs::write(directory.0.join("worker.md"), "").expect("owner worker");
        assert!(directory_may_hold_worker(&directory.0, true));
    }
}
