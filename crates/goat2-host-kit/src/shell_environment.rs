//! The host's own environment at start: the login shell's for a headless host (ported from GOAT 1), and the
//! folders provider CLIs are usually in for every host. Called only before threads start.
#[cfg(unix)]
mod posix {
    use std::collections::{HashMap, HashSet};
    use std::ffi::CStr;
    use std::io::{self, Read};
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use goat2_engine_api::vault_fence::{
        FENCE_START_TIMEOUT, FenceDecision, FenceRequest, FenceScope, FenceStartError,
        FencedCommand, installed,
    };

    use crate::fenced_start::remove_code_variables;

    const NAMES: [&str; 12] = [
        "PATH",
        "__MISE_DIFF",
        "FNM_MULTISHELL_PATH",
        "JAVA_HOME",
        "NVM_DIR",
        "FNM_DIR",
        "VOLTA_HOME",
        "PNPM_HOME",
        "BUN_INSTALL",
        "N_PREFIX",
        "MISE_DATA_DIR",
        "NODE_EXTRA_CA_CERTS",
    ];
    /// Taken from the shell when this process has none (cli_dirs roots + corporate CA bundle).
    const FILLED_START: usize = 4;

    const ACCOUNT_TIMEOUT: Duration = Duration::from_secs(2);
    // Cold cache miss cap: 5s first attempt + 5s retry + 2s launchctl fallback.
    const STARTUP_BUDGET: Duration = Duration::from_secs(12);
    type Account = (Option<String>, Option<String>);
    static STARTUP: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    static ACCOUNT: AccountCache = AccountCache(std::sync::OnceLock::new());

    struct AccountCache(std::sync::OnceLock<Option<Account>>);

    impl AccountCache {
        fn get(
            &self,
            timeout: Duration,
            lookup: impl FnOnce() -> Account + Send + 'static,
        ) -> Option<Account> {
            self.0.get_or_init(|| {
                let (sender, receiver) = std::sync::mpsc::channel();
                if std::thread::Builder::new().name("account-lookup".into()).spawn(move || {
                    let _ = sender.send(lookup());
                }).is_err() {
                    eprintln!("goat2-host: could not start account lookup");
                    return None;
                }
                match receiver.recv_timeout(timeout) {
                    Ok(account) => Some(account),
                    Err(_) => {
                        eprintln!("goat2-host: account lookup did not finish; keeping inherited environment");
                        None
                    }
                }
            }).clone()
        }
    }

    fn lookup_account() -> Account {
        // SAFETY: getpwuid_r writes only to our owned buffers; never accesses Rust's env API.
        unsafe {
            let (mut record, mut result, mut size) =
                (std::mem::zeroed(), std::ptr::null_mut(), 16 * 1024);
            loop {
                let mut buf = vec![0u8; size];
                let rc = libc::getpwuid_r(
                    libc::getuid(),
                    &mut record,
                    buf.as_mut_ptr().cast(),
                    buf.len(),
                    &mut result,
                );
                if rc == libc::ERANGE && size < 1024 * 1024 {
                    size *= 2;
                    continue;
                }
                if rc != 0 || result.is_null() {
                    return (None, None);
                }
                let read = |p: *const libc::c_char| {
                    (!p.is_null()).then(|| CStr::from_ptr(p).to_string_lossy().into_owned())
                };
                return (read(record.pw_dir), read(record.pw_shell));
            }
        }
    }

    fn account() -> Option<Account> {
        let deadline = *STARTUP.get_or_init(Instant::now) + STARTUP_BUDGET;
        let limit = ACCOUNT_TIMEOUT.min(deadline.saturating_duration_since(Instant::now()));
        ACCOUNT.get(limit, lookup_account)
    }

    fn restored_home(
        home: Option<String>,
        account: impl FnOnce() -> Option<Account>,
    ) -> Option<String> {
        if home.as_deref().is_some_and(|v| !v.trim().is_empty()) {
            return home;
        }
        account()
            .and_then(|v| v.0)
            .filter(|v| !v.is_empty())
            .or(home)
    }

