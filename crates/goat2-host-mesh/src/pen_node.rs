//! Keeping this machine's Pen node on the goat2-pen the host ships.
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

/// The arguments every Pen service definition runs the executable with (pen/install/si.goat.pen.plist, pen.service).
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

/// The Windows logon task `goat2-pen up` registers for `account` (`MACHINE\name` or `DOMAIN\name`):
/// `goat2-pen-<short name>-<hash>` (`goat2-dev-pen-` for Dev), the short name lowercased with every run of other
/// characters than `a-z0-9._-` turned into one `-`, and the hash the first 4 bytes of SHA-256 of the lowercased account
/// in hex (pen/internal/cli/service_task.go:41-64 taskName, pen/internal/state/names.go TaskPrefix).
pub fn task_name(channel: PenChannel, account: &str) -> String {
    use sha2::Digest as _;
    // Go lowercases rune by rune (unicode.ToLower gives one rune); the first char of Rust's lowercase is that rune
    let lower = |s: &str| -> String {
        s.chars()
            .map(|c| c.to_lowercase().next().unwrap_or(c))
            .collect()
    };
    let short = &account[account.rfind('\\').map_or(0, |i| i + 1)..];
    let mut name = String::new();
    let mut dash = false;
    for c in lower(short).chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-') {
            name.push(c);
            dash = false;
        } else if !dash {
            name.push('-');
            dash = true;
        }
    }
    let sum = sha2::Sha256::digest(lower(account).as_bytes());
    let hash: String = sum[..4].iter().map(|b| format!("{b:02x}")).collect();
    let prefix = match channel {
        PenChannel::Release => "goat2-pen-",
        PenChannel::Dev => "goat2-dev-pen-",
    };
    format!("{prefix}{name}-{hash}")
}

/// This user's account as Windows names it from the process token: `whoami` prints `domain\name` (lowercase), the
/// name Go's user.Current answers (pen/internal/cli/service_task.go:32-39). [task_name] lowercases the account, so
/// the case does not change the task. None when `whoami` gives nothing.
pub async fn windows_account(commands: &dyn ServiceCommands) -> Option<String> {
    let out = commands.run("whoami", Vec::new()).await.ok()?;
    let account = out.trim();
    (!account.is_empty() && !account.contains('\n')).then(|| account.to_owned())
}

/// Whether the Windows logon task that runs this channel's Go node for `account` exists (`schtasks /Query /TN <name>`
/// succeeds, as pen/internal/cli/service.go:107 installedService asks). Only the `GOAT_PEN_IMPL=rust` supervisor asks,
/// so a Rust opt-in never starts a node beside a Go task; the default path keeps today's launchd/systemd lookup.
pub async fn windows_task_installed(
    channel: PenChannel,
    account: &str,
    commands: &dyn ServiceCommands,
) -> bool {
    let name = task_name(channel, account);
    commands
        .run("schtasks", os(&["/Query", "/TN", &name], None))
        .await
        .is_ok()
}

/// Why the host leaves the Pen service alone under `selection`: with `GOAT_PEN_IMPL=rust` it never rewrites or
/// restarts an OS service (D6), so a user's installed Go service keeps starting Go.
pub fn refresh_refused(selection: &goat2_mesh::pen::ImplSelection) -> Option<&'static str> {
    selection.is_rust().then_some(
        "GOAT_PEN_IMPL=rust: the host changes no Pen service before Phase 4; the Go service was left as it is",
    )
}

