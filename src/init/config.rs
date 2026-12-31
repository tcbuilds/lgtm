use std::collections::HashSet;

use serde::de::{Deserialize, Deserializer, Error, IgnoredAny, MapAccess, SeqAccess, Visitor};

use super::*;

pub(super) type ValidatedSettings = Option<Map<String, Value>>;

/// Any JSON value in which no object repeats a key, compared after unescaping.
struct UniqueObjectKeys;

impl<'de> Deserialize<'de> for UniqueObjectKeys {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(Self)
    }
}

impl<'de> Visitor<'de> for UniqueObjectKeys {
    type Value = Self;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_unit<E>(self) -> Result<Self, E> {
        Ok(self)
    }

    fn visit_bool<E>(self, _: bool) -> Result<Self, E> {
        Ok(self)
    }

    fn visit_u64<E>(self, _: u64) -> Result<Self, E> {
        Ok(self)
    }

    fn visit_str<E>(self, _: &str) -> Result<Self, E> {
        Ok(self)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Self, A::Error> {
        while items.next_element::<Self>()?.is_some() {}
        Ok(self)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut members: A) -> Result<Self, A::Error> {
        let mut seen = HashSet::new();
        while let Some(key) = members.next_key::<String>()? {
            if seen.contains(&key) {
                // Escaped, so that a key cannot send control codes to a terminal.
                let key = key.escape_debug();
                return Err(A::Error::custom(format!("duplicate key `{key}`")));
            }
            seen.insert(key);
            members.next_value::<Self>()?;
        }
        Ok(self)
    }
}

/// Copy a valid JSON document, passing each number token to `replace`, which
/// writes its substitute. Strings, and so keys, are never looked into.
pub(super) fn replace_numbers<'a>(
    document: &'a [u8],
    mut replace: impl FnMut(&'a [u8], &mut Vec<u8>) -> Result<(), serde_json::Error>,
) -> Result<Vec<u8>, serde_json::Error> {
    let mut output = Vec::with_capacity(document.len());
    let mut position = 0;
    while let Some(&byte) = document.get(position) {
        if !matches!(byte, b'"' | b'-' | b'0'..=b'9') {
            output.push(byte);
            position += 1;
            continue;
        }
        let rest = &document[position..];
        let mut scalars = serde_json::Deserializer::from_slice(rest).into_iter::<IgnoredAny>();
        scalars.next().transpose()?;
        // The scalar starts at `rest`, so at least one byte is consumed.
        let token = &rest[..scalars.byte_offset().max(1)];
        if byte == b'"' {
            output.extend_from_slice(token);
        } else {
            replace(token, &mut output)?;
        }
        position += token.len();
    }
    Ok(output)
}

/// Parse a JSON document, replacing each number by the index of its exact text in
/// `numbers`, because parsing one could round it. New tokens follow the ones
/// already there, so an embedded document can share its owner's table.
pub(super) fn index_json<'a>(
    contents: &'a str,
    numbers: &mut Vec<&'a [u8]>,
) -> Result<Value, serde_json::Error> {
    // Check the whole document first, so that errors locate the owner's text.
    serde_json::from_str::<IgnoredAny>(contents)?;
    let indexed = replace_numbers(contents.as_bytes(), |token, output| {
        serde_json::to_writer(output, &numbers.len())?;
        numbers.push(token);
        Ok(())
    })?;
    // A `Value` keeps only the last of several equal keys. This runs on the
    // indexed text because a visitor may be unable to hold an owner's number.
    serde_json::from_slice::<UniqueObjectKeys>(&indexed)?;
    serde_json::from_slice(&indexed)
}

/// Whose settings a file holds, which decides how an unusable one is reported.
#[derive(Debug, Clone, Copy)]
pub(super) enum SettingsOwner {
    Claude,
    Pi,
}

impl SettingsOwner {
    fn malformed(self, path: &Path, error: &serde_json::Error) -> InitError {
        let (path, reason) = (path.to_path_buf(), error.to_string());
        match self {
            Self::Claude => InitError::MalformedSettings { path, reason },
            Self::Pi => InitError::MalformedPiConfig { path, reason },
        }
    }

    fn not_object(self, path: &Path) -> InitError {
        let path = path.to_path_buf();
        match self {
            Self::Claude => InitError::SettingsNotObject { path },
            Self::Pi => InitError::MalformedPiConfig {
                path,
                reason: "root must be a JSON object".to_string(),
            },
        }
    }
}

