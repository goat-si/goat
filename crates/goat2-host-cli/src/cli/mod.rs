//! Thin local `goat2` CLI for controlling a running `goat2-host` over its verified WebSocket API.
//!
//! Exit codes:
//! - [`EXIT_OK`] (`0`): read or mutation applied.
//! - [`EXIT_ERROR`] (`1`): error, refusal, usage failure, or host unavailable.
//! - [`EXIT_NEEDS_APPROVAL`] (`2`): host requires human approval before continuing.

pub mod args;
pub mod browser_cmd;
pub mod client;
pub mod computer_use_cmd;
pub mod domains;
mod entry;
pub mod host_cmd;
pub mod output;
pub mod service_cmd;
pub mod slot;
pub mod uninstall_cmd;
pub mod update_cmd;

pub use entry::{CLI_STACK_BYTES, run_main};

#[cfg(test)]
mod tests;

/// Read or mutation succeeded.
pub const EXIT_OK: i32 = 0;
/// Error, refusal, usage failure, or host not running.
pub const EXIT_ERROR: i32 = 1;
/// Action requires human approval.
pub const EXIT_NEEDS_APPROVAL: i32 = 2;

/// Runs the `goat2-host` subcommands that need no host and returns their exit code.
pub fn try_run_host_subcommand(args: &[String]) -> Option<i32> {
    let (name, rest) = args.split_first()?;
    match name.as_str() {
        uninstall_cmd::HOST_SUBCOMMAND => Some(uninstall_cmd::run_in_host(rest)),
        browser_cmd::HOST_SUBCOMMAND => Some(browser_cmd::run_in_host(rest)),
        "chrome-bridge" => Some(goat2_host_screen::chrome_bridge::installer::run_cli(rest)),
        _ => None,
    }
}

/// Structured outcome of a CLI invocation.
#[derive(Debug, Clone, PartialEq)]
pub enum CliOutcome {
    /// Command succeeded with a structured, redacted payload.
    Applied(serde_json::Value),
    /// Command paused for human approval.
    NeedsApproval {
        handoff_id: Option<String>,
        message: String,
        details: Option<serde_json::Value>,
    },
    /// Command paused non-destructively for a person to finish (e.g. sign-in handoff).
    NeedsPerson(serde_json::Value),
    /// Command ran a local subprocess that exited non-zero or timed out, carrying its structured
    /// payload and propagated process exit code.
    Exited {
        exit_code: i32,
        payload: serde_json::Value,
    },
    /// Command was refused or failed.
    Error { code: String, message: String },
}

impl CliOutcome {
    /// Maps this outcome to the CLI process exit code (`0`, `1`, `2`, or a child exit code).
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Applied(_) => EXIT_OK,
            Self::NeedsApproval { .. } | Self::NeedsPerson(_) => EXIT_NEEDS_APPROVAL,
            Self::Exited { exit_code, .. } => *exit_code,
            Self::Error { .. } => EXIT_ERROR,
        }
    }

    /// Convenience constructor for [`Self::Error`].
    pub fn error(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Error {
            code: code.into(),
            message: message.into(),
        }
    }
}

/// Rendered stdout, stderr, and exit code for one CLI run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliOutput {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}

/// Runs the CLI using `std::env::args()` (skipping argv[0]).
pub async fn run_from_env() -> CliOutput {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    run_args(argv).await
}

