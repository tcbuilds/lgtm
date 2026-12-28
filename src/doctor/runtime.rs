//! Live tool access, read from the inventory the LGTM extension records in Pi's
//! session log. Nothing is started, and anything unproven is reported as such.

use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use crate::fsutil::open_regular_file;
use crate::init::pi::settings_enable_tool;
use crate::pi_state::{child_link, installed_identity};

const MAX_SESSION_BYTES: u64 = 64 * 1024 * 1024;
const MAX_LINE_BYTES: u64 = 1024 * 1024;
const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;
const MAX_ITEMS: usize = 512;
const MAX_NAME_CHARS: usize = 128;
const MAX_REASON_CHARS: usize = 200;

const PARENT_LABEL: &str = "runtime tool access";
const WORKER_LABEL: &str = "background worker access";
const FROM_PI: &str = "run `lgtm doctor` from a Pi session's bash tool";
const RELOAD: &str =
    "run `lgtm refresh`, then /reload in Pi, then `lgtm doctor` from its bash tool";
const NOT_LIVE: &str = "the LGTM extension is not active in this session's process";
const NEW_WORKER: &str =
    "start a background worker from this session, then run `lgtm doctor` again";

/// The Pi session doctor runs inside, passed in so that tests control it.
pub struct HostSession {
    pub session_id: Option<String>,
    pub session_file: Option<PathBuf>,
    pub home: Option<PathBuf>,
    /// The marker nonce of the LGTM extension running in this process.
    pub live_nonce: Option<String>,
}

impl HostSession {
    pub fn from_process() -> Self {
        let variable = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
        let text = |name: &str| variable(name).and_then(|value| value.into_string().ok());
        let session_id = text("PI_SESSION_ID");
        let live_nonce = session_id
            .as_deref()
            .and_then(|id| text(&live_nonce_key(id)));
        Self {
            session_id,
            session_file: variable("PI_SESSION_FILE").map(PathBuf::from),
            home: variable("HOME").map(PathBuf::from),
            live_nonce,
        }
    }
}

// Keyed by session, as one process can host several. The extension writes it.
fn live_nonce_key(session_id: &str) -> String {
    let id = session_id.replace(|character: char| !character.is_ascii_alphanumeric(), "_");
    format!("LGTM_PI_NONCE_{id}")
}

#[derive(Deserialize)]
struct Tool {
    name: String,
    exposure: String,
    active: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Inventory {
    nonce: String,
    session_id: String,
    parent_session_id: Option<String>,
    root: PathBuf,
    pi_version: Option<String>,
    started_at_ms: u64,
    pending: Vec<String>,
    tools: Option<Vec<Tool>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Active,
    Deferred,
    CodemodeOnly,
    Inactive,
    Restricted,
}

impl Access {
    const ALL: [Self; 5] = [
        Self::Active,
        Self::Deferred,
        Self::CodemodeOnly,
        Self::Inactive,
        Self::Restricted,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Deferred => "deferred",
            Self::CodemodeOnly => "codemode-only",
            Self::Inactive => "inactive",
            Self::Restricted => "restricted",
        }
    }
}

type AccessMap = BTreeMap<String, Access>;

