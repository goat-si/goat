//! Service definition rendering and Linux user-service management.
//! Derived from v1 bootService.ts:95-205 and Pen service_task.go:27-79 @ 916b5ccc1b2.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

pub mod activate;
pub mod auto_update;
pub mod definitions;
pub mod env;
pub mod fleet_latest;
pub mod fleet_member;
pub mod fleet_updater;
pub mod launchd;
pub mod opencodex_child_link;
pub mod opencodex_child_sync;
pub mod opencodex_home_links;
pub mod runtime_install;
pub mod runtime_install_windows;
pub mod runtime_providers;
pub mod runtime_update_failure;
#[cfg(unix)]
pub mod stable_install;
pub mod systemd;
pub mod task;
pub mod updater;
pub mod updater_fence;
pub mod windows;
#[cfg(windows)]
pub mod windows_console;
pub mod windows_data_dir;
pub mod windows_detached;
pub mod windows_process;
pub mod windows_stable;

// Advisory lock serializes GOAT commands. An unrelated editor that ignores it is outside this guarantee.
#[cfg(unix)]
pub(crate) fn lock_unit(
    path: &Path,
    deadline: std::time::Instant,
) -> Result<std::fs::File, String> {
    use std::os::unix::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| format!("service lock: {e}"))?;
    if !f.metadata().map_err(|e| e.to_string())?.is_file() {
        return Err("service lock is not a regular file".into());
    }
    use std::os::fd::AsRawFd;
    loop {
        // SAFETY: f is an open descriptor owned by this scope.
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(f);
        }
        let e = std::io::Error::last_os_error();
        if e.kind() != std::io::ErrorKind::WouldBlock {
            return Err(format!("service lock: {e}"));
        }
        if std::time::Instant::now() >= deadline {
            return Err("service lock timed out".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}
#[cfg(windows)]
pub(crate) fn lock_unit(
    path: &Path,
    deadline: std::time::Instant,
) -> Result<std::fs::File, String> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    loop {
        match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
        {
            Ok(file) => {
                let meta = file.metadata().map_err(|e| format!("service lock: {e}"))?;
                if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                    return Err("service lock is not a regular file".into());
                }
                return Ok(file);
            }
            Err(e) if e.raw_os_error() == Some(32) => {
                if std::time::Instant::now() >= deadline {
                    return Err("service lock timed out".into());
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(e) => return Err(format!("service lock: {e}")),
        }
    }
}
#[cfg(not(any(unix, windows)))]
pub(crate) fn lock_unit(_: &Path, _: std::time::Instant) -> Result<std::fs::File, String> {
    Err("service management is not supported on this OS".into())
}

/// Dispatch to the service manager supported by this operating system.
pub fn dispatch(
    command: systemd::ServiceCommand,
    dir: &Path,
) -> Result<serde_json::Value, (i32, String)> {
    #[cfg(target_os = "macos")]
    {
        launchd::dispatch(command, dir)
    }
    #[cfg(windows)]
    {
        windows::dispatch(command, dir)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        systemd::dispatch(command, dir, std::env::consts::OS)
    }
}

/// Print a service command's JSON report, or its error and exit with its code (`goat2-host service`).
pub fn print_report(result: Result<serde_json::Value, (i32, String)>) {
    match result {
        Ok(report) => println!("{report}"),
        Err((code, err)) => {
            eprintln!("goat2-host service: {err}");
            std::process::exit(code);
        }
    }
}

/// Re-register a running managed service at a newly staged version.
pub fn update(
    dir: &Path,
    prefix: &Path,
    exe: &Path,
    version: &str,
) -> Result<serde_json::Value, (i32, String)> {
    #[cfg(target_os = "macos")]
    {
        launchd::update(dir, prefix, exe, version)
    }
    #[cfg(windows)]
    {
        windows::update(dir, prefix, exe, version)
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        systemd::update(dir, prefix, exe, version)
    }
}

pub fn status_for_update(dir: &Path, prefix: &Path) -> Result<serde_json::Value, (i32, String)> {
    #[cfg(windows)]
    {
        windows::status_for_update(dir, prefix)
    }
    #[cfg(not(windows))]
    {
        let _ = prefix;
        dispatch(systemd::ServiceCommand::Status, dir)
    }
}

/// Which service manager this OS uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Manager {
    Launchd,
    Systemd,
    Task,
}