/// Plan a change to settings that may hold any owner data, keeping the exact
/// text of every number.
///
/// `render` gets `None` for an absent or blank file. Every number it sees, and
/// every one it writes, is an index into the table; it must add its own numbers
/// there first. It returns `None` when nothing changes.
pub(super) fn plan_open_settings(
    path: &Path,
    owner: SettingsOwner,
    render: impl for<'a> FnOnce(
        ValidatedSettings,
        &mut Vec<&'a [u8]>,
    ) -> Result<Option<Vec<u8>>, InitError>,
) -> Result<Option<Vec<u8>>, InitError> {
    let contents = read_if_exists(path)?.unwrap_or_default();
    let mut numbers = Vec::new();
    let existing = if contents.trim().is_empty() {
        None
    } else {
        let value =
            index_json(&contents, &mut numbers).map_err(|error| owner.malformed(path, &error))?;
        let Value::Object(object) = value else {
            return Err(owner.not_object(path));
        };
        Some(object)
    };
    let Some(indexed) = render(existing, &mut numbers)? else {
        return Ok(None);
    };
    let bytes =
        restore_settings(&indexed, &numbers).map_err(|error| InitError::UnwritableTarget {
            path: path.to_path_buf(),
            reason: format!("serialize settings ({error})"),
        })?;
    check_output_size(path, &bytes)?;
    check_readable(path, &indexed, &bytes)?;
    Ok(Some(bytes))
}

/// Refuse output that the next run could not read back. A merge can nest owner
/// data one level deeper, past the reader's depth limit. Only the parse of the
/// indexed form enforces that limit, and it cannot trip over a large number;
/// the scan of the restored form covers the owner's numbers.
pub(super) fn check_readable(
    path: &Path,
    indexed: &[u8],
    restored: &[u8],
) -> Result<(), InitError> {
    serde_json::from_slice::<Value>(indexed)
        .and_then(|_| serde_json::from_slice::<IgnoredAny>(restored))
        .map(|_| ())
        .map_err(|error| InitError::UnwritableTarget {
            path: path.to_path_buf(),
            reason: format!(
                "the merged JSON nests too deeply or is not valid, so it could not be read back ({error})"
            ),
        })
}

/// Put the original numbers back, compactly if the next run could not read the
/// result otherwise.
fn restore_settings(indexed: &[u8], numbers: &[&[u8]]) -> Result<Vec<u8>, serde_json::Error> {
    let bytes = copy_numbers(indexed, numbers)?;
    if bytes.len() as u64 <= MAX_READ_BYTES {
        return Ok(bytes);
    }
    let mut compact = serde_json::to_vec(&serde_json::from_slice::<Value>(indexed)?)?;
    if indexed.ends_with(b"\n") {
        compact.push(b'\n');
    }
    copy_numbers(&compact, numbers)
}

/// Replace each index by its original token. A merge may drop or repeat owner
/// data, so a token need not be used exactly once.
fn copy_numbers(indexed: &[u8], numbers: &[&[u8]]) -> Result<Vec<u8>, serde_json::Error> {
    replace_numbers(indexed, |token, output| {
        let index: usize = serde_json::from_slice(token)?;
        let original = numbers
            .get(index)
            .ok_or_else(|| serde_json::Error::custom("a number has no original text"))?;
        output.extend_from_slice(original);
        Ok(())
    })
}

/// Read and validate a hook settings file without writing anything.
///
/// Returns `Ok(None)` when the file is absent or blank, `Ok(Some(object))` when
/// it parses to a well-shaped settings object, and an error when it is
/// malformed, not an object, or carries a `hooks` value whose shape would be
/// discarded by a merge (non-object `hooks`, or a non-array event value).
pub(super) fn validate_settings(path: &Path) -> Result<ValidatedSettings, InitError> {
    let contents = match read_if_exists(path)? {
        None => return Ok(None),
        Some(contents) if contents.trim().is_empty() => return Ok(None),
        Some(contents) => contents,
    };

    let value: Value =
        serde_json::from_str(&contents).map_err(|error| InitError::MalformedSettings {
            path: path.to_path_buf(),
            reason: error.to_string(),
        })?;

    let Value::Object(object) = value else {
        return Err(InitError::SettingsNotObject {
            path: path.to_path_buf(),
        });
    };

    validate_hooks(path, &object)?;
    Ok(Some(object))
}

