//! The keepalive loop of a Linux machine without a systemd user manager (containers, cloud VMs whose PID 1 is not
//! systemd). scripts/install-goat2-server.sh starts it in place of a service: `<prefix>/keepalive.sh` holds
//! `<prefix>/keepalive.lock`, writes its pid to `<prefix>/keepalive.pid` and starts `goat2-host serve` again every 30 s
//! when no host answers. Retiring or uninstalling the machine has to end this loop before the host, or the host is back
//! within 30 s ([stop]).
//!
//! One loop serves one prefix and one data folder. A loop for another data folder is never touched, and no process is
//! signalled unless it is proven to be the loop: the pid file names it, it belongs to this user, its command line is
//! exactly this prefix's script, and it has the lock file open. Anything less is an error, never a guess.

use std::path::{Path, PathBuf};

/// The loop's script. Its text names the prefix, the data folder and the launcher it starts.
pub const SCRIPT: &str = "keepalive.sh";
/// The pid of the running loop.
pub const PID_FILE: &str = "keepalive.pid";
/// Locked (flock) by the running loop for as long as it lives.
pub const LOCK: &str = "keepalive.lock";
/// Locked by an installer from its check for a running loop until its own loop holds [LOCK].
pub const INSTALL_LOCK: &str = "keepalive.install.lock";
/// Every file the installer and the loop leave in the prefix.
pub const FILES: [&str; 6] = [
    SCRIPT,
    PID_FILE,
    LOCK,
    INSTALL_LOCK,
    "keepalive.log",
    "host.log",
];
/// The second line of every script the installer writes.
const HEADER: &str = "# Written by install-goat2-server.sh: keeps goat2-host running where no systemd user manager exists.";

/// What an installer's keepalive script says it keeps running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Script {
    pub data_dir: PathBuf,
    /// The launcher the loop starts, as the script spells it.
    pub host: String,
}

/// Whose keepalive a prefix holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    /// No keepalive script.
    None,
    /// It keeps the asked data folder's host.
    This(Script),
    /// It keeps another data folder's host.
    Other(Script),
}

/// One single-quoted word as the installer's `squote` writes it (`'it'\''s'`).
fn unquote(word: &str) -> Option<String> {
    let inner = word.strip_prefix('\'')?.strip_suffix('\'')?;
    let mut out = String::with_capacity(inner.len());
    for (i, piece) in inner.split("'\\''").enumerate() {
        if piece.contains('\'') {
            return None;
        }
        if i > 0 {
            out.push('\'');
        }
        out.push_str(piece);
    }
    Some(out)
}

/// Reads a script the installer wrote; None for any other text.
fn parse_script(text: &str) -> Option<Script> {
    let mut lines = text.lines();
    if lines.next()? != "#!/bin/sh" || lines.next()? != HEADER {
        return None;
    }
    let value = |name: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
            .and_then(unquote)
    };
    Some(Script {
        data_dir: PathBuf::from(value("data")?),
        host: value("host")?,
    })
}

