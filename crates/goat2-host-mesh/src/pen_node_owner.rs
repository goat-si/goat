//! Phase 4a-1 (docs/design/devlog/2026-12-19-pen-host-rust-phase4a-1-service-and-labs.md), the host side:
//!
//! - The Labs setting: [init_from_settings] fixes this host process's Pen implementation from `GOAT_PEN_IMPL` (it always
//!   wins) and `HostSettings.penImpl`, once at start, before anything reads the selection; [impl_status] is what
//!   `host_status.penImpl` reports.
//! - Whose Pen service is installed ([installed_service]): goat2-pen-rust installs one now (behind the same opt-in), so
//!   the program a service starts decides between Go's and Rust's. With `rust` selected only a Go service is the
//!   mismatch of row 6; a Rust service is waited for. On the default path a Rust service is the one thing that would
//!   keep starting Rust after a rollback, so [back_to_go] points it at the bundled goat2-pen (the existing refresh).

use std::path::{Path, PathBuf};

use goat2_contracts::{PenImplChoice, PenImplStatus};

use super::*;

/// Fixes this host process's Pen implementation from `GOAT_PEN_IMPL` and the Labs setting in `<data_dir>/settings.json`
/// (a file this build cannot read counts as Go, its defaults). Called once by the host's start before anything reads
/// the selection; one read before it keeps the selection it made, and the setting applies at the next start.
pub fn init_from_settings(data_dir: &Path) {
    let setting = setting_in(data_dir);
    note_init(setting, goat2_mesh::pen::init_impl_selection(Some(setting)));
}

/// The Labs choice stored in `<data_dir>/settings.json`: Go when it is absent, and when the file is missing or cannot be
/// read (its defaults).
pub fn setting_in(data_dir: &Path) -> PenImplChoice {
    goat2_host_kit::settings::SettingsStore::open(data_dir)
        .get()
        .pen_impl
}

fn note_init(
    setting: PenImplChoice,
    init: Result<&'static goat2_mesh::pen::ResolvedImpl, &'static goat2_mesh::pen::ResolvedImpl>,
) {
    match init {
        Ok(r) => tracing::info!(
            target: "goat2_host::pen_impl",
            implementation = r.selection.requested.as_str(),
            source = ?r.source,
            setting = setting.as_str(),
            "pen implementation"
        ),
        Err(r) => tracing::warn!(
            target: "goat2_host::pen_impl",
            implementation = r.selection.requested.as_str(),
            setting = setting.as_str(),
            "the pen implementation was read before the Labs setting; the setting applies at the next start"
        ),
    }
}

/// `host_status.penImpl`: what this process runs and why.
pub fn impl_status() -> PenImplStatus {
    goat2_mesh::pen::impl_resolution().status()
}

/// This channel's Rust executable name, without .exe.
fn rust_binary(channel: PenChannel) -> &'static str {
    match channel {
        PenChannel::Release => "goat2-pen-rust",
        PenChannel::Dev => "goat2-dev-pen-rust",
    }
}

/// Whether `program` (a path as a service names it, Windows separators too) is this channel's goat2-pen-rust.
pub fn starts_rust(channel: PenChannel, program: &str) -> bool {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let stem = name
        .len()
        .checked_sub(4)
        .filter(|&i| name.is_char_boundary(i) && name[i..].eq_ignore_ascii_case(".exe"))
        .map_or(name, |i| &name[..i]);
    stem.eq_ignore_ascii_case(rust_binary(channel))
}

/// XML character data read back (the entities goat2-pen writes: Go's xml.EscapeText).
fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&#34;", "\"")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// The text of the first `<tag>…</tag>` after `from`.
fn element(xml: &str, from: usize, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let start = from + xml.get(from..)?.find(&open)? + open.len();
    let end = start + xml[start..].find(&format!("</{tag}>"))?;
    Some(xml_unescape(&xml[start..end]))
}

/// The program a service definition starts: the plist's first ProgramArguments string or the unit's ExecStart word.
pub fn file_program(file: &ServiceFile, home: &Path) -> Option<String> {
    let text = std::fs::read_to_string(&file.path).ok()?;
    match file.manager {
        Manager::Launchd => {
            let key = text.find("<key>ProgramArguments</key>")?;
            let array = key + text[key..].find("<array>")?;
            element(&text, array, "string")
        }
        Manager::Systemd => {
            parse_exec_start(&text, home).map(|(p, _)| p.to_string_lossy().into_owned())
        }
    }
}

/// The program a Windows task definition starts (`schtasks /Query /XML`; NULs dropped, in case it printed UTF-16).
pub fn task_program(xml: &str) -> Option<String> {
    let command = element(&xml.replace('\0', ""), 0, "Command")?;
    let command = command.trim();
    let command = command
        .strip_prefix('"')
        .and_then(|c| c.strip_suffix('"'))
        .unwrap_or(command);
    Some(command.to_owned())
}

/// A goat2-pen-rust service of this node's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustService {
    /// The launchd job or systemd unit and the home folder it is under; None for the Windows logon task.
    pub file: Option<(ServiceFile, PathBuf)>,
}