impl Manager {
    pub fn for_this_os() -> Option<Self> {
        match std::env::consts::OS {
            "macos" => Some(Self::Launchd),
            "linux" => Some(Self::Systemd),
            "windows" => Some(Self::Task),
            _ => None,
        }
    }
}

/// What a service starts.
#[derive(Debug, Clone)]
pub struct Spec {
    pub exe: PathBuf,
    pub data_dir: PathBuf,
    pub port: u16,
    /// PATH for the server and the agent CLIs it starts.
    pub path_env: String,
}

fn home() -> Option<PathBuf> {
    crate::config::home_dir()
}

/// Every definition file this module writes carries this text; a file at our path without it is
/// someone else's and is never overwritten or removed.
pub(crate) const MARKER: &str = "GOAT 2 server (goat2-host service)";

/// Size ceiling for `<data_dir>/service.log` before in-place tail rotation (2 MiB).
pub const SERVICE_LOG_MAX_BYTES: u64 = 2 * 1024 * 1024;
/// Tail retained in `<data_dir>/service.log` when rotated (512 KiB, aligned to a line boundary).
pub const SERVICE_LOG_KEEP_BYTES: u64 = 512 * 1024;

/// Bounds `<data_dir>/service.log` in place when it exceeds [SERVICE_LOG_MAX_BYTES], keeping at
/// most [SERVICE_LOG_KEEP_BYTES] of the most recent lines. Intended to be called only while holding
/// the service lock and while the managed service is confirmed stopped, so no extra files appear
/// in `data_dir` and the next start appends cleanly to the rotated file.
pub fn rotate_service_log(data_dir: &Path) -> std::io::Result<bool> {
    rotate_service_log_with_limits(data_dir, SERVICE_LOG_MAX_BYTES, SERVICE_LOG_KEEP_BYTES)
}

/// [rotate_service_log] with explicit size limits. Refuses symlinks and non-regular files.
pub fn rotate_service_log_with_limits(
    data_dir: &Path,
    max_bytes: u64,
    keep_bytes: u64,
) -> std::io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom, Write};

    if max_bytes == 0 {
        return Ok(false);
    }
    let path = data_dir.join("service.log");
    let pre_meta = match std::fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if !pre_meta.is_file() || pre_meta.file_type().is_symlink() || pre_meta.len() <= max_bytes {
        return Ok(false);
    }

    let mut open_opts = std::fs::OpenOptions::new();
    open_opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open_opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let mut file = open_opts.open(&path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() <= max_bytes {
        return Ok(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.dev() != pre_meta.dev() || meta.ino() != pre_meta.ino() {
            return Ok(false);
        }
    }

    let keep = keep_bytes.min(max_bytes);
    let mut tail = Vec::new();
    if keep > 0 {
        let start = meta.len().saturating_sub(keep);
        file.seek(SeekFrom::Start(start))?;
        Read::take(file, keep).read_to_end(&mut tail)?;
    } else {
        drop(file);
    }

    let retained = match tail.iter().position(|&b| b == b'\n') {
        Some(pos) if pos + 1 < tail.len() => &tail[pos + 1..],
        _ => &tail[..],
    };

    let tmp = data_dir.join(format!(
        ".service.log.rotate-{}",
        uuid::Uuid::new_v4().simple()
    ));
    let mut write_opts = std::fs::OpenOptions::new();
    write_opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        write_opts.mode(0o600);
    }
    let mut out = write_opts.open(&tmp)?;
    let write_res = out.write_all(retained).and_then(|()| out.sync_all());
    drop(out);
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }

    // Re-check destination identity right before replacing so we never swap over a newly-placed
    // symlink or unrelated file.
    let current_meta = match std::fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(err) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }
    };
    let still_same = current_meta.is_file() && !current_meta.file_type().is_symlink();
    #[cfg(unix)]
    let still_same = {
        use std::os::unix::fs::MetadataExt;
        still_same && current_meta.dev() == meta.dev() && current_meta.ino() == meta.ino()
    };
    if !still_same {
        let _ = std::fs::remove_file(&tmp);
        return Ok(false);
    }

    if let Err(err) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(true)
}

