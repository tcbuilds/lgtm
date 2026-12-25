//! Export the exact embedded policy bundle for inspection and CI pinning.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::fsutil::{StagingDirectory, exchange_paths, rename_no_replace};

fn artifacts() -> Vec<(&'static str, String)> {
    let mut artifacts = vec![
        ("rules.json", embedded_rules_json()),
        (
            "config-v2.schema.json",
            crate::config_v2::SCHEMA_JSON.to_string(),
        ),
        (
            "semgrep-python.yml",
            include_str!("../../policy/semgrep-python.yml").to_string(),
        ),
        (
            "profiles/default.json",
            include_str!("../../policy/profiles/default.json").to_string(),
        ),
        (
            "profiles/strict.json",
            include_str!("../../policy/profiles/strict.json").to_string(),
        ),
        (
            "profiles/prototype.json",
            include_str!("../../policy/profiles/prototype.json").to_string(),
        ),
        (
            "profiles/infrastructure.json",
            include_str!("../../policy/profiles/infrastructure.json").to_string(),
        ),
        ("examples.md", examples_markdown()),
    ];
    artifacts.extend(
        super::bundle_digest_sources().map(|(path, contents, _)| (path, contents.to_string())),
    );
    artifacts
}

fn embedded_rules_json() -> String {
    let rules = super::load_embedded_registry().expect("embedded policy registry must validate");
    serde_json::to_string_pretty(&rules).expect("embedded policy registry must serialize")
}

#[derive(Debug, Serialize)]
struct Manifest {
    binary_version: &'static str,
    policy_version: &'static str,
    files: Vec<FileDigest>,
}

#[derive(Debug, Serialize)]
struct FileDigest {
    path: String,
    sha256: String,
    bytes: usize,
}

pub fn run(output: &Path, force: bool) -> Result<String, String> {
    run_with(output, force, rename_no_replace, exchange_paths)
}

/// [`run`] with the two publication primitives supplied by the caller, so tests
/// can fail or race the publication of an already staged bundle.
fn run_with(
    output: &Path,
    force: bool,
    publish_new: impl Fn(&Path, &Path) -> io::Result<()>,
    exchange: impl Fn(&Path, &Path) -> io::Result<()>,
) -> Result<String, String> {
    let replace = inspect_output(output, force)?;
    let parent = output.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|error| format!("create export parent ({error})"))?;
    // Replacing a bundle that holds the current directory moves it, so no later
    // path may be resolved against the current directory.
    let target = fs::canonicalize(parent)
        .map_err(|error| format!("resolve export parent ({error})"))?
        .join(output.file_name().ok_or_else(not_dedicated)?);
    let staging = StagingDirectory::create_beside(&target)
        .map_err(|error| format!("create export staging ({error})"))?;
    // The bundle is a child so that it gets the umask mode, not the staging 0700.
    let bundle = staging.path().join("bundle");
    fs::create_dir(&bundle).map_err(|error| format!("create export staging ({error})"))?;
    write_bundle(&bundle)?;
    let leftover = if replace {
        replace_output(staging, &bundle, &target, exchange)?
    } else {
        publish_new(&bundle, &target).map_err(|error| publication_error(&error))?;
        None
    };
    let message = format!("exported policy bundle to {}", output.display());
    Ok(match leftover {
        Some(warning) => format!("{message}\n{warning}"),
        None => message,
    })
}

fn publication_error(error: &io::Error) -> String {
    #[cfg(unix)]
    let rejected = matches!(error.raw_os_error(), Some(libc::EINVAL | libc::ENOTSUP));
    #[cfg(not(unix))]
    let rejected = false;
    if rejected || error.kind() == io::ErrorKind::Unsupported {
        return format!(
            "publish export atomically: the file system does not support atomic publication without replacement ({error})"
        );
    }
    format!("publish export atomically ({error})")
}

fn not_dedicated() -> String {
    "export output must be a dedicated directory".to_string()
}

/// Validate the destination and report whether an existing bundle is replaced.
fn inspect_output(output: &Path, force: bool) -> Result<bool, String> {
    if output.as_os_str().is_empty() || output == Path::new(".") || output.ends_with("..") {
        return Err(not_dedicated());
    }
    if output.components().count() < 2 {
        return Err("export output must not be a filesystem root".to_string());
    }
    // A trailing slash would make the lookup follow a final symlink.
    match fs::symlink_metadata(output.components().collect::<PathBuf>()) {
        Ok(metadata) if !metadata.is_dir() => {
            Err("export output must be a real directory".to_string())
        }
        Ok(_) if !force => Err(format!(
            "export output already exists: {} (pass --force to replace it)",
            output.display()
        )),
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("inspect export output ({error})")),
    }
}

