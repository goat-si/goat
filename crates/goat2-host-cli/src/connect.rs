//! Local host attachment, Pen mesh control, and owner account connectivity (`goat2 connect`).
//!
//! Host credentials in `host.json` and invite/join tokens are never included in reports or errors.
//!
//! A host counts as attachable only when it is proven to be this data dir's host: `host.json` and
//! `/health` name the same non-empty instance, the same pid and the requested data dir (the
//! desktop's `hostAttach.ts` rule; an empty legacy instance proves nothing).
//!
//! The command dispatch lives here; each topic is a submodule and every public item keeps its
//! `connect::<name>` path through the re-exports below.

mod account;
mod join_qr;
mod login;
mod logout;
mod mesh;
mod pen_control;
pub(crate) mod phone;
mod status;
mod validate;

use std::fmt;
use std::path::Path;

use goat2_contracts::AccountProvider;

pub use self::account::{
    clear_local_account_state, load_local_account_state, save_local_account_state,
};
pub(crate) use self::join_qr::person_at_terminal;
use self::login::{execute_login, execute_redeem};
use self::logout::{execute_logout, execute_unbind};
use self::mesh::{
    execute_invite, execute_join, execute_leave, execute_phone_invite, execute_revoke,
};
pub use self::pen_control::{
    PenControlError, PenControlTransport, UnixPenControlTransport, timeout_for_op,
    timeout_for_request,
};
pub use self::phone::{
    execute_phone_command, execute_phone_invite_wait, normalize_verify_code,
    validate_phone_request_id,
};
use self::status::execute_status;
pub use self::status::report;
pub use self::validate::{validate_join_token, validate_login_url, validate_target_id};
use crate::cli::CliOutcome;

/// Default invite lifetime in seconds (10 minutes).
pub const DEFAULT_INVITE_TTL_SECS: u64 = 600;

/// Minimum allowed invite TTL in seconds (1 minute).
pub const MIN_INVITE_TTL_SECS: u64 = 60;

/// Maximum allowed invite TTL in seconds (24 hours).
pub const MAX_INVITE_TTL_SECS: u64 = 86_400;

/// Mandatory single-line credential-rotation warning appended to `ConnectRevokeResult::message`
/// when `--compromised` is set.
pub(crate) const COMPROMISED_ROTATION_WARNING: &str = "ACTION REQUIRED: Rotate SSH keys, provider API tokens/secrets, webhook signing secrets, and re-issue guest share links or credentials exposed to this node; review linked account sessions.";

/// Subcommands for `goat2 connect phone` (alias `phones`).
#[derive(Clone, PartialEq, Eq)]
pub enum ConnectPhoneCommand {
    List,
    Pending,
    Approve {
        request_id: String,
        verify_code: Option<String>,
    },
    Deny {
        request_id: String,
    },
}

impl fmt::Debug for ConnectPhoneCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::List => f.write_str("List"),
            Self::Pending => f.write_str("Pending"),
            Self::Approve {
                request_id,
                verify_code,
            } => f
                .debug_struct("Approve")
                .field("request_id", request_id)
                .field("verify_code", &verify_code.as_ref().map(|_| "<redacted>"))
                .finish(),
            Self::Deny { request_id } => f
                .debug_struct("Deny")
                .field("request_id", request_id)
                .finish(),
        }
    }
}

/// Parsed `goat2 connect` subcommand.
#[derive(Clone, PartialEq, Eq)]
pub enum ConnectCommand {
    Status,
    Invite {
        ttl_secs: u64,
        phone: bool,
        wait: bool,
    },
    Phone(ConnectPhoneCommand),
    Join {
        token: String,
        name: Option<String>,
    },
    Login {
        provider: AccountProvider,
        login_url: Option<String>,
        wait: bool,
    },
    Logout {
        delete_account: bool,
        confirm_delete: bool,
    },
    Unbind,
    Leave {
        force: bool,
    },
    Revoke {
        target_id: String,
        compromised: bool,
    },
    Redeem {
        code: String,
        login_url: Option<String>,
    },
    /// A machine waiting for approval to join the mesh shows the approval QR and code on its terminal.
    JoinQr,
}