/// The program a unit's `ExecStart=` runs and its arguments, unquoted the way pen/internal/cli/service.go
/// systemdWord quotes them (a double-quoted first word with `\\`, `\"` and `%%`), or a bare word with `%h` for
/// the home folder (pen/install/pen.service).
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
            let mut cmd = tokio::process::Command::new(program);
            cmd.no_console_window();
            goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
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
    if let Some(why) = refresh_refused(goat2_mesh::pen::impl_selection()) {
        return Err(why.into());
    }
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
    let target = service_target(&current, bundled, home);
    if let Some(why) = temporary.reason(&target) {
        return Err(format!(
            "{} is in {why}; the Pen service was left as it is",
            target.display()
        ));
    }
    let repoint = target != current;
    if repoint && !target.is_file() {
        return Err(format!("{} is not there; left as it is", target.display()));
    }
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
            let loaded = match load_launchd(commands, &job, &path, &target).await {
                Ok(()) if ready.wait_ready().await => Ok(()),
                Ok(()) => Err(NOT_READY.to_owned()),
                Err(e) => Err(e),
            };
            if let Err(e) = loaded {
                // Put the job back on the program it ran, so a failed refresh never leaves Pen without its job.
                return Err(match load_launchd(commands, &job, &path, &current).await {
                    Ok(()) => format!("{e}; the job runs its earlier program again"),
                    Err(r) => format!("{e}; restoring the earlier program failed too: {r}"),
                });
            }
        }
        Manager::Systemd => {
            let user = |verb: &str| os(&["--user", verb], None);
            let restart = || {
                let mut v = user("restart");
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
                    Ok(_) => match commands.run("systemctl", restart()).await {
                        Ok(_) if ready.wait_ready().await => Ok(()),
                        Ok(_) => Err(NOT_READY.to_owned()),
                        Err(e) => Err(e),
                    },
                    Err(e) => Err(e),
                };
                if let Err(e) = applied {
                    // The unit goes back to the program it ran, and that one starts again.
                    write_replacing(&file.path, unit.as_deref().unwrap_or_default())?;
                    let _ = commands.run("systemctl", user("daemon-reload")).await;
                    let back = commands.run("systemctl", restart()).await;
                    return Err(match back {
                        Ok(_) => format!("{e}; the unit runs its earlier program again"),
                        Err(r) => format!("{e}; restarting the earlier program failed too: {r}"),
                    });
                }
            } else {
                commands.run("systemctl", restart()).await?;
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

/// Sets the plist's ProgramArguments to program and [SERVICE_ARGS], then reloads and starts the job: bootout, then
/// bootstrap (retried while the old job still exits), then kickstart.
async fn load_launchd(
    commands: &dyn ServiceCommands,
    job: &str,
    path: &OsString,
    program: &Path,
) -> Result<(), String> {
    // The whole list: plutil -replace with an index inserts into an array instead of replacing the item.
    let program = program
        .to_str()
        .ok_or_else(|| format!("{} is not UTF-8", program.display()))?;
    let mut words = vec![program];
    words.extend(SERVICE_ARGS);
    let list = serde_json::to_string(&words).map_err(|e| e.to_string())?;
    let set = os(
        &["-replace", "ProgramArguments", "-json", &list],
        Some(path),
    );
    commands.run("plutil", set).await?;
    let _ = commands.run("launchctl", os(&["bootout", job], None)).await;
    let domain = format!("gui/{}", uid());
    let mut last = Ok(String::new());
    for attempt in 0..6 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        last = commands
            .run("launchctl", os(&["bootstrap", &domain], Some(path)))
            .await;
        if last.is_ok() {
            break;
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

// GOAT_PEN_IMPL: what answers on the node's control socket, and what the supervisor does about it (Phase 0 blueprint
// docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md, "Supervisor and service loop when rust is selected"
// and "On the default path").

pub use goat2_mesh::pen::NodeStatus;
use goat2_mesh::pen::{ControlError, PenImpl, PenNode};

/// What answered on a node's control socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeAnswer {
    /// A daemon without the Rust marker: Go (on the Rust path, one that failed the check).
    Go(NodeStatus),
    /// A Rust daemon: its `status` carried `impl` (default path), or it passed the check (Rust path).
    Rust(NodeStatus),
    /// Nothing answers for certain: no socket, nothing accepts on it, or no node folder of this channel.
    Absent(String),
    /// A socket that answered nothing usable: no answer in time, a broken or refused status (default path), or a check
    /// that neither passed nor failed (Rust path). The default supervisor treats it as before the switch (not alive),
    /// unless it knows a Rust daemon there.
    Unverified(String),
}

/// The prefix of a Rust daemon's `status` (`impl` is its first member), recognised in a reply over the probe's cap.
const RUST_STATUS_PREFIX: &[u8] = b"{\"impl\":\"rust\"";
/// The probe reads at most this much of a `status` reply (crates/goat2-host/src/pen_supervisor/probe.rs before P1-C).
const STATUS_CAP: usize = 64 * 1024;

/// One status probe within `timeout`. Default (Go): today's `{"op":"status"}` request with its 64 KiB cap and error
/// texts; a reply whose `impl` is anything but go, or a reply over the cap that starts with `{"impl":"rust"`, is
/// [NodeAnswer::Rust]; a failed connect is [NodeAnswer::Absent], and any later failure or no answer in time is
/// [NodeAnswer::Unverified] (both "not alive" to the default supervisor, as before). Rust: the same-connection check
/// and its compact status, sending nothing else; a Go daemon is [NodeAnswer::Go], no socket is [NodeAnswer::Absent],
/// and no answer in time or any other failure is [NodeAnswer::Unverified].
pub async fn probe_node(node: &PenNode, implementation: PenImpl, timeout: Duration) -> NodeAnswer {
    match implementation {
        PenImpl::Go => {
            let probe = async {
                let stream = match goat2_mesh::pen::connect_with(node, PenImpl::Go).await {
                    Ok((stream, _)) => stream,
                    Err(e) => return connect_failure(node, e),
                };
                match query_status(stream).await {
                    Ok((status, true)) => NodeAnswer::Rust(status),
                    Ok((status, false)) => NodeAnswer::Go(status),
                    Err(e) => NodeAnswer::Unverified(e),
                }
            };
            tokio::time::timeout(timeout, probe)
                .await
                .unwrap_or_else(|_| {
                    NodeAnswer::Unverified("control socket probe timed out".to_owned())
                })
        }
        PenImpl::Rust => {
            match tokio::time::timeout(timeout, goat2_mesh::pen::connect_with(node, PenImpl::Rust))
                .await
            {
                Ok(Ok((_, Some(status)))) => NodeAnswer::Rust(status),
                Ok(Ok((_, None))) => NodeAnswer::Unverified("no status from the check".into()),
                Ok(Err(ControlError::ImplMismatch)) => NodeAnswer::Go(NodeStatus::default()),
                Ok(Err(
                    e @ (ControlError::NoNode(_) | ControlError::Node(_) | ControlError::Io(_)),
                )) => connect_failure(node, e),
                Ok(Err(e)) => NodeAnswer::Unverified(e.to_string()),
                Err(_) => NodeAnswer::Unverified(ControlError::ImplUnverified.to_string()),
            }
        }
    }
}

/// The default path's status request (moved from goat2-host's ControlSocketProbe, texts kept): the status and whether
/// it carries the Rust marker.
async fn query_status(
    mut stream: goat2_mesh::pen::ControlStream,
) -> Result<(NodeStatus, bool), String> {
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
    stream
        .write_all(b"{\"op\":\"status\"}\n")
        .await
        .map_err(|err| format!("control socket probe write failed: {err}"))?;
    stream
        .flush()
        .await
        .map_err(|err| format!("control socket probe flush failed: {err}"))?;
    let mut reader = BufReader::new(stream).take(STATUS_CAP as u64);
    let mut line = Vec::new();
    let n = reader
        .read_until(b'\n', &mut line)
        .await
        .map_err(|err| format!("control socket probe read failed: {err}"))?;
    if n == 0 {
        return Err("control socket closed before status reply".to_owned());
    }
    // a Rust daemon with many sessions can pass the cap: its first bytes still say what it is (no competing spawn)
    if line.len() >= STATUS_CAP
        && line.last() != Some(&b'\n')
        && line.starts_with(RUST_STATUS_PREFIX)
    {
        return Ok((NodeStatus::default(), true));
    }
    let line = String::from_utf8(line).map_err(|_| {
        "control socket probe read failed: stream did not contain valid UTF-8".to_owned()
    })?;
    let value: serde_json::Value = serde_json::from_str(line.trim())
        .map_err(|err| format!("control socket status reply invalid JSON: {err}"))?;
    let obj = value
        .as_object()
        .ok_or_else(|| "control socket status reply is not a JSON object".to_owned())?;
    for key in ["err", "error"] {
        if let Some(msg) = obj.get(key).and_then(serde_json::Value::as_str)
            && !msg.trim().is_empty()
        {
            return Err(format!("control socket status error: {msg}"));
        }
    }
    let status = NodeStatus {
        version: obj
            .get("version")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned),
        pid: obj
            .get("pid")
            .and_then(serde_json::Value::as_u64)
            .and_then(|p| u32::try_from(p).ok()),
        features: obj
            .get("features")
            .and_then(|f| serde_json::from_value::<Vec<String>>(f.clone()).ok()),
    };
    Ok((status, goat2_mesh::pen::marked_rust(&value)))
}

/// Sends the Rust-only `impl.yield` (served to any client, no check) and reads its answer within `timeout`: the daemon
/// stops without writing the `down` marker. A refusal or a socket that closes before answering is an error; a Go
/// daemon answers `unknown op`, an error too.
pub async fn yield_node(node: &PenNode, timeout: Duration) -> Result<(), String> {
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
    let send = async {
        let (mut stream, _) = goat2_mesh::pen::connect_with(node, PenImpl::Go)
            .await
            .map_err(|e| e.to_string())?;
        stream
            .write_all(goat2_mesh::pen::IMPL_YIELD_LINE)
            .await
            .map_err(|e| e.to_string())?;
        let mut line = Vec::new();
        BufReader::new(stream)
            .take(STATUS_CAP as u64)
            .read_until(b'\n', &mut line)
            .await
            .map_err(|e| e.to_string())?;
        let answer: serde_json::Value =
            serde_json::from_slice(&line).map_err(|_| "no answer to impl.yield".to_owned())?;
        match answer.get("error").and_then(|e| e.as_str()) {
            Some(e) => Err(e.to_owned()),
            None => Ok(()),
        }
    };
    tokio::time::timeout(timeout, send)
        .await
        .map_err(|_| "no answer to impl.yield in time".to_owned())?
}

/// What the `GOAT_PEN_IMPL=rust` supervisor does with a node (rows 2 to 7 of the precedence; row 1, no Rust
/// executable, never starts a supervisor).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RustRule {
    /// Row 3: a Rust daemon passed the check; adopt it (no catch-up, no replacement).
    Adopt(NodeStatus),
    /// Row 7: nothing answers, no marker, no Go service: start `goat2-pen-rust up --foreground --service ...`.
    Spawn,
    /// Rows 2, 4, 5 and 6: no spawn, no stop, no registration; the reason goes to diagnostics, and the rules run
    /// again on the probe interval.
    Standby(String),
}