/// `None` for the default data dir (`~/.goat2`), else 8 hex of its path's SHA-256.
pub fn suffix(data_dir: &Path) -> Option<String> {
    if home().is_some_and(|h| h.join(".goat2") == data_dir) {
        return None;
    }
    Some(path_hash(data_dir))
}

fn path_hash(data_dir: &Path) -> String {
    let digest = Sha256::digest(data_dir.to_string_lossy().as_bytes());
    digest[..4].iter().map(|b| format!("{b:02x}")).collect()
}

/// Launchd label, with a data-directory hash for non-default directories.
pub fn label(data_dir: &Path) -> String {
    match suffix(data_dir) {
        None => "si.goat.goat2.host".to_owned(),
        Some(s) => format!("si.goat.goat2.host.{s}"),
    }
}

/// systemd unit and Windows task base name, distinct from v1 and Pen.
pub fn unit_base(data_dir: &Path) -> String {
    match suffix(data_dir) {
        None => "goat2-host".to_owned(),
        Some(s) => format!("goat2-host-{s}"),
    }
}

fn bad_text(s: &str) -> bool {
    s.chars().any(|c| (c as u32) < 0x20 || c == '\u{7f}')
}

fn xml_text(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// systemd quoted word (Pen `systemdWord`): \\ and \" inside double quotes, %% for a literal %.
fn systemd_word(s: &str) -> String {
    format!(
        "\"{}\"",
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
    )
}

fn args(spec: &Spec) -> Vec<String> {
    let mut out = vec![
        "serve".to_owned(),
        "--wait".to_owned(),
        "--data-dir".to_owned(),
        spec.data_dir.to_string_lossy().into_owned(),
    ];
    if spec.port != 0 {
        out.extend(["--port".to_owned(), spec.port.to_string()]);
    }
    out
}

fn check(spec: &Spec, forbidden: &[char], what: &str) -> Result<(), String> {
    if bad_text(&spec.path_env) {
        return Err(format!(
            "cannot write a {what} with this PATH: it has control characters (a newline would split the {what})"
        ));
    }
    for path in [&spec.exe, &spec.data_dir] {
        if !path.is_absolute() {
            return Err(format!(
                "{what} requires an absolute path: {}",
                path.display()
            ));
        }
        let Some(value) = path.to_str() else {
            return Err(format!(
                "cannot write a {what} that starts {path:?} exactly (not UTF-8); use a path without such bytes"
            ));
        };
        if bad_text(value) || value.contains(forbidden) {
            return Err(format!(
                "cannot write a {what} that starts {value:?} exactly (control characters or {forbidden:?}); use a path without them"
            ));
        }
    }
    Ok(())
}

/// launchd property list (v1 `si.goat.pen.plist`).
pub fn render_plist(spec: &Spec) -> Result<String, String> {
    render_plist_with(spec, true)
}

/// The plist the previous build wrote (no allocator settings). The launchd manager still owns it,
/// and its next install or update rewrites it as [render_plist].
pub fn render_plist_previous(spec: &Spec) -> Result<String, String> {
    render_plist_with(spec, false)
}

fn render_plist_with(spec: &Spec, malloc_env: bool) -> Result<String, String> {
    check(spec, &[], "launchd job")?;
    let label = label(&spec.data_dir);
    let mut program = vec![spec.exe.to_string_lossy().into_owned()];
    program.extend(args(spec));
    let program: String = program
        .iter()
        .map(|a| format!("\t\t<string>{}</string>\n", xml_text(a)))
        .collect();
    let log = spec.data_dir.join("service.log");
    let log = xml_text(&log.to_string_lossy());
    let path_env = xml_text(&spec.path_env);
    let home = home().ok_or("no HOME for launchd working directory")?;
    let working_dir = home
        .to_str()
        .filter(|s| home.is_absolute() && !bad_text(s))
        .ok_or("launchd requires an absolute UTF-8 HOME without control characters")?;
    let working_dir = xml_text(working_dir);
    let unit = xml_text(&format!("{label}.plist"));
    let malloc_env = if malloc_env {
        let mut block: String = env::HOST_MALLOC_ENV
            .iter()
            .map(|(key, value)| format!("\t\t<key>{key}</key>\n\t\t<string>{value}</string>\n"))
            .collect();
        let names: Vec<&str> = env::HOST_MALLOC_ENV.iter().map(|(key, _)| *key).collect();
        block.push_str(&format!(
            "\t\t<key>{}</key>\n\t\t<string>{}</string>\n",
            env::HOST_MALLOC_MARKER,
            names.join(",")
        ));
        block
    } else {
        String::new()
    };
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- {MARKER} -->
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{label}</string>
	<key>ProgramArguments</key>
	<array>
{program}	</array>
	<key>EnvironmentVariables</key>
	<dict>
		<key>PATH</key>
		<string>{path_env}</string>
		<key>GOAT2_HOST_OWNER</key>
		<string>service</string>
		<key>GOAT2_SERVICE_UNIT</key>
		<string>{unit}</string>
{malloc_env}	</dict>
	<key>WorkingDirectory</key>
	<string>{working_dir}</string>
	<key>ProcessType</key>
	<string>Interactive</string>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<true/>
	<key>ThrottleInterval</key>
	<integer>5</integer>
	<key>ExitTimeOut</key>
	<integer>90</integer>
	<key>StandardOutPath</key>
	<string>{log}</string>
	<key>StandardErrorPath</key>
	<string>{log}</string>
</dict>
</plist>
"#
    ))
}

