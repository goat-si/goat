//! Keeping this machine's Pen node on the goat2-pen-rust the host ships.
//!
//! A Pen node that a service manager runs (launchd's `si.goat.goat2.pen`, systemd's `goat2-pen.service`, or the Dev
//! channel's own names) keeps running the executable it started from: an app or runtime update replaces the bundled
//! goat2-pen, or the `~/.local/bin` link to it, but never restarts the node. A node from before `service.dial`
//! (pen/protocol/CONTRACT.md "Service dial") makes the host start one `goat2-pen pipe` process per service stream.
//! [staleness] tells such a node apart, and [refresh_service] points the existing service definition at the bundled
//! goat2-pen (only its program; it creates nothing) and restarts the node.
//!
//! GOAT 1 never managed the node's version: its server registered with whatever `pen` the person installed
//! (`apps/server/src/pen/PenRegistrar.ts:52-110` @ 916b5ccc1b2), and launchd's bootstrap right after a bootout can
//! fail while the old job still exits (`apps/server/src/cloud/bootService.ts:298-303` there), which [refresh_service]
//! retries.

use std::cmp::Ordering;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_fleet::auto_update::compare_versions;
use goat2_mesh::pen::PenChannel;

/// The status feature of a node that opens service streams itself (CONTRACT "Service dial").
pub const SERVICE_DIAL_FEATURE: &str = "service.dial/1";

/// The arguments every Pen service definition runs the executable with (crates/goat2-pen-cli/install/).
pub const SERVICE_ARGS: [&str; 3] = ["up", "--foreground", "--service"];

/// How the running node is behind the bundled goat2-pen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stale {
    /// Its version is older than the bundled one.
    Older,
    /// It has no comparable version and no [SERVICE_DIAL_FEATURE] (a node from before both, or a hand build).
    NoServiceDial,
}

/// Whether the node that answered `status` (`version`, `features`) is behind `bundled` (the first line of the
/// bundled `goat2-pen version`). An unversioned bundled build ("pen dev") never makes a node stale, and neither does
/// a node of the same or a newer version.
pub fn staleness(
    running: Option<&str>,
    features: Option<&[String]>,
    bundled: Option<&str>,
) -> Option<Stale> {
    let bundled = bundled.filter(|b| compare_versions(b, b).is_some())?;
    match running.and_then(|r| compare_versions(r, bundled)) {
        Some(Ordering::Less) => return Some(Stale::Older),
        Some(_) => return None,
        None => {}
    }
    let dials = features.is_some_and(|f| f.iter().any(|x| x == SERVICE_DIAL_FEATURE));
    (!dials).then_some(Stale::NoServiceDial)
}

/// Which service manager runs the node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Manager {
    Launchd,
    Systemd,
}

/// The node's service definition on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceFile {
    pub manager: Manager,
    /// The plist or unit file.
    pub path: PathBuf,
    /// The launchd label or the systemd unit name.
    pub name: &'static str,
}

/// The service definition `goat2-pen up` writes for `channel` under `home` (pen/internal/state/names.go
/// LaunchdLabel, SystemdUnit), when it exists. None on other systems.
pub fn service_file(channel: PenChannel, home: &Path) -> Option<ServiceFile> {
    let file = if cfg!(target_os = "macos") {
        let name = match channel {
            PenChannel::Release => "si.goat.goat2.pen",
            PenChannel::Dev => "si.goat.goat2.dev.pen",
        };
        ServiceFile {
            manager: Manager::Launchd,
            path: home
                .join("Library")
                .join("LaunchAgents")
                .join(format!("{name}.plist")),
            name,
        }
    } else if cfg!(target_os = "linux") {
        let name = match channel {
            PenChannel::Release => "goat2-pen.service",
            PenChannel::Dev => "goat2-dev-pen.service",
        };
        let path = home.join(".config").join("systemd").join("user").join(name);
        ServiceFile {
            manager: Manager::Systemd,
            path,
            name,
        }
    } else {
        return None;
    };
    file.path.is_file().then_some(file)
}