/// The precedence of the `rust` supervisor; the first match wins. `go_service` is asked only when nothing answers.
pub fn rust_rule(stop_marker: bool, answer: NodeAnswer, go_service: bool) -> RustRule {
    if stop_marker {
        return RustRule::Standby("the Pen node was stopped (down or left marker)".into());
    }
    match answer {
        NodeAnswer::Rust(status) => RustRule::Adopt(status),
        NodeAnswer::Go(_) => RustRule::Standby(goat2_mesh::pen::IMPL_MISMATCH_GO.into()),
        NodeAnswer::Unverified(why) => RustRule::Standby(format!(
            "pen impl rust requested: the daemon on the control socket did not pass the implementation check ({why})"
        )),
        NodeAnswer::Absent(_) if go_service => RustRule::Standby(
            "pen impl mismatch: rust requested, a Go goat2-pen service is installed for this node; run the opt-in on a scratch data home or remove the Go service first".into(),
        ),
        NodeAnswer::Absent(_) => RustRule::Spawn,
    }
}

/// The diagnostics note for an adopted Rust daemon: both versions (row 3), and when the daemon is older than the Rust
/// executable the host found, that the operator restarts it (the host never does, D6).
pub fn rust_adopt_note(running: Option<&str>, bundled: Option<&str>) -> String {
    let older = running
        .zip(bundled)
        .and_then(|(r, b)| compare_versions(r, b))
        .is_some_and(|o| o == Ordering::Less);
    let (running, bundled) = (
        running.unwrap_or("an unversioned build"),
        bundled.unwrap_or("an unversioned build"),
    );
    let mut note =
        format!("adopted the goat2-pen-rust daemon: it runs {running}, the host found {bundled}");
    if older {
        note.push_str("; it is older, restart it to update");
    }
    note
}