pub(super) fn access_lines(root: &Path, host: &HostSession) -> Vec<String> {
    let (Some(session_id), Some(session_file)) = (&host.session_id, &host.session_file) else {
        let reason = "no Pi session: PI_SESSION_ID and PI_SESSION_FILE are not both set";
        return vec![
            unverified(PARENT_LABEL, reason, FROM_PI),
            unverified(WORKER_LABEL, reason, FROM_PI),
        ];
    };
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let home = host.home.as_deref();
    let own = read_inventory(&root, home, session_file, session_id)
        .and_then(|own| require_live(own, host.live_nonce.as_deref()));
    let parent = match own {
        Ok(parent) => parent,
        Err(reason) => {
            return vec![
                unverified(PARENT_LABEL, &reason, RELOAD),
                unverified(WORKER_LABEL, "this session's access is unverified", RELOAD),
            ];
        }
    };
    let restricted = restrictions(&root);
    let parent_access = access_map(&parent, &restricted);
    let mut lines = own_lines(&parent, &parent_access);
    if parent.parent_session_id.is_some() {
        lines.push(unverified(
            WORKER_LABEL,
            "this session is itself a background worker",
            "run `lgtm doctor` in the parent session to compare",
        ));
        return lines;
    }
    match worker_inventory(&root, home, &parent) {
        Ok(worker) => {
            let worker_access = access_map(&worker, &restricted);
            lines.extend(comparison_lines(&parent_access, &worker_access));
            lines.extend(pending_line(&worker.pending));
        }
        Err(reason) => lines.push(unverified(WORKER_LABEL, &reason, NEW_WORKER)),
    }
    lines
}

// A resumed session file keeps the marker of a process without the extension.
fn require_live(inventory: Inventory, live_nonce: Option<&str>) -> Result<Inventory, String> {
    if live_nonce != Some(inventory.nonce.as_str()) {
        return Err(NOT_LIVE.to_string());
    }
    Ok(inventory)
}

fn worker_inventory(
    root: &Path,
    home: Option<&Path>,
    parent: &Inventory,
) -> Result<Inventory, String> {
    let link = child_link(root, &parent.session_id)?
        .ok_or("no background worker is recorded for this session")?;
    let worker = read_inventory(root, home, &link.session_file, &link.session_id)?;
    if worker.nonce != link.runtime_nonce {
        return Err("the worker runtime has changed".to_string());
    }
    if worker.parent_session_id.as_deref() != Some(parent.session_id.as_str()) {
        return Err("the worker inventory does not name this session as its parent".to_string());
    }
    if worker.pi_version.is_none() || worker.pi_version != parent.pi_version {
        return Err("the worker and this session do not report the same Pi version".to_string());
    }
    if worker.started_at_ms < parent.started_at_ms {
        return Err("the worker started before this session's latest reload".to_string());
    }
    Ok(worker)
}

fn read_inventory(
    root: &Path,
    home: Option<&Path>,
    session_file: &Path,
    session_id: &str,
) -> Result<Inventory, String> {
    let (marker, entry) = scan_session(session_file)?;
    let marker = marker.ok_or("the session has no LGTM runtime marker")?;
    let entry = entry.ok_or("no tool inventory follows the latest LGTM runtime marker")?;
    let field = |key: &str| marker.get(key).and_then(Value::as_str);
    if field("sessionId") != Some(session_id) {
        return Err("the runtime marker belongs to another session".to_string());
    }
    let scope = field("scope").ok_or("the runtime marker has no scope")?;
    let (template_digest, binary_digest) = installed_identity(root, home, scope)?;
    if field("extensionDigest") != Some(template_digest.as_str())
        || field("binaryDigest") != Some(binary_digest.as_str())
    {
        return Err("the session loaded a different extension or LGTM executable".to_string());
    }
    parse_inventory(entry, root, session_id)
}

fn parse_inventory(entry: Value, root: &Path, session_id: &str) -> Result<Inventory, String> {
    if entry.get("protocolVersion").and_then(Value::as_u64) != Some(1) {
        return Err("the tool inventory protocol version is unsupported".to_string());
    }
    let inventory: Inventory =
        serde_json::from_value(entry).map_err(|_| "the tool inventory is malformed")?;
    if inventory.session_id != session_id {
        return Err("the tool inventory belongs to another session".to_string());
    }
    let same_root = inventory.root.is_absolute()
        && inventory
            .root
            .canonicalize()
            .is_ok_and(|found| found == root);
    if !same_root {
        return Err("the tool inventory was recorded for another project root".to_string());
    }
    let tools = inventory
        .tools
        .as_ref()
        .ok_or("the extension withheld the tool list (too many tools or an invalid name)")?;
    let mut names: Vec<&str> = tools.iter().map(|tool| tool.name.as_str()).collect();
    names.sort_unstable();
    let unique = names.windows(2).all(|pair| pair[0] != pair[1]);
    let bounded = tools.len() <= MAX_ITEMS
        && inventory.pending.len() <= MAX_ITEMS
        && tools.iter().all(|tool| is_name(&tool.exposure))
        && names.iter().all(|name| is_name(name))
        && inventory.pending.iter().all(|name| is_name(name));
    if !(unique && bounded) {
        return Err("the tool inventory exceeds its bounds or repeats a name".to_string());
    }
    Ok(inventory)
}