/// The program a unit's `ExecStart=` runs and its arguments, unquoted the way pen/internal/cli/service.go
/// systemdWord quotes them (a double-quoted first word with `\\`, `\"` and `%%`), or a bare word with `%h` for
/// the home folder (crates/goat2-pen-cli/install/pen.service).
pub fn parse_exec_start(unit: &str, home: &Path) -> Option<(PathBuf, Vec<String>)> {
    let line = unit.lines().find_map(|l| l.strip_prefix("ExecStart="))?;
    let (program, rest) = if let Some(quoted) = line.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = quoted.char_indices();
        let end = loop {
            let (i, c) = chars.next()?;
            match c {
                '"' => break i + 1,
                '\\' => out.push(chars.next()?.1),
                '%' => {
                    if chars.next()?.1 != '%' {
                        return None;
                    }
                    out.push('%');
                }
                c => out.push(c),
            }
        };
        (out, &quoted[end..])
    } else {
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        let home = home.to_str()?;
        (word.replace("%h", home).replace("%%", "%"), rest)
    };
    let args = rest.split_whitespace().map(str::to_owned).collect();
    Some((PathBuf::from(program), args))
}

/// `unit` with its `ExecStart=` running `program` (quoted as systemdWord does) with [SERVICE_ARGS].
pub fn with_exec_start(unit: &str, program: &Path) -> Option<String> {
    let program = program.to_str()?;
    if program.contains('$') || program.chars().any(char::is_control) {
        return None;
    }
    let word = format!(
        "\"{}\"",
        program
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
    );
    let mut out = String::with_capacity(unit.len() + word.len());
    let mut done = false;
    for line in unit.split_inclusive('\n') {
        if !done && line.starts_with("ExecStart=") {
            out.push_str(&format!("ExecStart={word} {}\n", SERVICE_ARGS.join(" ")));
            done = true;
        } else {
            out.push_str(line);
        }
    }
    done.then_some(out)
}

/// The executable the definition should start: the one it names when that is the bundled file already (an updated
/// link keeps working across updates), else `~/.local/bin/<name>` when that links to the bundled file or to a file
/// of the same bytes, else the bundled file itself.
pub fn service_target(current: &Path, bundled: &Path, home: &Path) -> PathBuf {
    let same = |p: &Path| match (std::fs::canonicalize(p), std::fs::canonicalize(bundled)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    if same(current) {
        return current.to_path_buf();
    }
    if let Some(name) = bundled.file_name() {
        let link = home.join(".local").join("bin").join(name);
        // A macOS host runs from its stable install copy, a file of its own with the bytes of the
        // version the link names (#4766): the link counts when it reaches a file of the same bytes.
        if same(&link) || same_bytes(&link, bundled) {
            return link;
        }
    }
    bundled.to_path_buf()
}

/// Whether `a` and `b` (links followed) are regular files with the same bytes.
fn same_bytes(a: &Path, b: &Path) -> bool {
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) if x.is_file() && y.is_file() && x.len() == y.len() => {
            matches!((std::fs::read(a), std::fs::read(b)), (Ok(x), Ok(y)) if x == y)
        }
        _ => false,
    }
}

/// Where this GOAT's files last only while it runs (#4766). A Pen service left starting Pen from there cannot start it
/// once GOAT quits, and the next host, seeing the service installed, waits for it instead of running its own node.
#[derive(Debug, Clone)]
pub struct Temporary {
    /// The AppImage's mount point (`$APPDIR`) when this GOAT runs from one.
    pub appdir: Option<PathBuf>,
    /// Whether a file lies on a read-only volume ([read_only_volume] on this machine; tests answer for it).
    pub read_only: fn(&Path) -> bool,
}

impl Temporary {
    /// This process's: an AppImage host inherits `APPDIR` from the app that started it.
    pub fn of_this_process() -> Self {
        Self {
            appdir: std::env::var_os("APPDIR").map(PathBuf::from),
            read_only: read_only_volume,
        }
    }