/// systemd user unit (v1 `pen.service`).
pub fn render_unit(spec: &Spec) -> Result<String, String> {
    check(spec, &[], "systemd unit")?;
    let mut words = vec![systemd_word(&spec.exe.to_string_lossy())];
    words.extend(args(spec).iter().map(|a| systemd_word(a)));
    // The ':' command prefix disables environment expansion of literal dollar signs.
    let exec_prefix = if words.iter().any(|word| word.contains('$')) {
        ":"
    } else {
        ""
    };
    let exec = format!("{exec_prefix}{}", words.join(" "));
    let path_env = systemd_word(&format!("PATH={}", spec.path_env));
    let unit_name = format!("{}.service", unit_base(&spec.data_dir));
    Ok(format!(
        "# goat2-host service: data-dir={}\n[Unit]\nDescription={MARKER}\nAfter=network-online.target\nWants=network-online.target\nStartLimitIntervalSec=300\nStartLimitBurst=5\n\n[Service]\nWorkingDirectory=%h\nExecStart={exec}\nEnvironment={path_env}\nEnvironment=GOAT2_HOST_OWNER=service\nEnvironment=GOAT2_SERVICE_UNIT={unit_name}\nKillMode=mixed\nKillSignal=SIGTERM\nRestartKillSignal=SIGTERM\nFinalKillSignal=SIGKILL\nSendSIGKILL=yes\nSendSIGHUP=no\nOOMPolicy=continue\nCPUWeight=1000\nIOWeight=1000\nMemoryLow=1536M\nManagedOOMPreference=avoid\nRestart=always\nRestartSec=5\nStandardOutput=append:{}\nStandardError=append:{}\n\n[Install]\nWantedBy=default.target\n",
        spec.data_dir.display(),
        spec.data_dir
            .join("service.log")
            .to_string_lossy()
            .replace('%', "%%"),
        spec.data_dir
            .join("service.log")
            .to_string_lossy()
            .replace('%', "%%")
    ))
}