fn is_name(name: &str) -> bool {
    !name.is_empty() && name.chars().count() <= MAX_NAME_CHARS
}

// The latest runtime marker, and the latest inventory recorded after it for it.
fn scan_session(path: &Path) -> Result<(Option<Value>, Option<Value>), String> {
    if !path.is_absolute() {
        return Err("the session file path is not absolute".to_string());
    }
    let unreadable = |_: io::Error| "the session file cannot be read".to_string();
    let file = open_regular_file(path)
        .map_err(unreadable)?
        .ok_or("the session file is missing, linked, or not a regular file")?;
    let too_long = || "the session file exceeds 64 MiB".to_string();
    if file.metadata().map_err(unreadable)?.len() > MAX_SESSION_BYTES {
        return Err(too_long());
    }
    // One spare byte shows that the file grew past the bound while being read.
    let mut reader = BufReader::new(file.take(MAX_SESSION_BYTES + 1));
    let (mut marker, mut entry) = (None::<Value>, None);
    let mut line = Vec::new();
    while next_line(&mut reader, &mut line).map_err(unreadable)? {
        let Some((kind, data)) = lgtm_entry(&line) else {
            continue;
        };
        if kind == "lgtm-runtime" {
            (marker, entry) = (Some(data), None);
        } else if marker
            .as_ref()
            .is_some_and(|marker| marker["nonce"].is_string() && marker["nonce"] == data["nonce"])
        {
            entry = Some(data);
        }
    }
    if reader.get_ref().limit() == 0 {
        return Err(too_long());
    }
    Ok((marker, entry))
}

// Fills `line` with the next complete line. An over-long one is left empty and
// discarded unbuffered; an unterminated one is still being written.
fn next_line(reader: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<bool> {
    line.clear();
    let read = reader
        .by_ref()
        .take(MAX_LINE_BYTES + 1)
        .read_until(b'\n', line)?;
    if line.ends_with(b"\n") {
        return Ok(true);
    }
    if read as u64 <= MAX_LINE_BYTES {
        return Ok(false);
    }
    line.clear();
    reader.skip_until(b'\n')?;
    Ok(true)
}

// Only Pi's own custom entries count: messages and tool results may quote them.
fn lgtm_entry(line: &[u8]) -> Option<(&'static str, Value)> {
    let text = std::str::from_utf8(line).ok()?;
    // A cheap filter. `\u00` is let through since it could spell an ASCII name.
    if !text.contains("lgtm-") && !text.contains("\\u00") {
        return None;
    }
    let mut value: Value = serde_json::from_str(text).ok()?;
    if value["type"] != "custom" {
        return None;
    }
    let kind = match value["customType"].as_str()? {
        "lgtm-runtime" => "lgtm-runtime",
        "lgtm-tools" => "lgtm-tools",
        _ => return None,
    };
    Some((kind, value.get_mut("data")?.take()))
}

// Tools that the project's `defaultTools` turns off; the last entry naming one
// wins. Unreadable or linked settings restrict nothing.
fn restrictions(root: &Path) -> BTreeMap<String, bool> {
    let path = root.join(".pi/settings.json");
    let Ok(Some(file)) = open_regular_file(&path) else {
        return BTreeMap::new();
    };
    let mut contents = String::new();
    let read = file
        .take(MAX_SETTINGS_BYTES + 1)
        .read_to_string(&mut contents);
    let bounded = read.is_ok_and(|read| read as u64 <= MAX_SETTINGS_BYTES);
    if !bounded || settings_enable_tool(&path, "").is_err() {
        return BTreeMap::new();
    }
    let settings: Value = serde_json::from_str(&contents).unwrap_or_default();
    let entries = settings["defaultTools"].as_array();
    entries
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|entry| {
            let name = entry.strip_prefix(['+', '-']).unwrap_or(entry);
            (name.to_string(), entry.starts_with('-'))
        })
        .collect()
}