    /// Why the file `path` leads to (links followed) goes away when this GOAT quits, or None for a lasting one. The
    /// desktop's own update check reads the same signs (apps/desktop/src/updates/updateInstallation.ts): the AppImage
    /// mount, macOS App Translocation, and a read-only volume under /Volumes (a disk image run in place).
    pub fn reason(&self, path: &Path) -> Option<&'static str> {
        let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Some(dir) = self
            .appdir
            .as_deref()
            .filter(|dir| !dir.as_os_str().is_empty())
        {
            let canonical = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
            if resolved.starts_with(dir) || resolved.starts_with(&canonical) {
                return Some("the AppImage GOAT runs from, mounted only while it runs");
            }
        }
        if resolved
            .components()
            .any(|part| part.as_os_str().eq_ignore_ascii_case("AppTranslocation"))
        {
            return Some("a copy macOS App Translocation made, removed when GOAT quits");
        }
        if resolved.starts_with("/Volumes") && (self.read_only)(&resolved) {
            return Some("a read-only disk image, gone once it is ejected");
        }
        None
    }
}

/// Whether `path` lies on a read-only volume (`statvfs` `ST_RDONLY`); false when that cannot be read, and off Unix.
pub fn read_only_volume(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        // SAFETY: statvfs is plain old data; all zero bytes (padding included) is a valid value.
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: path is NUL-terminated and stat is a live statvfs for the call to fill.
        if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
            return false;
        }
        (stat.f_flag & libc::ST_RDONLY) != 0
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

/// Runs one service manager command and answers its stdout (tests answer for it).
pub trait ServiceCommands: Send + Sync {
    fn run<'a>(
        &'a self,
        program: &'a str,
        args: Vec<OsString>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send + 'a>>;
}

/// Fallback `XDG_RUNTIME_DIR` and `DBUS_SESSION_BUS_ADDRESS` for `systemctl --user` when launched from SSH, cron,
/// or a headless shell without login-session variables. Only uses `/run/user/<uid>` when owned by `uid` and not
/// group/world-writable, and only sets `DBUS_SESSION_BUS_ADDRESS` when `<xdg>/bus` is a Unix socket.
pub fn systemd_user_env_fallback(
    xdg_runtime_dir: Option<&OsString>,
    dbus_addr: Option<&OsString>,
    uid: u32,
    dir_owned: impl FnOnce(&Path) -> bool,
    bus_is_socket: impl FnOnce(&Path) -> bool,
) -> Vec<(&'static str, OsString)> {
    let mut out = Vec::new();
    let effective_xdg = match xdg_runtime_dir.filter(|v| !v.is_empty()) {
        Some(existing) => PathBuf::from(existing),
        None => {
            let candidate = PathBuf::from(format!("/run/user/{uid}"));
            if !dir_owned(&candidate) {
                return out;
            }
            out.push(("XDG_RUNTIME_DIR", candidate.as_os_str().to_owned()));
            candidate
        }
    };
    if dbus_addr.is_none_or(|v| v.is_empty()) {
        // systemd --user is Linux-only; build `<xdg>/bus` with POSIX `/` rather than `Path::join` so
        // `DBUS_SESSION_BUS_ADDRESS` and the socket path never pick up a `\` separator on Windows.
        let mut bus_os = effective_xdg.as_os_str().to_owned();
        if !effective_xdg.to_string_lossy().ends_with('/') {
            bus_os.push("/");
        }
        bus_os.push("bus");
        let bus = PathBuf::from(&bus_os);
        if bus_is_socket(&bus) {
            let mut addr = OsString::from("unix:path=");
            addr.push(&bus_os);
            out.push(("DBUS_SESSION_BUS_ADDRESS", addr));
        }
    }
    out
}