/// Check every Claude settings field that LGTM merges into.
pub(super) fn validate_claude_settings(
    path: &Path,
    existing: ValidatedSettings,
) -> Result<ValidatedSettings, InitError> {
    let Some(object) = existing else {
        return Ok(None);
    };
    if let Some(enabled_plugins) = object.get("enabledPlugins")
        && !enabled_plugins
            .as_object()
            .is_some_and(|plugins| plugins.values().all(Value::is_boolean))
    {
        return Err(InitError::SettingsFieldWrongType {
            path: path.to_path_buf(),
            field: "enabledPlugins".to_string(),
        });
    }

    validate_hooks(path, &object)?;

    if let Some(permissions) = object.get("permissions") {
        let Some(permissions) = permissions.as_object() else {
            return Err(InitError::SettingsFieldWrongType {
                path: path.to_path_buf(),
                field: "permissions".to_string(),
            });
        };
        if let Some(deny) = permissions.get("deny")
            && !deny
                .as_array()
                .is_some_and(|entries| entries.iter().all(Value::is_string))
        {
            return Err(InitError::SettingsFieldWrongType {
                path: path.to_path_buf(),
                field: "permissions.deny".to_string(),
            });
        }
    }

    Ok(Some(object))
}

fn validate_hooks(path: &Path, settings: &Map<String, Value>) -> Result<(), InitError> {
    let Some(hooks) = settings.get("hooks") else {
        return Ok(());
    };
    let Value::Object(hooks) = hooks else {
        return Err(InitError::SettingsHooksNotObject {
            path: path.to_path_buf(),
        });
    };
    for (event, entries) in hooks {
        if !entries.is_array() {
            return Err(InitError::SettingsEventNotArray {
                path: path.to_path_buf(),
                event: event.clone(),
            });
        }
    }
    Ok(())
}

/// Validated `.lgtm/config.json` data plus whether init should rewrite it.
pub(super) struct ValidatedConfig {
    pub(super) object: Map<String, Value>,
    pub(super) contents: String,
    pub(super) needs_repair: bool,
}

pub(super) type OptionalValidatedConfig = Option<ValidatedConfig>;

/// Read and validate an existing `.lgtm/config.json` without writing anything.
///
/// Returns `Ok(None)` when the file is absent or blank, or validated data paired
/// with the exact bytes read from disk. The raw contents are returned so
/// [`render_config`] can avoid a second read. Strict V2 parsing rejects unknown
/// fields, except obsolete V1 gate fields are removed when the remaining V2
/// config validates; `needs_repair` then makes init rewrite that file.
pub(super) fn validate_config(path: &Path) -> Result<OptionalValidatedConfig, InitError> {
    let contents = match read_if_exists(path)? {
        None => return Ok(None),
        Some(contents) if contents.trim().is_empty() => return Ok(None),
        Some(contents) => contents,
    };

    let malformed = |error: serde_json::Error| InitError::MalformedConfig {
        path: path.to_path_buf(),
        reason: error.to_string(),
    };
    // Only for its repeated-key check: the typed policy needs the real numbers.
    index_json(&contents, &mut Vec::new()).map_err(malformed)?;
    let value: Value = serde_json::from_str(&contents).map_err(malformed)?;

    let Value::Object(ref object) = value else {
        return Err(InitError::ConfigNotObject {
            path: path.to_path_buf(),
        });
    };

    validate_optional_field(path, object, "profile", Value::is_string)?;
    validate_optional_field(path, object, "version", Value::is_string)?;
    crate::policy::config_version::validate(object).map_err(|reason| {
        InitError::MalformedConfig {
            path: path.to_path_buf(),
            reason,
        }
    })?;
    let is_v2 = object.get("version").and_then(Value::as_str) == Some("2");
    let (object, needs_repair) = if is_v2 {
        match crate::config_v2::parse(&value) {
            Ok(_) => (object.clone(), false),
            Err(error) => {
                let mut repaired = object.clone();
                let removed_languages = repaired.remove("languages").is_some();
                let removed_commands = repaired.remove("required_commands").is_some();
                let repaired_value = Value::Object(repaired.clone());
                if (removed_languages || removed_commands)
                    && crate::config_v2::parse(&repaired_value).is_ok()
                {
                    (repaired, true)
                } else {
                    return Err(InitError::MalformedConfig {
                        path: path.to_path_buf(),
                        reason: error.to_string(),
                    });
                }
            }
        }
    } else {
        validate_optional_field(path, object, "languages", is_string_array)?;
        validate_optional_field(path, object, "disabled_rules", is_string_array)?;
        validate_optional_field(path, object, "severity_overrides", is_string_valued_object)?;
        (object.clone(), false)
    };
    if let Some(value) = object.get("command_timeout_seconds")
        && !value
            .as_u64()
            .is_some_and(|seconds| (1..=3600).contains(&seconds))
    {
        return Err(InitError::ConfigFieldWrongType {
            path: path.to_path_buf(),
            field: "command_timeout_seconds".to_string(),
        });
    }
    if let Some(required) = object.get("required_commands") {
        let Value::Object(commands) = required else {
            return Err(InitError::ConfigFieldWrongType {
                path: path.to_path_buf(),
                field: "required_commands".to_string(),
            });
        };
        if !commands.values().all(is_string_array) {
            return Err(InitError::ConfigFieldWrongType {
                path: path.to_path_buf(),
                field: "required_commands".to_string(),
            });
        }
    }

    Ok(Some(ValidatedConfig {
        object,
        contents,
        needs_repair,
    }))
}

