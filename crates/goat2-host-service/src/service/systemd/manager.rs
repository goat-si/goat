//! The unit grammar, the systemd version floor, the user manager environment, the service account
//! and the folder the user manager loads units from.
use super::*;

pub(super) fn unit_exec_start(body: &str) -> Option<(&str, bool)> {
    let value = body
        .lines()
        .find_map(|line| line.strip_prefix("ExecStart="))?;
    Some(match value.strip_prefix(':') {
        Some(literal) => (literal, true),
        None => (value, false),
    })
}

// The only accepted grammar is our own complete rendered unit. This rejects overrides,
// multiple ExecStart directives, foreign commands and malformed quoted words.
pub(super) fn unquote_first(s: &str) -> Option<(String, &str)> {
    let s = s.strip_prefix('"')?;
    let mut result = String::new();
    let mut chars = s.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((result, &s[i + 1..])),
            '\\' => {
                let (_, next) = chars.next()?;
                if next != '\\' && next != '"' {
                    return None;
                }
                result.push(next);
            }
            '%' => {
                if chars.next()?.1 != '%' {
                    return None;
                }
                result.push('%');
            }
            _ => result.push(c),
        }
    }
    None
}
pub(super) fn bus_unit_path(unit: &str) -> String {
    let mut out = String::new();
    for byte in unit.bytes() {
        if byte.is_ascii_alphanumeric() {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("_{byte:02x}"));
        }
    }
    out
}
pub(super) fn validate_definition(body: &str, dir: &Path) -> bool {
    let Some((exec, _)) = unit_exec_start(body) else {
        return false;
    };
    let Some((exe, _)) = unquote_first(exec) else {
        return false;
    };
    let exe = PathBuf::from(exe);
    if !exe.is_absolute() || exe.file_name().and_then(|s| s.to_str()) != Some("goat2-host") {
        return false;
    }
    let Some(env) = body.lines().find_map(|s| s.strip_prefix("Environment=")) else {
        return false;
    };
    let Some((env, rest)) = unquote_first(env) else {
        return false;
    };
    if !rest.is_empty() {
        return false;
    }
    let Some(path_env) = env.strip_prefix("PATH=") else {
        return false;
    };
    let spec = Spec {
        exe,
        data_dir: dir.to_path_buf(),
        port: 0,
        path_env: path_env.to_owned(),
    };
    render_unit(&spec).is_ok_and(|expected| body == expected)
        || render_unit_s4b(&spec).is_ok_and(|expected| body == expected)
}
/// Oldest systemd the service supports: `busctl --json` arrived in 240 (Ubuntu 20.04 has 245,
/// Debian 10 has 241). Older managers (CentOS 7's 219, RHEL 8's 239) are refused up front.
pub(super) const MIN_SYSTEMD: u32 = 240;

/// The programs that talk to the user's service manager; they get [user_manager_env].
pub(super) const MANAGER_PROGRAMS: &[&str] = &["systemctl", "busctl", "loginctl", "systemd-run"];