/// One periodic probe of an attached daemon: `Some(healthy)` to stay attached, None when the other implementation took
/// the socket (the switch's rules decide again). A Rust daemon the default host sees is recorded at once
/// ([goat2_mesh::pen::report_rust_daemon]), so a socket that then answers nothing usable stays that daemon's (standby,
/// no pipe), never an absent node with a Go spawn beside it.
pub fn attached_check(
    implementation: PenImpl,
    home: &Path,
    answer: Option<NodeAnswer>,
) -> Option<bool> {
    match (implementation, answer) {
        (PenImpl::Go, Some(NodeAnswer::Rust(_))) => {
            goat2_mesh::pen::report_rust_daemon(home, true);
            None
        }
        (PenImpl::Rust, Some(NodeAnswer::Go(_))) => None,
        (_, Some(NodeAnswer::Go(_) | NodeAnswer::Rust(_))) => Some(true),
        _ => Some(false),
    }
}

/// A connect failure as the switch sees it: `Absent` only when it proves no daemon listens there (no socket, a socket
/// nothing accepts on, or a fresh folder with no channel record and no socket); any other failure (a folder of the
/// other channel, an unreadable record, a socket file of a folder without a record) is `Unverified`.
fn connect_failure(node: &PenNode, e: ControlError) -> NodeAnswer {
    use goat2_mesh::pen::NodeError;
    match e {
        ControlError::NoNode(_) => NodeAnswer::Absent(e.to_string()),
        ControlError::Node(NodeError::NoRecord(_))
            if matches!(node.socket_path().try_exists(), Ok(false)) =>
        {
            NodeAnswer::Absent(e.to_string())
        }
        e => NodeAnswer::Unverified(e.to_string()),
    }
}

