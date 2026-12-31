use std::io::{self, Read, Write};
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};

use std::path::{Path, PathBuf};

use lgtm::compile;
use lgtm::hooks::post_tool_use;
use lgtm::hooks::pre_tool_use;
use lgtm::hooks::session_start;
use lgtm::hooks::stop;
use lgtm::hooks::user_prompt_submit;
use lgtm::init;

/// Agent-neutral policy compiler and enforcement runtime.
#[derive(Debug, Parser)]
#[command(name = "lgtm", version, about, long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Set up LGTM policy, hooks, and guidance in the current repository.
    ///
    /// Without --agent this configures Claude Code, Pi, and Antigravity together:
    /// Claude hooks, the Pi extension and settings, the shared rules in
    /// .claude/rules/, a compact AGENTS.md entry, and .agents/rules.json.
    /// Codex is set up only by --agent codex.
    Init {
        /// Preview detected workspaces and exact planned files without writing.
        #[arg(long)]
        dry_run: bool,
        /// Convert an existing V1 config to structured V2 with a backup.
        #[arg(long)]
        migrate_config: bool,
        /// Allow medium-confidence fallback commands during normal init.
        #[arg(long)]
        accept_guesses: bool,
        /// Set up only this agent [default: Claude Code, Pi, and Antigravity].
        #[arg(long, value_enum)]
        agent: Option<InitAgentKind>,
        /// Install every supported harness, including Codex, under $HOME instead of this repository.
        #[arg(
            short = 'g',
            long = "global",
            conflicts_with_all = ["migrate_config", "accept_guesses", "agent", "rules_only"]
        )]
        global: bool,
        /// Write only the selected agent's guidance; no hooks, settings, or .lgtm files.
        ///
        /// Default: .claude/rules/, a compact AGENTS.md entry, and .agents/rules.json.
        /// claude: .claude/rules/. pi: .claude/rules/ and the AGENTS.md entry.
        /// antigravity: .claude/rules/ and .agents/rules.json.
        /// codex: every standard in AGENTS.md.
        #[arg(long, conflicts_with_all = ["dry_run", "migrate_config", "accept_guesses"])]
        rules_only: bool,
    },
    /// Run the policy runtime for a single agent lifecycle event.
    Hook {
        /// Lifecycle event that triggered this invocation.
        event: HookEvent,
        /// Agent hook protocol to use.
        #[arg(long, value_enum, default_value_t = AgentKind::Claude)]
        adapter: AgentKind,
    },
    /// Report missing wrapped tools and their install commands.
    Doctor,
    /// Compile the policy registry into task-specific outputs.
    Compile {
        /// Validate the embedded registry against its schema instead of compiling.
        #[arg(long)]
        validate: bool,
    },
    /// Summarize evidence records for completed tasks.
    Report {
        #[arg(long)]
        evidence: Option<PathBuf>,
        #[arg(long)]
        task: Option<String>,
    },
    /// Summarize local evidence without network transmission.
    Stats {
        #[arg(long)]
        evidence: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Create or replace an audited, expiring waiver for a non-protected rule.
    Waive {
        #[arg(long)]
        rule: String,
        #[arg(long)]
        reason: String,
        #[arg(long)]
        owner: String,
        #[arg(long)]
        expires: String,
    },
    /// Check for or install a newer LGTM release.
    Update {
        /// Report the available version without replacing the binary.
        #[arg(long)]
        check: bool,
        /// Install a specific v-prefixed release instead of the latest.
        #[arg(long)]
        version: Option<String>,
    },
    /// Inspect the embedded policy registry.
    Policy {
        #[command(subcommand)]
        command: PolicyCommand,
    },
    /// Validate and inspect repository configuration.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// Run the same bounded policy checks outside an agent hook.
    Check {
        /// Restrict structured commands to one workspace id.
        #[arg(long)]
        workspace: Option<String>,
        /// Run only commands in the selected tier.
        #[arg(long)]
        tier: Option<CheckTier>,
    },
    /// Refresh tracked LGTM-managed files and the current project's Pi installation.
    #[command(alias = "refresh-pi")]
    Refresh,
    #[command(name = "__command-supervisor", hide = true)]
    InternalSupervisor,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CheckTier {
    Fast,
    Targeted,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum AgentKind {
    Claude,
    Codex,
    Pi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum InitAgentKind {
    /// Hooks in .claude/settings.json and rules in .claude/rules/
    Claude,
    /// Hooks in .codex/hooks.json and every standard in AGENTS.md
    Codex,
    /// Extension and settings in .pi/, .claude/rules/, and an AGENTS.md entry
    Pi,
    /// Guidance only: .claude/rules/ through .agents/rules.json, without hooks
    Antigravity,
}

#[derive(Debug, Subcommand)]
enum ConfigCommand {
    /// Validate the repository config without writing.
    Validate,
    /// Print the repository config as formatted JSON.
    Show,
    /// Report stale workspace paths and missing command binaries.
    Doctor,
}

#[derive(Debug, Subcommand)]
enum PolicyCommand {
    /// List every embedded rule.
    List {
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show one embedded rule in detail.
    Show {
        /// Stable rule identifier.
        rule_id: String,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Explain rule selection and preview the compact packet for a file.
    Explain {
        /// Repository-relative file path used as the task observable.
        #[arg(long)]
        file: PathBuf,
        /// Optional intent signal added to deterministic rule selection.
        #[arg(long)]
        intent: Option<String>,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Export the embedded policy bundle and checksums.
    Export {
        /// Destination directory for the exported bundle.
        #[arg(long)]
        output: PathBuf,
        /// Replace an existing destination directory.
        #[arg(long)]
        force: bool,
    },
    /// Generate a supported-standards Markdown matrix from the ledger.
    Docs {
        /// Destination Markdown file.
        #[arg(long)]
        output: PathBuf,
        /// Check for drift without writing.
        #[arg(long)]
        check: bool,
    },
    /// Inspect full rule examples without injecting them into normal packets.
    Examples {
        /// Stable rule identifier.
        rule_id: String,
        /// Optional language label for the displayed guidance.
        #[arg(long)]
        language: Option<String>,
    },
    /// Show standards coverage status.
    Coverage {
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Validate a rule object or registry JSON file without embedding it.
    Validate {
        /// Rule object or registry array to validate.
        #[arg(long)]
        input: PathBuf,
    },
    /// Append a validated rule object to a registry atomically.
    Add {
        /// Registry JSON file to update.
        #[arg(long)]
        registry: PathBuf,
        /// Complete rule object to append.
        #[arg(long)]
        rule: PathBuf,
    },
    /// Validate fixture files; names containing `.invalid.` must fail.
    Test {
        /// Directory containing JSON fixtures.
        #[arg(long)]
        fixtures: PathBuf,
    },
    /// Compare an installed registry with the embedded policy bundle.
    Drift {
        /// Candidate rule object or registry array.
        #[arg(long)]
        candidate: PathBuf,
        /// Explicitly accept newly added or strengthened hard rules.
        #[arg(long)]
        accept_hardening: bool,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
}

/// Native agent lifecycle events exposed by the CLI adapters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum HookEvent {
    SessionStart,
    UserPromptSubmit,
    BeforeAgentStart,
    PreToolUse,
    PermissionRequest,
    SubagentStart,
    SubagentStop,
    PostToolUse,
    #[value(alias = "agent-settled", alias = "agent-end")]
    Stop,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    run(cli.command)
}

/// Dispatch a parsed command to its handler.
///
/// Implemented commands dispatch to their handlers. Remaining stubs report to
/// stderr and exit successfully so unfinished hooks never wedge an agent session.
fn run(command: Command) -> ExitCode {
    match command {
        Command::Init {
            dry_run,
            migrate_config,
            accept_guesses,
            agent,
            global,
            rules_only,
        } => {
            let home = match init::checkpoint::home() {
                Ok(home) => home,
                Err(error) => {
                    eprintln!("init failed: {error}");
                    return ExitCode::FAILURE;
                }
            };
            // Check the global destination before any repository scaffolding.
            if let Err(error) = init::checkpoint::install(&home, true) {
                eprintln!("init failed: {error}");
                return ExitCode::FAILURE;
            }
            if let Err(error) = init::jev_auto::retire(&home, true) {
                let error = init::jev_auto::retirement_failure(&error);
                eprintln!("init failed: global Jev auto ({error})");
                return ExitCode::FAILURE;
            }
            let agent = init_agent(agent);
            let result = if global {
                run_init_global(dry_run)
            } else if rules_only {
                run_init_rules_only(agent)
            } else {
                run_init(dry_run, migrate_config, accept_guesses, agent)
            };
            if result != ExitCode::SUCCESS {
                return result;
            }
            match init::checkpoint::install(&home, dry_run) {
                Ok(note) => println!("  note: {note}"),
                Err(error) => {
                    eprintln!(
                        "init failed: global Pi checkpoint ({error}); earlier init outputs remain installed"
                    );
                    return ExitCode::FAILURE;
                }
            }
            match init::jev_auto::retire(&home, dry_run) {
                Ok(note) => {
                    if let Some(note) = note {
                        println!("  note: {note}");
                    }
                    result
                }
                Err(error) => {
                    let error = init::jev_auto::retirement_failure(&error);
                    eprintln!(
                        "init failed: global Jev auto ({error}); earlier init outputs remain installed"
                    );
                    ExitCode::FAILURE
                }
            }
        }
        Command::Hook { event, adapter } => run_hook(event, adapter),
        Command::Doctor => run_doctor(),
        Command::Compile { validate } => run_compile(validate),
        Command::Report { evidence, task } => run_report(evidence, task),
        Command::Stats { evidence, json } => run_stats(evidence, json),
        Command::Waive {
            rule,
            reason,
            owner,
            expires,
        } => run_waive(&rule, &reason, &owner, &expires),
        Command::Update { check, version } => run_update(check, version.as_deref()),
        Command::Policy { command } => run_policy(command),
        Command::Config { command } => run_config(command),
        Command::Check { workspace, tier } => run_check(workspace.as_deref(), tier),
        Command::Refresh => match lgtm::init::pi_installations::refresh() {
            Ok(message) => {
                println!("{message}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("LGTM managed-file refresh failed: {error}");
                ExitCode::FAILURE
            }
        },
        Command::InternalSupervisor => lgtm::checks::commands::run_command_supervisor(),
    }
}

fn run_check(workspace: Option<&str>, tier: Option<CheckTier>) -> ExitCode {
    let tier = tier.or(Some(CheckTier::Full));
    let root = match std::env::current_dir() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("check failed: cannot resolve repository root ({error})");
            return ExitCode::FAILURE;
        }
    };
    let payload = serde_json::json!({
        "cwd": root,
        "check": true,
        "workspace": workspace,
        "tier": tier.map(|value| format!("{value:?}").to_ascii_lowercase()),
    });
    let mut input = std::io::Cursor::new(payload.to_string());
    let mut output = Vec::new();
    let code = stop::run_check(&mut input, &mut output);
    print!("{}", String::from_utf8_lossy(&output));
    code
}

fn run_policy(command: PolicyCommand) -> ExitCode {
    let rules = match lgtm::policy::load_embedded_registry() {
        Ok(rules) => rules,
        Err(error) => {
            eprintln!("policy failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    match command {
        PolicyCommand::List { json } => {
            if json {
                return write_json(&rules);
            }
            println!("ID\tLEVEL\tSEVERITY\tMODE\tMECHANISM\tCONFIDENCE\tSTAGE\tCATEGORY\tTITLE");
            for rule in rules {
                println!(
                    "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                    rule.id,
                    rule.level,
                    rule.severity,
                    rule.enforcement.mode,
                    rule.mechanism,
                    rule.confidence,
                    rule.enforcement_stage,
                    rule.category,
                    rule.title
                );
            }
            ExitCode::SUCCESS
        }
        PolicyCommand::Show { rule_id, json } => {
            let Some(rule) = rules.into_iter().find(|rule| rule.id == rule_id) else {
                eprintln!("policy failed: unknown rule `{rule_id}`");
                return ExitCode::FAILURE;
            };
            if json {
                return write_json(&rule);
            }
            println!("id: {}", rule.id);
            println!("title: {}", rule.title);
            println!("description: {}", rule.description);
            println!("level: {}", rule.level);
            println!("severity: {}", rule.severity);
            println!("category: {}", rule.category);
            println!("enforcement: {}", rule.enforcement.mode);
            println!("mechanism: {}", rule.mechanism);
            println!("confidence: {}", rule.confidence);
            println!("enforcement stage: {}", rule.enforcement_stage);
            println!("checks: {}", rule.enforcement.checks.join(", "));
            println!("languages: {}", rule.applies_to.languages.join(", "));
            println!("domains: {}", rule.applies_to.domains.join(", "));
            println!("files: {}", rule.applies_to.file_patterns.join(", "));
            println!("instruction: {}", rule.instruction);
            println!(
                "examples: {}",
                rule.examples
                    .iter()
                    .map(|example| example.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" | ")
            );
            println!("limitations: {}", rule.limitations.join(" | "));
            println!("evidence: {}", rule.evidence.required.join(", "));
            println!("overridable: {}", rule.overridable);
            ExitCode::SUCCESS
        }
        PolicyCommand::Explain { file, intent, json } => {
            run_policy_explain(&rules, &file, intent.as_deref(), json)
        }
        PolicyCommand::Export { output, force } => {
            match lgtm::policy::export::run(&output, force) {
                Ok(message) => {
                    println!("{message}");
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("policy export failed: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        PolicyCommand::Docs { output, check } => match lgtm::policy::docs::write(&output, check) {
            Ok(()) => {
                println!(
                    "{} {}",
                    if check {
                        "generated docs clean:"
                    } else {
                        "generated docs:"
                    },
                    output.display()
                );
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("policy docs failed: {error}");
                ExitCode::FAILURE
            }
        },
        PolicyCommand::Examples { rule_id, language } => {
            let Some(rule) = rules.iter().find(|rule| rule.id == rule_id) else {
                eprintln!("policy examples failed: unknown rule `{rule_id}`");
                return ExitCode::FAILURE;
            };
            println!("rule: {}", rule.id);
            println!("language: {}", language.as_deref().unwrap_or("all"));
            println!("examples:");
            if rule.examples.is_empty() {
                println!("  (none embedded)");
            } else {
                for example in &rule.examples {
                    println!(
                        "  - [{}] {} (schematic: {})",
                        example.language, example.text, example.schematic
                    );
                }
            }
            println!("limitations: {}", rule.limitations.join(" | "));
            ExitCode::SUCCESS
        }
        PolicyCommand::Coverage { json } => {
            let report = match lgtm::policy::coverage::report() {
                Ok(report) => report,
                Err(error) => {
                    eprintln!("policy coverage failed: {error}");
                    return ExitCode::FAILURE;
                }
            };
            if json {
                return write_json(&report);
            }
            let mut counts = [0_usize; 3];
            println!("SECTION\tSTATUS\tMECHANISM\tRULES\tNOTES");
            for section in report.ledger.sections {
                let index = match section.status {
                    lgtm::policy::coverage::CoverageStatus::Covered => 0,
                    lgtm::policy::coverage::CoverageStatus::Partial => 1,
                    lgtm::policy::coverage::CoverageStatus::Unsupported => 2,
                };
                counts[index] += 1;
                println!(
                    "{}\t{}\t{}\t{}\t{}",
                    section.heading,
                    section.status,
                    section.mechanism,
                    section.rule_ids.join(","),
                    section.notes
                );
            }
            println!(
                "summary: covered={} partial={} unsupported={}",
                counts[0], counts[1], counts[2]
            );
            ExitCode::SUCCESS
        }
        PolicyCommand::Validate { input } => match lgtm::policy::authoring::validate_file(&input) {
            Ok(count) => {
                println!("policy valid: {count} rule(s)");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("policy validate failed: {error}");
                ExitCode::FAILURE
            }
        },
        PolicyCommand::Add { registry, rule } => {
            match lgtm::policy::authoring::add_rule(&registry, &rule) {
                Ok(count) => {
                    println!("policy updated: {count} rule(s) in {}", registry.display());
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("policy add failed: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        PolicyCommand::Test { fixtures } => {
            match lgtm::policy::authoring::test_fixtures(&fixtures) {
                Ok((passed, total)) => {
                    println!("policy fixtures passed: {passed}/{total}");
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("policy test failed: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        PolicyCommand::Drift {
            candidate,
            accept_hardening,
            json,
        } => {
            let report = match lgtm::policy::drift::compare(&candidate) {
                Ok(report) => report,
                Err(error) => {
                    eprintln!("policy drift failed: {error}");
                    return ExitCode::FAILURE;
                }
            };
            if let Err(error) = lgtm::policy::drift::enforce_acceptance(&report, accept_hardening) {
                eprintln!("policy drift blocked: {error}");
                return ExitCode::FAILURE;
            }
            if json {
                return write_json(&report);
            }
            println!("added: {}", report.added.join(", "));
            println!("removed: {}", report.removed.join(", "));
            println!("severity changed: {}", report.severity_changed.join(", "));
            println!(
                "hardening accepted: {}",
                accept_hardening || report.hardening.is_empty()
            );
            ExitCode::SUCCESS
        }
    }
}

fn run_policy_explain(
    rules: &[lgtm::policy::Rule],
    file: &Path,
    intent: Option<&str>,
    json: bool,
) -> ExitCode {
    let root = match std::env::current_dir() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("policy explain failed: resolve cwd ({error})");
            return ExitCode::FAILURE;
        }
    };
    let relative = if file.is_absolute() {
        match file.strip_prefix(&root) {
            Ok(path) => path.to_path_buf(),
            Err(_) => {
                eprintln!("policy explain failed: file must be inside the repository");
                return ExitCode::FAILURE;
            }
        }
    } else {
        file.to_path_buf()
    };
    let relative = relative.to_string_lossy().replace('\\', "/");
    if relative.is_empty()
        || relative.starts_with('/')
        || relative.split('/').any(|part| part == "..")
    {
        eprintln!("policy explain failed: file must be a safe repository-relative path");
        return ExitCode::FAILURE;
    }
    let mut context = lgtm::context::build(&root, std::slice::from_ref(&relative), "");
    // A dotenv path is a credential-bearing configuration boundary even when
    // the file-only explain command cannot derive a language or domain.
    let is_dotenv = Path::new(&relative)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name == ".env" || name.starts_with(".env."));
    if is_dotenv {
        context.domains.push("backend".to_string());
        context.risk_signals.push("env-file".to_string());
        context.domains.sort();
        context.domains.dedup();
        context.risk_signals.sort();
        context.risk_signals.dedup();
    }
    if let Some(intent) = intent.filter(|intent| !intent.trim().is_empty()) {
        context.risk_signals.push(intent.to_string());
        context.risk_signals.sort();
        context.risk_signals.dedup();
    }
    let decisions = lgtm::select::explain_rules(&context, rules, lgtm::policy::ChangeType::Modify);
    let selected: Vec<_> =
        lgtm::select::select_rules(&context, rules, lgtm::policy::ChangeType::Modify);
    let compiled = lgtm::compile::compile_selected(&selected, &context.files_touched);
    if json {
        return write_json(&serde_json::json!({
            "file": relative,
            "intent": intent,
            "context": context,
            "decisions": decisions,
            "packet": compiled.packet,
            "plan": compiled.plan,
        }));
    }
    println!("file: {relative}");
    println!("languages: {}", context.languages.join(", "));
    println!("domains: {}", context.domains.join(", "));
    println!("signals: {}", context.risk_signals.join(", "));
    println!("selected rules:");
    for decision in decisions.iter().filter(|decision| decision.selected) {
        println!("  + {} ({})", decision.rule_id, decision.reason);
    }
    println!("rejected rules:");
    for decision in decisions.iter().filter(|decision| !decision.selected) {
        println!("  - {} ({})", decision.rule_id, decision.reason);
    }
    println!("\npacket:\n{}", compiled.packet);
    ExitCode::SUCCESS
}

fn run_config(command: ConfigCommand) -> ExitCode {
    let root = match std::env::current_dir() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("config failed: resolve cwd ({error})");
            return ExitCode::FAILURE;
        }
    };
    let path = root.join(".lgtm/config.json");
    let raw = lgtm::fsutil::read_optional_bounded(&path, 256 * 1024);
    if raw.trim().is_empty() {
        eprintln!("config failed: .lgtm/config.json is missing or empty");
        return ExitCode::FAILURE;
    }
    let value: serde_json::Value = match serde_json::from_str(&raw) {
        Ok(value) => value,
        Err(error) => {
            report_config_diagnostic("config failed", format_args!("invalid JSON ({error})"));
            return ExitCode::FAILURE;
        }
    };
    match command {
        ConfigCommand::Validate => {
            let success_message = if value.get("version").and_then(serde_json::Value::as_str)
                == Some(lgtm::config_v2::VERSION)
            {
                match lgtm::config_v2::parse(&value) {
                    Ok(_) => "config valid: V2",
                    Err(error) => {
                        report_config_invalid(error);
                        return ExitCode::FAILURE;
                    }
                }
            } else if let Err(error) = lgtm::checks::commands::load(&root) {
                report_config_invalid(error);
                return ExitCode::FAILURE;
            } else {
                "config valid: V1 compatibility"
            };
            if let Err(error) = lgtm::policy::load_profiled_registry(&root) {
                report_config_invalid(error);
                return ExitCode::FAILURE;
            }
            println!("{success_message}");
            ExitCode::SUCCESS
        }
        ConfigCommand::Show => write_json(&value),
        ConfigCommand::Doctor => {
            if value.get("version").and_then(serde_json::Value::as_str)
                != Some(lgtm::config_v2::VERSION)
            {
                println!("config doctor: V1 compatibility mode; run `lgtm init --migrate-config`");
                return ExitCode::SUCCESS;
            }
            let config = match lgtm::config_v2::parse(&value) {
                Ok(config) => config,
                Err(error) => {
                    eprintln!("config doctor failed: {error}");
                    return ExitCode::FAILURE;
                }
            };
            let mut findings = 0_usize;
            for workspace in &config.workspaces {
                let workspace_available = lgtm::fsutil::open_directory_capability(
                    &root,
                    &workspace.root,
                    &workspace.root,
                )
                .is_ok();
                if !workspace_available {
                    findings += 1;
                    println!(
                        "STALE workspace={} root={}",
                        workspace.id,
                        workspace.root.display()
                    );
                }
                for command in &workspace.commands {
                    if !command_available(
                        &command.argv,
                        &root,
                        &workspace.root,
                        &command.cwd,
                        command.timeout_seconds.saturating_mul(1000),
                    ) {
                        findings += 1;
                        println!(
                            "MISSING workspace={} command={}",
                            workspace.id, command.argv[0]
                        );
                    }
                }
                for coverage in &workspace.coverage {
                    if !command_available(
                        &coverage.argv,
                        &root,
                        &workspace.root,
                        &coverage.cwd,
                        coverage.timeout_seconds.saturating_mul(1000),
                    ) {
                        findings += 1;
                        println!(
                            "MISSING workspace={} command={}",
                            workspace.id, coverage.argv[0]
                        );
                    }
                }
            }
            if findings == 0 {
                println!("config doctor: clean");
            } else {
                println!(
                    "config doctor: {findings} finding(s); propose repair with `lgtm init --dry-run`"
                );
            }
            ExitCode::SUCCESS
        }
    }
}

fn report_config_invalid(error: impl std::fmt::Display) {
    report_config_diagnostic("config invalid", error);
}

fn report_config_diagnostic(prefix: &str, error: impl std::fmt::Display) {
    let diagnostic = lgtm::config_v2::sanitize_config_diagnostic(error);
    eprintln!("{prefix}: {diagnostic}");
}

fn command_available(
    argv: &[String],
    repository_root: &Path,
    workspace_root: &Path,
    cwd: &Path,
    timeout_ms: u64,
) -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
    if !lgtm::checks::commands::request_is_transportable(
        argv,
        repository_root,
        workspace_root,
        cwd,
        timeout_ms,
    ) {
        return false;
    }
    let Some(command) = argv.first() else {
        return false;
    };
    let Ok(cwd_capability) =
        lgtm::fsutil::open_directory_capability(repository_root, workspace_root, cwd)
    else {
        return false;
    };
    let path = Path::new(command);
    if path.is_absolute() {
        return lgtm::fsutil::absolute_file_is_executable(path).is_ok_and(|available| available);
    }
    if path.components().count() > 1 {
        return lgtm::fsutil::directory_contains_executable(&cwd_capability, path)
            .is_ok_and(|available| available);
    }
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|directory| {
            if directory.is_absolute() {
                return lgtm::fsutil::absolute_file_is_executable(&directory.join(command))
                    .is_ok_and(|available| available);
            }
            lgtm::fsutil::directory_contains_executable(&cwd_capability, &directory.join(command))
                .is_ok_and(|available| available)
        })
    })
}

fn write_json<T: serde::Serialize>(value: &T) -> ExitCode {
    match serde_json::to_string_pretty(value) {
        Ok(rendered) => {
            println!("{rendered}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("policy failed: serialize output ({error})");
            ExitCode::FAILURE
        }
    }
}

fn run_update(check: bool, version: Option<&str>) -> ExitCode {
    match lgtm::update::run(check, version) {
        Ok(message) => {
            println!("{message}");
            ExitCode::SUCCESS
        }
        Err(reason) => {
            eprintln!("update failed: {reason}");
            ExitCode::FAILURE
        }
    }
}

fn run_waive(rule: &str, reason: &str, owner: &str, expires: &str) -> ExitCode {
    let root = match std::env::current_dir() {
        Ok(root) => root,
        Err(error) => {
            eprintln!("waive failed: resolve cwd ({error})");
            return ExitCode::FAILURE;
        }
    };
    match lgtm::policy::waivers::create(&root, rule, reason, owner, expires) {
        Ok(()) => {
            println!("waiver recorded for {rule} through {expires}");
            ExitCode::SUCCESS
        }
        Err(reason) => {
            eprintln!("waive failed: {reason}");
            ExitCode::FAILURE
        }
    }
}

fn run_report(evidence: Option<PathBuf>, task: Option<String>) -> ExitCode {
    let path = evidence.unwrap_or_else(|| PathBuf::from(".lgtm/evidence/evidence.jsonl"));
    let stdout = io::stdout();
    match lgtm::report::render(&path, task.as_deref(), &mut stdout.lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("report failed: {reason}");
            ExitCode::FAILURE
        }
    }
}

fn run_stats(evidence: Option<PathBuf>, json: bool) -> ExitCode {
    let path = evidence.unwrap_or_else(|| PathBuf::from(".lgtm/evidence/evidence.jsonl"));
    let report = match lgtm::stats::summarize(&path) {
        Ok(report) => report,
        Err(error) => {
            eprintln!("stats failed: {error}");
            return ExitCode::FAILURE;
        }
    };
    if json {
        return write_json(&report);
    }
    println!("records: {}", report.records);
    println!("statuses: {}", format_counts(&report.status_counts));
    println!("missing tools: {}", report.missing_tools);
    println!("slowest commands (ms): {:?}", report.slowest_commands_ms);
    println!(
        "noisy rules: {}",
        report
            .noisy_rules
            .iter()
            .map(|item| format!("{}={}", item.rule_id, item.findings))
            .collect::<Vec<_>>()
            .join(", ")
    );
    ExitCode::SUCCESS
}

fn format_counts(counts: &std::collections::BTreeMap<String, usize>) -> String {
    counts
        .iter()
        .map(|(status, count)| format!("{status}={count}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Handle `lgtm compile`.
///
/// With `--validate`, load the embedded registry, validate it against the rule
/// schema, deserialize it, and print a summary table on stdout — exiting 0 when
/// valid and non-zero with precise errors when not. Without the flag, the full
/// compile pipeline is not yet implemented.
fn run_compile(validate: bool) -> ExitCode {
    if !validate {
        report_unimplemented("compile");
        return ExitCode::SUCCESS;
    }
    let stdout = io::stdout();
    let mut handle = stdout.lock();
    let result = compile::validate_registry(&mut handle);
    compile_exit_code(result, &mut handle)
}

/// Map a validation result to a process exit code, reporting failures to stderr.
///
/// On failure the stdout handle is flushed before the error is written so any
/// partial summary is not interleaved with the error line. The error message is
/// printed with a single trailing newline. The two flush results are
/// deliberately ignored: nothing actionable remains if flushing stderr fails
/// while the process is already exiting non-zero.
fn compile_exit_code(
    result: Result<Vec<lgtm::policy::Rule>, compile::CompileError>,
    stdout: &mut impl Write,
) -> ExitCode {
    match result {
        Ok(_) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = stdout.flush();
            eprintln!("registry validation failed: {error}");
            let _ = io::stderr().flush();
            ExitCode::FAILURE
        }
    }
}

/// Handle `lgtm init --rules-only`.
///
/// Installs the standards documents for the selected agent without registering
/// any hooks, then prints a concise report to stdout. On failure the precise
/// cause is written to stderr and the process exits non-zero without partially
/// reporting success.
fn run_init_rules_only(agent: init::InitAgent) -> ExitCode {
    let root = Path::new(".");
    // A registry that cannot take the record must stop before any guidance.
    if let Err(error) = init::pi_installations::check_rules_registration(root, agent) {
        eprintln!("init failed: register rules ({error})");
        return ExitCode::FAILURE;
    }
    match init::install_guidance(root, agent) {
        Ok(summary) => {
            if let Err(error) = init::pi_installations::register_rules(root, agent) {
                let error = init::InitError::after_install(error, &summary.files_changed);
                eprintln!("init failed: {error}");
                return ExitCode::FAILURE;
            }
            report_rules_only_summary(agent, &summary);
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("init failed: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Print the rules-only report, naming the destination each agent actually reads
/// and stating the cost of inlining every standard for Codex.
fn report_rules_only_summary(agent: init::InitAgent, summary: &init::Installed) {
    let (summary, shared) = split_shared_guidance(agent, summary);
    println!("lgtm rules installed");
    println!("  written: {}", summary.written.len());
    if !summary.updated.is_empty() {
        println!("  updated: {}", summary.updated.len());
    }
    if !summary.unchanged.is_empty() {
        println!("  unchanged: {}", summary.unchanged.len());
    }
    let prefix = rule_prefix(agent);
    for kept in &summary.kept {
        println!("  kept (locally edited): {prefix}{kept}");
    }
    for updated in &summary.updated {
        println!("  updated (previous LGTM template): {prefix}{updated}");
    }
    for (file, state) in shared {
        println!("  {file}: {}", state.applied());
    }
    for warning in &summary.warnings {
        println!("  note: {warning}");
    }
    if agent == init::InitAgent::Codex {
        println!(
            "  note: Codex has no path-scoped rules mechanism, so every standard is inlined into AGENTS.md"
        );
        println!(
            "  note: that means no lazy loading; all {} lines enter every Codex session",
            init::agents_document_lines()
        );
    }
    if agent.includes_pi() {
        println!("  note: Pi receives compact guidance only; enforcement is not installed");
        if Path::new("AGENTS.override.md").is_file() {
            println!(
                "  note: AGENTS.override.md takes precedence over AGENTS.md; review it before relying on LGTM guidance"
            );
        }
    }
    println!("  note: no hooks registered; these files guide but do not enforce");
    if agent == init::InitAgent::Antigravity {
        println!("  note: LGTM has no Antigravity hooks to install");
    } else {
        println!("  note: run `lgtm init` to install enforcement hooks as well");
    }
}

/// Install every supported harness in the current user's home directory.
fn run_init_global(dry_run: bool) -> ExitCode {
    let Some(user_home) = std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
    else {
        eprintln!("init failed: HOME is missing or empty");
        return ExitCode::FAILURE;
    };
    match init::run_global(&user_home, dry_run) {
        Ok(summary) => {
            println!("lgtm global init complete");
            if summary.files_written.is_empty() {
                println!("  files: already up to date");
            } else {
                let label = if dry_run { "planned" } else { "written" };
                println!("  files {label}: {}", summary.files_written.join(", "));
            }
            for note in summary.notes {
                println!("  note: {note}");
            }
            report_rule_files(init::InitAgent::Claude, &summary.rules, dry_run);
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("init failed: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run_init(
    dry_run: bool,
    migrate_config: bool,
    accept_guesses: bool,
    agent: init::InitAgent,
) -> ExitCode {
    let result = if migrate_config {
        init::migrate_config(Path::new("."), dry_run)
    } else if dry_run {
        init::preview_with_agent(Path::new("."), agent)
    } else {
        init::run_with_agent(Path::new("."), accept_guesses, agent)
    };
    match result {
        Ok(summary) => {
            report_init_summary(&summary, agent, summary.rules.as_ref(), dry_run);
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("init failed: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Print the human-readable init report to stdout.
fn report_init_summary(
    summary: &init::InitSummary,
    agent: init::InitAgent,
    rules: Option<&init::Installed>,
    dry_run: bool,
) {
    let languages = if summary.detection.languages.is_empty() {
        "none".to_string()
    } else {
        summary.detection.languages.join(", ")
    };
    println!("lgtm init complete");
    println!("  git repo: {}", summary.detection.is_git_repo);
    println!("  languages: {languages}");
    println!("  workspaces: {}", summary.workspaces.len());
    for workspace in &summary.workspaces {
        println!(
            "    {} ({}) cwd={}",
            workspace.id,
            workspace.language,
            workspace.root.display()
        );
        for command in &workspace.commands {
            println!(
                "      {} [{}] confidence={}",
                command.argv.join(" "),
                command.purpose,
                command.confidence
            );
        }
    }
    for (language, commands) in &summary.detection.required_commands {
        println!("  commands ({language}): {}", commands.join(", "));
    }
    if summary.files_written.is_empty() {
        println!("  files: already up to date");
    } else {
        println!("  files: {}", summary.files_written.join(", "));
    }
    for note in &summary.notes {
        println!("  note: {note}");
    }
    if let Some(rules) = rules {
        report_rule_files(agent, rules, dry_run);
    }
}

/// Report rule-file changes alongside the normal init summary.
fn report_rule_files(agent: init::InitAgent, summary: &init::Installed, dry_run: bool) {
    let (summary, shared) = split_shared_guidance(agent, summary);
    let label = if dry_run { "planned" } else { "written" };
    let planned = summary.written.len() + summary.updated.len();
    println!("  rule files: {label} {planned}");
    if !summary.updated.is_empty() {
        println!("  rule files updated: {}", summary.updated.len());
    }
    if !summary.unchanged.is_empty() {
        println!("  rule files unchanged: {}", summary.unchanged.len());
    }
    let prefix = rule_prefix(agent);
    for kept in &summary.kept {
        println!("  rule kept (locally edited): {prefix}{kept}");
    }
    for updated in &summary.updated {
        println!("  rule updated (previous LGTM template): {prefix}{updated}");
    }
    for (file, state) in shared {
        let state = if dry_run {
            state.planned()
        } else {
            state.applied()
        };
        println!("  {file}: {state}");
    }
}

/// Where reported rule names start. Pi and Codex reports already mix them with
/// root files, so those stay as they are.
fn rule_prefix(agent: init::InitAgent) -> &'static str {
    match agent {
        init::InitAgent::ProjectDefault
        | init::InitAgent::Claude
        | init::InitAgent::Antigravity => ".claude/rules/",
        init::InitAgent::Codex | init::InitAgent::Pi => "",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GuidanceState {
    New,
    Updated,
    Unchanged,
}

impl GuidanceState {
    fn applied(self) -> &'static str {
        match self {
            Self::New => "written",
            Self::Updated => "updated",
            Self::Unchanged => "unchanged",
        }
    }

    fn planned(self) -> &'static str {
        match self {
            Self::New => "planned (new)",
            Self::Updated => "planned (update)",
            Self::Unchanged => "unchanged",
        }
    }
}

/// Separate the entry document and the Antigravity manifest from the rule files,
/// so that the rule counts cover only the catalog. Older selections keep their
/// combined count.
fn split_shared_guidance(
    agent: init::InitAgent,
    summary: &init::Installed,
) -> (init::Installed, Vec<(&'static str, GuidanceState)>) {
    let mut catalog = summary.clone();
    let mut shared = Vec::new();
    if !agent.includes_bridge() {
        return (catalog, shared);
    }
    for file in ["AGENTS.md", ".agents/rules.json"] {
        for (names, state) in [
            (&mut catalog.written, GuidanceState::New),
            (&mut catalog.updated, GuidanceState::Updated),
            (&mut catalog.unchanged, GuidanceState::Unchanged),
        ] {
            if let Some(index) = names.iter().position(|name| name == file) {
                names.remove(index);
                shared.push((file, state));
            }
        }
    }
    (catalog, shared)
}

/// Dispatch a lifecycle-event invocation to its handler.
///
/// Implemented hooks read their payload from stdin and write their agent-facing
/// response to stdout. Stop is the deliberate exception to the usual fail-safe
/// success exit: it returns 2 when a rerun confirms an unresolved MUST failure.
fn run_hook(event: HookEvent, adapter: AgentKind) -> ExitCode {
    if adapter == AgentKind::Pi {
        return run_pi_hook(event);
    }
    if adapter == AgentKind::Codex {
        return run_codex_hook(event);
    }
    match event {
        HookEvent::SessionStart => {
            let stdin = io::stdin();
            let stdout = io::stdout();
            session_start::run(&mut stdin.lock(), &mut stdout.lock())
        }
        HookEvent::UserPromptSubmit => {
            let stdin = io::stdin();
            let stdout = io::stdout();
            user_prompt_submit::run(&mut stdin.lock(), &mut stdout.lock())
        }
        HookEvent::BeforeAgentStart => ExitCode::SUCCESS,
        HookEvent::PreToolUse => {
            let stdin = io::stdin();
            let stdout = io::stdout();
            pre_tool_use::run(&mut stdin.lock(), &mut stdout.lock())
        }
        HookEvent::PermissionRequest => ExitCode::SUCCESS,
        HookEvent::SubagentStart | HookEvent::SubagentStop => ExitCode::SUCCESS,
        HookEvent::PostToolUse => {
            let stdin = io::stdin();
            let stdout = io::stdout();
            post_tool_use::run(&mut stdin.lock(), &mut stdout.lock())
        }
        HookEvent::Stop => {
            let stdin = io::stdin();
            let stdout = io::stdout();
            stop::run(&mut stdin.lock(), &mut stdout.lock())
        }
    }
}

fn run_pi_hook(event: HookEvent) -> ExitCode {
    use lgtm::adapter::{HookAdapter, PiAdapter};

    let mut raw = String::new();
    if io::stdin()
        .lock()
        .take(1_024 * 1_024 + 1)
        .read_to_string(&mut raw)
        .is_err()
        || raw.len() > 1_024 * 1_024
    {
        eprintln!(
            "pi hook failed: entity=stdin reason=malformed or oversized payload retryable=false"
        );
        return ExitCode::FAILURE;
    }
    let adapter = PiAdapter;
    let adapter_event = adapter_event(event);
    let request = match adapter.parse_request(adapter_event, &raw) {
        Ok(request) => request,
        Err(reason) => {
            eprintln!("pi hook failed: entity=stdin reason={reason} retryable=false");
            return ExitCode::FAILURE;
        }
    };
    let normalized = if matches!(event, HookEvent::PreToolUse | HookEvent::PostToolUse) {
        match normalize_pi_payload(&raw, &request) {
            Ok(normalized) => normalized,
            Err(reason) => {
                eprintln!("pi hook failed: entity=payload reason={reason} retryable=false");
                return ExitCode::FAILURE;
            }
        }
    } else {
        String::new()
    };
    let mut input = io::Cursor::new(normalized);
    let mut output = io::stdout();
    match event {
        HookEvent::SessionStart => match serde_json::from_str::<serde_json::Value>(&raw) {
            Ok(payload) => match lgtm::pi_state::record_attestation(Path::new("."), &payload) {
                Ok(()) => ExitCode::SUCCESS,
                Err(reason) => {
                    eprintln!("pi hook failed: entity=attestation reason={reason} retryable=false");
                    ExitCode::FAILURE
                }
            },
            Err(reason) => {
                eprintln!("pi hook failed: entity=attestation reason={reason} retryable=false");
                ExitCode::FAILURE
            }
        },
        HookEvent::PreToolUse => {
            lgtm::hooks::pre_tool_use::run_with_adapter(&mut input, &mut output, &adapter)
        }
        HookEvent::PostToolUse => {
            lgtm::hooks::post_tool_use::run_with_adapter(&mut input, &mut output, &adapter)
        }
        HookEvent::Stop => {
            let event_type = serde_json::from_str::<serde_json::Value>(&raw)
                .ok()
                .and_then(|value| {
                    value
                        .get("type")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string)
                });
            if event_type.as_deref() != Some("agent_settled") {
                return ExitCode::SUCCESS;
            }
            let Some(session_id) = request.session_id.as_deref() else {
                eprintln!(
                    "pi hook failed: entity=session reason=session id is missing retryable=false"
                );
                return ExitCode::FAILURE;
            };
            match lgtm::hooks::stop::write_pi_settled_evidence(Path::new("."), session_id) {
                Ok(()) => ExitCode::SUCCESS,
                Err(reason) => {
                    eprintln!("pi hook failed: entity=evidence reason={reason} retryable=false");
                    ExitCode::FAILURE
                }
            }
        }
        _ => ExitCode::SUCCESS,
    }
}

fn normalize_pi_payload(raw: &str, request: &lgtm::adapter::HookRequest) -> Result<String, String> {
    let tool_name = request
        .tool_name
        .as_deref()
        .ok_or_else(|| "tool name is missing".to_string())?;
    let tool_input = request
        .tool_input
        .as_ref()
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| "tool input is not an object".to_string())?;
    let policy_marker = serde_json::from_str::<serde_json::Value>(raw)
        .ok()
        .and_then(|value| value.get("input").cloned())
        .and_then(|value| value.get("__lgtmPolicyInput").cloned())
        .and_then(|value| value.as_str().map(str::to_owned));
    let privacy_preserving_input = policy_marker.as_deref() == Some("lgtm-pi-policy-input-v1");
    let mut object = serde_json::Map::new();
    if let Some(cwd) = request.cwd.as_deref() {
        object.insert("cwd".to_string(), serde_json::json!(cwd));
    }
    if let Some(session_id) = request.session_id.as_deref() {
        object.insert("session_id".to_string(), serde_json::json!(session_id));
    }
    object.insert(
        "tool_name".to_string(),
        serde_json::json!(canonical_pi_tool_name(tool_name)),
    );
    if let Some(call) = serde_json::from_str::<serde_json::Value>(raw)
        .ok()
        .and_then(|value| value.get("toolCallId").cloned())
    {
        object.insert("tool_use_id".to_string(), call);
    }
    let mut normalized = serde_json::Map::new();
    match tool_name {
        "Bash" => {
            if !tool_input
                .get("command")
                .is_some_and(serde_json::Value::is_string)
            {
                return Err("tool input command is not a string".to_string());
            }
        }
        "Edit" => {
            if !tool_input
                .get("path")
                .is_some_and(serde_json::Value::is_string)
            {
                return Err("tool input path is not a string".to_string());
            }
            let valid_edits = tool_input
                .get("edits")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|edits| {
                    edits.iter().all(|edit| {
                        edit.get("oldText")
                            .and_then(serde_json::Value::as_str)
                            .is_some()
                            && edit
                                .get("newText")
                                .and_then(serde_json::Value::as_str)
                                .is_some()
                    })
                });
            if !privacy_preserving_input && !valid_edits {
                return Err("tool input edits are invalid".to_string());
            }
        }
        "Write" => {
            if !tool_input
                .get("path")
                .is_some_and(serde_json::Value::is_string)
            {
                return Err("tool input path is not a string".to_string());
            }
            if !privacy_preserving_input
                && !tool_input
                    .get("content")
                    .is_some_and(serde_json::Value::is_string)
            {
                return Err("tool input content is not a string".to_string());
            }
        }
        "Read" => {
            if !privacy_preserving_input
                || !tool_input
                    .get("path")
                    .is_some_and(serde_json::Value::is_string)
            {
                return Err("tool input read payload is unverified".to_string());
            }
        }
        _ => return Err("Pi tool input does not match its verified contract".to_string()),
    }
    if let Some(path) = tool_input.get("path") {
        if !path.is_string() {
            return Err("tool input path is not a string".to_string());
        }
        normalized.insert("file_path".to_string(), path.clone());
    }
    if let Some(command) = tool_input.get("command").or_else(|| tool_input.get("cmd")) {
        if !command.is_string() {
            return Err("tool input command is not a string".to_string());
        }
        normalized.insert("command".to_string(), command.clone());
    }
    object.insert(
        "tool_input".to_string(),
        serde_json::Value::Object(normalized),
    );
    serde_json::to_string(&serde_json::Value::Object(object))
        .map_err(|error| format!("serialize normalized Pi payload ({error})"))
}

fn canonical_pi_tool_name(tool_name: &str) -> &str {
    match tool_name {
        "bash" => "Bash",
        "read" => "Read",
        "edit" => "Edit",
        "write" => "Write",
        other => other,
    }
}

fn run_codex_hook(event: HookEvent) -> ExitCode {
    use lgtm::adapter::{CodexAdapter, HookAdapter};

    let mut raw = String::new();
    if io::stdin()
        .lock()
        .take(1_024 * 1_024 + 1)
        .read_to_string(&mut raw)
        .is_err()
        || raw.len() > 1_024 * 1_024
    {
        eprintln!(
            "codex hook failed: entity=stdin reason=malformed or oversized payload retryable=false"
        );
        return ExitCode::SUCCESS;
    }
    let adapter = CodexAdapter;
    let adapter_event = adapter_event(event);
    let request = match adapter.parse_request(adapter_event, &raw) {
        Ok(request) => request,
        Err(reason) => {
            eprintln!("codex hook failed: entity=stdin reason={reason} retryable=false");
            return ExitCode::SUCCESS;
        }
    };
    let mut payload: serde_json::Value = if raw.trim().is_empty() {
        serde_json::json!({})
    } else {
        match serde_json::from_str(&raw) {
            Ok(payload) => payload,
            Err(reason) => {
                eprintln!("codex hook failed: entity=stdin reason={reason} retryable=false");
                return ExitCode::SUCCESS;
            }
        }
    };
    let Some(object) = payload.as_object_mut() else {
        eprintln!(
            "codex hook failed: entity=stdin reason=payload is not a JSON object retryable=false"
        );
        return ExitCode::SUCCESS;
    };
    if let Some(tool_name) = request.tool_name {
        object.insert("tool_name".to_string(), serde_json::json!(tool_name));
    }
    if object.get("user_prompt").is_none()
        && let Some(prompt) = request.prompt
    {
        object.insert("user_prompt".to_string(), serde_json::json!(prompt));
    }
    let normalized = payload.to_string();
    let mut input = std::io::Cursor::new(normalized);
    let mut output = io::stdout();
    match event {
        HookEvent::SessionStart => {
            lgtm::hooks::session_start::run_with_adapter(&mut input, &mut output, &adapter)
        }
        HookEvent::UserPromptSubmit => {
            lgtm::hooks::user_prompt_submit::run_with_adapter(&mut input, &mut output, &adapter)
        }
        HookEvent::BeforeAgentStart => ExitCode::SUCCESS,
        HookEvent::PreToolUse => {
            lgtm::hooks::pre_tool_use::run_with_adapter(&mut input, &mut output, &adapter)
        }
        HookEvent::PermissionRequest => {
            lgtm::hooks::pre_tool_use::run_permission_request(&mut input, &mut output, &adapter)
        }
        HookEvent::SubagentStart => lgtm::hooks::session_start::run_subagent_start_with_adapter(
            &mut input,
            &mut output,
            &adapter,
        ),
        HookEvent::SubagentStop => {
            lgtm::hooks::stop::run_subagent_stop_with_adapter(&mut input, &mut output, &adapter)
        }
        HookEvent::PostToolUse => {
            lgtm::hooks::post_tool_use::run_with_adapter(&mut input, &mut output, &adapter)
        }
        HookEvent::Stop => lgtm::hooks::stop::run_with_adapter(&mut input, &mut output, &adapter),
    }
}

fn init_agent(agent: Option<InitAgentKind>) -> init::InitAgent {
    match agent {
        None => init::InitAgent::ProjectDefault,
        Some(InitAgentKind::Claude) => init::InitAgent::Claude,
        Some(InitAgentKind::Codex) => init::InitAgent::Codex,
        Some(InitAgentKind::Pi) => init::InitAgent::Pi,
        Some(InitAgentKind::Antigravity) => init::InitAgent::Antigravity,
    }
}

fn adapter_event(event: HookEvent) -> lgtm::adapter::HookEvent {
    match event {
        HookEvent::SessionStart => lgtm::adapter::HookEvent::SessionStart,
        HookEvent::UserPromptSubmit => lgtm::adapter::HookEvent::UserPromptSubmit,
        HookEvent::BeforeAgentStart => lgtm::adapter::HookEvent::BeforeAgentStart,
        HookEvent::PreToolUse => lgtm::adapter::HookEvent::PreToolUse,
        HookEvent::PermissionRequest => lgtm::adapter::HookEvent::PermissionRequest,
        HookEvent::SubagentStart => lgtm::adapter::HookEvent::SubagentStart,
        HookEvent::SubagentStop => lgtm::adapter::HookEvent::SubagentStop,
        HookEvent::PostToolUse => lgtm::adapter::HookEvent::PostToolUse,
        HookEvent::Stop => lgtm::adapter::HookEvent::Stop,
    }
}

/// Report whether wrapped tools and repository-relevant language servers are ready.
fn run_doctor() -> ExitCode {
    let pi = lgtm::pi_state::assess(Path::new("."));
    println!(
        "pi: {} scope={} reason={}",
        pi.state.as_str(),
        pi.scope.as_deref().unwrap_or("none"),
        pi.reason
    );
    match lgtm::checks::gitleaks::installed_version() {
        Some(version) => println!("gitleaks: ready ({version})"),
        None => {
            println!("gitleaks: MISSING");
            println!("  Install: https://github.com/gitleaks/gitleaks#installing");
            println!("  macOS: brew install gitleaks");
            println!("  Go: go install github.com/zricethezav/gitleaks/v8@latest");
        }
    }
    if lgtm::checks::gitleaks::repository_config_loads_no_rules(Path::new(".")) {
        println!("  WARNING: .gitleaks.toml loads no detection rules; secret scans are unverified");
        println!("  Fix: {}", lgtm::checks::gitleaks::NO_RULES_REMEDIATION);
    }
    match lgtm::checks::ruff::installed_version() {
        Some(version) => println!("ruff: ready ({version})"),
        None => {
            println!("ruff: MISSING");
            println!("  Install: uv tool install ruff");
            println!("  Alternative: pipx install ruff");
        }
    }
    match lgtm::checks::semgrep::installed_version() {
        Some(version) => println!("semgrep: ready ({version})"),
        None => {
            println!("semgrep: MISSING");
            println!("  Install: uv tool install semgrep");
        }
    }
    print_language_server_recommendations();
    match lgtm::checks::commands::load(Path::new(".")) {
        Ok(settings) if !settings.structured.is_empty() => {
            println!(
                "config V2: ready ({} structured commands)",
                settings.structured.len()
            );
            for command in settings.structured {
                println!(
                    "  {} (cwd={})",
                    command.argv.join(" "),
                    command.cwd.display()
                );
            }
        }
        Ok(_) => println!("config gates: legacy or none detected"),
        Err(reason) => println!("config gates: invalid ({reason})"),
    }
    let environment = lgtm::doctor::ProbeEnvironment::from_process();
    let host = lgtm::doctor::HostSession::from_process();
    for line in lgtm::doctor::tool_health(Path::new("."), &environment, &host) {
        println!("{line}");
    }
    ExitCode::SUCCESS
}

fn print_language_server_recommendations() {
    let workspaces = match lgtm::discovery::discover(Path::new(".")) {
        Ok(workspaces) => workspaces,
        Err(_) => {
            println!(
                "language servers: unavailable (repository discovery failed; no recommendations made)"
            );
            return;
        }
    };
    println!("language servers (advisory; repository-derived):");
    for server in lgtm::doctor::recommendations(&workspaces) {
        let ready = std::env::var_os("PATH")
            .map(|path| {
                let pathext = std::env::var_os("PATHEXT")
                    .unwrap_or_else(|| std::ffi::OsString::from(".COM;.EXE;.BAT;.CMD"));
                lgtm::doctor::probe_status(server.command, &path, cfg!(windows), &pathext)
            })
            .unwrap_or(lgtm::doctor::ProbeStatus::Missing);
        match ready {
            lgtm::doctor::ProbeStatus::Ready => println!("  {}: ready", server.command),
            lgtm::doctor::ProbeStatus::Missing => {
                println!("  {}: MISSING", server.command);
                println!("    Install: {}", server.install);
            }
            lgtm::doctor::ProbeStatus::UnverifiedRustupProxy => {
                println!(
                    "  {}: UNVERIFIED (rustup proxy; component availability not proven)",
                    server.command
                );
                println!("    Install: {}", server.install);
            }
        }
        if let Some(note) = server.note {
            println!("    Note: {note}");
        }
    }
}

/// Emit a stable "not yet implemented" line to stderr for a subcommand.
fn report_unimplemented(subcommand: &str) {
    eprintln!("not yet implemented: {subcommand}");
}

#[cfg(test)]
mod tests {
    use super::*;

    use clap::CommandFactory;
    use clap::error::ErrorKind;

    #[test]
    fn generated_pi_edit_payload_accepts_path_without_user_content() {
        use lgtm::adapter::{HookAdapter, HookEvent, PiAdapter};

        let raw = r#"{"type":"tool_call","toolName":"edit","input":{"path":"secret.txt","__lgtmPolicyInput":"lgtm-pi-policy-input-v1"},"cwd":"/repo","sessionId":"session"}"#;
        let request = PiAdapter
            .parse_request(HookEvent::PreToolUse, raw)
            .expect("generated Pi payload parses");
        let normalized = normalize_pi_payload(raw, &request).expect("path-only payload normalizes");
        assert!(normalized.contains("secret.txt"));
        assert!(!normalized.contains("oldText"));
        assert!(!normalized.contains("newText"));
    }

    #[test]
    fn generated_pi_read_result_accepts_path_without_result_content() {
        use lgtm::adapter::{HookAdapter, HookEvent, PiAdapter};

        let raw = r#"{"type":"tool_result","toolName":"read","input":{"path":"src/app.py","__lgtmPolicyInput":"lgtm-pi-policy-input-v1"},"cwd":"/repo","sessionId":"session"}"#;
        let request = PiAdapter
            .parse_request(HookEvent::PostToolUse, raw)
            .expect("generated Pi read result parses");
        let normalized =
            normalize_pi_payload(raw, &request).expect("path-only read result normalizes");
        assert!(normalized.contains("src/app.py"));
        assert!(!normalized.contains("offset"));
        assert!(!normalized.contains("limit"));
    }

    #[test]
    fn direct_pi_read_payload_without_marker_remains_rejected() {
        use lgtm::adapter::{HookAdapter, HookEvent, PiAdapter};

        let raw = r#"{"type":"tool_result","toolName":"read","input":{"path":"src/app.py"},"cwd":"/repo","sessionId":"session"}"#;
        let request = PiAdapter
            .parse_request(HookEvent::PostToolUse, raw)
            .expect("request shape parses before contract validation");
        assert!(normalize_pi_payload(raw, &request).is_err());
    }

    #[test]
    fn direct_pi_edit_payload_without_edits_remains_rejected() {
        use lgtm::adapter::{HookAdapter, HookEvent, PiAdapter};

        let raw = r#"{"type":"tool_call","toolName":"edit","input":{"path":"secret.txt"},"cwd":"/repo","sessionId":"session"}"#;
        let request = PiAdapter
            .parse_request(HookEvent::PreToolUse, raw)
            .expect("request shape parses before contract validation");
        assert!(normalize_pi_payload(raw, &request).is_err());
    }

    #[test]
    fn version_flag_requests_version_display() {
        let error = Cli::try_parse_from(["lgtm", "--version"])
            .expect_err("--version should short-circuit parsing");
        assert_eq!(error.kind(), ErrorKind::DisplayVersion);
    }

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parses_init_subcommand() {
        let cli = Cli::try_parse_from(["lgtm", "init"]).expect("init should parse");
        assert!(matches!(
            cli.command,
            Command::Init {
                dry_run: false,
                migrate_config: false,
                accept_guesses: false,
                agent: None,
                global: false,
                rules_only: false,
            }
        ));
    }

    #[test]
    fn parses_doctor_subcommand() {
        let cli = Cli::try_parse_from(["lgtm", "doctor"]).expect("doctor should parse");
        assert!(matches!(cli.command, Command::Doctor));
    }

    #[test]
    fn parses_config_subcommands() {
        let cli =
            Cli::try_parse_from(["lgtm", "config", "doctor"]).expect("config doctor should parse");
        assert!(matches!(cli.command, Command::Config { .. }));
    }

    #[test]
    fn parses_report_subcommand() {
        let cli = Cli::try_parse_from(["lgtm", "report"]).expect("report should parse");
        assert!(matches!(cli.command, Command::Report { .. }));
    }

    #[test]
    fn parses_check_filters() {
        let cli = Cli::try_parse_from([
            "lgtm",
            "check",
            "--workspace",
            "backend",
            "--tier",
            "targeted",
        ])
        .expect("check should parse");
        assert!(matches!(
            cli.command,
            Command::Check {
                workspace: Some(_),
                tier: Some(CheckTier::Targeted)
            }
        ));
    }

    #[test]
    fn parses_policy_commands() {
        let list = Cli::try_parse_from(["lgtm", "policy", "list", "--json"])
            .expect("policy list should parse");
        assert!(matches!(
            list.command,
            Command::Policy {
                command: PolicyCommand::List { json: true }
            }
        ));
        let show = Cli::try_parse_from(["lgtm", "policy", "show", "external-call-timeout"])
            .expect("policy show should parse");
        assert!(matches!(
            show.command,
            Command::Policy {
                command: PolicyCommand::Show { ref rule_id, json: false }
            } if rule_id == "external-call-timeout"
        ));
    }

    #[test]
    fn parses_update_options() {
        let cli = Cli::try_parse_from(["lgtm", "update", "--check", "--version", "v1.2.3"])
            .expect("update should parse");
        assert!(matches!(
            cli.command,
            Command::Update {
                check: true,
                version: Some(ref version)
            } if version == "v1.2.3"
        ));
    }

    #[test]
    fn parses_compile_without_validate() {
        let cli = Cli::try_parse_from(["lgtm", "compile"]).expect("compile should parse");
        assert!(matches!(cli.command, Command::Compile { validate: false }));
    }

    #[test]
    fn parses_compile_with_validate_flag() {
        let cli =
            Cli::try_parse_from(["lgtm", "compile", "--validate"]).expect("compile should parse");
        assert!(matches!(cli.command, Command::Compile { validate: true }));
    }

    #[test]
    fn parses_every_hook_event() {
        let cases = [
            ("session-start", HookEvent::SessionStart),
            ("user-prompt-submit", HookEvent::UserPromptSubmit),
            ("before-agent-start", HookEvent::BeforeAgentStart),
            ("pre-tool-use", HookEvent::PreToolUse),
            ("permission-request", HookEvent::PermissionRequest),
            ("subagent-start", HookEvent::SubagentStart),
            ("subagent-stop", HookEvent::SubagentStop),
            ("post-tool-use", HookEvent::PostToolUse),
            ("stop", HookEvent::Stop),
        ];
        for (arg, expected) in cases {
            let cli = Cli::try_parse_from(["lgtm", "hook", arg]).expect("hook event should parse");
            match cli.command {
                Command::Hook { event, .. } => assert_eq!(event, expected),
                other => panic!("expected hook command, got {other:?}"),
            }
        }
    }

    #[test]
    fn parses_explicit_codex_adapter_flag() {
        let cli = Cli::try_parse_from(["lgtm", "hook", "stop", "--adapter", "codex"])
            .expect("Codex adapter flag should parse");
        assert!(matches!(
            cli.command,
            Command::Hook {
                event: HookEvent::Stop,
                adapter: AgentKind::Codex
            }
        ));
    }

    #[test]
    fn parses_codex_init_agent_flag() {
        let cli = Cli::try_parse_from(["lgtm", "init", "--agent", "codex"])
            .expect("Codex init agent should parse");
        assert!(matches!(
            cli.command,
            Command::Init {
                agent: Some(InitAgentKind::Codex),
                ..
            }
        ));
    }

    #[test]
    fn omitted_agent_selects_the_project_default_and_antigravity_has_no_hook_adapter() {
        for (arguments, expected) in [
            (vec!["lgtm", "init"], init::InitAgent::ProjectDefault),
            (
                vec!["lgtm", "init", "--agent", "antigravity"],
                init::InitAgent::Antigravity,
            ),
        ] {
            let cli = Cli::try_parse_from(arguments).expect("init should parse");
            let Command::Init { agent, .. } = cli.command else {
                panic!("expected init");
            };
            assert_eq!(init_agent(agent), expected);
        }
        for rejected in [
            vec!["lgtm", "init", "--agent", "default"],
            vec!["lgtm", "init", "--agent", "all"],
            vec!["lgtm", "hook", "stop", "--adapter", "antigravity"],
        ] {
            assert!(Cli::try_parse_from(&rejected).is_err(), "{rejected:?}");
        }
    }

    #[test]
    fn parses_global_init_short_flag() {
        let cli = Cli::try_parse_from(["lgtm", "init", "-g"]).expect("global init should parse");
        assert!(matches!(
            cli.command,
            Command::Init {
                global: true,
                agent: None,
                ..
            }
        ));
    }

    #[test]
    fn parses_pi_for_init_and_hook_adapter() {
        let init = Cli::try_parse_from(["lgtm", "init", "--agent", "pi"])
            .expect("Pi init agent should parse");
        assert!(matches!(
            init.command,
            Command::Init {
                agent: Some(InitAgentKind::Pi),
                ..
            }
        ));

        let hook = Cli::try_parse_from(["lgtm", "hook", "stop", "--adapter", "pi"])
            .expect("Pi hook adapter should parse in M23.3");
        assert!(matches!(
            hook.command,
            Command::Hook {
                adapter: AgentKind::Pi,
                ..
            }
        ));
    }

    #[test]
    fn rejects_unknown_hook_event() {
        let result = Cli::try_parse_from(["lgtm", "hook", "not-a-real-event"]);
        assert!(result.is_err(), "unknown hook event must be rejected");
    }

    #[test]
    fn compile_exit_code_is_success_when_validation_ok() {
        let mut sink = Vec::new();
        let code = compile_exit_code(Ok(Vec::new()), &mut sink);
        assert_eq!(
            format!("{code:?}"),
            format!("{:?}", ExitCode::SUCCESS),
            "a successful validation must exit with success"
        );
    }

    #[test]
    fn compile_exit_code_is_failure_when_validation_fails() {
        let failure = compile::CompileError::Write(io::Error::other("write failed"));
        let mut sink = Vec::new();
        let code = compile_exit_code(Err(failure), &mut sink);
        assert_eq!(
            format!("{code:?}"),
            format!("{:?}", ExitCode::FAILURE),
            "a failing validation must exit with failure"
        );
    }
}
