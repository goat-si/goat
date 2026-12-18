//! The OS service of `up`, `down` and `leave` (Phase 4a-1, docs/design/devlog/2026-12-19-pen-host-rust-phase4a-1-service-and-labs.md):
//! a systemd user unit, a launchd job or a Windows logon task that runs `goat2-pen-rust up --foreground --service`
//! (`up --supervise` for the task), as Go's pen/internal/cli/service.go and service_task.go install them, under the same
//! names (one service per node home, so Go and Rust never run one each on the same home).
//!
//! The opt-in (blueprint D6 for Phase 4): goat2-pen-rust installs a service, or replaces one that starts anything but
//! this channel's goat2-pen-rust (a Go service), only with `GOAT_PEN_IMPL=rust`, the switch the host reads too. It
//! never stops or removes a service it does not own, and never starts a node beside a Go service. A service it owns is
//! managed as Go manages its own (`up` restarts it, `down` stops it, `leave` removes it). Rollback to Go:
//! `goat2-pen-rust yield` (the daemon exits 0, so no service manager restarts it), then Go's `goat2-pen up`, which
//! writes its own definition over this one; a default-path host does the same through its service refresh.
//!
//! Every effect goes through [Sys], so the tests drive the systemd, launchd and task paths with a fake system on any OS.

mod manager;
mod spawn;
mod system;
mod task;
mod templates;
mod win;

#[cfg(test)]
mod fake;
#[cfg(test)]
mod task_tests;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;

pub(super) use manager::{remove_service, start_note, start_service, stop_service};
pub(super) use spawn::{spawn_detached, start_detached};
pub(super) use system::System;
pub(super) use task::{
    note_refused, run_supervised, start_request_of, task_turn, task_turn_applies,
};
pub(super) use templates::Owner;

/// The variable that opts this host into the Rust implementation (blueprint D1), read here as the opt-in for
/// installing or replacing an OS service.
pub(super) const PEN_IMPL_ENV: &str = "GOAT_PEN_IMPL";

/// `readyTimeout`: how long `up` waits for a started daemon or service to answer.
pub(super) const READY_TIMEOUT: Duration = Duration::from_secs(20);
/// `probeTimeout`.
pub(super) const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
/// `commandTimeout`: a service manager command that has not ended by then is ended.
pub(super) const COMMAND_TIMEOUT: Duration = Duration::from_secs(15);
/// `downWait`.
pub(super) const DOWN_WAIT: Duration = Duration::from_secs(10);

/// What a probe of the node's control socket found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Answer {
    /// A Rust daemon passed the implementation check (its pid from the compact status).
    Rust(i64),
    /// A Go daemon answered: goat2-pen-rust drives none (the text names it).
    Go(String),
    /// Nothing listens.
    None,
    /// Something answered but did not pass the check: a start beside it is refused, a wait goes on.
    Unverified(String),
}

/// The operating system whose service manager applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Os {
    Linux,
    Darwin,
    Windows,
    Other,
}

impl Os {
    pub(super) fn this() -> Os {
        if cfg!(target_os = "linux") {
            Os::Linux
        } else if cfg!(target_os = "macos") {
            Os::Darwin
        } else if cfg!(windows) {
            Os::Windows
        } else {
            Os::Other
        }
    }
}

/// The service a node runs under (`serviceMode`, `installedService`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    None,
    Systemd,
    Launchd,
    Task,
}

impl Mode {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Mode::None => "none",
            Mode::Systemd => "systemd",
            Mode::Launchd => "launchd",
            Mode::Task => "task",
        }
    }
}

/// Everything the service code asks of the machine.
pub(super) trait Sys {
    fn os(&self) -> Os;
    /// The user's home folder (where LaunchAgents and the systemd user folder live).
    fn user_home(&self) -> Option<PathBuf>;
    fn env(&self, name: &str) -> Option<String>;
    /// This executable, links resolved (`exePath`).
    fn exe(&self) -> Result<PathBuf, String>;
    /// The numeric user id (`id -u`), for launchd's gui domain and loginctl.
    fn uid(&self) -> Result<String, String>;
    /// The signed-in Windows account, MACHINE\name or DOMAIN\name.
    fn account(&self) -> Result<String, String>;
    /// A service manager command, ended after [COMMAND_TIMEOUT]; its failure carries its output.
    fn run(&self, name: &str, args: &[&str]) -> Result<(), String>;
    /// A command whose standard output is read.
    fn output(&self, name: &str, args: &[&str]) -> Result<String, String>;
    /// Whether systemctl --user or launchctl answers here.
    fn manager_found(&self, mode: Mode) -> bool;
    /// The implementation check on the node's control socket.
    fn probe(&self, home: &Home) -> Answer;
    /// One request on a checked connection and its answer.
    fn call(
        &self,
        home: &Home,
        req: &serde_json::Value,
        within: Duration,
    ) -> Result<serde_json::Value, String>;
    fn now(&self) -> Instant;
    fn pause(&self, d: Duration);
    /// Whether process `pid` ended within `d`.
    fn wait_exit(&self, pid: i64, d: Duration) -> bool;
    /// 8 random bytes in hex (a start request id).
    fn random_id(&self) -> Result<String, String>;
}

/// `serviceOptedOut`: `--no-service`, `<PREFIX>SERVICE=none`, or a non-default state folder (scratch and test homes never
/// get a service, so they cannot replace the real one).
pub(super) fn opted_out(sys: &dyn Sys, ch: ChannelTag, no_service: bool) -> bool {
    no_service
        || sys
            .env(&goat2_pen_store::dirs::env_name(ch, "SERVICE"))
            .as_deref()
            == Some("none")
        || sys
            .env(&goat2_pen_store::dirs::env_name(ch, "HOME"))
            .is_some_and(|h| !h.is_empty())
}