/// `systemd 245 (245.4-4ubuntu3)` -> 245.
pub(super) fn systemd_version(raw: &str) -> Option<u32> {
    raw.lines()
        .next()?
        .strip_prefix("systemd ")?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

/// `systemctl --version` output of a systemd this service supports (see [MIN_SYSTEMD]).
pub(super) fn supported_systemd(raw: &str) -> Result<(), String> {
    match systemd_version(raw) {
        Some(version) if version >= MIN_SYSTEMD => Ok(()),
        Some(version) => Err(format!(
            "systemd {version} is too old: the goat2-host service needs systemd {MIN_SYSTEMD} or newer (Ubuntu 20.04, Debian 10 or later)"
        )),
        None => Err("cannot read the systemd version".into()),
    }
}

/// The value of `key` from `systemctl show -p KEY` or `loginctl show-user -p KEY` output.
/// `--value` is never passed: systemd before 230 (CentOS 7's 219) rejects it. Without it systemd
/// prints `KEY=value`, and like `--value` it prints nothing for an empty value it skips, so no
/// output is the empty value. Anything else (another key, two lines) is refused.
pub(crate) fn property_value(raw: &str, key: &str) -> Result<String, String> {
    let mut lines = raw.lines().filter(|line| !line.trim().is_empty());
    let Some(line) = lines.next() else {
        return Ok(String::new());
    };
    match (
        line.strip_prefix(key)
            .and_then(|rest| rest.strip_prefix('=')),
        lines.next(),
    ) {
        (Some(value), None) => Ok(value.to_owned()),
        _ => Err(format!("unexpected systemd output for {key}")),
    }
}

/// Changes to a manager command's environment: `Some` sets the variable, `None` removes it.
pub(crate) type ManagerEnv = Vec<(&'static str, Option<std::ffi::OsString>)>;

/// What a manager command needs to reach this user's systemd from an SSH, cron or headless shell
/// that has no login session variables. `XDG_RUNTIME_DIR` is `/run/user/<uid>` when unset or
/// not this user's (`su` keeps the caller's); `DBUS_SESSION_BUS_ADDRESS` is that folder's `bus`
/// socket when unset or when the folder was replaced. Only a folder this user owns that nobody
/// else can write to is used. An inherited value that is not this user's and has no safe
/// replacement is removed, so a command never reaches a stale or foreign bus.
pub(crate) fn user_manager_env() -> ManagerEnv {
    #[cfg(unix)]
    {
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        user_manager_env_from(
            std::env::var_os("XDG_RUNTIME_DIR"),
            std::env::var_os("DBUS_SESSION_BUS_ADDRESS"),
            uid,
            &|dir| runtime_dir_owned(dir, uid),
            &|bus| {
                use std::os::unix::fs::FileTypeExt;
                std::fs::symlink_metadata(bus).is_ok_and(|m| m.file_type().is_socket())
            },
        )
    }
    #[cfg(not(unix))]
    Vec::new()
}

#[cfg(unix)]
pub(super) fn runtime_dir_owned(dir: &Path, uid: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(dir)
        .is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o022 == 0)
}

#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn user_manager_env_from(
    xdg: Option<std::ffi::OsString>,
    dbus: Option<std::ffi::OsString>,
    uid: u32,
    runtime_ok: &dyn Fn(&Path) -> bool,
    bus_ok: &dyn Fn(&Path) -> bool,
) -> ManagerEnv {
    let mut env = Vec::new();
    let had_xdg = xdg.as_ref().is_some_and(|v| !v.is_empty());
    let had_dbus = dbus.as_ref().is_some_and(|v| !v.is_empty());
    let given = xdg
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute() && runtime_ok(dir));
    let replaced = given.is_none();
    let runtime = match given {
        Some(dir) => Some(dir),
        None => {
            let dir = PathBuf::from(format!("/run/user/{uid}"));
            if runtime_ok(&dir) {
                env.push(("XDG_RUNTIME_DIR", Some(dir.clone().into_os_string())));
                Some(dir)
            } else {
                if had_xdg {
                    env.push(("XDG_RUNTIME_DIR", None));
                }
                None
            }
        }
    };
    if replaced || !had_dbus {
        match runtime.map(|dir| dir.join("bus")).filter(|bus| bus_ok(bus)) {
            Some(bus) => env.push((
                "DBUS_SESSION_BUS_ADDRESS",
                Some(format!("unix:path={}", bus.display()).into()),
            )),
            None if had_dbus => env.push(("DBUS_SESSION_BUS_ADDRESS", None)),
            None => {}
        }
    }
    env
}

/// The account this process runs as: its name and home from the password database. `USER` and
/// `HOME` are only a fallback (cron and `systemd-run` may not set them; `su` keeps the caller's).
pub(super) struct Account {
    pub(super) name: String,
    pub(super) home: PathBuf,
}
pub(super) fn service_account() -> Result<Account, String> {
    #[cfg(unix)]
    {
        // SAFETY: geteuid has no preconditions.
        if let Some(account) = account_of(unsafe { libc::geteuid() }) {
            return Ok(account);
        }
    }
    Ok(Account {
        name: std::env::var("USER")
            .map_err(|_| "cannot tell this account's name (USER is not set)")?,
        home: super::super::home().ok_or("no HOME")?,
    })
}
#[cfg(unix)]
pub(super) fn account_of(uid: libc::uid_t) -> Option<Account> {
    let mut buf = vec![0 as libc::c_char; 16 * 1024];
    // SAFETY: a zeroed passwd is a valid out-parameter; getpwuid_r fills it with pointers into buf,
    // which outlives every read below.
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result = std::ptr::null_mut();
    let rc = unsafe { libc::getpwuid_r(uid, &mut pwd, buf.as_mut_ptr(), buf.len(), &mut result) };
    if rc != 0 || result.is_null() || pwd.pw_name.is_null() || pwd.pw_dir.is_null() {
        return None;
    }
    // SAFETY: both are NUL-terminated strings inside buf.
    let name = unsafe { std::ffi::CStr::from_ptr(pwd.pw_name) }
        .to_str()
        .ok()?
        .to_owned();
    let home = unsafe { std::ffi::CStr::from_ptr(pwd.pw_dir) };
    use std::os::unix::ffi::OsStrExt;
    let home = PathBuf::from(std::ffi::OsStr::from_bytes(home.to_bytes()));
    (!name.is_empty() && home.is_absolute()).then_some(Account { name, home })
}