/// Swap `bundle` with the directory at `output`, then remove the old tree. The
/// returned warning names what could not be removed.
fn replace_output(
    staging: StagingDirectory,
    bundle: &Path,
    output: &Path,
    exchange: impl Fn(&Path, &Path) -> io::Result<()>,
) -> Result<Option<String>, String> {
    exchange(bundle, output).map_err(|error| {
        format!("replace export output ({error}); the existing bundle was left unchanged")
    })?;
    if fs::symlink_metadata(bundle).is_ok_and(|metadata| metadata.is_dir()) {
        // The new bundle is already published, so this is not a failure. Drop
        // retries whatever remains.
        return Ok(fs::remove_dir_all(bundle).err().map(|error| {
            format!(
                "warning: the replaced bundle could not be fully removed ({error}); left at {}",
                bundle.display()
            )
        }));
    }
    // Something else took the output's place after inspection: put it back.
    match exchange(bundle, output) {
        Ok(()) => Err(
            "export output stopped being a real directory during export; it was left unchanged"
                .to_string(),
        ),
        Err(error) => {
            let kept = bundle.display().to_string();
            // Dropping the staging directory would delete the entry we could not restore.
            std::mem::forget(staging);
            Err(format!(
                "restore export output ({error}); its previous entry is kept at {kept}"
            ))
        }
    }
}

fn write_bundle(directory: &Path) -> Result<(), String> {
    let mut files = Vec::new();
    for (relative, contents) in artifacts() {
        let path = directory.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("create artifact parent ({error})"))?;
        }
        fs::write(&path, contents.as_bytes())
            .map_err(|error| format!("write {relative} ({error})"))?;
        files.push(FileDigest {
            path: relative.to_string(),
            sha256: digest(contents.as_bytes()),
            bytes: contents.len(),
        });
    }
    let manifest = Manifest {
        binary_version: env!("CARGO_PKG_VERSION"),
        policy_version: "V2",
        files,
    };
    let manifest_text = serde_json::to_string_pretty(&manifest)
        .map_err(|error| format!("serialize export manifest ({error})"))?;
    fs::write(
        directory.join("manifest.json"),
        format!("{manifest_text}\n"),
    )
    .map_err(|error| format!("write manifest ({error})"))
}

fn examples_markdown() -> String {
    let rules = super::load_embedded_registry().expect("embedded policy registry must validate");
    let mut markdown = String::from(
        "# LGTM Policy Examples\n\nGenerated from the embedded policy registry. Examples are guidance, not automated proof.\n\n",
    );
    for rule in rules {
        if rule.examples.is_empty() {
            continue;
        }
        markdown.push_str(&format!("## `{}` — {}\n\n", rule.id, rule.title));
        markdown.push_str(&format!("- Languages: {}\n", language_scope(&rule)));
        markdown.push_str(&format!(
            "- Limitations: {}\n\n",
            rule.limitations.join(" ")
        ));
        for example in rule.examples {
            markdown.push_str(&format!(
                "- [{}] {} (schematic: {})\n",
                example.language,
                example.text.replace('\n', " "),
                example.schematic
            ));
        }
        markdown.push('\n');
    }
    markdown
}

fn language_scope(rule: &super::Rule) -> String {
    if rule.applies_to.languages.is_empty() {
        "all".to_string()
    } else {
        rule.applies_to.languages.join(", ")
    }
}