/// A future the switch's probe answers with.
pub type ProbeFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// The host supervisor's probe, as the switch step and the catch-up helpers below ask it (goat2-host adapts its
/// HealthProbe to it).
pub trait SwitchProbe: Send + Sync {
    /// What answers on the control socket ([probe_node] for the real probe).
    fn identify(&self) -> ProbeFuture<'_, NodeAnswer>;
    /// Sends the Rust-only `impl.yield` ([yield_node] for the real probe).
    fn yield_rust(&self) -> ProbeFuture<'_, Result<(), String>>;
    /// Ends an unmanaged node with `pid` without marking it down.
    fn stop_external(&self, pid: Option<u32>) -> ProbeFuture<'_, Result<(), String>>;
}

/// A callback that receives one report (diagnostics), Debug for the configs that carry it.
#[derive(Clone)]
pub struct Report<T>(pub std::sync::Arc<dyn Fn(T) + Send + Sync>);

impl<T> std::fmt::Debug for Report<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Report(..)")
    }
}

/// What the supervisor knows when it runs one switch step.
pub struct SwitchContext<'a> {
    pub implementation: PenImpl,
    /// The node's folder (the key of [goat2_mesh::pen::report_rust_daemon]).
    pub pen_home: &'a Path,
    pub probe_timeout: Duration,
    /// How long a yielded Rust daemon may take to go away (the supervisor's graceful stop time).
    pub graceful: Duration,
    /// The version of the executable the host found (for the adopted Rust daemon's note).
    pub bundled: Option<&'a str>,
    /// GOAT_PEN_IMPL problems for diagnostics (None: none).
    pub report: &'a (dyn Fn(Option<String>) + Sync),
}