/// Frozen S4b systemd renderer, kept for exact recognition and safe migration.
pub(crate) fn render_unit_s4b(spec: &Spec) -> Result<String, String> {
    check(spec, &['$'], "systemd unit")?;
    let mut words = vec![systemd_word(&spec.exe.to_string_lossy())];
    words.extend(args(spec).iter().map(|a| systemd_word(a)));
    let exec = words.join(" ");
    let path_env = systemd_word(&format!("PATH={}", spec.path_env));
    let unit_name = format!("{}.service", unit_base(&spec.data_dir));
    Ok(format!(
        "# goat2-host service: data-dir={}\n[Unit]\nDescription={MARKER}\nAfter=network-online.target\nWants=network-online.target\nStartLimitIntervalSec=300\nStartLimitBurst=5\n\n[Service]\nWorkingDirectory=%h\nExecStart={exec}\nEnvironment={path_env}\nEnvironment=GOAT2_HOST_OWNER=service\nEnvironment=GOAT2_SERVICE_UNIT={unit_name}\nKillMode=mixed\nOOMPolicy=continue\nCPUWeight=1000\nIOWeight=1000\nMemoryLow=1536M\nManagedOOMPreference=avoid\nRestart=always\nRestartSec=5\nStandardOutput=append:{}\nStandardError=append:{}\n\n[Install]\nWantedBy=default.target\n",
        spec.data_dir.display(),
        spec.data_dir
            .join("service.log")
            .to_string_lossy()
            .replace('%', "%%"),
        spec.data_dir
            .join("service.log")
            .to_string_lossy()
            .replace('%', "%%")
    ))
}

/// Task Scheduler definition (v1 `pen-task.xml`). Task Scheduler expands %VAR% without an escape,
/// so a path with % is refused (as Pen does).
pub fn render_task(spec: &Spec, account: &str) -> Result<String, String> {
    render_named_task(spec, account, &windows_task_name(&spec.data_dir))
}

fn render_named_task(spec: &Spec, account: &str, name: &str) -> Result<String, String> {
    check(spec, &['%', '"'], "task")?;
    if account.is_empty() || bad_text(account) {
        return Err("task requires an account without control characters".into());
    }
    let mut task_args = args(spec);
    task_args.extend(["--service-unit".to_owned(), name.to_owned()]);
    let arguments: Vec<String> = task_args.iter().map(|a| win_quote(a)).collect();
    let (exe, user, arguments, uri, description) = (
        xml_text(&spec.exe.to_string_lossy()),
        xml_text(account),
        xml_text(&arguments.join(" ")),
        xml_text(name),
        xml_text(&format!("{MARKER}: data-dir={}", spec.data_dir.display())),
    );
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <URI>{uri}</URI>
    <Description>{description}</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>false</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>5</Priority>
    <RestartOnFailure>
      <Interval>PT1M</Interval>
      <Count>999</Count>
    </RestartOnFailure>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
      <Arguments>{arguments}</Arguments>
    </Exec>
  </Actions>
</Task>
"#
    ))
}

/// Task Scheduler path for this data directory.
pub fn windows_task_name(data_dir: &Path) -> String {
    format!("\\GOAT 2\\{}", unit_base(data_dir))
}

/// Encode a Task Scheduler XML document as UTF-16LE with the required byte-order mark.
/// Pen uses the same encoding in `pen/internal/cli/service_task.go:82-94`.
pub fn task_xml_utf16(xml: &str) -> Vec<u8> {
    let mut bytes = vec![0xff, 0xfe];
    bytes.extend(xml.encode_utf16().flat_map(u16::to_le_bytes));
    bytes
}