fn digest(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    #[test]
    fn export_writes_manifest_and_embedded_sources() {
        let output = std::env::temp_dir().join(format!("lgtm-export-{}", std::process::id()));
        let _ = fs::remove_dir_all(&output);
        let embedded_rule_count = crate::policy::load_embedded_registry()
            .expect("embedded registry")
            .len();
        let message = run(&output, false).expect("export succeeds");
        assert!(message.contains("exported policy bundle"));
        assert!(output.join("manifest.json").is_file());
        assert!(output.join("rules.json").is_file());
        assert!(output.join("examples.md").is_file());
        assert!(
            fs::read_to_string(output.join("examples.md"))
                .expect("exported examples")
                .contains("LGTM Policy Examples")
        );
        assert!(output.join("profiles/strict.json").is_file());
        let exported_rules = fs::read_to_string(output.join("rules.json")).expect("exported rules");
        let rules: serde_json::Value = serde_json::from_str(&exported_rules).expect("rules JSON");
        assert_eq!(
            rules.as_array().expect("rule array").len(),
            embedded_rule_count
        );

        // Every source hashed by bundle_digest must be present in the export.
        let manifest_text =
            fs::read_to_string(output.join("manifest.json")).expect("exported manifest");
        let manifest: serde_json::Value =
            serde_json::from_str(&manifest_text).expect("manifest JSON");
        let manifest_files = manifest["files"].as_array().expect("manifest files");
        for (path, contents, _) in crate::policy::bundle_digest_sources() {
            assert_eq!(
                fs::read_to_string(output.join(path)).expect("exported digest source"),
                contents,
                "exported source must preserve {path}"
            );
            assert!(
                manifest_files.iter().any(|file| {
                    file["path"] == path && file["sha256"] == digest(contents.as_bytes())
                }),
                "manifest must enumerate digest source {path}"
            );
        }
        assert_eq!(
            manifest["binary_version"],
            env!("CARGO_PKG_VERSION"),
            "manifest must expose the version hashed by bundle_digest"
        );

        assert!(run(&output, false).is_err());
        fs::write(output.join("rules.json"), "modified\n").expect("modify export");
        run(&output, true).expect("force replaces modified export");
        let reexported_rules =
            fs::read_to_string(output.join("rules.json")).expect("re-exported rules");
        let rules: serde_json::Value =
            serde_json::from_str(&reexported_rules).expect("re-exported rules JSON");
        assert_eq!(
            rules.as_array().expect("rule array").len(),
            embedded_rule_count
        );
        fs::remove_dir_all(output).ok();
    }

    fn scratch() -> StagingDirectory {
        StagingDirectory::create_beside(&std::env::temp_dir().join("lgtm-export"))
            .expect("scratch directory")
    }

    /// Every entry under `root`, with file contents; directories map to `None`.
    fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
        let mut entries = BTreeMap::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(directory) = pending.pop() {
            for entry in fs::read_dir(directory).expect("list directory") {
                let path = entry.expect("directory entry").path();
                let contents = (!path.is_dir()).then(|| fs::read(&path).expect("file contents"));
                if contents.is_none() {
                    pending.push(path.clone());
                }
                let relative = path.strip_prefix(root).expect("under root").to_path_buf();
                entries.insert(relative, contents);
            }
        }
        entries
    }

    fn old_bundle(output: &Path) {
        run(output, false).expect("initial export");
        fs::write(output.join("rules.json"), "old\n").expect("modify export");
        fs::write(output.join("stale.txt"), "stale").expect("extra file");
    }

    fn fail(_: &Path, _: &Path) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "injected"))
    }

    #[test]
    fn failed_replacement_keeps_the_old_bundle_and_leaves_no_residue() {
        let root = scratch();
        let output = root.path().join("bundle");
        old_bundle(&output);
        let before = snapshot(root.path());

        let error = run_with(&output, true, rename_no_replace, fail).expect_err("injected");

        assert!(error.contains("injected"), "{error}");
        assert!(
            error.contains("existing bundle was left unchanged"),
            "{error}"
        );
        assert_eq!(snapshot(root.path()), before);
    }

    #[cfg(unix)]
    #[test]
    fn unsupported_publication_is_named_and_keeps_the_os_error() {
        let root = scratch();
        let output = root.path().join("bundle");
        let unsupported = "does not support atomic publication without replacement";

        for code in [libc::EINVAL, libc::ENOSYS, libc::ENOTSUP, libc::EACCES] {
            let reject = |_: &Path, _: &Path| Err(io::Error::from_raw_os_error(code));
            let error = run_with(&output, false, reject, exchange_paths).expect_err("rejected");

            assert_eq!(error.contains(unsupported), code != libc::EACCES, "{error}");
            let original = io::Error::from_raw_os_error(code).to_string();
            assert!(error.contains(&original), "{error}");
        }
        assert!(snapshot(root.path()).is_empty());
    }

    #[test]
    fn failed_first_publication_leaves_nothing() {
        let root = scratch();
        let output = root.path().join("bundle");

        run_with(&output, false, fail, exchange_paths).expect_err("injected");

        assert!(snapshot(root.path()).is_empty());
    }

    #[test]
    fn first_publication_keeps_an_entry_that_appeared_meanwhile() {
        let root = scratch();
        let output = root.path().join("bundle");
        let racing = |bundle: &Path, output: &Path| {
            fs::create_dir(output).expect("racing directory");
            rename_no_replace(bundle, output)
        };

        run_with(&output, false, racing, exchange_paths).expect_err("taken meanwhile");

        let expected = BTreeMap::from([(PathBuf::from("bundle"), None)]);
        assert_eq!(snapshot(root.path()), expected);
    }

    /// Replace a still-empty output directory with a file, then exchange. The
    /// swap back sees the non-empty new bundle and only exchanges.
    fn swap_in_file(bundle: &Path, output: &Path) -> io::Result<()> {
        if fs::read_dir(output).is_ok_and(|mut entries| entries.next().is_none()) {
            fs::remove_dir(output)?;
            fs::write(output, "racer")?;
        }
        exchange_paths(bundle, output)
    }

    #[test]
    fn replacement_keeps_the_swapped_entry_when_it_cannot_be_restored() {
        let root = scratch();
        let output = root.path().join("bundle");
        fs::create_dir(&output).expect("existing output");
        let calls = std::cell::Cell::new(0);
        let exchange = |bundle: &Path, output: &Path| {
            calls.set(calls.get() + 1);
            if calls.get() == 1 {
                swap_in_file(bundle, output)
            } else {
                fail(bundle, output)
            }
        };

        let error = run_with(&output, true, rename_no_replace, exchange).expect_err("race");

        assert!(error.contains("previous entry is kept at"), "{error}");
        assert!(
            snapshot(root.path())
                .values()
                .any(|contents| contents.as_deref() == Some(b"racer".as_slice()))
        );
    }

    #[test]
    fn replacement_restores_a_non_directory_swapped_in_meanwhile() {
        let root = scratch();
        let output = root.path().join("bundle");
        fs::create_dir(&output).expect("existing output");
        let error = run_with(&output, true, rename_no_replace, swap_in_file).expect_err("race");

        assert!(error.contains("left unchanged"), "{error}");
        let expected = BTreeMap::from([(PathBuf::from("bundle"), Some(b"racer".to_vec()))]);
        assert_eq!(snapshot(root.path()), expected);
    }

    #[test]
    fn force_publishes_exactly_the_new_bundle() {
        let root = scratch();
        let fresh = root.path().join("fresh");
        run(&fresh, false).expect("reference export");
        let expected = snapshot(&fresh);
        let output = root.path().join("bundle");
        old_bundle(&output);
        let before = snapshot(root.path());

        let error = run(&output, false).expect_err("no --force");
        assert!(error.contains("pass --force"), "{error}");
        assert_eq!(snapshot(root.path()), before);

        run(&output, true).expect("replace bundle");

        assert_eq!(snapshot(&output), expected);
        assert_eq!(fs::read_dir(root.path()).expect("list").count(), 2);
    }

    #[test]
    fn planted_directory_at_the_former_staging_name_survives() {
        let root = scratch();
        let planted = root
            .path()
            .join(format!(".lgtm-export-{}", std::process::id()));
        fs::create_dir(&planted).expect("planted directory");
        fs::write(planted.join("sentinel"), "sentinel").expect("planted file");

        run(&root.path().join("bundle"), false).expect("export");

        assert_eq!(
            fs::read_to_string(planted.join("sentinel")).expect("sentinel"),
            "sentinel"
        );
    }

    #[cfg(unix)]
    #[test]
    fn dangling_link_and_bare_name_are_refused_before_staging() {
        let root = scratch();
        let link = root.path().join("bundle");
        std::os::unix::fs::symlink("missing", &link).expect("dangling link");

        for force in [false, true] {
            let error = run(&link, force).expect_err("dangling link");
            assert_eq!(error, "export output must be a real directory");
        }
        assert_eq!(
            fs::read_link(&link).expect("link"),
            PathBuf::from("missing")
        );
        assert_eq!(fs::read_dir(root.path()).expect("list").count(), 1);
        fs::create_dir(root.path().join("missing")).expect("link destination");
        let slashed = root.path().join("bundle/");
        let error = run(&slashed, true).expect_err("slashed link");
        assert_eq!(error, "export output must be a real directory");
        let error = run(Path::new("bundle"), false).expect_err("bare name");
        assert_eq!(error, "export output must not be a filesystem root");
    }
}
