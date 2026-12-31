//! Merge-safe project configuration installed with the Pi adapter.

use super::config::{SettingsOwner, index_json, plan_open_settings, replace_numbers};
use super::*;

const PI_LSP_TEMPLATE: &str = include_str!("../../templates/pi/pi-lsp.json");
const PI_SETTINGS_TEMPLATE: &str = include_str!("../../templates/pi/settings.json");

type ValidatedPiObject = Option<Map<String, Value>>;

/// Read and check a settings file, exactly as a merge would, without planning
/// one. See [`original_value`] for its numbers.
pub(super) fn validate_settings(path: &Path) -> Result<ValidatedPiObject, InitError> {
    check_settings(path, read_object(path)?)
}

/// Plan the project settings, keeping the exact text of owner numbers.
pub(super) fn plan_settings(
    path: &Path,
    root: &Path,
    home: Option<&Path>,
) -> Result<Option<Vec<u8>>, InitError> {
    plan_open_settings(path, SettingsOwner::Pi, |existing, _| {
        Ok(render_settings(check_settings(path, existing)?, root, home))
    })
}

/// Plan the personal settings, keeping the exact text of owner numbers.
pub(super) fn plan_codemode_settings(path: &Path) -> Result<Option<Vec<u8>>, InitError> {
    plan_open_settings(path, SettingsOwner::Pi, |existing, _| {
        Ok(render_codemode_settings(check_settings(path, existing)?))
    })
}

/// Plan the language servers, keeping the exact text of owner numbers. A shipped
/// server is only added once its command is installed, because pi-lsp fails a
/// whole diagnostics call when a configured command is missing.
pub(super) fn plan_lsp(path: &Path) -> Result<Option<Vec<u8>>, InitError> {
    plan_open_settings(path, SettingsOwner::Pi, |existing, numbers| {
        if let Some(object) = &existing {
            let timeout = object
                .get("timeout")
                .map(|timeout| original_value(timeout, numbers));
            check_lsp(path, object, timeout.as_ref())?;
        }
        let required =
            index_json(PI_LSP_TEMPLATE, numbers).expect("embedded Pi LSP template is valid JSON");
        let required = required
            .as_object()
            .expect("embedded Pi LSP template is an object");
        Ok(render_lsp_from(existing, installed_on_path, required))
    })
}

/// The value the owner wrote for an indexed one. A number that cannot be
/// represented becomes null, which no numeric check accepts. The reader's depth
/// limit bounds the recursion.
fn original_value(indexed: &Value, numbers: &[&[u8]]) -> Value {
    match indexed {
        Value::Number(index) => index
            .as_u64()
            .and_then(|index| usize::try_from(index).ok())
            .and_then(|index| numbers.get(index))
            .and_then(|token| serde_json::from_slice(token).ok())
            .unwrap_or(Value::Null),
        Value::Array(items) => items
            .iter()
            .map(|item| original_value(item, numbers))
            .collect(),
        Value::Object(object) => Value::Object(original_object(object, numbers)),
        Value::Null | Value::Bool(_) | Value::String(_) => indexed.clone(),
    }
}

fn original_object(indexed: &Map<String, Value>, numbers: &[&[u8]]) -> Map<String, Value> {
    indexed
        .iter()
        .map(|(key, value)| (key.clone(), original_value(value, numbers)))
        .collect()
}

fn check_settings(path: &Path, object: ValidatedPiObject) -> Result<ValidatedPiObject, InitError> {
    if let Some(packages) = object.as_ref().and_then(|value| value.get("packages")) {
        let Some(packages) = packages.as_array() else {
            return malformed(path, "packages must be an array");
        };
        if packages
            .iter()
            .any(|package| package_source(package).is_none())
        {
            return malformed(
                path,
                "packages entries must be strings or objects with a string source",
            );
        }
    }
    if let Some(tools) = object.as_ref().and_then(|value| value.get("defaultTools"))
        && !tools
            .as_array()
            .is_some_and(|items| items.iter().all(Value::is_string))
    {
        return malformed(path, "defaultTools must be a string array");
    }
    Ok(object)
}

