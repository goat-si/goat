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

    fn account() -> (Option<String>, Option<String>) {
        // SAFETY: called on the single main thread before the runtime or other threads exist;
        // copy the fields immediately while the libc-owned passwd record remains valid.
        unsafe {
            let pw = libc::getpwuid(libc::getuid());
            if pw.is_null() {
                return (None, None);
            }
            let read = |p: *const libc::c_char| {
                if p.is_null() {
                    None
                } else {
                    Some(CStr::from_ptr(p).to_string_lossy().into_owned())
                }
            };
            (read((*pw).pw_dir), read((*pw).pw_shell))
        }
    }

    pub fn restore_home() {
        if std::env::var("HOME")
            .ok()
            .is_none_or(|v| v.trim().is_empty())
        {
            if let Some(home) = account().0.filter(|v| !v.is_empty()) {
                // SAFETY: main calls this before any thread is started.
                unsafe { std::env::set_var("HOME", home) };
            } else {
                eprintln!("goat2-host: could not restore HOME from the user account");
            }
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

    // The detached probe group is disposable, even after the shell exits successfully.
    struct Probe(Child);

    impl Drop for Probe {
        fn drop(&mut self) {
            // SAFETY: setsid made the child's PID its process group ID.
            unsafe { libc::kill(-(self.0.id() as libc::pid_t), libc::SIGKILL) };
            let _ = self.0.wait();
        }
    }

    // Nonblocking stdout avoids a reader thread: environment mutation remains single-threaded.
    fn run(
        program: &str,
        args: &[&str],
        timeout: Duration,
        started: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<String> {
        let mut command = Command::new(program);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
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
        let mut child = Probe(command.spawn()?);
        let mut stdout = child.0.stdout.take().expect("piped stdout");
        use std::os::fd::AsRawFd;
        // SAFETY: stdout is a live owned descriptor; flags are read and updated on it only.
        let flags_ok = unsafe {
            let flags = libc::fcntl(stdout.as_raw_fd(), libc::F_GETFL);
            flags != -1
                && libc::fcntl(stdout.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) != -1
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
            if let Some(status) = child.0.try_wait()? {
                // The shell may have written between the last read and try_wait.
                drain(&mut stdout, &mut bytes, &mut buffer, deadline)?;
                return if status.success() {
                    Ok(String::from_utf8_lossy(&bytes).into_owned())
                } else {
                    Err(io::Error::other(format!("exit {status}")))
                };
            }
            std::thread::sleep(Duration::from_millis(10));
        }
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

    pub fn hydrate() {
        let inherited = std::env::var("PATH").ok();
        let mut candidates = Vec::new();
        for candidate in [
            std::env::var("SHELL").ok(),
            account().1,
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
        let mut found = HashMap::new();
        let mut retried = false;
        for shell in candidates {
            let command = capture_command(&shell, inherited.as_deref().unwrap_or(""));
            let mut result = run(&shell, &["-ilc", &command], Duration::from_secs(5), || {
                Ok(())
            });
            if result
                .as_ref()
                .is_err_and(|e| e.kind() == io::ErrorKind::TimedOut)
                && !retried
            {
                retried = true;
                eprintln!("goat2-host: login shell {shell} timed out; retrying for 20 seconds");
                result = run(&shell, &["-ilc", &command], Duration::from_secs(20), || {
                    Ok(())
                });
            }
            match result {
                Ok(output) => {
                    found = parse(&output);
                    if found.contains_key("PATH") {
                        eprintln!("goat2-host: PATH discovered from login shell {shell}");
                        break;
                    }
                }
                Err(err) => eprintln!("goat2-host: login shell {shell} failed: {err}"),
            }
        }
        let shell_path = found.get("PATH");
        let fallback = if cfg!(target_os = "macos") && shell_path.is_none() {
            match run(
                "/bin/launchctl",
                &["getenv", "PATH"],
                Duration::from_secs(2),
                || Ok(()),
            ) {
                Ok(value) if !value.trim().is_empty() => {
                    eprintln!("goat2-host: PATH discovered from launchctl fallback");
                    Some(value.trim_end_matches(['\r', '\n']).to_string())
                }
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
            use std::os::unix::fs::PermissionsExt;
            let dir = tempfile::tempdir().unwrap();
            let fake = dir.path().join("fake-shell");
            let ready = dir.path().join("ready");
            std::fs::write(
                &fake,
                format!("#!/bin/sh\ntouch '{}'; printf '__GOAT_ENV_PATH_START__\\n/fake\\n__GOAT_ENV_PATH_END__\\n'\n", ready.display()),
            )
            .unwrap();
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
            let output = run(
                fake.to_str().unwrap(),
                &["-ilc", "ignored"],
                Duration::from_secs(5),
                || wait_ready(&ready),
            )
            .unwrap();
            assert_eq!(parse(&output).get("PATH").unwrap(), "/fake");
            std::fs::remove_file(&ready).unwrap();
            let script = format!("#!/bin/sh\ntouch '{}'; exec sleep 30\n", ready.display());
            std::fs::write(&fake, script).unwrap();
            let result = run(
                fake.to_str().unwrap(),
                &["-ilc", "ignored"],
                Duration::from_millis(100),
                || wait_ready(&ready),
            );
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
        }
        #[test]
        fn probe_kills_background_stdout_holder() {
            let dir = tempfile::tempdir().unwrap();
            let pidfile = dir.path().join("pid");
            let script = format!(
                "sleep 30 & echo $! > '{}'; printf '__GOAT_ENV_PATH_START__\\n/fake\\n__GOAT_ENV_PATH_END__\\n'",
                pidfile.display()
            );
            let output = run("/bin/sh", &["-c", &script], Duration::from_secs(5), || {
                wait_ready(&pidfile)
            })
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
        fn probe_refuses_output_over_limit() {
            let dir = tempfile::tempdir().unwrap();
            let ready = dir.path().join("ready");
            let script = format!("touch '{}'; head -c 1100000 /dev/zero", ready.display());
            let error = run("/bin/sh", &["-c", &script], Duration::from_secs(5), || {
                wait_ready(&ready)
            })
            .unwrap_err();
            assert!(error.to_string().contains("exceeded 1 MiB"));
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