#[cfg(unix)]
fn systemd_fallback_for_this_user() -> Vec<(&'static str, OsString)> {
    use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _, PermissionsExt as _};
    // SAFETY: geteuid has no preconditions and cannot fail.
    let euid = unsafe { libc::geteuid() };
    let xdg = std::env::var_os("XDG_RUNTIME_DIR");
    let dbus = std::env::var_os("DBUS_SESSION_BUS_ADDRESS");
    systemd_user_env_fallback(
        xdg.as_ref(),
        dbus.as_ref(),
        euid,
        |dir| {
            std::fs::symlink_metadata(dir).is_ok_and(|m| {
                m.file_type().is_dir() && m.uid() == euid && (m.permissions().mode() & 0o022) == 0
            })
        },
        |bus| std::fs::symlink_metadata(bus).is_ok_and(|m| m.file_type().is_socket()),
    )
}

/// True when `launchctl bootstrap` failed with a non-retryable domain/path error (e.g. exit 125 headless SSH without
/// an Aqua GUI session, or missing plist), where retrying 6× would only waste wall time.
pub fn launchd_non_retryable_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("domain does not support specified action")
        || lower.contains("bootstrap failed: 125")
        || lower.contains("no such file or directory")
}

/// True when `systemctl --user` failed because no user systemd/D-Bus manager is available (Docker, WSL without
/// systemd, or headless shell without a user bus).
pub fn systemd_bus_unavailable(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("failed to connect to bus")
        || lower.contains("system has not been booted with systemd")
        || lower.contains("no medium found")
        || lower.contains("dbus_session_bus_address")
        || lower.contains("xdg_runtime_dir")
        || (lower.contains("systemctl") && lower.contains("no such file or directory"))
}

/// [ServiceCommands] on this machine: each command bounded by 15 s, without the host's runtime variables.
pub struct SystemCommands;

impl ServiceCommands for SystemCommands {
    fn run<'a>(
        &'a self,
        program: &'a str,
        args: Vec<OsString>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send + 'a>>
    {
        Box::pin(async move {
            use goat2_engine_api::spawn_guard::{NoConsoleWindow, spawn_locked};
            let path = goat2_host_kit::fenced_start::unchangeable(Path::new(program));
            let path = path.await.map_err(|error| error.to_string())?;
            let mut cmd = tokio::process::Command::new(path);
            cmd.no_console_window();
            goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
            #[cfg(unix)]
            if program == "systemctl" {
                for (key, value) in systemd_fallback_for_this_user() {
                    cmd.env(key, value);
                }
            }
            cmd.args(&args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true);
            let child = spawn_locked(|| cmd.spawn()).map_err(|e| format!("{program}: {e}"))?;
            let out = tokio::time::timeout(Duration::from_secs(15), child.wait_with_output())
                .await
                .map_err(|_| format!("{program}: no answer within 15 s"))?
                .map_err(|e| format!("{program}: {e}"))?;
            if out.status.success() {
                Ok(String::from_utf8_lossy(&out.stdout).into_owned())
            } else {
                let err = String::from_utf8_lossy(&out.stderr);
                Err(format!(
                    "{program} {}: {}",
                    args.first()
                        .map(|a| a.to_string_lossy())
                        .unwrap_or_default(),
                    err.trim()
                ))
            }
        })
    }
}

/// Whether the node answers on its control socket after a restart, waiting a bounded time (the host passes its status
/// probe). A service manager's success only says it started the process, not that Pen came up.
pub trait NodeReady: Send + Sync {
    fn wait_ready<'a>(
        &'a self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>>;

    /// Waits (bounded) for a previously running daemon to stop answering on the control socket after its service was
    /// unloaded/ended, so `daemon.lock` and `control.sock` are released before the replacement binary starts.
    fn wait_stopped<'a>(
        &'a self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(std::future::ready(()))
    }

    /// Waits (bounded) until the daemon a failed restart started answers no more, before its definition is put back.
    fn wait_gone<'a>(
        &'a self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(std::future::ready(()))
    }
}