pub(super) fn validate_lsp(path: &Path) -> Result<ValidatedPiObject, InitError> {
    let object = read_object(path)?;
    if let Some(object) = object.as_ref() {
        check_lsp(path, object, object.get("timeout"))?;
    }
    Ok(object)
}

/// Check either accepted shape. `timeout` is the owner's own value, never an
/// index.
fn check_lsp(
    path: &Path,
    object: &Map<String, Value>,
    timeout: Option<&Value>,
) -> Result<(), InitError> {
    validate_timeout(path, timeout)?;
    let Some(servers) = object.get("servers") else {
        if timeout.is_some() {
            return malformed(
                path,
                "timeout requires the wrapper shape with a servers object",
            );
        }
        return validate_servers(path, object);
    };
    let Some(servers) = servers.as_object() else {
        return malformed(path, "servers must be an object");
    };
    validate_servers(path, servers)
}

pub(super) fn render_settings(
    existing: ValidatedPiObject,
    root: &Path,
    home: Option<&Path>,
) -> Option<Vec<u8>> {
    render_settings_with(existing, root, home, pi_worker::agents_relocated())
}

// Takes the environment's answer as a value so that tests do not depend on it.
pub(super) fn render_settings_with(
    existing: ValidatedPiObject,
    root: &Path,
    home: Option<&Path>,
    agents_relocated: bool,
) -> Option<Vec<u8>> {
    let original = existing.unwrap_or_default();
    let mut merged = original.clone();
    let required = template_object(PI_SETTINGS_TEMPLATE);
    let home = home.filter(|home| home.is_absolute());
    let global = home.and_then(global_settings);
    let unknown = Map::new();
    let preferences = global.as_ref().unwrap_or(&unknown);
    add_packages(&mut merged, &required, preferences);
    migrate_documentation_packages(&mut merged, preferences);
    add_default_tools(&mut merged, preferences);
    // The worker default needs positive knowledge of the owner's global settings.
    if let (Some(home), Some(global), false) = (home, &global, agents_relocated) {
        let worker = &required["subagents"]["agentOverrides"]["worker"];
        pi_worker::add_default(&mut merged, global, root, home, worker);
    }
    render_changed(original, merged)
}

fn add_packages(
    settings: &mut Map<String, Value>,
    required: &Map<String, Value>,
    global: &Map<String, Value>,
) {
    let required_packages = required["packages"]
        .as_array()
        .expect("Pi settings template packages are an array");
    let packages = settings
        .entry("packages")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .expect("validated Pi settings packages are an array");

    for package in packages.iter_mut() {
        migrate_shipped_pin(package);
    }
    for package in required_packages {
        let required_source = package_source(package).expect("template package has a source");
        let required_identity = package_identity(required_source);
        let already_present = packages.iter().any(|entry| {
            package_source(entry)
                .is_some_and(|source| package_identity(source) == required_identity)
        });
        if !already_present && !global_customizes(global, &required_identity) {
            packages.push(package.clone());
        }
    }
}

// A project entry replaces the global one for the same package, so adding a plain
// default would undo an owner's global version pin or resource filters.
fn global_customizes(global: &Map<String, Value>, identity: &str) -> bool {
    global
        .get("packages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .any(|entry| {
            package_source(entry).is_some_and(|source| {
                package_identity(source) == identity
                    && (source.starts_with("npm:") && source != identity
                        || entry.as_object().is_some_and(|object| object.len() > 1))
            })
        })
}