/// The folder this user's systemd reads unit files from. The manager's search path is fixed by
/// its own environment when it started, which a shell's `XDG_CONFIG_HOME` need not match, so it
/// is asked (`UnitPath`, a typed array: paths may hold spaces). The shell's folder is used when
/// the manager searches it, else the manager's own config folder under the home. A manager that
/// does not answer at all leaves the folder unknown (`None`): the shell's environment does not
/// prove the one the manager started with. One that answers but cannot be asked for `UnitPath`
/// is an error, never "unavailable" (a running systemd 219 rejects `busctl --json`: it gets the
/// version refusal).
pub(super) fn resolve_unit_dir(
    runner: &dyn ManagerRunner,
    shell_config: Option<std::ffi::OsString>,
    home: &Path,
) -> Result<Option<PathBuf>, String> {
    let default = home.join(".config/systemd/user");
    let candidate = shell_config
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .map_or_else(|| default.clone(), |dir| dir.join("systemd/user"));
    match ask_unit_path(runner)? {
        Some(raw) => pick_unit_dir(&raw, &candidate, home).map(Some),
        None => Ok(None),
    }
}

/// Every folder the running systemd user manager loads unit files from (its `UnitPath`); `None`
/// when no manager answers, an error when one answers but cannot say ([resolve_unit_dir]).
pub(super) fn manager_unit_paths(
    runner: &dyn ManagerRunner,
) -> Result<Option<Vec<PathBuf>>, String> {
    ask_unit_path(runner)?
        .map(|raw| parse_unit_path(&raw))
        .transpose()
}

/// The raw `UnitPath` property of a running user manager (`None` when none answers).
fn ask_unit_path(runner: &dyn ManagerRunner) -> Result<Option<String>, String> {
    let timeout = Duration::from_secs(10);
    if runner
        .run("systemctl", &["--user", "show-environment"], timeout)
        .is_err()
    {
        return Ok(None);
    }
    let version = runner
        .run("systemctl", &["--version"], timeout)
        .map_err(|e| format!("systemctl --version: {e:?}"))?;
    supported_systemd(&version.stdout)?;
    let asked = runner.run(
        "busctl",
        &[
            "--user",
            "--json=short",
            "get-property",
            "org.freedesktop.systemd1",
            "/org/freedesktop/systemd1",
            "org.freedesktop.systemd1.Manager",
            "UnitPath",
        ],
        timeout,
    );
    match asked {
        Ok(out) => Ok(Some(out.stdout)),
        Err(e) => Err(format!(
            "the systemd user manager answers but its unit folder cannot be read: {e:?}"
        )),
    }
}

/// Status when the user manager cannot be reached: whether a unit is installed is unknown (its
/// folder is the manager's to say), and nothing it would run can be running.
pub(super) fn manager_unavailable_report(dir: &Path) -> Value {
    json!({
        "installed": null,
        "running": false,
        "state": "manager unavailable",
        "manager": "systemd",
        "problems": ["user-manager-unavailable"],
        "server": ProcessRunner.host_status(dir, Duration::from_secs(2)),
    })
}
pub(super) const MANAGER_UNREACHABLE: &str = "cannot reach the systemd user manager to find the folder it loads units from; log in once or run sudo loginctl enable-linger <user>, then try again";
pub(super) fn pick_unit_dir(raw: &str, candidate: &Path, home: &Path) -> Result<PathBuf, String> {
    let paths = parse_unit_path(raw)?;
    if paths.iter().any(|p| p == candidate) {
        return Ok(candidate.to_path_buf());
    }
    paths
        .into_iter()
        .find(|p| p.starts_with(home) && p.ends_with("systemd/user"))
        .ok_or_else(|| {
            format!(
                "the systemd user manager does not read unit files from {}; refusing to install where it cannot load them",
                candidate.display()
            )
        })
}

