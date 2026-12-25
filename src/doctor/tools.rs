//! Which of the commands Pi and LGTM rely on can actually run. Nothing is
//! started: every probe is a lookup on disk.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{ProbeStatus, probe_status};
use crate::init::pi::{lsp_servers, settings_enable_tool};
use crate::pi_state::resolve_initialized_root;

const MAX_LISTED_SERVERS: usize = 64;
const MAX_NAME_CHARS: usize = 64;

/// The environment a probe reads, passed in so that tests control it.
pub struct ProbeEnvironment {
    pub path: OsString,
    pub pathext: OsString,
    pub is_windows: bool,
    /// Pi's own download directory, which it searches before `PATH`.
    pub pi_bin: Option<PathBuf>,
}

impl ProbeEnvironment {
    pub fn from_process() -> Self {
        let pi_agent = std::env::var_os("PI_CODING_AGENT_DIR")
            .map(PathBuf::from)
            .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".pi/agent")));
        Self {
            path: std::env::var_os("PATH").unwrap_or_default(),
            pathext: std::env::var_os("PATHEXT").unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".into()),
            is_windows: cfg!(windows),
            pi_bin: pi_agent.map(|agent| agent.join("bin")),
        }
    }

    fn status(&self, command: &str, path: &OsStr) -> ProbeStatus {
        probe_status(command, path, self.is_windows, &self.pathext)
    }

    fn found(&self, command: &str) -> bool {
        self.status(command, &self.path) != ProbeStatus::Missing
    }

    fn in_pi_bin(&self, command: &str) -> bool {
        self.pi_bin.as_ref().is_some_and(|directory| {
            self.status(command, directory.as_os_str()) != ProbeStatus::Missing
        })
    }
}

/// The report lines `lgtm doctor` prints for the project containing `directory`.
pub fn tool_health(directory: &Path, environment: &ProbeEnvironment) -> Vec<String> {
    let root = resolve_initialized_root(directory).unwrap_or_else(|| directory.to_path_buf());
    let mut lines = command_lines(&root, environment);
    lines.extend(server_lines(&root, environment));
    lines.push(
        "runtime tool access: UNVERIFIED for parent and child Pi sessions (doctor cannot see a \
         running session); ask the session, and a subagent it starts, to list their tools"
            .to_string(),
    );
    lines
}

struct Tool {
    command: &'static str,
    purpose: &'static str,
    install: &'static str,
}

const TOOLS: &[Tool] = &[
    Tool {
        command: "rg",
        purpose: "content search for Pi's grep tool",
        install: "https://github.com/BurntSushi/ripgrep#installation",
    },
    Tool {
        command: "fd",
        purpose: "file search for Pi's find tool",
        install: "https://github.com/sharkdp/fd#installation",
    },
    Tool {
        command: "codegraph",
        purpose: "code graph queries",
        install: "https://github.com/colbymchenry/codegraph#readme",
    },
    Tool {
        command: "marksman",
        purpose: "Markdown diagnostics",
        install: "https://github.com/artempyanykh/marksman#how-to-install",
    },
    Tool {
        command: "markdownlint",
        purpose: "the full-tier Markdown check",
        install: "npm install -g markdownlint-cli",
    },
];

const POWERSHELL: Tool = Tool {
    command: "pwsh",
    purpose: "the powershell tool your Pi settings enable",
    install: "https://learn.microsoft.com/powershell/scripting/install/installing-powershell",
};

fn command_lines(root: &Path, environment: &ProbeEnvironment) -> Vec<String> {
    let mut lines = vec!["commands (ready means found on disk, not exercised):".to_string()];
    for tool in TOOLS {
        push_command(&mut lines, tool, environment);
    }
    let settings = root.join(".pi/settings.json");
    match (
        is_linked(&settings),
        settings_enable_tool(&settings, "powershell"),
    ) {
        (false, Ok(true)) => push_command(&mut lines, &POWERSHELL, environment),
        (false, Ok(false)) => {}
        _ => lines.push("  pwsh: UNVERIFIED (.pi/settings.json cannot be read)".to_string()),
    }
    lines
}