/// Whose Pen service this node has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstalledService {
    None,
    /// Go's (or a program this build cannot read, or a service manager the host was told about).
    Go,
    Rust(RustService),
}

/// home when the node lives in this channel's default folder under it (~/.goat2/pen, ~/.goat2-dev/pen), the only one
/// Pen gives a service.
pub fn default_home(
    channel: PenChannel,
    pen_home: &Path,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    let home = home?;
    let product = match channel {
        PenChannel::Release => ".goat2",
        PenChannel::Dev => ".goat2-dev",
    };
    (pen_home == home.join(product).join("pen")).then_some(home)
}

/// The node's installed service and whose it is: none for a folder other than the channel's default, Go for a service
/// manager the host was told about (`managed`) or a definition whose program cannot be read.
pub async fn installed_service(
    channel: PenChannel,
    pen_home: &Path,
    managed: bool,
    user_home: Option<PathBuf>,
    commands: &dyn ServiceCommands,
) -> InstalledService {
    if managed {
        return InstalledService::Go;
    }
    let Some(home) = default_home(channel, pen_home, user_home) else {
        return InstalledService::None;
    };
    if cfg!(windows) {
        let Some(account) = windows_account(commands).await else {
            return InstalledService::None;
        };
        let name = task_name(channel, &account);
        return match commands
            .run("schtasks", os(&["/Query", "/TN", &name, "/XML"], None))
            .await
        {
            Err(_) => InstalledService::None,
            Ok(xml) => match task_program(&xml) {
                Some(p) if starts_rust(channel, &p) => {
                    InstalledService::Rust(RustService { file: None })
                }
                _ => InstalledService::Go,
            },
        };
    }
    let Some(file) = service_file(channel, &home) else {
        return InstalledService::None;
    };
    match file_program(&file, &home) {
        Some(p) if starts_rust(channel, &p) => InstalledService::Rust(RustService {
            file: Some((file, home)),
        }),
        _ => InstalledService::Go,
    }
}

/// Whether this process has not tried to roll back the service at `key` yet (and now has).
/// Rollback attempts of this process: the service definition, and the failure its one try ended with (None: it went
/// through, or is under way).
fn rollbacks() -> std::sync::MutexGuard<'static, std::collections::BTreeMap<PathBuf, Option<String>>>
{
    static TRIED: std::sync::OnceLock<
        std::sync::Mutex<std::collections::BTreeMap<PathBuf, Option<String>>>,
    > = std::sync::OnceLock::new();
    TRIED
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

/// None when this process has not tried to roll back the service at `key` yet (and now has); otherwise the failure the
/// try ended with, if any.
fn first_rollback(key: &Path) -> Option<Option<String>> {
    let mut tried = rollbacks();
    if let Some(failed) = tried.get(key) {
        return Some(failed.clone());
    }
    tried.insert(key.to_path_buf(), None);
    None
}

/// Row 6 with a Rust service: nothing answers, and the goat2-pen-rust service installed for this node starts it.
pub const RUST_SERVICE_WAIT: &str = "pen impl rust: nothing answers yet; the goat2-pen-rust service installed for this node starts it (the host waits for it)";

/// The default path's rollback of a goat2-pen-rust service: its launchd job or systemd unit is pointed at the bundled
/// goat2-pen and restarted (Go's `goat2-pen up` would write its own over it the same way). A Windows logon task is not
/// rewritten by the host: diagnostics say to run goat2-pen up. Errors go to diagnostics; the supervisor then waits for
/// the service as before. Tried once per service definition and process: a failed refresh puts the Rust program back
/// and restarts it, and another try would yield and restart it again on every probe (review r1 finding 8).
pub async fn back_to_go(
    cx: &SwitchContext<'_>,
    probe: &dyn SwitchProbe,
    installed: InstalledService,
) {
    let InstalledService::Rust(rust) = installed else {
        return;
    };
    // the task note runs nothing, so it is said every time (a later yield cleared it)
    let Some((file, home)) = rust.file else {
        (cx.report)(Some(
            "the Windows logon task of this node starts goat2-pen-rust; run goat2-pen up to point it back at goat2-pen".into(),
        ));
        return;
    };
    // a try that failed before is said again, never repeated (review r2 finding 2)
    if let Some(failed) = first_rollback(&file.path) {
        if failed.is_some() {
            (cx.report)(failed);
        }
        return;
    }
    let ready = ProbeReady {
        probe,
        timeout: cx.probe_timeout,
        old_pid: None,
    };
    match refresh_service(&file, cx.binary, &home, cx.commands, &ready).await {
        Ok(done) => {
            tracing::info!(target: "goat2_host::pen_supervisor", ?done, "pointed the goat2-pen-rust service back at goat2-pen")
        }
        Err(e) => {
            let why = format!(
                "the {} service of this node starts goat2-pen-rust; pointing it back at goat2-pen failed: {e}",
                file.name
            );
            rollbacks().insert(file.path.clone(), Some(why.clone()));
            (cx.report)(Some(why));
        }
    }
}