fn validate_optional_field(
    path: &Path,
    object: &Map<String, Value>,
    field: &str,
    predicate: fn(&Value) -> bool,
) -> Result<(), InitError> {
    if object.get(field).is_none_or(predicate) {
        return Ok(());
    }
    Err(InitError::ConfigFieldWrongType {
        path: path.to_path_buf(),
        field: field.to_string(),
    })
}

/// True when `value` is a JSON array whose every element is a string.
///
/// Used to validate legacy `disabled_rules` and each `required_commands` entry
/// before V1 migration, avoiding silent preservation of malformed values.
fn is_string_array(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|items| items.iter().all(Value::is_string))
}

/// True when `value` is a JSON object whose every value is a string.
///
/// Used to validate a preserved `severity_overrides` map, which maps rule ids to
/// string severities; a non-object map or a non-string severity is a
/// preservation hazard and is refused.
fn is_string_valued_object(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|map| map.values().all(Value::is_string))
}

/// Render the desired `.lgtm/config.json` bytes, preserving any existing
/// user-edited config, or `None` when the file is already up to date.
///
/// On a fresh repo (`existing_config` is `None`) the detected config is
/// produced. When a valid config already exists it is preserved verbatim:
/// user-edited fields are never overwritten. Existing V2 config is preserved
/// byte-for-byte; legacy config is migrated to detected workspace commands.
/// Returns `None` when no write is needed.
pub(super) fn render_config(
    workspaces: &[Workspace],
    existing_config: Option<Map<String, Value>>,
    existing_contents: &str,
    needs_repair: bool,
    notes: &mut Vec<String>,
) -> Result<Option<Vec<u8>>, InitError> {
    let desired = match existing_config {
        None => settings::build_v2_config(workspaces),
        Some(existing) if existing.get("version").and_then(Value::as_str) != Some("2") => {
            notes.push("migrated legacy config using detected workspace gates".to_string());
            let migrated =
                crate::config_v2::migrate_v1_with_workspaces(&Value::Object(existing), workspaces)
                    .map_err(|error| InitError::MalformedConfig {
                        path: PathBuf::from(".lgtm/config.json"),
                        reason: error.to_string(),
                    })?;
            serde_json::to_value(migrated).expect("V2 config model serializes")
        }
        Some(existing) if needs_repair => {
            notes.push(
                "removed obsolete V1 languages and required_commands from V2 config".to_string(),
            );
            Value::Object(existing)
        }
        Some(_existing) => {
            notes.push("preserved existing .lgtm/config.json".to_string());
            return Ok(None);
        }
    };

    let mut serialized = serde_json::to_string_pretty(&desired)
        .expect("config value is a plain JSON object and always serializes");
    serialized.push('\n');

    if existing_contents == serialized {
        return Ok(None);
    }

    Ok(Some(serialized.into_bytes()))
}