fn push_command(lines: &mut Vec<String>, tool: &Tool, environment: &ProbeEnvironment) {
    let Tool {
        command, purpose, ..
    } = tool;
    let managed = matches!(*command, "rg" | "fd") && environment.in_pi_bin(command);
    if managed || environment.found(command) {
        lines.push(format!("  {command}: ready ({purpose})"));
    } else if *command == "fd" && environment.found("fdfind") {
        lines.push(format!(
            "  fd: ready as fdfind ({purpose}; Pi looks for `fd`, then `fdfind`)"
        ));
    } else {
        lines.push(format!("  {command}: MISSING ({purpose})"));
        lines.push(format!("    Install: {}", tool.install));
    }
}

fn server_lines(root: &Path, environment: &ProbeEnvironment) -> Vec<String> {
    const TITLE: &str = "configured language servers (.pi/pi-lsp.json)";
    let file = root.join(".pi/pi-lsp.json");
    let servers = match (is_linked(&file), lsp_servers(&file)) {
        (false, Ok(Some(servers))) if !servers.is_empty() => servers,
        (false, Ok(Some(_))) => return vec![format!("{TITLE}: none")],
        (false, Ok(None)) => {
            return vec![format!(
                "{TITLE}: no project file; pi-lsp then uses a legacy .pi/lsp.json, its global \
                 file or its own defaults, which doctor does not inspect"
            )];
        }
        _ => {
            return vec![format!(
                "{TITLE}: unreadable (malformed, linked, or too large)"
            )];
        }
    };
    let mut lines = vec![format!("{TITLE}:")];
    let mut missing = false;
    for (name, server) in servers.iter().take(MAX_LISTED_SERVERS) {
        let server_name = quoted(name);
        // pi-lsp never starts a route that matches no extension.
        if server["extensions"].as_array().is_some_and(Vec::is_empty) {
            lines.push(format!("  {server_name}: disabled (no extensions)"));
            continue;
        }
        let program = server["command"][0].as_str().unwrap_or_default();
        let status = server_status(root, server, program, environment);
        let server = server_name;
        let basename = program.rsplit(['/', '\\']).next().unwrap_or_default();
        let command = quoted(basename);
        match status {
            ProbeStatus::Ready => lines.push(format!("  {server}: ready (command {command})")),
            ProbeStatus::UnverifiedRustupProxy => {
                lines.push(format!(
                    "  {server}: UNVERIFIED (command {command} is a rustup proxy)"
                ));
                if basename == "rust-analyzer" {
                    lines.push("    Repair: rustup component add rust-analyzer".to_string());
                }
            }
            ProbeStatus::Missing => {
                missing = true;
                lines.push(format!("  {server}: MISSING (command {command})"));
                lines.push(format!(
                    "    Repair: install {command}, or remove the {server} route"
                ));
            }
        }
    }
    if servers.len() > MAX_LISTED_SERVERS {
        let rest = servers.len() - MAX_LISTED_SERVERS;
        lines.push(format!("  {rest} more servers not checked"));
    }
    if missing {
        lines.push(
            "  An lsp_diagnostics call fails when it covers files matching a missing server."
                .to_string(),
        );
    }
    lines
}

// The validated reader treats a link as absent, but Pi would follow it.
fn is_linked(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_symlink())
}

// Resolves as pi-lsp does: the server's own `env.PATH` replaces the process one,
// and a command containing a separator is relative to the project.
fn server_status(
    root: &Path,
    server: &Value,
    program: &str,
    environment: &ProbeEnvironment,
) -> ProbeStatus {
    if program.is_empty() {
        return ProbeStatus::Missing;
    }
    let path = server["env"]["PATH"]
        .as_str()
        .map_or(environment.path.as_os_str(), OsStr::new);
    if program.contains(['/', '\\']) {
        return environment.status(program, root.as_os_str());
    }
    let directories = std::env::split_paths(path).map(|directory| root.join(directory));
    match std::env::join_paths(directories) {
        Ok(path) => environment.status(program, &path),
        Err(_) => ProbeStatus::Missing,
    }
}

// Names come from a repository file, so only visible, bounded text is printed.
fn quoted(name: &str) -> String {
    let visible: String = name
        .chars()
        .filter(|character| character.is_ascii_graphic() || *character == ' ')
        .filter(|character| *character != '"')
        .collect();
    let mut shown: String = visible.chars().take(MAX_NAME_CHARS).collect();
    if visible.len() > shown.len() {
        shown.push_str("...");
    }
    format!("\"{shown}\"")
}