/// The folders of a `busctl --json=short get-property ... UnitPath` answer.
fn parse_unit_path(raw: &str) -> Result<Vec<PathBuf>, String> {
    let property: Value =
        serde_json::from_str(raw).map_err(|_| "cannot parse the systemd UnitPath property")?;
    if property["type"] != "as" {
        return Err("invalid systemd UnitPath property".into());
    }
    property["data"]
        .as_array()
        .ok_or("invalid systemd UnitPath property")?
        .iter()
        .map(|v| v.as_str().map(PathBuf::from))
        .collect::<Option<_>>()
        .ok_or_else(|| "invalid systemd UnitPath property".to_owned())
}
pub(in crate::service) fn bad_binary(exe: &Path) -> bool {
    exe.starts_with("/tmp")
        || exe.starts_with("/var/tmp")
        || exe.starts_with(std::env::temp_dir())
        || exe.components().any(|c| c.as_os_str() == "target")
        || in_cargo_build_dir(exe)
}

/// A test or dev binary in a Cargo build directory is refused like one under `target/`, whatever
/// `CARGO_TARGET_DIR` names it (the lidge CI cache `~/.cache/goat-ci-target` has no `target`
/// component). Cargo writes `CACHEDIR.TAG` only into a target directory it created itself, and
/// lidge pre-creates its folder, so the profile directory's build lock (`.cargo-lock`) and
/// fingerprint folder (`.fingerprint`), written on every build, mark it as well.
fn in_cargo_build_dir(exe: &Path) -> bool {
    exe.ancestors().skip(1).any(|dir| {
        dir.join(".cargo-lock").is_file()
            || dir.join(".fingerprint").is_dir()
            || std::fs::read_to_string(dir.join("CACHEDIR.TAG"))
                .is_ok_and(|tag| tag.contains("created by cargo"))
    })
}

#[cfg(test)]
mod bad_binary_tests {
    use super::{bad_binary, in_cargo_build_dir};

    #[test]
    fn a_binary_in_a_cargo_tagged_build_dir_of_any_name_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let build = root.path().join("goat-ci-target");
        std::fs::create_dir_all(build.join("debug")).unwrap();
        let exe = build.join("debug/goat2-host");
        assert!(!in_cargo_build_dir(&exe), "no tag yet");
        std::fs::write(
            build.join("CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n# This file is a cache directory tag created by cargo.\n",
        )
        .unwrap();
        assert!(in_cargo_build_dir(&exe));
    }

    /// lidge pre-creates `~/.cache/goat-ci-target`, so Cargo never tags it: its profile
    /// directory's build lock alone refuses the binary. The fixture lives in the crate folder,
    /// outside every temporary directory and `target` component, so only the lock can refuse it.
    #[test]
    fn a_binary_in_a_precreated_untagged_build_dir_is_refused_by_its_cargo_lock() {
        let root = tempfile::Builder::new()
            .prefix(".bad-binary-fixture-")
            .tempdir_in(env!("CARGO_MANIFEST_DIR"))
            .unwrap();
        let profile = root.path().join("goat-ci-target/debug");
        std::fs::create_dir_all(&profile).unwrap();
        let exe = profile.join("goat2-host");
        assert!(!bad_binary(&exe), "no Cargo marker yet: {}", exe.display());
        std::fs::write(profile.join(".cargo-lock"), "").unwrap();
        assert!(!root.path().join("goat-ci-target/CACHEDIR.TAG").exists());
        assert!(bad_binary(&exe));
    }

    #[test]
    fn a_binary_beside_a_cargo_fingerprint_folder_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("goat-ci-target/debug");
        std::fs::create_dir_all(profile.join(".fingerprint")).unwrap();
        assert!(in_cargo_build_dir(&profile.join("goat2-host")));
    }

    #[test]
    fn another_tools_cache_tag_does_not_refuse_an_installed_binary() {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(
            root.path().join("CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n# created by another tool\n",
        )
        .unwrap();
        assert!(!in_cargo_build_dir(&bin.join("goat2-host")));
    }
}