    pub fn restore_home() {
        STARTUP.get_or_init(Instant::now);
        let home = std::env::var("HOME").ok();
        let restored = restored_home(home.clone(), account);
        if restored != home {
            if let Some(value) = restored {
                // SAFETY: account lookup completed before this change; the helper uses no env API.
                unsafe { std::env::set_var("HOME", value) };
            }
        } else if home.as_deref().is_none_or(|v| v.trim().is_empty()) {
            eprintln!("goat2-host: could not restore HOME from the user account");
        }
    }

    fn capture_command(shell: &str, inherited: &str) -> String {
        let name = std::path::Path::new(shell)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        let nu = name.starts_with("nu");
        let fish = name == "fish";
        let debug = ["bash", "zsh", "sh", "ksh", "ksh93"].contains(&name.as_str());
        let fallback = debug || fish || ["dash", "ash"].contains(&name.as_str());
        let mut result = String::new();
        if debug {
            result.push_str("(trap - DEBUG) 2>/dev/null && trap - DEBUG; ");
        }
        if fallback {
            let absolute = inherited
                .split(':')
                .filter(|s| !s.is_empty())
                .map(|s| {
                    std::path::absolute(s)
                        .unwrap_or_else(|_| s.into())
                        .to_string_lossy()
                        .into_owned()
                })
                .collect::<Vec<_>>()
                .join(":")
                .replace('\'', "'\\''");
            let lookup = format!(
                "/bin/sh -c 'command -v printenv || {{ [ -n \"$1\" ] && PATH=\"$1\" command -v printenv; }} || printf %s /usr/bin/printenv' goat '{absolute}'"
            );
            if fish {
                result.push_str(&format!("set -l __GOAT_PRINTENV ({lookup}); "));
            } else {
                result.push_str(&format!("__GOAT_PRINTENV=$({lookup}); "));
            }
        }
        for name in NAMES {
            if nu {
                let default = if name == "PATH" {
                    "if ($env.PATH? | describe | str starts-with 'list') { $env.PATH | each {|p| if ($p | str starts-with '~') { $p | path expand --no-symlink } else { $p } } | str join (char esep) } else { $env.PATH? | default '' }".to_string()
                } else {
                    format!("$env.{name}? | default ''")
                };
                result.push_str(&format!("print '__GOAT_ENV_{name}_START__'; print (if $env.{name}? == null {{ '' }} else if $env.ENV_CONVERSIONS?.{name}?.to_string? != null {{ $env.{name} | do $env.ENV_CONVERSIONS.{name}.to_string $env.{name} }} else {{ {default} }}); print '__GOAT_ENV_{name}_END__'; "));
            } else {
                let value = if fish {
                    format!("printenv {name}; or \"$__GOAT_PRINTENV\" {name}; or true")
                } else if fallback {
                    format!("printenv {name} || \"$__GOAT_PRINTENV\" {name} || true")
                } else {
                    format!("printenv {name} || true")
                };
                result.push_str(&format!("printf '%s\\n' '__GOAT_ENV_{name}_START__'; {value}; printf '%s\\n' '__GOAT_ENV_{name}_END__'; "));
            }
        }
        result
    }

    fn parse(output: &str) -> HashMap<String, String> {
        NAMES
            .into_iter()
            .filter_map(|name| {
                let tail = output.split_once(&format!("__GOAT_ENV_{name}_START__"))?.1;
                let raw = tail.split_once(&format!("__GOAT_ENV_{name}_END__"))?.0;
                let v = raw
                    .strip_prefix("\r\n")
                    .or_else(|| raw.strip_prefix('\n'))
                    .unwrap_or(raw);
                let v = v
                    .strip_suffix("\r\n")
                    .or_else(|| v.strip_suffix('\n'))
                    .unwrap_or(v);
                (!v.is_empty()).then(|| (name.to_string(), v.to_string()))
            })
            .collect()
    }

    const CLEANUP_TIMEOUT: Duration = Duration::from_secs(2);

    // Keep the leader unreaped until the group has been killed: its zombie pins the pgid.
    struct Probe {
        child: Child,
        killed: bool,
    }

    impl Probe {
        fn kill_group(&mut self) {
            if !self.killed {
                // SAFETY: setsid made the unreaped child's PID its process group ID.
                unsafe { libc::kill(-(self.child.id() as libc::pid_t), libc::SIGKILL) };
                self.killed = true;
            }
        }

