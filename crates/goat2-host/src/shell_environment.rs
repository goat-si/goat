//! Headless login-shell environment, ported from GOAT 1. Called only before threads start.
#[cfg(unix)]
mod posix {
    use std::collections::{HashMap, HashSet};
    use std::ffi::CStr;
    use std::io::{self, Read};
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    const NAMES: [&str; 4] = ["PATH", "__MISE_DIFF", "FNM_MULTISHELL_PATH", "JAVA_HOME"];

    const ACCOUNT_TIMEOUT: Duration = Duration::from_secs(2);
    // v1: up to three 5s candidates, one 20s retry and a 2s launchctl fallback.
    const STARTUP_BUDGET: Duration = Duration::from_secs(37);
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
        // SAFETY: getpwuid_r writes only to our owned buffers. Unlike v1's synchronous
        // userInfo lookup, this runs on a bounded helper; it never accesses Rust's env API.
        unsafe {
            let mut record: libc::passwd = std::mem::zeroed();
            let mut result = std::ptr::null_mut();
            let mut size = 16 * 1024;
            loop {
                let mut buffer = vec![0u8; size];
                let rc = libc::getpwuid_r(
                    libc::getuid(),
                    &mut record,
                    buffer.as_mut_ptr().cast(),
                    buffer.len(),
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
                    if p.is_null() {
                        None
                    } else {
                        Some(CStr::from_ptr(p).to_string_lossy().into_owned())
                    }
                };
                return (read(record.pw_dir), read(record.pw_shell));
            }
        }
    }

    fn account() -> Option<Account> {
        let deadline = *STARTUP.get_or_init(Instant::now) + STARTUP_BUDGET;
        ACCOUNT.get(
            ACCOUNT_TIMEOUT.min(deadline.saturating_duration_since(Instant::now())),
            lookup_account,
        )
    }

    fn restored_home(
        home: Option<String>,
        account: impl FnOnce() -> Option<Account>,
    ) -> Option<String> {
        if home.as_deref().is_some_and(|v| !v.trim().is_empty()) {
            return home;
        }
        account()
            .and_then(|value| value.0)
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
                let start = format!("__GOAT_ENV_{name}_START__");
                let end = format!("__GOAT_ENV_{name}_END__");
                let tail = output.split_once(&start)?.1;
                let raw = tail.split_once(&end)?.0;
                let value = raw
                    .strip_prefix("\r\n")
                    .or_else(|| raw.strip_prefix('\n'))
                    .unwrap_or(raw);
                let value = value
                    .strip_suffix("\r\n")
                    .or_else(|| value.strip_suffix('\n'))
                    .unwrap_or(value);
                (!value.is_empty()).then(|| (name.to_string(), value.to_string()))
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
            // Covers early returns and unwinding without ever waiting indefinitely.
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
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if result == -1 {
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
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("shell-probe".into())
            .spawn(move || work(sender))
            .map_err(|error| RunError {
                error,
                cleanup_failed: true,
            })?;
        receiver.recv_timeout(timeout).unwrap_or_else(|error| {
            Err(RunError {
                error: io::Error::other(format!("shell probe worker did not finish: {error}")),
                cleanup_failed: true,
            })
        })
    }

    fn run(
        program: &str,
        args: &[&str],
        timeout: Duration,
        deadline: Instant,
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
        run_on_worker((timeout + CLEANUP_TIMEOUT).min(remaining), move |sender| {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            let result = run_with_reaper(
                (&program, &args),
                timeout,
                || Ok(()),
                CLEANUP_TIMEOUT,
                Child::try_wait,
                // Deliberately outside the host's spawn lock (goat2_engine_api::spawn_guard): the caller
                // abandons this worker at its deadline, and a spawn stuck in exec would then hold the
                // process-wide lock and stall every guarded spawn. It starts once in main, before the
                // runtime; a worker abandoned at its deadline can still spawn after the runtime started,
                // a residual leak window (allowlisted in scripts/lib/spawn-guard-allowlist.ts).
                Command::spawn,
                |child| {
                    let _ = sender.send(Err(RunError {
                        error: io::Error::other("probe cleanup incomplete"),
                        cleanup_failed: true,
                    }));
                    // Detached worker holds no host locks and eventually reaps a stuck child.
                    let _ = child.wait();
                },
            );
            let _ = sender.send(result);
        })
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
        let mut probe = Probe {
            child,
            killed: false,
        };
        let result = (|| -> io::Result<String> {
            let mut stdout = probe.child.stdout.take().expect("piped stdout");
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
        let status = match probe.cleanup_with(cleanup_timeout, reap) {
            Ok(Some(status)) => {
                loop {
                    // SAFETY: signal zero only checks for members of this probe group.
                    let alive = unsafe { libc::kill(-(probe.child.id() as libc::pid_t), 0) } == 0
                        || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
                    if !alive {
                        break status;
                    }
                    if Instant::now() >= cleanup_deadline {
                        eprintln!(
                            "goat2-host: probe cleanup incomplete for pid {}",
                            probe.child.id()
                        );
                        return Err(RunError {
                            error: io::Error::other("probe cleanup incomplete"),
                            cleanup_failed: true,
                        });
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            _ => {
                eprintln!(
                    "goat2-host: probe cleanup incomplete for pid {}",
                    probe.child.id()
                );
                on_abandon(&mut probe.child);
                return Err(RunError {
                    error: io::Error::other("probe cleanup incomplete"),
                    cleanup_failed: true,
                });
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
                Ok(n) => {
                    if bytes.len() + n > 1024 * 1024 {
                        return Err(io::Error::other("shell output exceeded 1 MiB"));
                    }
                    bytes.extend_from_slice(&buffer[..n]);
                }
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
            .filter(|p| !p.is_empty())
            .filter(|p| {
                !stale.is_some_and(|s| {
                    *p == s || p.strip_prefix(s).is_some_and(|rest| rest.starts_with('/'))
                })
            })
            .filter(|p| seen.insert(*p))
            .collect();
        (!entries.is_empty()).then(|| entries.join(":"))
    }

    fn append_cli(path: Option<String>, home: Option<&str>) -> Option<String> {
        let mut path = path.filter(|p| !p.is_empty())?;
        let mut dirs = Vec::new();
        if let Some(home) = home
            .map(|s| s.trim_end_matches('/'))
            .filter(|h| h.starts_with('/') && !h.is_empty() && !h.contains(':'))
        {
            dirs.push(format!("{home}/.local/bin"));
            dirs.push(format!("{home}/.bun/bin"));
        }
        dirs.push(
            if cfg!(target_os = "macos") {
                "/opt/homebrew/bin"
            } else {
                "/home/linuxbrew/.linuxbrew/bin"
            }
            .into(),
        );
        dirs.push("/usr/local/bin".into());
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
            if result
                .as_ref()
                .is_err_and(|e| e.error.kind() == io::ErrorKind::TimedOut)
                && !retried
            {
                retried = true;
                eprintln!("goat2-host: login shell {shell} timed out; retrying for 20 seconds");
                result = runner(&shell, &command, Duration::from_secs(20));
            }
            if result.as_ref().is_err_and(|e| e.cleanup_failed) {
                return None;
            }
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
        }
        Some(found)
    }

    pub fn hydrate() {
        hydrate_with(account);
    }

    fn hydrate_with(account_lookup: impl FnOnce() -> Option<Account>) {
        let deadline = *STARTUP.get_or_init(Instant::now) + STARTUP_BUDGET;
        // A timed-out lookup may still be inside NSS; preserve the inherited environment.
        let Some(account) = account_lookup() else {
            return;
        };
        let inherited = std::env::var("PATH").ok();
        let mut candidates = Vec::new();
        for candidate in [
            std::env::var("SHELL").ok(),
            account.1,
            Some(
                if cfg!(target_os = "macos") {
                    "/bin/zsh"
                } else {
                    "/bin/bash"
                }
                .into(),
            ),
        ]
        .into_iter()
        .flatten()
        {
            let candidate = candidate.trim().to_string();
            if !candidate.is_empty() && !candidates.contains(&candidate) {
                candidates.push(candidate);
            }
        }
        let Some(found) = probe_candidates(
            candidates,
            inherited.as_deref(),
            |shell, command, timeout| run(shell, &["-ilc", command], timeout, deadline),
        ) else {
            return;
        };
        let shell_path = found.get("PATH");
        let fallback = if cfg!(target_os = "macos") && shell_path.is_none() {
            match run(
                "/bin/launchctl",
                &["getenv", "PATH"],
                Duration::from_secs(2),
                deadline,
            ) {
                Ok(value) if !value.trim().is_empty() => {
                    eprintln!("goat2-host: PATH discovered from launchctl fallback");
                    Some(value.trim_end_matches(['\r', '\n']).to_string())
                }
                Err(e) if e.cleanup_failed => return,
                _ => None,
            }
        } else {
            None
        };
        if shell_path.is_none() && fallback.is_none() {
            eprintln!("goat2-host: no login shell or launchctl PATH; keeping inherited PATH");
        }
        let new_fnm = shell_path.and_then(|_| found.get("FNM_MULTISHELL_PATH"));
        let path = merge(
            shell_path.or(fallback.as_ref()).map(String::as_str),
            inherited.as_deref(),
            std::env::var("FNM_MULTISHELL_PATH").ok().as_deref(),
            new_fnm.map(String::as_str),
        );
        if let Some(path) = append_cli(path, std::env::var("HOME").ok().as_deref()) {
            // SAFETY: this function is called before any thread is started.
            unsafe { std::env::set_var("PATH", path) };
        }
        for name in ["__MISE_DIFF", "FNM_MULTISHELL_PATH"] {
            if shell_path.is_some()
                && let Some(value) = found.get(name)
            {
                // SAFETY: startup has not started any threads.
                unsafe { std::env::set_var(name, value) };
            }
        }
        if std::env::var("JAVA_HOME").ok().is_none_or(|v| v.is_empty())
            && let Some(value) = found.get("JAVA_HOME")
        {
            // SAFETY: startup has not started any threads.
            unsafe { std::env::set_var("JAVA_HOME", value) };
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        fn wait_ready(path: &std::path::Path) -> io::Result<()> {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !path.exists() {
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "fake shell did not start",
                    ));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(())
        }

        #[test]
        fn stuck_account_is_bounded_and_cached_for_home_and_hydration() {
            use std::sync::{
                Arc,
                atomic::{AtomicUsize, Ordering},
            };
            let cache = AccountCache(std::sync::OnceLock::new());
            let calls = Arc::new(AtomicUsize::new(0));
            let calls_worker = Arc::clone(&calls);
            let (ready_tx, ready_rx) = std::sync::mpsc::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let before = Instant::now();
            let restored = restored_home(None, || {
                cache.get(Duration::from_millis(200), move || {
                    calls_worker.fetch_add(1, Ordering::SeqCst);
                    ready_tx.send(()).unwrap();
                    let _ = release_rx.recv();
                    (Some("/unexpected".into()), Some("/unexpected-shell".into()))
                })
            });
            ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            assert_eq!(restored, None);
            let path = std::env::var_os("PATH");
            let home = std::env::var_os("HOME");
            hydrate_with(|| cache.get(Duration::from_secs(2), || panic!("cached lookup repeated")));
            assert_eq!(std::env::var_os("PATH"), path);
            assert_eq!(std::env::var_os("HOME"), home);
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            assert!(before.elapsed() < Duration::from_secs(10));
            release_tx.send(()).unwrap();
        }

        #[test]
        fn exhausted_startup_budget_refuses_a_new_probe() {
            let result = run(
                "/bin/sh",
                &["-c", "exit 0"],
                Duration::from_secs(5),
                Instant::now(),
            );
            assert!(result.unwrap_err().cleanup_failed);
        }

        #[test]
        fn captures_chatter_and_shell_syntax() {
            let values = parse("hello\n__GOAT_ENV_PATH_START__\n/a:/b\n__GOAT_ENV_PATH_END__\nbye");
            assert_eq!(values.get("PATH").unwrap(), "/a:/b");
            assert!(capture_command("fish", "/bin").contains("set -l __GOAT_PRINTENV"));
            assert!(capture_command("nu", "/bin").contains("str join (char esep)"));
        }
        #[test]
        fn merges_and_removes_stale_fnm() {
            assert_eq!(
                merge(
                    Some("/new/bin:/usr/bin"),
                    Some("/old/bin:/usr/bin:/x"),
                    Some("/old"),
                    Some("/new")
                ),
                Some("/new/bin:/usr/bin:/x".into())
            );
            assert_eq!(append_cli(None, Some("/home/a")), None);
            assert_eq!(
                append_cli(Some("/usr/bin:/home/a/.local/bin/".into()), Some("/home/a")),
                Some(format!(
                    "/usr/bin:/home/a/.local/bin/:/home/a/.bun/bin:{}:/usr/local/bin",
                    if cfg!(target_os = "macos") {
                        "/opt/homebrew/bin"
                    } else {
                        "/home/linuxbrew/.linuxbrew/bin"
                    }
                ))
            );
        }
        #[test]
        fn probe_fake_shell_and_timeout() {
            // The fake shells are written by a child sh, so the write descriptor never exists in this
            // test process: a fork by another test thread can't inherit it and make the exec below
            // fail with ETXTBSY ("Text file busy", seen once in a lidge merge gate).
            fn write_script(path: &std::path::Path, body: &str) {
                use std::io::Write;
                let mut child = Command::new("/bin/sh")
                    .args(["-c", "cat > \"$1\" && chmod 700 \"$1\"", "sh"])
                    .arg(path)
                    .stdin(Stdio::piped())
                    .spawn()
                    .unwrap();
                child
                    .stdin
                    .take()
                    .unwrap()
                    .write_all(body.as_bytes())
                    .unwrap();
                assert!(child.wait().unwrap().success());
            }
            let dir = tempfile::tempdir().unwrap();
            let fake = dir.path().join("fake-shell");
            let ready = dir.path().join("ready");
            write_script(
                &fake,
                &format!(
                    "#!/bin/sh\ntouch '{}'; printf '__GOAT_ENV_PATH_START__\\n/fake\\n__GOAT_ENV_PATH_END__\\n'\n",
                    ready.display()
                ),
            );
            let output = run_with_reaper(
                (fake.to_str().unwrap(), &["-ilc", "ignored"]),
                Duration::from_secs(5),
                || wait_ready(&ready),
                CLEANUP_TIMEOUT,
                Child::try_wait,
                Command::spawn,
                |_| {},
            )
            .unwrap();
            assert_eq!(parse(&output).get("PATH").unwrap(), "/fake");
            std::fs::remove_file(&ready).unwrap();
            // A second file: the first was just executed and is never rewritten.
            let fake = dir.path().join("fake-shell-slow");
            let script = format!("#!/bin/sh\ntouch '{}'; exec sleep 30\n", ready.display());
            write_script(&fake, &script);
            let result = run_with_reaper(
                (fake.to_str().unwrap(), &["-ilc", "ignored"]),
                Duration::from_millis(100),
                || wait_ready(&ready),
                CLEANUP_TIMEOUT,
                Child::try_wait,
                Command::spawn,
                |_| {},
            );
            assert_eq!(result.unwrap_err().error.kind(), io::ErrorKind::TimedOut);
        }
        #[test]
        fn probe_kills_background_stdout_holder() {
            let dir = tempfile::tempdir().unwrap();
            let pidfile = dir.path().join("pid");
            let script = format!(
                "sleep 30 & echo $! > '{}'; printf '__GOAT_ENV_PATH_START__\\n/fake\\n__GOAT_ENV_PATH_END__\\n'",
                pidfile.display()
            );
            let output = run_with_reaper(
                ("/bin/sh", &["-c", &script]),
                Duration::from_secs(5),
                || wait_ready(&pidfile),
                CLEANUP_TIMEOUT,
                Child::try_wait,
                Command::spawn,
                |_| {},
            )
            .unwrap();
            assert_eq!(parse(&output).get("PATH").unwrap(), "/fake");
            let pid: libc::pid_t = std::fs::read_to_string(pidfile)
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                // SAFETY: signal zero checks whether this test's recorded process exists.
                if unsafe { libc::kill(pid, 0) } == -1
                    && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
                {
                    break;
                }
                assert!(Instant::now() < deadline, "background child {pid} survived");
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        #[test]
        fn cleanup_timeout_aborts_candidates() {
            let dir = tempfile::tempdir().unwrap();
            let ready = dir.path().join("ready");
            let script = format!("touch '{}'; exec sleep 30", ready.display());
            let mut calls = 0;
            let mut pid = 0;
            let before = Instant::now();
            let found = probe_candidates(vec!["first".into(), "second".into()], None, |_, _, _| {
                calls += 1;
                run_with_reaper(
                    ("/bin/sh", &["-c", &script]),
                    Duration::from_millis(20),
                    || wait_ready(&ready),
                    Duration::from_millis(100),
                    |child| {
                        pid = child.id();
                        Ok(None)
                    },
                    Command::spawn,
                    |child| {
                        child.wait().unwrap();
                    },
                )
            });
            assert!(found.is_none());
            assert_eq!(calls, 1);
            assert!(before.elapsed() < Duration::from_secs(10));
            let mut status = 0;
            assert_eq!(
                unsafe { libc::waitpid(pid as libc::pid_t, &mut status, libc::WNOHANG) },
                -1
            );
            assert_eq!(
                io::Error::last_os_error().raw_os_error(),
                Some(libc::ECHILD)
            );
        }

        #[test]
        fn stuck_spawn_aborts_hydration_without_next_candidate() {
            let (ready_tx, ready_rx) = std::sync::mpsc::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let mut calls = 0;
            let mut release_rx = Some(release_rx);
            let before = Instant::now();
            let found = probe_candidates(
                vec!["first".into(), "second".into()],
                Some("/inherited"),
                |_, _, _| {
                    calls += 1;
                    let ready_tx = ready_tx.clone();
                    // This injectable worker models spawn stuck in exec. It releases only after
                    // the caller has returned, so the test does not leak a thread.
                    let release_rx = release_rx.take().unwrap();
                    run_on_worker(Duration::from_secs(2), move |sender| {
                        let result = run_with_reaper(
                            ("/bin/sh", &[]),
                            Duration::from_secs(1),
                            || Ok(()),
                            CLEANUP_TIMEOUT,
                            Child::try_wait,
                            |_| {
                                ready_tx.send(()).unwrap();
                                let _ = release_rx.recv();
                                Err(io::Error::other("simulated stuck spawn released"))
                            },
                            |_| {},
                        );
                        let _ = sender.send(result);
                    })
                },
            );
            ready_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            assert!(found.is_none());
            assert_eq!(calls, 1);
            assert!(before.elapsed() < Duration::from_secs(10));
            release_tx.send(()).unwrap();
        }

        #[test]
        fn leader_is_reaped_once_after_group_kill() {
            let dir = tempfile::tempdir().unwrap();
            let ready = dir.path().join("ready");
            let leader = dir.path().join("leader");
            let script = format!(
                "echo $$ > '{}'; sleep 30 & echo $! > '{}'; exit 0",
                leader.display(),
                ready.display()
            );
            let mut reaps = 0;
            let result = run_with_reaper(
                ("/bin/sh", &["-c", &script]),
                Duration::from_secs(5),
                || {
                    wait_ready(&ready)?;
                    let pid: u32 = std::fs::read_to_string(&leader)?.trim().parse().unwrap();
                    let deadline = Instant::now() + Duration::from_secs(10);
                    while !exited_unreaped(pid)? {
                        if Instant::now() >= deadline {
                            return Err(io::Error::other("shell did not exit"));
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Ok(())
                },
                CLEANUP_TIMEOUT,
                |child| {
                    // The leader is still a waitable zombie when cleanup begins.
                    assert!(exited_unreaped(child.id())?);
                    let result = child.try_wait()?;
                    if result.is_some() {
                        reaps += 1;
                    }
                    Ok(result)
                },
                Command::spawn,
                |_| {},
            );
            assert!(result.is_ok(), "{:?}", result.err());
            assert_eq!(reaps, 1);
            let pid: libc::pid_t = std::fs::read_to_string(ready)
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        }

        #[test]
        fn probe_refuses_output_over_limit() {
            let dir = tempfile::tempdir().unwrap();
            let ready = dir.path().join("ready");
            let script = format!("touch '{}'; head -c 1100000 /dev/zero", ready.display());
            let error = run_with_reaper(
                ("/bin/sh", &["-c", &script]),
                Duration::from_secs(5),
                || wait_ready(&ready),
                CLEANUP_TIMEOUT,
                Child::try_wait,
                Command::spawn,
                |_| {},
            )
            .unwrap_err();
            assert!(error.error.to_string().contains("exceeded 1 MiB"));
        }
    }
}

#[cfg(unix)]
pub use posix::{hydrate, restore_home};
#[cfg(not(unix))]
pub fn restore_home() {}
#[cfg(not(unix))]
pub fn hydrate() {
    eprintln!(
        "goat2-host: headless shell PATH discovery is not implemented on Windows; keeping inherited environment"
    );
}