/// `serviceMode`: systemd --user, launchd, a Windows logon task, or none (a detached daemon).
pub(super) fn service_mode(sys: &dyn Sys, ch: ChannelTag, no_service: bool) -> Mode {
    if opted_out(sys, ch, no_service) {
        return Mode::None;
    }
    match sys.os() {
        Os::Linux if sys.manager_found(Mode::Systemd) => Mode::Systemd,
        Os::Darwin if sys.manager_found(Mode::Launchd) => Mode::Launchd,
        Os::Windows => Mode::Task,
        _ => Mode::None,
    }
}

/// Whether this process carries the opt-in: `GOAT_PEN_IMPL=rust` exactly (the host switch's value).
pub(super) fn opted_in(sys: &dyn Sys) -> bool {
    sys.env(PEN_IMPL_ENV).as_deref() == Some("rust")
}

/// An installed service definition and whose it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Installed {
    pub mode: Mode,
    pub owner: Owner,
    /// The program it starts, when it could be read.
    pub program: Option<String>,
    /// The launchd label, the systemd unit or the task name.
    pub name: String,
}

pub(super) fn unit_path(user_home: &Path, ch: ChannelTag) -> PathBuf {
    user_home
        .join(".config")
        .join("systemd")
        .join("user")
        .join(templates::systemd_unit(ch))
}

pub(super) fn plist_path(user_home: &Path, ch: ChannelTag) -> PathBuf {
    user_home
        .join("Library")
        .join("LaunchAgents")
        .join(format!("{}.plist", templates::launchd_label(ch)))
}

/// `installedService`, with the program it starts, for the node in `home_dir`: none for a folder other than the
/// channel's default one under this user's home (the only one a service runs). Go looks at `GOAT2_PEN_HOME` being set
/// instead; the folder itself is checked here, so a variable that names the default folder still finds its service.
pub(super) fn installed(sys: &dyn Sys, ch: ChannelTag, home_dir: &Path) -> Option<Installed> {
    let user = sys.user_home()?;
    let default = goat2_pen_store::dirs::default_dir_in(ch, &user);
    if !goat2_pen_store::dirs::same_path(home_dir, &default) {
        return None;
    }
    let found = |mode: Mode, program: Option<String>, name: String| Installed {
        mode,
        owner: templates::owner_of(ch, program.as_deref()),
        program,
        name,
    };
    match sys.os() {
        Os::Windows => {
            let name = templates::task_name(ch, &sys.account().ok()?);
            let xml = sys
                .output("schtasks", &["/Query", "/TN", &name, "/XML"])
                .ok()?;
            Some(found(Mode::Task, templates::task_program(&xml), name))
        }
        Os::Linux => {
            let text = std::fs::read_to_string(unit_path(&user, ch)).ok()?;
            let program = templates::unit_program(&text, &user);
            Some(found(
                Mode::Systemd,
                program,
                templates::systemd_unit(ch).into(),
            ))
        }
        Os::Darwin => {
            let text = std::fs::read_to_string(plist_path(&user, ch)).ok()?;
            let program = templates::plist_program(&text);
            Some(found(
                Mode::Launchd,
                program,
                templates::launchd_label(ch).into(),
            ))
        }
        Os::Other => None,
    }
}

/// What `up` may do about services before it changes anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Guard {
    Proceed,
    /// Refused with this exit code and text (`pen: <text>` on stderr).
    Refuse(i32, String),
}

/// The opt-in rules for an `up` that would start the node in the background in `mode`, with `installed` on this machine.
pub(super) fn up_guard(mode: Mode, installed: Option<&Installed>, opted_in: bool) -> Guard {
    match installed {
        Some(svc) if svc.owner == Owner::Go => {
            let program = svc
                .program
                .as_deref()
                .unwrap_or("a program this build cannot read");
            let what = format!(
                "the installed {} service {} starts {} (not goat2-pen-rust)",
                svc.mode.as_str(),
                svc.name,
                crate::pq_flag::quote(program)
            );
            if !opted_in {
                Guard::Refuse(
                    1,
                    format!(
                        "{what}; goat2-pen-rust leaves it as it is. To switch this node to goat2-pen-rust, stop it (goat2-pen down) and run {PEN_IMPL_ENV}=rust goat2-pen-rust up, which replaces it"
                    ),
                )
            } else if mode == Mode::None {
                Guard::Refuse(
                    1,
                    format!(
                        "{what} and would start it on this node again; run {PEN_IMPL_ENV}=rust goat2-pen-rust up without --no-service to replace it"
                    ),
                )
            } else {
                Guard::Proceed
            }
        }
        // goat2-pen-rust's own service, or none with no service wanted: nothing of another implementation changes
        Some(_) => Guard::Proceed,
        None if mode == Mode::None || opted_in => Guard::Proceed,
        None => Guard::Refuse(
            2,
            format!(
                "goat2-pen-rust installs an OS service ({}) only when this node is opted in to the Rust implementation: run {PEN_IMPL_ENV}=rust goat2-pen-rust up, or goat2-pen-rust up --no-service for a node without one",
                mode.as_str()
            ),
        ),
    }
}

/// The installed service this implementation may stop or remove (`down`, `leave`): only its own.
pub(super) fn own_service(sys: &dyn Sys, home: &Home) -> Option<Installed> {
    installed(sys, home.channel(), home.dir()).filter(|s| s.owner == Owner::Rust)
}