impl fmt::Debug for ConnectCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Status => f.write_str("Status"),
            Self::Invite {
                ttl_secs,
                phone,
                wait,
            } => f
                .debug_struct("Invite")
                .field("ttl_secs", ttl_secs)
                .field("phone", phone)
                .field("wait", wait)
                .finish(),
            Self::Phone(cmd) => f.debug_tuple("Phone").field(cmd).finish(),
            Self::Join { name, .. } => f
                .debug_struct("Join")
                .field("token", &"<redacted>")
                .field("name", name)
                .finish(),
            Self::Login {
                provider,
                login_url,
                wait,
            } => f
                .debug_struct("Login")
                .field("provider", provider)
                .field("login_url", login_url)
                .field("wait", wait)
                .finish(),
            Self::Logout {
                delete_account,
                confirm_delete,
            } => f
                .debug_struct("Logout")
                .field("delete_account", delete_account)
                .field("confirm_delete", confirm_delete)
                .finish(),
            Self::Unbind => f.write_str("Unbind"),
            Self::Leave { force } => f.debug_struct("Leave").field("force", force).finish(),
            Self::Revoke {
                target_id,
                compromised,
            } => f
                .debug_struct("Revoke")
                .field("target_id", target_id)
                .field("compromised", compromised)
                .finish(),
            Self::Redeem { login_url, .. } => f
                .debug_struct("Redeem")
                .field("code", &"<redacted>")
                .field("login_url", login_url)
                .finish(),
            Self::JoinQr => f.write_str("JoinQr"),
        }
    }
}

/// Executes one `goat2 connect` subcommand using the real local Pen control socket.
pub async fn execute(data_dir: &Path, command: &ConnectCommand) -> CliOutcome {
    let transport = UnixPenControlTransport::new(data_dir);
    execute_with_transport(data_dir, command, &transport).await
}

/// Runs `goat2 connect join-qr` with the person's terminal: the one place the approval code is written. Without one
/// (`--json`, a pipe, no terminal) nothing is refreshed or shown.
pub async fn execute_join_qr(
    data_dir: &Path,
    terminal: Option<&mut (dyn std::io::Write + Send)>,
) -> CliOutcome {
    let transport = UnixPenControlTransport::new(data_dir);
    join_qr::execute_join_qr(&transport, terminal, &now_ms).await
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Executes one `goat2 connect` subcommand against an injectable [`PenControlTransport`].
pub async fn execute_with_transport(
    data_dir: &Path,
    command: &ConnectCommand,
    transport: &dyn PenControlTransport,
) -> CliOutcome {
    match command {
        ConnectCommand::Status => execute_status(data_dir, transport).await,
        ConnectCommand::Invite {
            ttl_secs,
            phone,
            wait,
        } => {
            if *phone && *wait {
                CliOutcome::error(
                    "interactive_terminal_required",
                    "goat2 connect invite --phone --wait requires an interactive terminal (run without --json in your own terminal, or use `goat2 connect invite --phone` + `goat2 connect phone pending`)",
                )
            } else if *phone {
                execute_phone_invite(data_dir, *ttl_secs).await
            } else {
                execute_invite(*ttl_secs, transport).await
            }
        }
        ConnectCommand::Phone(phone_cmd) => execute_phone_command(data_dir, phone_cmd, false).await,
        ConnectCommand::Join { token, name } => {
            execute_join(token, name.as_deref(), transport).await
        }
        ConnectCommand::Login {
            provider,
            login_url,
            wait,
        } => execute_login(data_dir, *provider, login_url.as_deref(), *wait, transport).await,
        ConnectCommand::Logout {
            delete_account,
            confirm_delete,
        } => execute_logout(data_dir, *delete_account, *confirm_delete, transport).await,
        ConnectCommand::Unbind => execute_unbind(data_dir, transport).await,
        ConnectCommand::Leave { force } => execute_leave(data_dir, *force, transport).await,
        ConnectCommand::Revoke {
            target_id,
            compromised,
        } => Box::pin(execute_revoke(data_dir, target_id, *compromised, transport)).await,
        ConnectCommand::Redeem { code, login_url } => {
            execute_redeem(data_dir, code, login_url.as_deref(), transport).await
        }
        // No terminal here: the code is shown only through [execute_join_qr].
        ConnectCommand::JoinQr => join_qr::execute_join_qr(transport, None, &now_ms).await,
    }
}

#[cfg(test)]
mod tests;