/// What the supervisor does next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchStep {
    /// Attach to the daemon that answered (as for any external node before the switch).
    Attach(NodeStatus),
    /// Go on as if nothing answered (the stop marker and service checks, then a spawn).
    Spawn,
    /// Stay stopped, start nothing, and run the step again after one probe interval.
    Standby,
}

/// One switch step for what answered (Phase 0 blueprint): with `rust` the precedence of [rust_rule] (`go_service` is
/// awaited only when nothing answers); by default a Go daemon is attached as before, and a Rust one is sent
/// `impl.yield` (whatever its version) and then treated as absent once it went away within `graceful`, or left in
/// standby with a diagnostic when it does not go. While the default host knows of a Rust daemon, no pipe is started
/// for this node ([goat2_mesh::pen::rust_daemon_reported]).
pub async fn switch_step(
    cx: &SwitchContext<'_>,
    probe: &dyn SwitchProbe,
    answer: NodeAnswer,
    stop_marker: bool,
    go_service: impl std::future::Future<Output = bool>,
) -> SwitchStep {
    let report = cx.report;
    if cx.implementation == PenImpl::Rust {
        let service = matches!(answer, NodeAnswer::Absent(_)) && go_service.await;
        return match rust_rule(stop_marker, answer, service) {
            RustRule::Adopt(status) => {
                report(Some(rust_adopt_note(status.version.as_deref(), cx.bundled)));
                SwitchStep::Attach(status)
            }
            RustRule::Spawn => {
                report(None);
                SwitchStep::Spawn
            }
            RustRule::Standby(why) => {
                report(Some(why));
                SwitchStep::Standby
            }
        };
    }
    let home = cx.pen_home;
    let gone = |step| {
        goat2_mesh::pen::report_rust_daemon(home, false);
        report(None);
        step
    };
    match answer {
        NodeAnswer::Go(status) => return gone(SwitchStep::Attach(status)),
        NodeAnswer::Absent(_) => return gone(SwitchStep::Spawn),
        // a socket that answers nothing usable: not alive, as before the switch, unless a Rust daemon was seen there
        // and never seen to go (its pause and its diagnostic stay)
        NodeAnswer::Unverified(_) if goat2_mesh::pen::rust_daemon_reported(home) => {
            return SwitchStep::Standby;
        }
        NodeAnswer::Unverified(_) => return SwitchStep::Spawn,
        NodeAnswer::Rust(_) => {}
    }
    goat2_mesh::pen::report_rust_daemon(home, true);
    // the yield and the wait for its effect share one grace period; only a socket that is gone for certain, or a Go
    // daemon that answers, ends it (a probe that times out or fails is not proof that the Rust daemon went away)
    let deadline = tokio::time::Instant::now() + cx.graceful;
    let within = || {
        cx.probe_timeout
            .min(deadline.saturating_duration_since(tokio::time::Instant::now()))
            .max(Duration::from_millis(5))
    };
    let yielded = tokio::time::timeout(within(), probe.yield_rust())
        .await
        .map_err(|_| "impl.yield timed out".to_owned())
        .and_then(|r| r);
    let outcome = match yielded {
        Err(e) => Err(e),
        Ok(()) => loop {
            match tokio::time::timeout(within(), probe.identify()).await {
                Ok(NodeAnswer::Absent(_)) => break Ok(SwitchStep::Spawn),
                Ok(NodeAnswer::Go(status)) => break Ok(SwitchStep::Attach(status)),
                _ => {}
            }
            if tokio::time::Instant::now() >= deadline {
                break Err("its socket did not go away after impl.yield".to_owned());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        },
    };
    match outcome {
        Ok(step) => gone(step),
        Err(e) => {
            report(Some(format!(
                "a goat2-pen-rust daemon runs this node and did not yield ({e}); run goat2-pen-rust yield"
            )));
            SwitchStep::Standby
        }
    }
}

/// What `GOAT_PEN_IMPL` means for this host's Pen at start, with its diagnostics reporter.
pub struct ImplStart {
    /// Row 1: `rust` was selected and its executable is not on this machine. Pen stays off for this host: no service
    /// loop, no supervisor, no adoption, no Go instead (D5).
    pub pen_off: bool,
    /// Reports GOAT_PEN_IMPL problems into diagnostics with the selection and the resolved executable (D10).
    pub report: Option<Report<Option<String>>>,
}

/// Reads this process's selection, resolves its executable, says an ignored value or a missing Rust executable once
/// in diagnostics (and the log), and answers whether Pen stays off.
pub fn impl_start(
    channel: PenChannel,
    diagnostics: Option<&goat2_host_diagnostics::HostDiagnostics>,
) -> ImplStart {
    impl_start_with(
        goat2_mesh::pen::impl_selection(),
        channel,
        diagnostics,
        |s| crate::pen_links::pen_binary_for(channel, s),
    )
}

/// [impl_start] for an explicit selection and executable lookup (tests answer for them).
pub fn impl_start_with(
    selection: &goat2_mesh::pen::ImplSelection,
    channel: PenChannel,
    diagnostics: Option<&goat2_host_diagnostics::HostDiagnostics>,
    find: impl FnOnce(&goat2_mesh::pen::ImplSelection) -> Option<PathBuf>,
) -> ImplStart {
    use goat2_host_diagnostics::host_diagnostics::PenImplReport;
    let binary = find(selection);
    let pen_off = selection.is_rust() && binary.is_none();
    let missing = pen_off.then(|| goat2_mesh::pen::rust_binary_missing(channel));
    if let Some(warning) = selection.warning() {
        tracing::warn!(%warning, "GOAT_PEN_IMPL ignored");
    }
    if let Some(missing) = &missing {
        tracing::warn!(%missing, "Pen stays off for this host");
    }
    let report = diagnostics.cloned().map(|d| {
        let (selected, ignored) = (selection.requested.as_str(), selection.ignored.clone());
        Report(std::sync::Arc::new(move |problem: Option<String>| {
            d.report_pen_impl(PenImplReport::of(
                selected,
                ignored.as_deref(),
                binary.as_deref(),
                problem,
            ))
        })
            as std::sync::Arc<dyn Fn(Option<String>) + Send + Sync>)
    });
    if let Some(r) = &report {
        (r.0)(missing);
    }
    ImplStart { pen_off, report }
}

/// A restarted service node is up once a node other than `old_pid` answers status, within 20 s.
pub struct ProbeReady<'a> {
    pub probe: &'a dyn SwitchProbe,
    pub timeout: Duration,
    pub old_pid: Option<u32>,
}