struct NoStopWait;
impl NodeReady for NoStopWait {
    fn wait_ready<'a>(
        &'a self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
        Box::pin(std::future::ready(true))
    }
}

const NOT_READY: &str = "the restarted node did not answer on its control socket";

/// What [refresh_service] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refreshed {
    /// The definition already starts the bundled goat2-pen: only the node was restarted.
    Restarted,
    /// The definition now starts `target` (it started `was`), and the node was restarted.
    Repointed { was: PathBuf, target: PathBuf },
}

/// [service_target] for a service (`what`) that starts `current`; Err when the host may not write that program into it.
pub(super) fn allowed_target(
    current: &Path,
    bundled: &Path,
    home: &Path,
    temporary: &Temporary,
    what: &str,
) -> Result<PathBuf, String> {
    let target = service_target(current, bundled, home);
    if let Some(why) = temporary.reason(&target) {
        return Err(format!(
            "{} is in {why}; the {what} was left as it is",
            target.display()
        ));
    }
    if target != current && !crate::pen_links::is_executable_file(&target) {
        return Err(format!(
            "{} is not there or not executable; left as it is",
            target.display()
        ));
    }
    Ok(target)
}

/// The program `file` starts, and the unit's text for systemd. Err for a definition the host cannot read or that does not run
/// [SERVICE_ARGS]: someone changed it, so the host neither moves nor stops it.
pub(super) async fn service_program(
    file: &ServiceFile,
    home: &Path,
    commands: &dyn ServiceCommands,
) -> Result<(PathBuf, Option<String>), String> {
    let path = file.path.as_os_str().to_owned();
    let (current, args, unit) = match file.manager {
        Manager::Launchd => {
            let out = commands
                .run(
                    "plutil",
                    os(
                        &["-extract", "ProgramArguments", "json", "-o", "-"],
                        Some(&path),
                    ),
                )
                .await?;
            let mut words: Vec<String> = serde_json::from_str(out.trim()).map_err(|_| {
                "the Pen service's ProgramArguments is not a list of words".to_owned()
            })?;
            if words.is_empty() {
                return Err("the Pen service names no program".into());
            }
            let program = PathBuf::from(words.remove(0));
            (program, words, None)
        }
        Manager::Systemd => {
            let text = std::fs::read_to_string(&file.path).map_err(|e| e.to_string())?;
            let (program, args) = parse_exec_start(&text, home)
                .ok_or_else(|| "the Pen unit has no ExecStart this host can read".to_owned())?;
            (program, args, Some(text))
        }
    };
    if args != SERVICE_ARGS {
        return Err(
            "the Pen service runs other arguments than goat2-pen up writes; left as it is".into(),
        );
    }
    Ok((current, unit))
}

/// Points `file` at `bundled` (see [service_target]) and restarts the node through its service manager. Refuses a
/// definition that does not run [SERVICE_ARGS], so a service someone changed is left as it is, and one that would then
/// start a file in this process's [Temporary] folders (#4766), which it leaves as it is and does not restart.
pub async fn refresh_service(
    file: &ServiceFile,
    bundled: &Path,
    home: &Path,
    commands: &dyn ServiceCommands,
    ready: &dyn NodeReady,
) -> Result<Refreshed, String> {
    let temporary = Temporary::of_this_process();
    refresh_service_with(file, bundled, home, &temporary, commands, ready).await
}