/// Whether both paths are the same folder, links resolved when both exist.
pub(crate) fn same_folder(a: &Path, b: &Path) -> bool {
    a == b
        || matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// Whose keepalive `prefix` holds, read from its script. A script that is not the installer's is an error: it may
/// start a host nobody can account for.
pub fn owner(prefix: &Path, data_dir: &Path) -> Result<Owner, String> {
    let path = prefix.join(SCRIPT);
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Owner::None),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let unknown = || {
        format!(
            "{} is not a keepalive script of install-goat2-server.sh; it was left unchanged",
            path.display()
        )
    };
    if !meta.is_file() || meta.len() > 64 * 1024 {
        return Err(unknown());
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let script = parse_script(&text).ok_or_else(unknown)?;
    Ok(if same_folder(&script.data_dir, data_dir) {
        Owner::This(script)
    } else {
        Owner::Other(script)
    })
}

/// The install prefixes whose keepalive may keep this machine's host: the one this binary is installed in, the one the
/// launcher every loop starts leads to, then the default one.
#[must_use]
pub fn candidate_prefixes() -> Vec<PathBuf> {
    let own = std::env::current_exe()
        .ok()
        .and_then(|exe| crate::update::prefix_of(&exe));
    let mut out: Vec<PathBuf> = Vec::new();
    let launcher = crate::config::home_dir()
        .and_then(|home| crate::update::prefix_of(&home.join(".local/bin/goat2-host")));
    let default = crate::update::default_prefix().ok();
    for prefix in own.into_iter().chain(launcher).chain(default) {
        if !out.iter().any(|p| same_folder(p, &prefix)) {
            out.push(prefix);
        }
    }
    out
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{Stopped, running, starting_hosts, stop};
#[cfg(target_os = "linux")]
pub(crate) use linux::{is_ours, serves_a_host};

#[cfg(not(target_os = "linux"))]
mod other;
#[cfg(not(target_os = "linux"))]
pub(crate) use other::serves_a_host;
#[cfg(not(target_os = "linux"))]
pub use other::{Stopped, running, starting_hosts, stop};

/// What [stop] did.
#[derive(Debug)]
pub enum StopOutcome {
    /// The prefix holds no keepalive.
    None,
    /// Its keepalive keeps another data folder's host and was left alone.
    Other(PathBuf),
    /// No loop keeps this data folder's host any more, and none can start while this value lives.
    Stopped(Stopped),
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    //! The installer's own keepalive text, for tests that run the real loop.
    use std::path::{Path, PathBuf};

    const INSTALLER: &str = include_str!("../../../scripts/install-goat2-server.sh");

    fn squote(s: &str) -> String {
        format!("'{}'", s.replace('\'', "'\\''"))
    }

    /// Writes `<prefix>/keepalive.sh` exactly as start_keepalive in the installer does, with its own loop text.
    pub fn try_write_script(
        prefix: &Path,
        data: &Path,
        host: &Path,
        interval: u32,
    ) -> Result<PathBuf, String> {
        let body = INSTALLER
            .split_once("cat <<'KEEP'\n")
            .and_then(|(_, rest)| rest.split_once("\nKEEP\n"))
            .ok_or_else(|| "missing keepalive text in install-goat2-server.sh".to_owned())?
            .0;
        if !INSTALLER.contains(super::HEADER) {
            return Err("install-goat2-server.sh missing expected keepalive header".to_owned());
        }
        let quote_path = |label: &str, path: &Path| {
            path.to_str()
                .map(squote)
                .ok_or_else(|| format!("non-UTF-8 {label} path: {}", path.display()))
        };
        let p = quote_path("prefix", prefix)?;
        let d = quote_path("data", data)?;
        let h = quote_path("host", host)?;
        let text = format!(
            "#!/bin/sh\n{}\nset -u\nprefix={p}\ndata={d}\nhost={h}\ninterval={interval}\n{body}\n",
            super::HEADER
        );
        let path = prefix.join(super::SCRIPT);
        std::fs::write(&path, text)
            .map_err(|e| format!("failed to write {}: {e}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| format!("failed to chmod {}: {e}", path.display()))?;
        }
        Ok(path)
    }

    /// Writes `<prefix>/keepalive.sh` exactly as start_keepalive in the installer does, with its own loop text.
    pub fn write_script(prefix: &Path, data: &Path, host: &Path, interval: u32) -> PathBuf {
        try_write_script(prefix, data, host, interval).expect("write keepalive script")
    }
}

#[cfg(test)]
#[path = "keepalive_tests.rs"]
mod tests;

#[cfg(test)]
mod try_write_tests {
    use super::test_support::try_write_script;

    #[test]
    fn try_write_script_writes_valid_prefix_and_errors_on_missing_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let written = try_write_script(
            dir.path(),
            &dir.path().join("data"),
            &dir.path().join("goat2-host"),
            30,
        )
        .expect("writes keepalive script into existing directory");
        assert!(written.is_file());

        let missing = dir.path().join("does-not-exist");
        assert!(
            try_write_script(
                &missing,
                &dir.path().join("data"),
                &dir.path().join("goat2-host"),
                30,
            )
            .is_err()
        );
    }
}