/// One Windows command-line argument (CommandLineToArgvW rules): quoted, backslashes doubled only
/// where they precede a quote, including the closing one (`D:\` becomes `"D:\\"`).
pub fn win_quote(arg: &str) -> String {
    let mut out = String::from("\"");
    let mut backslashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.push_str(&"\\".repeat(backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.push_str(&"\\".repeat(backslashes * 2));
    out.push('"');
    out
}

/// Windows task name: `<base>-<short account>-<hash>` (v1 `taskName`: task names are machine-wide).
pub fn task_name(data_dir: &Path, account: &str) -> String {
    format!("{}-{}", unit_base(data_dir), account_suffix(account))
}

/// `<short account>-<hash>`, which keeps two accounts' tasks apart (Pen's logon task ends the same way).
pub(crate) fn account_suffix(account: &str) -> String {
    let short = account
        .rsplit('\\')
        .next()
        .unwrap_or(account)
        .to_lowercase();
    let mut name = String::new();
    let mut dash = false;
    for c in short.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            name.push(c);
            dash = false;
        } else if !dash {
            name.push('-');
            dash = true;
        }
    }
    let digest = Sha256::digest(account.to_lowercase().as_bytes());
    let hash: String = digest[..4].iter().map(|b| format!("{b:02x}")).collect();
    format!("{name}-{hash}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An absolute path on this platform: `/opt/x` on Unix, `C:/opt/x` on Windows (where `/opt/x` has no drive).
    pub(crate) fn abs(posix: &str) -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(format!("C:{posix}"))
        } else {
            PathBuf::from(posix)
        }
    }

    #[test]
    fn task_xml_escapes_values_and_encodes_utf16le() {
        let spec = Spec {
            exe: abs("/opt/a&b/goat2-host.exe"),
            data_dir: abs("/home/한<글/data"),
            port: 0,
            path_env: "/bin".into(),
        };
        let xml = render_task(&spec, "DOMAIN\\a&b").unwrap();
        assert!(xml.contains("/opt/a&amp;b/goat2-host.exe"));
        assert!(xml.contains("/home/한&lt;글/data"));
        assert!(xml.contains("DOMAIN\\a&amp;b"));
        assert!(xml.contains(&format!("<URI>{}</URI>", windows_task_name(&spec.data_dir))));
        let drive = if cfg!(windows) { "C:" } else { "" };
        assert!(xml.contains(&format!("data-dir={drive}/home/한&lt;글/data")));
        assert!(xml.contains("&quot;--service-unit&quot;"));
        let bytes = task_xml_utf16(&xml);
        assert_eq!(&bytes[..2], &[0xff, 0xfe]);
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect();
        assert_eq!(String::from_utf16(&units).unwrap(), xml);
        assert!(render_task(&spec, "bad\naccount").is_err());
        assert!(render_task(&spec, "").is_err());
    }
    #[test]
    fn names_are_stable_and_distinct_from_v1_and_pen() {
        let d = home().unwrap().join(".goat2");
        assert_eq!(unit_base(&d), "goat2-host");
        assert_eq!(label(&d), "si.goat.goat2.host");
        let other = d.join("other");
        assert_ne!(unit_base(&d), unit_base(&other));
        assert_eq!(unit_base(&other), unit_base(&other));
    }
    // launchd (macOS) and systemd (other Unix) are only used on Unix; their renderers take Unix paths.
    #[cfg(unix)]
    #[test]
    fn plist_escapes_values_and_sets_service_environment() {
        let spec = Spec {
            exe: "/opt/a&b/goat2-host".into(),
            data_dir: "/home/a<b/data".into(),
            port: 0,
            path_env: "/opt/\"tools\":/bin".into(),
        };
        let plist = render_plist(&spec).unwrap();
        assert!(plist.contains("/opt/a&amp;b/goat2-host"));
        assert!(plist.contains("/home/a&lt;b/data"));
        assert!(plist.contains("/opt/&quot;tools&quot;:/bin"));
        assert!(plist.contains("<key>GOAT2_HOST_OWNER</key>\n\t\t<string>service</string>"));
        assert!(plist.contains(&format!("<string>{}.plist</string>", label(&spec.data_dir))));
        assert!(plist.contains("<key>WorkingDirectory</key>"));
        assert!(plist.contains("<key>ProcessType</key>\n\t<string>Interactive</string>"));
        // The host's allocator settings, and the marker that lets the host drop them for its
        // children (env.rs take_host_malloc_env).
        assert!(plist.contains("<key>MallocSpaceEfficient</key>\n\t\t<string>1</string>"));
        assert!(plist.contains("<key>MallocNanoZone</key>\n\t\t<string>0</string>"));
        assert!(plist.contains(
            "<key>GOAT2_HOST_MALLOC_ENV</key>\n\t\t<string>MallocSpaceEfficient,MallocNanoZone</string>"
        ));
        assert_eq!(
            env::marked_malloc_keys("MallocSpaceEfficient,MallocNanoZone").len(),
            env::HOST_MALLOC_ENV.len()
        );
        // The previous render is the same job without those three entries.
        let previous = render_plist_previous(&spec).unwrap();
        assert!(!previous.contains("Malloc"));
        assert_eq!(
            plist
                .replace("\t\t<key>MallocSpaceEfficient</key>\n\t\t<string>1</string>\n", "")
                .replace("\t\t<key>MallocNanoZone</key>\n\t\t<string>0</string>\n", "")
                .replace(
                    "\t\t<key>GOAT2_HOST_MALLOC_ENV</key>\n\t\t<string>MallocSpaceEfficient,MallocNanoZone</string>\n",
                    ""
                ),
            previous
        );
    }
    #[test]
    fn service_definitions_quote_paths_and_keep_v1_restart_settings() {
        let spec = Spec {
            exe: abs("/opt/a b/host"),
            data_dir: abs("/home/a b/data%"),
            port: 0,
            path_env: "/usr/bin:/bin".into(),
        };
        // systemd and launchd are only used on Unix.
        #[cfg(unix)]
        {
            let unit = render_unit(&spec).unwrap();
            assert!(unit.contains(
                "ExecStart=\"/opt/a b/host\" \"serve\" \"--wait\" \"--data-dir\" \"/home/a b/data%%\""
            ));
            assert!(unit.contains("WorkingDirectory=%h"));
            assert!(unit.contains("IOWeight=1000"));
            assert!(unit.contains("ManagedOOMPreference=avoid"));
            assert!(unit.contains("KillMode=mixed"));
            assert!(unit.contains("Restart=always\nRestartSec=5"));
            let plist = render_plist(&spec).unwrap();
            assert!(plist.contains("<key>ExitTimeOut</key>\n\t<integer>90</integer>"));
        }
        // Task Scheduler expands %VAR%, so a task refuses the % in the data dir.
        let err = render_task(&spec, "EXAMPLE\\user").unwrap_err();
        assert!(err.contains('%'), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn systemd_exec_start_keeps_literal_dollars() {
        let spec = Spec {
            exe: abs("/opt/goat $USER/goat2-host"),
            data_dir: abs("/home/a b/data ${HOME}%"),
            port: 0,
            path_env: "/usr/bin:/bin".into(),
        };
        let unit = render_unit(&spec).unwrap();
        assert!(unit.contains(
            "ExecStart=:\"/opt/goat $USER/goat2-host\" \"serve\" \"--wait\" \"--data-dir\" \"/home/a b/data ${HOME}%%\""
        ));
        assert!(render_unit_s4b(&spec).is_err());
    }

    #[test]
    fn rotate_service_log_bounds_oversized_log_in_place_without_extra_files() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("service.log");
        // Missing log or zero max_bytes is a no-op.
        assert!(!rotate_service_log_with_limits(dir.path(), 128, 64).unwrap());
        assert!(!rotate_service_log_with_limits(dir.path(), 0, 64).unwrap());

        // Under-limit log is left untouched.
        std::fs::write(&log, "line 1\nline 2\n").unwrap();
        assert!(!rotate_service_log_with_limits(dir.path(), 128, 64).unwrap());
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "line 1\nline 2\n");

        // Oversized log is rotated in place keeping a clean newline-aligned tail.
        let mut content = String::new();
        for i in 0..40 {
            content.push_str(&format!("entry-{i:03}-payload\n"));
        }
        std::fs::write(&log, &content).unwrap();
        assert!(rotate_service_log_with_limits(dir.path(), 200, 100).unwrap());
        let after = std::fs::read_to_string(&log).unwrap();
        assert!(after.len() <= 100, "rotated size: {}", after.len());
        assert!(after.ends_with("entry-039-payload\n"), "{after:?}");
        assert!(
            after.starts_with("entry-"),
            "retained tail must start on a clean line boundary: {after:?}"
        );
        // No sidecar backup or temp files remain in data_dir.
        let entries: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["service.log"]);
    }

    #[cfg(unix)]
    #[test]
    fn rotate_service_log_refuses_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("outside.txt");
        let payload = "x".repeat(512);
        std::fs::write(&target, &payload).unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join("service.log")).unwrap();
        assert!(!rotate_service_log_with_limits(dir.path(), 100, 50).unwrap());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), payload);
    }
}
