//! Detects a `.gitleaks.toml` that leaves gitleaks with no detection rules.
//!
//! Given such a file (typically only an `[allowlist]`), gitleaks finds nothing
//! and exits 0, which is indistinguishable from a clean scan. This is a
//! line-based reader rather than a TOML parser, and it errs toward "has rules":
//! any custom `rules` entry, a `useDefault` that is not false, or a non-empty
//! `[extend]` `path` counts. An extended file is not followed; it is assumed to
//! have rules.

/// Keys are compared lowercased because gitleaks' loader ignores their case.
pub(super) fn loads_no_rules(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    let mut table = Vec::new();
    let mut lines = text
        .trim_start_matches('\u{feff}')
        .lines()
        .map(|line| strip_comment(line).trim())
        .filter(|line| !line.is_empty())
        .peekable();
    while let Some(line) = lines.next() {
        if line.starts_with('[') && line.ends_with(']') {
            table = key_path(line.trim_matches(['[', ']']));
            if table.first() == Some(&"rules") {
                return false;
            }
        } else if let Some((key, value)) = line.split_once('=') {
            // A bracketed line inside a multi-line value can pass for a table
            // header, so the key is also read as a root key.
            let key = key_path(key);
            let scoped = [table.as_slice(), &key].concat();
            let next_line = lines.peek().copied();
            if [scoped, key]
                .iter()
                .any(|path| assignment_loads_rules(path, value.trim(), next_line))
            {
                return false;
            }
        }
    }
    true
}

fn assignment_loads_rules(path: &[&str], value: &str, next_line: Option<&str>) -> bool {
    match path {
        ["rules"] => !is_empty_array(value, next_line),
        ["rules", ..] => true,
        ["extend", "path"] => !matches!(value, "\"\"" | "''"),
        ["extend", "usedefault"] => {
            !matches!(value.trim_matches(['"', '\'']), "false" | "f" | "0" | "")
        }
        ["extend"] => inline_table_loads_rules(value),
        _ => false,
    }
}

fn is_empty_array(value: &str, next_line: Option<&str>) -> bool {
    match value.strip_prefix('[').map(str::trim) {
        Some("") => next_line.is_some_and(|line| line.starts_with(']')),
        Some(rest) => rest.starts_with(']'),
        None => false,
    }
}

/// An inline table left open on its line is unknown, so it counts as rules.
fn inline_table_loads_rules(value: &str) -> bool {
    let Some(body) = value.strip_prefix('{') else {
        return false;
    };
    let Some(body) = body.strip_suffix('}') else {
        return true;
    };
    body.split(',')
        .filter_map(|entry| entry.split_once('='))
        .any(|(key, value)| {
            let path = [&["extend"][..], &key_path(key)].concat();
            assignment_loads_rules(&path, value.trim(), None)
        })
}

/// Split a bare, quoted, or dotted key into its unquoted segments.
fn key_path(key: &str) -> Vec<&str> {
    key.split('.')
        .map(|segment| segment.trim().trim_matches(['"', '\'']))
        .collect()
}

/// Drop a trailing comment, keeping any `#` that sits inside a quoted string.
fn strip_comment(line: &str) -> &str {
    let mut quote = None;
    let mut escaped = false;
    for (index, character) in line.char_indices() {
        match quote {
            Some(_) if escaped => escaped = false,
            Some('"') if character == '\\' => escaped = true,
            Some(open) if character == open => quote = None,
            Some(_) => {}
            None if character == '"' || character == '\'' => quote = Some(character),
            None if character == '#' => return &line[..index],
            None => {}
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_configs_without_rules() {
        let cases = [
            "",
            "title = \"mine\"\n",
            "[allowlist]\npaths = ['''fixtures/''']\n",
            "[[allowlists]]\npaths = [\n  '''a#b''',\n]\n",
            "# [extend]\n# useDefault = true\n[allowlist]\n",
            "[allowlist] # useDefault = true\n",
            "[allowlist]\ndescription = \"set useDefault = true\"\npaths = [\"fixtures/\"]\n",
            "[extend]\nuseDefault = false\n",
            "[extend]\nuseDefault = false # not true\n",
            "extend.useDefault = false\n",
            "[extend]\nuseDefault = \"false\"\n",
            "[extend]\nuseDefault = 'F'\n",
            "[extend]\nuseDefault = 0\n",
            "[extend]\nuseDefault = \"\"\n",
            "[extend]\npath = \"\"\n",
            "extend = { path = '' }\n",
            "extend = { useDefault = false, disabledRules = [\"a\"] }\n",
            "[allowlist]\nuseDefault = true\npath = \"x\"\npaths = [\"fixtures/\"]\n",
            "rules = []\n",
            "rules = [ ] # none yet\n",
            "rules = [\n  # none yet\n]\n",
        ];
        for text in cases {
            assert!(loads_no_rules(text), "expected no rules: {text:?}");
        }
    }

    #[test]
    fn recognizes_every_way_of_loading_rules() {
        let cases = [
            "[extend]\nuseDefault = true\n",
            "[extend]\nuseDefault = \"true\"\n",
            "title = \"\"\"\n[x]\n\"\"\"\nextend = { useDefault = true }\n",
            "title = '''\n[x]\n'''\nextend.useDefault = true\n",
            "title = '''\n[x]\n'''\nrules = [{ id = \"custom\", regex = \"x\" }]\n",
            "\u{feff}[extend]\r\nuseDefault = true\r\n",
            " [ extend ] # base\n  usedefault=true # keep\n",
            "[Extend]\nUSEDEFAULT = true\n",
            "[\"extend\"]\n\"useDefault\" = true\n",
            "extend.useDefault = true\n",
            "extend . 'useDefault' = true\n",
            "extend = { useDefault = true }\n",
            "extend = {disabledRules=[\"a\", \"b\"], useDefault=true}\n",
            "[extend]\npath = \"base.toml\"\n",
            "extend.path = 'base.toml'\n",
            "extend = { path = \"base#1.toml\" }\n",
            "[[rules]]\nid = \"custom\"\nregex = '''x'''\n",
            "[allowlist]\npaths = [\"fixtures/\"]\n[[ rules ]] # custom\nid = \"custom\"\nregex = '''x'''\n",
            "[rules]\nid = \"custom\"\nregex = '''x'''\n",
            "rules.id = \"custom\"\nrules.regex = '''x'''\n",
            "rules = [{ id = \"custom\", regex = \"x\" }]\n",
            "rules = [\n  { id = \"custom\", regex = \"x\" },\n]\n",
        ];
        for text in cases {
            assert!(!loads_no_rules(text), "expected rules: {text:?}");
        }
    }
}