/// [refresh_service] with the [Temporary] folders given (tests answer for them).
pub async fn refresh_service_with(
    file: &ServiceFile,
    bundled: &Path,
    home: &Path,
    temporary: &Temporary,
    commands: &dyn ServiceCommands,
    ready: &dyn NodeReady,
) -> Result<Refreshed, String> {
    let path = file.path.as_os_str().to_owned();
    let (current, unit) = service_program(file, home, commands).await?;
    let target = allowed_target(&current, bundled, home, temporary, "Pen service")?;
    let repoint = target != current;
    match file.manager {
        Manager::Launchd => {
            let job = format!("gui/{}/{}", uid(), file.name);
            if !repoint {
                commands
                    .run("launchctl", os(&["kickstart", "-k", &job], None))
                    .await?;
                return if ready.wait_ready().await {
                    Ok(Refreshed::Restarted)
                } else {
                    Err(NOT_READY.into())
                };
            }
            let loaded = match load_launchd(commands, &job, &path, &target, ready).await {
                Ok(()) if ready.wait_ready().await => Ok(()),
                Ok(()) => Err(NOT_READY.to_owned()),
                Err(e) => Err(e),
            };
            if let Err(e) = loaded {
                // Put the job back on the program it ran, so a failed refresh never leaves Pen without its job.
                return Err(
                    match load_launchd(commands, &job, &path, &current, &NoStopWait).await {
                        Ok(()) => format!("{e}; the job runs its earlier program again"),
                        Err(r) => format!("{e}; restoring the earlier program failed too: {r}"),
                    },
                );
            }
        }
        Manager::Systemd => {
            let user = |verb: &str| os(&["--user", verb], None);
            let with_unit = |verb: &str| {
                let mut v = user(verb);
                v.push(file.name.into());
                v
            };
            if repoint {
                let text = with_exec_start(unit.as_deref().unwrap_or_default(), &target)
                    .ok_or_else(|| {
                        format!("cannot write a unit that starts {}", target.display())
                    })?;
                write_replacing(&file.path, &text)?;
                let applied = match commands.run("systemctl", user("daemon-reload")).await {
                    Ok(_) => {
                        // Clear any prior `failed` / `StartLimitBurst` lockout before restarting onto the new binary.
                        let _ = commands.run("systemctl", with_unit("reset-failed")).await;
                        match commands.run("systemctl", with_unit("restart")).await {
                            Ok(_) if ready.wait_ready().await => Ok(()),
                            Ok(_) => Err(NOT_READY.to_owned()),
                            Err(e) => Err(e),
                        }
                    }
                    Err(e) => Err(e),
                };
                if let Err(e) = applied {
                    // The unit goes back to the program it ran atomically.
                    write_replacing(&file.path, unit.as_deref().unwrap_or_default())?;
                    if systemd_bus_unavailable(&e) {
                        return Err(format!(
                            "systemd --user is unavailable ({e}); restored the original unit file unchanged"
                        ));
                    }
                    let _ = commands.run("systemctl", user("daemon-reload")).await;
                    let _ = commands.run("systemctl", with_unit("reset-failed")).await;
                    let back = commands.run("systemctl", with_unit("restart")).await;
                    return Err(match back {
                        Ok(_) => format!("{e}; the unit runs its earlier program again"),
                        Err(r) => format!("{e}; restarting the earlier program failed too: {r}"),
                    });
                }
            } else {
                let _ = commands.run("systemctl", with_unit("reset-failed")).await;
                commands.run("systemctl", with_unit("restart")).await?;
                if !ready.wait_ready().await {
                    return Err(NOT_READY.into());
                }
            }
        }
    }
    Ok(if repoint {
        Refreshed::Repointed {
            was: current,
            target,
        }
    } else {
        Refreshed::Restarted
    })
}

fn os(words: &[&str], tail: Option<&OsString>) -> Vec<OsString> {
    let mut v: Vec<OsString> = words.iter().map(OsString::from).collect();
    if let Some(tail) = tail {
        v.push(tail.clone());
    }
    v
}