fn access_map(inventory: &Inventory, restricted: &BTreeMap<String, bool>) -> AccessMap {
    let tools = inventory.tools.as_deref().unwrap_or_default();
    let codemode = tools
        .iter()
        .any(|tool| tool.name == "codemode" && tool.active);
    tools
        .iter()
        .map(|tool| {
            let access = if tool.active {
                Access::Active
            } else if tool.exposure == "deferred" {
                Access::Deferred
            } else if tool.exposure == "codemode" && codemode {
                Access::CodemodeOnly
            } else if restricted.get(&tool.name) == Some(&true) {
                Access::Restricted
            } else {
                Access::Inactive
            };
            (tool.name.clone(), access)
        })
        .collect()
}

fn own_lines(inventory: &Inventory, access: &AccessMap) -> Vec<String> {
    let version = inventory.pi_version.as_deref().map_or_else(
        || "version unknown".to_string(),
        |version| printable(version, MAX_NAME_CHARS),
    );
    let mut lines = vec![format!(
        "{PARENT_LABEL} (Pi {version}, this session; access only, not command health):"
    )];
    for group in Access::ALL {
        let names: Vec<String> = access
            .iter()
            .filter(|(_, found)| **found == group)
            .map(|(name, _)| shown(name))
            .collect();
        if !names.is_empty() {
            lines.push(format!("  {}: {}", group.label(), names.join(", ")));
        }
    }
    lines.extend(pending_line(&inventory.pending));
    lines
}

fn pending_line(pending: &[String]) -> Option<String> {
    let names: Vec<String> = pending.iter().map(|name| shown(name)).collect();
    (!names.is_empty()).then(|| format!("  still connecting: {}", names.join(", ")))
}

fn comparison_lines(parent: &AccessMap, worker: &AccessMap) -> Vec<String> {
    let parent_only: Vec<String> = parent
        .keys()
        .filter(|name| !worker.contains_key(*name))
        .map(|name| shown(name))
        .collect();
    let changed: Vec<String> = parent
        .iter()
        .filter_map(|(name, access)| {
            let other = worker.get(name).filter(|other| *other != access)?;
            let (name, from, to) = (shown(name), access.label(), other.label());
            Some(format!("{name} ({from} -> {to})"))
        })
        .collect();
    let list = |names: Vec<String>| {
        if names.is_empty() {
            "none".to_string()
        } else {
            names.join(", ")
        }
    };
    vec![
        format!("{WORKER_LABEL} (last recorded worker of this session):"),
        format!("  parent-only: {}", list(parent_only)),
        format!("  changed: {}", list(changed)),
    ]
}

fn unverified(label: &str, reason: &str, next: &str) -> String {
    let reason = printable(reason, MAX_REASON_CHARS);
    format!("{label}: UNVERIFIED ({reason}); {next}")
}

// Names are untrusted: no spaces or separators that could pass as more entries.
fn shown(name: &str) -> String {
    name.chars()
        .filter(|character| character.is_ascii_graphic() && !matches!(character, ',' | '"'))
        .take(MAX_NAME_CHARS)
        .collect()
}

fn printable(text: &str, limit: usize) -> String {
    text.chars()
        .filter(|character| character.is_ascii_graphic() || *character == ' ')
        .take(limit)
        .collect()
}