impl NodeReady for ProbeReady<'_> {
    fn wait_ready<'b>(&'b self) -> ProbeFuture<'b, bool> {
        Box::pin(async move {
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while std::time::Instant::now() < deadline {
                let answer = tokio::time::timeout(self.timeout, self.probe.identify()).await;
                if let Ok(NodeAnswer::Go(s) | NodeAnswer::Rust(s)) = answer
                    && (s.pid.is_none() || s.pid != self.old_pid)
                {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            false
        })
    }
}

/// Stops a node no service manager runs, so the supervisor starts the bundled goat2-pen; an error when it still
/// answers after `graceful`.
pub async fn stop_unmanaged(
    probe: &dyn SwitchProbe,
    pid: Option<u32>,
    probe_timeout: Duration,
    graceful: Duration,
) -> Result<String, String> {
    probe.stop_external(pid).await?;
    let deadline = std::time::Instant::now() + graceful;
    let alive = || async {
        matches!(
            tokio::time::timeout(
                probe_timeout.max(Duration::from_millis(5)),
                probe.identify()
            )
            .await,
            Ok(NodeAnswer::Go(_) | NodeAnswer::Rust(_))
        )
    };
    while alive().await {
        if std::time::Instant::now() >= deadline {
            return Err("the node still answers after it was asked to stop".into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Ok("stopped it".into())
}

#[cfg(test)]
#[path = "pen_node_tests.rs"]
mod tests;