        fn cleanup_with(
            &mut self,
            timeout: Duration,
            mut reap: impl FnMut(&mut Child) -> io::Result<Option<std::process::ExitStatus>>,
        ) -> io::Result<Option<std::process::ExitStatus>> {
            self.kill_group();
            let deadline = Instant::now() + timeout;
            loop {
                match reap(&mut self.child) {
                    Ok(Some(status)) => return Ok(Some(status)),
                    Ok(None) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(10))
                    }
                    result => return result,
                }
            }
        }
    }

    impl Drop for Probe {
        fn drop(&mut self) {
            if !self.killed
                && !matches!(
                    self.cleanup_with(CLEANUP_TIMEOUT, Child::try_wait),
                    Ok(Some(_))
                )
            {
                eprintln!(
                    "goat2-host: probe cleanup incomplete for pid {}",
                    self.child.id()
                );
            }
        }
    }

    fn exited_unreaped(pid: u32) -> io::Result<bool> {
        // SAFETY: siginfo is zero initialized as required by waitid; pid is our child.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let rc = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if rc == -1 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                Ok(false)
            } else {
                Err(err)
            }
        } else {
            // SAFETY: waitid initialized siginfo; si_pid is zero when no child has exited.
            Ok(unsafe { info.si_pid() } != 0)
        }
    }

    #[derive(Debug)]
    struct RunError {
        error: io::Error,
        cleanup_failed: bool,
    }

    fn run_on_worker(
        timeout: Duration,
        work: impl FnOnce(std::sync::mpsc::Sender<Result<String, RunError>>) + Send + 'static,
    ) -> Result<String, RunError> {
        let (tx, rx) = std::sync::mpsc::channel();
        let failed = |error| RunError {
            error,
            cleanup_failed: true,
        };
        std::thread::Builder::new()
            .name("shell-probe".into())
            .spawn(move || work(tx))
            .map_err(failed)?;
        rx.recv_timeout(timeout).unwrap_or_else(|e| {
            Err(failed(io::Error::other(format!(
                "shell probe worker did not finish: {e}"
            ))))
        })
    }

    fn run(
        program: &str,
        args: &[&str],
        timeout: Duration,
        deadline: Instant,
        start: Start,
    ) -> Result<String, RunError> {
        let program = program.to_owned();
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        // SAFETY: only this helper uses Command's standard environment capture, which uses
        // std's environment lock. On a deadline the caller returns without mutating the
        // environment; otherwise it waits for this helper to finish before any set_var.
        // An abandoned helper does not access environment variables after its spawn.
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(RunError {
                error: io::Error::new(io::ErrorKind::TimedOut, "startup budget exhausted"),
                cleanup_failed: true,
            });
        }
        // The launcher's answer is no part of the shell's own limit, only of the whole budget.
        let answer_timeout = match start {
            Start::Fenced(_) => FENCE_START_TIMEOUT.min(remaining),
            Start::Plain | Start::System => Duration::ZERO,
        };
        let limit = (answer_timeout + timeout + CLEANUP_TIMEOUT).min(remaining);
        run_on_worker(limit, move |sender| {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let on_abandon = |child: &mut Child| {
                let _ = sender.send(Err(RunError {
                    error: io::Error::other("probe cleanup incomplete"),
                    cleanup_failed: true,
                }));
                // Detached worker holds no host locks and eventually reaps a stuck child.
                let _ = child.wait();
            };
            let result = match start {
                Start::Fenced(request) => start_fenced(request, &program, &args, answer_timeout)
                    .and_then(|child| {
                        watch(
                            child,
                            timeout,
                            || Ok(()),
                            CLEANUP_TIMEOUT,
                            Child::try_wait,
                            on_abandon,
                        )
                    }),
                Start::Plain | Start::System => run_with_reaper(
                    (&program, &args),
                    timeout,
                    || Ok(()),
                    CLEANUP_TIMEOUT,
                    Child::try_wait,
                    // Outside spawn_guard (allowlisted in scripts/lib/spawn-guard-allowlist.ts): an abandoned worker
                    // stuck in exec must not hold the process-wide spawn lock.
                    |command| {
                        if matches!(start, Start::System) {
                            remove_code_variables(command);
                        }
                        command.spawn()
                    },
                    on_abandon,
                ),
            };
            let _ = sender.send(result);
        })
    }

    /// How a program is started here.
    enum Start {
        /// As without a Vault fence.
        Plain,
        /// One of the system's own programs, without the fence that is up.
        System,
        Fenced(FenceRequest),
    }

    /// The log is not open yet at this time.
    fn say_why(error: &io::Error) {
        if let Some(refusal) = FenceStartError::of(error) {
            eprintln!("goat2-host: Vault fence: {}", refusal.detail());
        }
    }

    /// A shell behind the Vault fence. It leads a session of its own, as the one of [run_with_reaper] does.
    ///
    /// Its start files can ask for a terminal and get none, which does not stop it. What they leave in its process group
    /// ends with it. Something that made a group of its own lives on, behind the fence.
    fn start_fenced(
        request: FenceRequest,
        program: &str,
        args: &[&str],
        answer_timeout: Duration,
    ) -> Result<Child, RunError> {
        let failed = |error: io::Error| {
            say_why(&error);
            RunError {
                error,
                cleanup_failed: false,
            }
        };
        if !program.starts_with('/') {
            return Err(failed(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the Vault fence needs the full path of a shell",
            )));
        }
        // Nobody reads its error output, and a full pipe would hold up a shell with a lot to say.
        let quiet = [r#"exec "$0" "$@" 2>/dev/null"#, program];
        FencedCommand::new_session(request, "/bin/sh")
            .answer_timeout(answer_timeout)
            .arg("-c")
            .args(quiet)
            .args(args)
            .spawn_std()
            .and_then(|child| child.confirm_blocking())
            .map_err(failed)
    }

    fn run_with_reaper(
        command_spec: (&str, &[&str]),
        timeout: Duration,
        started: impl FnOnce() -> io::Result<()>,
        cleanup_timeout: Duration,
        reap: impl FnMut(&mut Child) -> io::Result<Option<std::process::ExitStatus>>,
        spawn: impl FnOnce(&mut Command) -> io::Result<Child>,
        on_abandon: impl FnOnce(&mut Child),
    ) -> Result<String, RunError> {
        let (program, args) = command_spec;
        let mut command = Command::new(program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        // Kept as a pre_exec hook (allowlisted, scripts/lib/ratchet-source.ts): an interactive login shell in the host's
        // session would take a controlling terminal the host runs from and stop on SIGTTIN, process_group(0) does not
        // prevent that, and std's own setsid forks on macOS too. The macOS fork abort needs another thread inside a
        // libSystem initializer: hydrate runs once in main before the runtime, and only after the account lookup ended.
        // SAFETY: setsid is async-signal-safe and touches no Rust state in the child.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
        let child = spawn(&mut command).map_err(|error| RunError {
            error,
            cleanup_failed: false,
        })?;
        watch(child, timeout, started, cleanup_timeout, reap, on_abandon)
    }

    /// Read what `child`, the leader of a session, writes until it ends, and end the rest of its process group.
    fn watch(
        child: Child,
        timeout: Duration,
        started: impl FnOnce() -> io::Result<()>,
        cleanup_timeout: Duration,
        reap: impl FnMut(&mut Child) -> io::Result<Option<std::process::ExitStatus>>,
        on_abandon: impl FnOnce(&mut Child),
    ) -> Result<String, RunError> {
        let mut probe = Probe {
            child,
            killed: false,
        };
        let result = (|| -> io::Result<String> {
            let Some(mut stdout) = probe.child.stdout.take() else {
                return Err(io::Error::other("shell probe stdout was not piped"));
            };
            use std::os::fd::AsRawFd;
            // SAFETY: stdout is a live owned descriptor; flags are read and updated on it only.
            let flags_ok = unsafe {
                let flags = libc::fcntl(stdout.as_raw_fd(), libc::F_GETFL);
                flags != -1
                    && libc::fcntl(stdout.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK)
                        != -1
            };
            if !flags_ok {
                return Err(io::Error::last_os_error());
            }
            started()?;
            let deadline = Instant::now() + timeout;
            let mut bytes = Vec::new();
            let mut buffer = [0; 8192];
            loop {
                drain(&mut stdout, &mut bytes, &mut buffer, deadline)?;
                if exited_unreaped(probe.child.id())? {
                    drain(&mut stdout, &mut bytes, &mut buffer, deadline)?;
                    return Ok(String::from_utf8_lossy(&bytes).into_owned());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        })();
        let cleanup_deadline = Instant::now() + cleanup_timeout;
        let cleanup_err = |pid: u32| {
            eprintln!("goat2-host: probe cleanup incomplete for pid {pid}");
            RunError {
                error: io::Error::other("probe cleanup incomplete"),
                cleanup_failed: true,
            }
        };
        let status = match probe.cleanup_with(cleanup_timeout, reap) {
            Ok(Some(status)) => loop {
                // SAFETY: signal zero only checks for members of this probe group.
                let alive = unsafe { libc::kill(-(probe.child.id() as libc::pid_t), 0) } == 0
                    || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
                if !alive {
                    break status;
                }
                if Instant::now() >= cleanup_deadline {
                    return Err(cleanup_err(probe.child.id()));
                }
                std::thread::sleep(Duration::from_millis(10));
            },
            _ => {
                on_abandon(&mut probe.child);
                return Err(cleanup_err(probe.child.id()));
            }
        };
        result
            .and_then(|output| {
                if status.success() {
                    Ok(output)
                } else {
                    Err(io::Error::other(format!("exit {status}")))
                }
            })
            .map_err(|error| RunError {
                error,
                cleanup_failed: false,
            })
    }

    fn drain(
        stdout: &mut impl Read,
        bytes: &mut Vec<u8>,
        buffer: &mut [u8],
        deadline: Instant,
    ) -> io::Result<()> {
        loop {
            if Instant::now() >= deadline {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "probe timed out"));
            }
            match stdout.read(buffer) {
                Ok(0) => return Ok(()),
                Ok(n) if bytes.len() + n > 1024 * 1024 => {
                    return Err(io::Error::other("shell output exceeded 1 MiB"));
                }
                Ok(n) => bytes.extend_from_slice(&buffer[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }

    fn merge(
        shell: Option<&str>,
        inherited: Option<&str>,
        old_fnm: Option<&str>,
        new_fnm: Option<&str>,
    ) -> Option<String> {
        let stale = old_fnm.filter(|old| new_fnm.is_some_and(|new| new != *old));
        let mut seen = HashSet::new();
        let entries: Vec<_> = shell
            .into_iter()
            .chain(inherited)
            .flat_map(|p| p.split(':'))
            .filter(|p| {
                !p.is_empty()
                    && !p.contains("/fnm_multishells/")
                    && !p.ends_with("/fnm_multishells")
                    && !stale.is_some_and(|s| {
                        *p == s || p.strip_prefix(s).is_some_and(|r| r.starts_with('/'))
                    })
                    && seen.insert(*p)
            })
            .collect();
        (!entries.is_empty()).then(|| entries.join(":"))
    }

    fn append_cli(path: Option<String>, home: Option<&str>) -> Option<String> {
        let mut path = path.filter(|p| !p.is_empty())?;
        let mut dirs = Vec::new();
        if let Some(h) = home
            .map(|s| s.trim_end_matches('/'))
            .filter(|h| h.starts_with('/') && !h.is_empty() && !h.contains(':'))
        {
            dirs.extend([format!("{h}/.local/bin"), format!("{h}/.bun/bin")]);
        }
        let brew = if cfg!(target_os = "macos") {
            "/opt/homebrew/bin"
        } else {
            "/home/linuxbrew/.linuxbrew/bin"
        };
        dirs.extend([brew.into(), "/usr/local/bin".into()]);
        for dir in dirs {
            if !path.split(':').any(|p| p.trim_end_matches('/') == dir) {
                path.push(':');
                path.push_str(&dir);
            }
        }
        Some(path)
    }

    fn probe_candidates(
        candidates: Vec<String>,
        inherited: Option<&str>,
        mut runner: impl FnMut(&str, &str, Duration) -> Result<String, RunError>,
    ) -> Option<HashMap<String, String>> {
        let mut found = HashMap::new();
        let mut retried = false;
        for shell in candidates {
            let command = capture_command(&shell, inherited.unwrap_or(""));
            let mut result = runner(&shell, &command, Duration::from_secs(5));
            if result.as_ref().is_err_and(|e| e.cleanup_failed) {
                return None;
            }
            if !retried
                && result
                    .as_ref()
                    .is_err_and(|e| e.error.kind() == io::ErrorKind::TimedOut)
            {
                retried = true;
                eprintln!("goat2-host: login shell {shell} timed out; retrying for 5 seconds");
                result = runner(&shell, &command, Duration::from_secs(5));
                if result.as_ref().is_err_and(|e| e.cleanup_failed) {
                    return None;
                }
            }
            let is_refused = result
                .as_ref()
                .is_err_and(|e| FenceStartError::of(&e.error).is_some());
            match result {
                Ok(output) => {
                    found = parse(&output);
                    if found.contains_key("PATH") {
                        eprintln!("goat2-host: PATH discovered from login shell {shell}");
                        break;
                    }
                }
                Err(err) => eprintln!("goat2-host: login shell {shell} failed: {}", err.error),
            }
            if is_refused {
                break;
            }
        }
        Some(found)
    }

    const CACHE_FILE: &str = "shell-env-cache.json";
    const MAX_CACHE_BYTES: u64 = 1024 * 1024;
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    fn cache_key(home: Option<&str>, shell: Option<&str>, zdotdir: Option<&str>) -> String {
        // SAFETY: getuid is a read-only syscall.
        let uid = unsafe { libc::getuid() };
        format!(
            "{uid}\0{}\0{}\0{}",
            home.unwrap_or(""),
            shell.unwrap_or(""),
            zdotdir.unwrap_or("")
        )
    }

    fn load_cache(cache_dir: &std::path::Path, key: &str) -> Option<HashMap<String, String>> {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let path = cache_dir.join(CACHE_FILE);
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)
            .ok()?;
        let meta = file.metadata().ok()?;
        // SAFETY: getuid is a read-only syscall.
        let uid = unsafe { libc::getuid() };
        if !meta.file_type().is_file()
            || meta.len() > MAX_CACHE_BYTES
            || meta.uid() != uid
            || (meta.mode() & 0o077) != 0
        {
            return None;
        }
        let mut raw_bytes = Vec::new();
        file.take(MAX_CACHE_BYTES + 1)
            .read_to_end(&mut raw_bytes)
            .ok()?;
        if raw_bytes.len() as u64 > MAX_CACHE_BYTES {
            return None;
        }
        let (v, k, raw): (u32, String, HashMap<String, String>) =
            serde_json::from_slice(&raw_bytes).ok()?;
        (v == 1 && k == key).then_some(())?;
        let env: HashMap<String, String> = raw
            .into_iter()
            .filter(|(n, val)| {
                n != "FNM_MULTISHELL_PATH" && NAMES.contains(&n.as_str()) && !val.trim().is_empty()
            })
            .collect();
        env.contains_key("PATH").then_some(env)
    }

    fn save_cache(cache_dir: &std::path::Path, key: &str, found: &HashMap<String, String>) {
        use std::{
            io::Write,
            os::unix::fs::OpenOptionsExt,
            sync::atomic::Ordering,
            time::{SystemTime, UNIX_EPOCH},
        };
        let Some(clean) = found
            .get("PATH")
            .and_then(|p| merge(Some(p), None, None, None))
        else {
            return;
        };
        let mut env: HashMap<String, String> = NAMES
            .into_iter()
            .filter(|&n| n != "PATH" && n != "FNM_MULTISHELL_PATH")
            .filter_map(|n| {
                found
                    .get(n)
                    .filter(|v| !v.is_empty())
                    .map(|v| (n.into(), v.clone()))
            })
            .collect();
        env.insert("PATH".into(), clean);
        let Ok(payload) = serde_json::to_vec(&(1u32, key, env)) else {
            return;
        };
        let _ = std::fs::create_dir_all(cache_dir);
        let now_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed) as u128;
        let nonce = now_ns ^ ((std::process::id() as u128) << 64) ^ seq;
        let tmp = cache_dir.join(format!("{CACHE_FILE}.tmp.{nonce:032x}"));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW);
        let written = opts.open(&tmp).and_then(|mut f| f.write_all(&payload));
        if written.is_err() || std::fs::rename(&tmp, cache_dir.join(CACHE_FILE)).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }

    type EnvSnap = (
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    fn capture_env() -> EnvSnap {
        let var = |k| std::env::var(k).ok();
        (
            var("PATH"),
            var("HOME"),
            var("SHELL"),
            var("FNM_MULTISHELL_PATH"),
            var("ZDOTDIR"),
        )
    }

    fn probe_shell_env(
        account_lookup: impl FnOnce() -> Option<Account>,
        (inherited, home, shell_var, old_fnm, _): &EnvSnap,
        fence: Option<std::sync::Arc<dyn goat2_engine_api::vault_fence::HostFence>>,
    ) -> Option<(Option<String>, HashMap<String, String>, bool)> {
        let deadline = *STARTUP.get_or_init(Instant::now) + STARTUP_BUDGET;
        let account = account_lookup()?;
        let default_sh = if cfg!(target_os = "macos") {
            "/bin/zsh"
        } else {
            "/bin/bash"
        };
        let mut candidates = Vec::new();
        for c in [shell_var.clone(), account.1, Some(default_sh.into())]
            .into_iter()
            .flatten()
        {
            let c = c.trim().to_string();
            if !c.is_empty() && !candidates.contains(&c) {
                candidates.push(c);
            }
        }
        let found = probe_candidates(candidates, inherited.as_deref(), |shell, cmd, timeout| {
            let start = match fence.as_ref().map(|f| f.decide(FenceScope::Startup)) {
                None | Some(FenceDecision::Plain) => Start::Plain,
                Some(FenceDecision::Fenced(req)) => Start::Fenced(req),
                Some(FenceDecision::Refuse(e)) => {
                    let error = e.into();
                    say_why(&error);
                    return Err(RunError {
                        error,
                        cleanup_failed: false,
                    });
                }
            };
            run(shell, &["-ilc", cmd], timeout, deadline, start)
        })?;
        let shell_path = found.get("PATH");
        let fallback = if cfg!(target_os = "macos") && shell_path.is_none() {
            let start = if fence.is_some() {
                Start::System
            } else {
                Start::Plain
            };
            match run(
                "/bin/launchctl",
                &["getenv", "PATH"],
                Duration::from_secs(2),
                deadline,
                start,
            ) {
                Ok(v) if !v.trim().is_empty() => {
                    eprintln!("goat2-host: PATH discovered from launchctl fallback");
                    Some(v.trim_end_matches(['\r', '\n']).to_string())
                }
                Err(e) if e.cleanup_failed => return None,
                _ => None,
            }
        } else {
            None
        };
        if shell_path.is_none() && fallback.is_none() {
            eprintln!("goat2-host: no login shell or launchctl PATH; keeping inherited PATH");
        }
        let new_fnm = shell_path.and_then(|_| found.get("FNM_MULTISHELL_PATH"));
        let merged = merge(
            shell_path.or(fallback.as_ref()).map(String::as_str),
            inherited.as_deref(),
            old_fnm.as_deref(),
            new_fnm.map(String::as_str),
        );
        let has_shell_path = shell_path.is_some();
        Some((append_cli(merged, home.as_deref()), found, has_shell_path))
    }

    fn apply_env_before_threads(
        path: Option<String>,
        found: &HashMap<String, String>,
        has_shell_path: bool,
    ) {
        // SAFETY: callers invoke this only before any worker or runtime threads start.
        if let Some(p) = path {
            unsafe { std::env::set_var("PATH", p) };
        }
        for name in ["__MISE_DIFF", "FNM_MULTISHELL_PATH"] {
            if has_shell_path && let Some(v) = found.get(name) {
                unsafe { std::env::set_var(name, v) };
            }
        }
        let mut filled = Vec::new();
        for &name in std::iter::once(&"JAVA_HOME").chain(&NAMES[FILLED_START..]) {
            if std::env::var_os(name).is_none_or(|v| v.is_empty())
                && let Some(v) = found.get(name)
            {
                unsafe { std::env::set_var(name, v) };
                if name != "JAVA_HOME" {
                    filled.push(name.to_owned());
                }
            }
        }
        goat2_engine_api::cli_dirs::note_added_names(filled);
    }

    pub fn hydrate() {
        hydrate_with(account);
    }

    fn hydrate_with(account_lookup: impl FnOnce() -> Option<Account>) {
        let snap = capture_env();
        if let Some((path, found, has_path)) = probe_shell_env(account_lookup, &snap, installed()) {
            apply_env_before_threads(path, &found, has_path);
        }
    }

    pub fn hydrate_cached(cache_dir: &std::path::Path) -> bool {
        let snap = capture_env();
        let key = cache_key(snap.1.as_deref(), snap.2.as_deref(), snap.4.as_deref());
        if let Some(cached) = load_cache(cache_dir, &key) {
            let merged = merge(
                cached.get("PATH").map(String::as_str),
                snap.0.as_deref(),
                snap.3.as_deref(),
                None,
            );
            apply_env_before_threads(append_cli(merged, snap.1.as_deref()), &cached, true);
            return true;
        }
        if let Some((path, found, has_path)) = probe_shell_env(account, &snap, installed()) {
            apply_env_before_threads(path, &found, has_path);
            if has_path {
                save_cache(cache_dir, &key, &found);
            }
        }
        false
    }

    #[cfg(test)]
    mod fenced_tests;
    #[cfg(test)]
    mod tests;
}

#[cfg(unix)]
pub use posix::restore_home;
#[cfg(not(unix))]
pub fn restore_home() {}

/// Removes AppImage launcher env vars before threads start (goat2_engine_api::process::app_image_env_edits).
pub fn leave_app_image() {
    for (name, value) in goat2_engine_api::process::app_image_env_edits(|n| std::env::var_os(n)) {
        let listed = ["LD_LIBRARY_PATH", "XDG_DATA_DIRS", "GSETTINGS_SCHEMA_DIR"].contains(&name);
        if value.is_none() && listed && std::env::var(name).unwrap_or_default().ends_with(':') {
            goat2_engine_api::cli_dirs::note_dropped(name, ":");
        }
        // SAFETY: the caller has not started any threads.
        match value {
            Some(v) => unsafe { std::env::set_var(name, v) },
            None => unsafe { std::env::remove_var(name) },
        }
    }
}

/// Synchronous login-shell hydration + well-known CLI dirs. Call only before starting threads.
pub fn hydrate() {
    if std::env::var("GOAT2_SHELL_PROBE").as_deref() == Ok("0") {
        return;
    }
    #[cfg(unix)]
    if std::env::var("GOAT2_SHELL_ENV").as_deref() != Ok("desktop") {
        posix::hydrate();
    }
    #[cfg(windows)]
    goat2_engine_api::windows_path::refresh();
    add_cli_dirs();
}

/// Cache-first startup hydration (call only before starting threads): applies the persisted
/// login-shell cache in <1 ms with zero shell spawns on warm boots, and probes + persists
/// single-threaded on cold misses so `pre_exec`/`spawn` never race the runtime.
pub fn hydrate_cached(cache_dir: &std::path::Path) -> bool {
    if std::env::var("GOAT2_SHELL_PROBE").as_deref() == Ok("0") {
        return true;
    }
    #[cfg(unix)]
    let hit = std::env::var("GOAT2_SHELL_ENV").as_deref() == Ok("desktop")
        || posix::hydrate_cached(cache_dir);
    #[cfg(not(unix))]
    let (_, hit) = (cache_dir, true);
    #[cfg(windows)]
    goat2_engine_api::windows_path::refresh();
    add_cli_dirs();
    hit
}

fn add_cli_dirs() {
    use goat2_engine_api::cli_dirs;
    let home = goat2_engine_api::home::home_dir();
    let before = std::env::var_os("PATH");
    let mut dirs = cli_dirs::on_this_machine(home.as_deref());
    if let Some(path) = cli_dirs::appended(before.as_deref(), &dirs) {
        // SAFETY: startup has not started any threads.
        unsafe { std::env::set_var("PATH", path) };
        dirs.retain(|dir| !cli_dirs::is_on_path(dir, before.as_deref()));
        cli_dirs::note_added_folders(dirs);
    }
}