// Reads the owner's global settings as Pi does: through links and past a BOM. A
// missing file is empty. `None` means something is there that cannot be
// inspected, which is not this project's error and must not fail its setup.
fn global_settings(home: &Path) -> Option<Map<String, Value>> {
    let path = home.join(".pi/agent/settings.json");
    let target = match std::fs::canonicalize(&path) {
        Ok(target) => target,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let dangling = path.ancestors().take(3).any(|part| {
                std::fs::symlink_metadata(part).is_ok_and(|found| found.is_symlink())
                    && !part.exists()
            });
            return (!dangling).then(Map::new);
        }
        Err(_) => return None,
    };
    let contents = read_if_exists(&target).ok()??;
    let contents = contents.trim_start_matches('\u{feff}');
    if contents.trim().is_empty() {
        return Some(Map::new());
    }
    parse_personal_preferences(contents)
}

// Only for looking up preferences, never for writing: as in Pi, the last of
// several equal keys wins, and every number becomes 0, because one may not fit a
// native type and no preference depends on a number's value. Files that LGTM
// writes go through `index_json`, which refuses a repeated key.
fn parse_personal_preferences(contents: &str) -> Option<Map<String, Value>> {
    // Masking expects valid JSON, so check the owner's own text first.
    serde_json::from_str::<serde::de::IgnoredAny>(contents).ok()?;
    let masked = replace_numbers(contents.as_bytes(), |_, output| {
        output.push(b'0');
        Ok(())
    })
    .ok()?;
    match serde_json::from_slice(&masked) {
        Ok(Value::Object(settings)) => Some(settings),
        _ => None,
    }
}

pub(super) fn render_codemode_settings(existing: ValidatedPiObject) -> Option<Vec<u8>> {
    let original = existing.unwrap_or_default();
    let mut merged = original.clone();
    migrate_documentation_packages(&mut merged, &Map::new());
    add_default_tools(&mut merged, &Map::new());
    render_changed(original, merged)
}

// Built-in MCP replaces the bridge; Context7 replaces RTFD. Preserve all other
// packages and any existing Context7 version or resource filters.
fn migrate_documentation_packages(settings: &mut Map<String, Value>, global: &Map<String, Value>) {
    let packages = settings
        .entry("packages")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .expect("validated Pi settings packages are an array");
    packages.retain(|package| {
        !package_source(package).is_some_and(|source| {
            source.starts_with("npm:")
                && matches!(
                    package_identity(source).as_str(),
                    "npm:pi-mcp-extension" | "npm:rtfd-pi"
                )
        })
    });
    let declared = packages.iter().any(|package| {
        package_source(package).is_some_and(|source| {
            source.starts_with("npm:") && package_identity(source) == "npm:@upstash/context7-pi"
        })
    });
    if !declared && !global_customizes(global, "npm:@upstash/context7-pi") {
        packages.push(Value::String("npm:@upstash/context7-pi".to_string()));
    }
}

// Adds the template's `+name` defaults that neither the settings nor the owner's
// global settings have decided against. An empty list is an opt-out, and a list
// with a plain name is custom: it only gains codemode. A disabled built-in
// codemode extension suppresses only codemode. Existing entries always stay.
fn add_default_tools(settings: &mut Map<String, Value>, global: &Map<String, Value>) {
    let own = tool_list(settings);
    let inherited = tool_list(global);
    if [&own, &inherited]
        .iter()
        .any(|list| list.as_ref().is_some_and(Vec::is_empty))
    {
        return;
    }
    let own = own.unwrap_or_default();
    let inherited = inherited.unwrap_or_default();
    let codemode_disabled = [&*settings, global].into_iter().any(disables_codemode);
    let custom = own
        .iter()
        .chain(&inherited)
        .any(|tool| !tool.starts_with(['+', '-']));
    let additions = tool_additions(&own, &inherited, codemode_disabled, custom);
    // Never create an empty list: Pi reads it as disabling every built-in tool.
    if additions.is_empty() {
        return;
    }
    settings
        .entry("defaultTools")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .expect("validated defaultTools array")
        .extend(additions);
}