/// Safely reloads a launchd LaunchAgent onto `program` + [SERVICE_ARGS] keeping the same `Label` and plist path:
/// 1. `bootout` first so `KeepAlive` cannot race the plist rewrite.
/// 2. Poll `launchctl print` until launchd finishes unloading the job asynchronously (avoids exit 5/36 races).
/// 3. Wait (bounded) for the old daemon to release `control.sock` / `daemon.lock` (`ready.wait_stopped()`).
/// 4. Atomically replace only `ProgramArguments` via `plutil -replace` (same Label avoids BTM duplicate items).
/// 5. Best-effort `launchctl enable` (clears prior `leave` disable).
/// 6. `launchctl bootstrap` (retried on transient exit 5/36, fast-failed on exit 125 headless/domain errors).
/// 7. `launchctl kickstart` to guarantee immediate start.
async fn load_launchd(
    commands: &dyn ServiceCommands,
    job: &str,
    path: &OsString,
    program: &Path,
    ready: &dyn NodeReady,
) -> Result<(), String> {
    // The whole list: plutil -replace with an index inserts into an array instead of replacing the item.
    let program = program
        .to_str()
        .ok_or_else(|| format!("{} is not UTF-8", program.display()))?;
    let mut words = vec![program];
    words.extend(SERVICE_ARGS);
    let list = serde_json::to_string(&words).map_err(|e| e.to_string())?;

    // Unload first so KeepAlive never respawns the old binary mid-swap (ignore ESRCH 3 / 113 if already unloaded).
    let _ = commands.run("launchctl", os(&["bootout", job], None)).await;
    for attempt in 0..20 {
        match commands.run("launchctl", os(&["print", job], None)).await {
            Err(_) => break,
            Ok(out) if out.trim().is_empty() => break,
            Ok(_) if attempt < 19 => tokio::time::sleep(Duration::from_millis(100)).await,
            Ok(_) => break,
        }
    }
    ready.wait_stopped().await;

    let set = os(
        &["-replace", "ProgramArguments", "-json", &list],
        Some(path),
    );
    commands.run("plutil", set).await?;
    let _ = commands.run("launchctl", os(&["enable", job], None)).await;

    let domain = format!("gui/{}", uid());
    let mut last = Ok(String::new());
    for attempt in 0..6 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        last = commands
            .run("launchctl", os(&["bootstrap", &domain], Some(path)))
            .await;
        match &last {
            Ok(_) => break,
            Err(err) if launchd_non_retryable_error(err) => break,
            Err(_) => {}
        }
    }
    last?;
    // bootstrap with RunAtLoad sometimes registers without starting; kickstart without -k starts it then.
    commands
        .run("launchctl", os(&["kickstart", job], None))
        .await
        .map(|_| ())
}

/// Writes `path` through a sibling file and a rename, so systemd never reads half a unit.
fn write_replacing(path: &Path, text: &str) -> Result<(), String> {
    let tmp = path.with_extension("service.goat2-host-tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

#[cfg(unix)]
fn uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

#[cfg(not(unix))]
fn uid() -> u32 {
    0
}

#[cfg(test)]
#[path = "pen_node_impl_tests.rs"]
mod impl_tests;
/// The first line of `<binary> version` when it is a comparable version (None: no answer within 2 s, a failure, or
/// an unversioned build such as `pen dev`). Run once per supervisor (moved out of goat2-host's supervisor).
pub async fn bundled_version(binary: &Path) -> Option<String> {
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let binary = goat2_host_kit::fenced_start::unchangeable(binary)
        .await
        .ok()?;
    let mut cmd = tokio::process::Command::new(binary);
    cmd.no_console_window();
    cmd.arg("version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).ok()?;
    let out = tokio::time::timeout(Duration::from_secs(2), child.wait_with_output())
        .await
        .ok()?
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let ver = String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();
    compare_versions(&ver, &ver).map(|_| ver)
}

#[path = "pen_node_switch.rs"]
mod switch;
pub use switch::*;

#[path = "pen_node_owner.rs"]
mod owner;
pub use owner::*;

#[path = "pen_node_systemd.rs"]
mod systemd_cleanup;
pub use systemd_cleanup::*;

#[cfg(test)]
#[path = "pen_node_owner_tests.rs"]
mod owner_tests;

#[cfg(test)]
#[path = "pen_node_tests.rs"]
mod tests;