/// Parses and executes a CLI invocation from the provided arguments (without argv[0]).
pub async fn run_args(argv: Vec<String>) -> CliOutput {
    let parsed = match args::parse(argv) {
        Ok(parsed) => parsed,
        Err(err) => {
            if err.exit_code == Some(domains::repl_cmd::EXIT_REPL_USAGE_OR_HOST) {
                return domains::repl_cmd::format_parse_error(&err.code, &err.message, err.json);
            }
            let outcome = CliOutcome::error(err.code, err.message);
            return output::format_outcome(&outcome, None, err.json);
        }
    };

    if matches!(parsed.command, args::CliCommand::Help) {
        return CliOutput {
            stdout: args::HELP_TEXT.to_owned(),
            stderr: String::new(),
            exit_code: EXIT_OK,
        };
    }

    if let args::CliCommand::Provider(args::ProviderCommand::Help { topic }) = &parsed.command {
        return CliOutput {
            stdout: args::provider_help(topic.as_deref()),
            stderr: String::new(),
            exit_code: EXIT_OK,
        };
    }

    if matches!(parsed.command, args::CliCommand::Version) {
        let version = goat2_host_kit::build_info::version();
        let stdout = if parsed.json {
            serde_json::json!({ "version": version }).to_string()
        } else {
            format!("goat2 {version}")
        };
        return CliOutput {
            stdout,
            stderr: String::new(),
            exit_code: EXIT_OK,
        };
    }

    if matches!(
        parsed.command,
        args::CliCommand::Repl(args::ReplCommand::Guide)
    ) {
        return domains::repl_cmd::execute_guide(parsed.json);
    }

    if let args::CliCommand::Schema(schema_args) = &parsed.command {
        return domains::schema_cmd::execute_output(schema_args, parsed.json);
    }

    let data_dir = match crate::config::resolve_data_dir(parsed.data_dir) {
        Ok(dir) => dir,
        Err(err) => {
            let outcome = CliOutcome::error("invalid_data_dir", client::scrub_text(&err, &[]));
            return output::format_outcome(&outcome, Some(&parsed.command), parsed.json);
        }
    };

    if let args::CliCommand::UsageReceipt(receipt_cmd) = &parsed.command {
        return domains::receipt_cmd::execute_output(&data_dir, receipt_cmd, parsed.json).await;
    }

    if let args::CliCommand::Auth(auth_cmd) = &parsed.command {
        return domains::auth_cmd::execute_output(&data_dir, auth_cmd, parsed.json);
    }

    if let args::CliCommand::Repl(repl_cmd) = &parsed.command {
        return domains::repl_cmd::execute_output(&data_dir, repl_cmd, parsed.json).await;
    }

    if let args::CliCommand::ThreadWait(wait_args) = &parsed.command {
        return domains::wait_cmd::execute_output(&data_dir, wait_args, parsed.json).await;
    }

    if let args::CliCommand::ThreadDeleteFinished(cleanup) = &parsed.command {
        return domains::thread_cleanup_cmd::execute_output(&data_dir, cleanup, parsed.json).await;
    }

    if let args::CliCommand::ThreadTeleport(teleport) = &parsed.command {
        return domains::teleport_cmd::execute_teleport_output(&data_dir, teleport, parsed.json)
            .await;
    }

    if let args::CliCommand::ThreadMove(mv) = &parsed.command {
        return domains::teleport_cmd::execute_move_output(&data_dir, mv, parsed.json).await;
    }

    if let args::CliCommand::Board(board_cmd) = &parsed.command {
        return domains::board_cmd::execute_output(&data_dir, board_cmd, parsed.json).await;
    }

    if let args::CliCommand::Cloud(cloud_cmd) = &parsed.command {
        return domains::cloud_cmd::execute_output(&data_dir, cloud_cmd, parsed.json).await;
    }

    if let args::CliCommand::Uninstall(uninstall) = &parsed.command {
        return uninstall_cmd::execute_output(&data_dir, uninstall, parsed.json).await;
    }

    let outcome = match &parsed.command {
        args::CliCommand::SlotRun(slot_args) => slot::execute(&data_dir, slot_args).await,
        args::CliCommand::Storage(storage_cmd) => {
            domains::storage_cmd::execute(&data_dir, storage_cmd).await
        }
        args::CliCommand::Stats(stats_cmd) => {
            domains::stats_cmd::execute(&data_dir, stats_cmd).await
        }
        args::CliCommand::ServiceInstall { .. }
        | args::CliCommand::ServiceUninstall { .. }
        | args::CliCommand::ServiceStatus { .. } => {
            service_cmd::execute(&data_dir, &parsed.command).await
        }
        args::CliCommand::HostRestart { force } => {
            host_cmd::execute_restart(&data_dir, *force).await
        }
        args::CliCommand::UpdateCheck { .. } | args::CliCommand::UpdateApply { .. } => {
            update_cmd::execute(&data_dir, &parsed.command).await
        }
        args::CliCommand::ComputerUseInstallDriver => {
            computer_use_cmd::execute_install_driver(&data_dir).await
        }
        args::CliCommand::ComputerUseSnapshot {
            pid,
            window_id,
            app,
            since,
            compact,
            read_only,
        } => {
            computer_use_cmd::execute_snapshot(
                &data_dir,
                *pid,
                *window_id,
                app.as_deref(),
                since.as_deref(),
                *compact,
                *read_only,
            )
            .await
        }
        args::CliCommand::Provider(cmd) => {
            Box::pin(domains::provider_cmd::execute(&data_dir, cmd, parsed.json)).await
        }
        args::CliCommand::Ssh(cmd @ args::SshCommand::Add { .. }) => {
            use std::io::IsTerminal as _;
            let mut terminal = domains::ssh_cmd::TerminalPrompt;
            let interactive =
                !parsed.json && std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
            let prompt: Option<&mut dyn domains::ssh_cmd::TrustPrompt> =
                interactive.then_some(&mut terminal as _);
            domains::ssh_cmd::execute_add(&data_dir, cmd, prompt).await
        }
        args::CliCommand::Connect(crate::connect::ConnectCommand::JoinQr) => {
            use std::io::IsTerminal as _;
            // The approval code goes to a person at a terminal only: the trust prompt's rule above, and never a GOAT
            // thread's shell (its output is stored in the thread).
            let mut stderr = std::io::stderr();
            let interactive = crate::connect::person_at_terminal(
                parsed.json,
                std::io::stdin().is_terminal(),
                stderr.is_terminal(),
                |name: &str| std::env::var_os(name),
            );
            let terminal: Option<&mut (dyn std::io::Write + Send)> =
                interactive.then_some(&mut stderr as _);
            crate::connect::execute_join_qr(&data_dir, terminal).await
        }
        args::CliCommand::Connect(crate::connect::ConnectCommand::Invite {
            ttl_secs,
            phone: true,
            wait: true,
        }) => {
            use std::io::IsTerminal as _;
            let interactive = crate::connect::person_at_terminal(
                parsed.json,
                std::io::stdin().is_terminal(),
                std::io::stderr().is_terminal(),
                |name: &str| std::env::var_os(name),
            );
            if !interactive {
                CliOutcome::error(
                    "interactive_terminal_required",
                    "goat2 connect invite --phone --wait requires an interactive terminal (run without --json in your own terminal, never in a pipe or a GOAT agent's shell)",
                )
            } else {
                crate::connect::execute_phone_invite_wait(&data_dir, *ttl_secs).await
            }
        }
        args::CliCommand::Connect(crate::connect::ConnectCommand::Phone(phone_cmd)) => {
            use std::io::IsTerminal as _;
            let interactive = crate::connect::person_at_terminal(
                parsed.json,
                std::io::stdin().is_terminal(),
                std::io::stderr().is_terminal(),
                |name: &str| std::env::var_os(name),
            );
            crate::connect::execute_phone_command(&data_dir, phone_cmd, interactive).await
        }
        _ => client::execute(&data_dir, &parsed.command).await,
    };
    output::format_outcome(&outcome, Some(&parsed.command), parsed.json)
}