fn tool_additions(
    own: &[&str],
    inherited: &[&str],
    codemode_disabled: bool,
    custom: bool,
) -> Vec<Value> {
    let required = template_object(PI_SETTINGS_TEMPLATE);
    required["defaultTools"]
        .as_array()
        .expect("Pi settings template defaultTools are an array")
        .iter()
        .filter(|default| {
            let name = default
                .as_str()
                .and_then(|tool| tool.strip_prefix('+'))
                .expect("Pi settings template tools are additions");
            let suppressed = if name == "codemode" {
                codemode_disabled
            } else {
                custom
            };
            let decided = own
                .iter()
                .any(|tool| tool.strip_prefix(['+', '-']).unwrap_or(tool) == name)
                || inherited
                    .iter()
                    .any(|tool| tool.strip_prefix('-') == Some(name));
            !suppressed && !decided
        })
        .cloned()
        .collect()
}

fn tool_list(settings: &Map<String, Value>) -> Option<Vec<&str>> {
    let tools = settings.get("defaultTools")?.as_array()?;
    tools.iter().map(Value::as_str).collect()
}

fn disables_codemode(settings: &Map<String, Value>) -> bool {
    settings
        .get("extensions")
        .and_then(Value::as_array)
        .is_some_and(|items| {
            items
                .iter()
                .any(|item| item.as_str() == Some("-builtin:codemode"))
        })
}

// Merges the template with its ordinary numbers, for tests of the map alone.
#[cfg(test)]
pub(super) fn render_lsp_with(
    existing: ValidatedPiObject,
    installed: impl Fn(&str) -> bool,
) -> Option<Vec<u8>> {
    render_lsp_from(existing, installed, &template_object(PI_LSP_TEMPLATE))
}

// Takes the PATH answer as a value so that tests do not depend on the host. The
// numbers of `required` must mean the same as those of `existing`.
fn render_lsp_from(
    existing: ValidatedPiObject,
    installed: impl Fn(&str) -> bool,
    required: &Map<String, Value>,
) -> Option<Vec<u8>> {
    let original = existing.unwrap_or_default();
    let mut merged = if original.is_empty() || original.contains_key("servers") {
        original.clone()
    } else {
        let mut wrapper = Map::new();
        wrapper.insert("servers".to_string(), Value::Object(original.clone()));
        wrapper
    };
    let servers = merged
        .entry("servers")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .expect("validated Pi LSP servers are an object");
    add_servers(servers, required, installed);
    // An empty project file would hide pi-lsp's defaults and the owner's global
    // servers, so nothing is written until there is a server to route.
    if servers.is_empty() {
        return None;
    }
    if !merged.contains_key("timeout") {
        merged.insert("timeout".to_string(), required["timeout"].clone());
    }
    render_changed(original, merged)
}

fn add_servers(
    servers: &mut Map<String, Value>,
    required: &Map<String, Value>,
    installed: impl Fn(&str) -> bool,
) {
    let markdown_routed = routes_markdown(servers);
    let shipped = required["servers"]
        .as_object()
        .expect("Pi LSP template servers are an object");
    for (name, server) in shipped {
        if servers.contains_key(name) || (name == "marksman" && markdown_routed) {
            continue;
        }
        let program = server["command"][0]
            .as_str()
            .expect("Pi LSP template commands are strings");
        if installed(program) {
            servers.insert(name.clone(), server.clone());
        }
    }
}

fn installed_on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        let pathext = std::env::var_os("PATHEXT").unwrap_or_default();
        crate::doctor::executable_on_path(program, &path, cfg!(windows), &pathext).is_some()
    })
}

// pi-lsp runs every route matching a file, and `lsp_fix` fails when two match
// and no server is named. A second Markdown route would break the owner's one.
fn routes_markdown(servers: &Map<String, Value>) -> bool {
    servers
        .values()
        .filter_map(|server| server.get("extensions").and_then(Value::as_array))
        .flatten()
        .filter_map(Value::as_str)
        // pi-lsp accepts extensions with or without the leading dot.
        .any(|extension| {
            matches!(
                extension.strip_prefix('.').unwrap_or(extension),
                "md" | "markdown"
            )
        })
}

/// Read an object through the same checked reader as a merge, so that a repeated
/// key is refused and an owner's number of any size is accepted.
fn read_object(path: &Path) -> Result<ValidatedPiObject, InitError> {
    let mut object = None;
    plan_open_settings(path, SettingsOwner::Pi, |existing, numbers| {
        object = existing.map(|existing| original_object(&existing, numbers));
        Ok(None)
    })?;
    Ok(object)
}

fn validate_timeout(path: &Path, timeout: Option<&Value>) -> Result<(), InitError> {
    if timeout.is_none_or(|value| {
        value
            .as_f64()
            .is_some_and(|value| value.is_finite() && value > 0.0)
    }) {
        Ok(())
    } else {
        malformed(path, "timeout must be a positive number")
    }
}

fn validate_servers(path: &Path, servers: &Map<String, Value>) -> Result<(), InitError> {
    for (name, server) in servers {
        let Some(server) = server.as_object() else {
            return malformed(path, &format!("server {name} must be an object"));
        };
        let valid_command = server
            .get("command")
            .and_then(Value::as_array)
            .is_some_and(|items| !items.is_empty() && items.iter().all(Value::is_string));
        if !valid_command {
            return malformed(
                path,
                &format!("server {name}.command must be a non-empty string array"),
            );
        }
        let valid_extensions = server
            .get("extensions")
            .and_then(Value::as_array)
            .is_some_and(|items| items.iter().all(Value::is_string));
        if !valid_extensions {
            return malformed(
                path,
                &format!("server {name}.extensions must be a string array"),
            );
        }
    }
    Ok(())
}

// Only exact specifications shipped by LGTM are migrated. Other pins remain
// owner-controlled, and object-form resource filters remain unchanged.
fn migrate_shipped_pin(package: &mut Value) {
    let Some(source) = package_source(package) else {
        return;
    };
    if !matches!(
        source,
        "npm:@narumitw/pi-lsp@0.49.4"
            | "npm:@narumitw/pi-worktree@0.51.1"
            | "npm:@the-forge-flow/pi-rules@0.1.0"
            | "npm:pi-ask-user@0.14.0"
            | "npm:pi-subagents@0.50.0"
    ) {
        return;
    }
    let unpinned = Value::String(package_identity(source));
    match package {
        Value::String(_) => *package = unpinned,
        Value::Object(object) => {
            object.insert("source".to_string(), unpinned);
        }
        _ => unreachable!("validated package source"),
    }
}

fn package_source(value: &Value) -> Option<&str> {
    match value {
        Value::String(source) => Some(source),
        Value::Object(object) => object.get("source").and_then(Value::as_str),
        _ => None,
    }
}

fn package_identity(source: &str) -> String {
    let (prefix, spec) = source
        .strip_prefix("npm:")
        .map_or(("", source), |spec| ("npm:", spec));
    if prefix.is_empty() && (spec.starts_with('.') || spec.starts_with('/') || spec.contains(':')) {
        return source.to_string();
    }
    let version_start = if spec.starts_with('@') {
        spec.find('/')
            .and_then(|slash| spec[slash + 1..].rfind('@').map(|index| slash + 1 + index))
    } else {
        spec.rfind('@')
    };
    let name = version_start.map_or(spec, |index| &spec[..index]);
    format!("npm:{name}")
}

fn template_object(template: &str) -> Map<String, Value> {
    serde_json::from_str::<Value>(template)
        .expect("embedded Pi config template is valid JSON")
        .as_object()
        .expect("embedded Pi config template is an object")
        .clone()
}

fn render_changed(original: Map<String, Value>, merged: Map<String, Value>) -> Option<Vec<u8>> {
    if original == merged {
        return None;
    }
    let mut serialized = serde_json::to_string_pretty(&Value::Object(merged))
        .expect("validated Pi config serializes");
    serialized.push('\n');
    Some(serialized.into_bytes())
}

fn malformed<T>(path: &Path, reason: &str) -> Result<T, InitError> {
    Err(InitError::MalformedPiConfig {
        path: path.to_path_buf(),
        reason: reason.to_string(),
    })
}
