//! The ssh config that reaches members as `goat2-pen-<name>` (`goat2-dev-pen-<name>` in a Dev build): one `Host`
//! block per member name with `ProxyCommand <this binary> pipe %n 22`, one exact `goat2-pen-<nodeId>` block per member
//! that pins its noise key, and a `goat2-pen-*` fallback for names added later; the daemon's `known_hosts` with strict
//! checking, and a shared connection per host for 10 minutes where ssh has one (not on Windows) and the control
//! socket path fits.
//!
//! `ssh-config --write` writes it to `<ssh dir>/goat2-pen/config`, `--install` also puts its `Include` line first in
//! `<ssh dir>/config` (below v1 Pen's own, which v1 removes only as the first line), keeping a backup, through a
//! symlinked config, under a lock the release and Dev builds share; `--uninstall` removes exactly that line and the
//! file. The daemon rewrites the file on every new view once it exists ([`refresh`]), so a joined machine sees its new
//! peers without another command.
//!
//! Owner: lane P2-I (dashboard). Ports `pen/internal/cli/sshconfig.go`, `sshconfig_unix.go`, `sshconfig_windows.go`
//! and `pen/internal/cli/common.go` (`knownHostsPath`); the verb is `goat2-pen-cli`'s `ssh_config`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use goat2_pen_proto::mesh::view::View;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::dirs::{self, env_name, user_home};

use super::gopath::{self, path_error};
use super::hostkeys::{mkdir_private, replace_with, ssh_alias, ssh_dir_name};

/// The smallest `sun_path` (macOS, with its NUL): ssh binds the control socket under its path plus a 17-byte
/// `.<16 random>` suffix, and `%C` expands to 40 hex digits.
const CONTROL_SOCKET_MAX: usize = 104;

/// Where the ssh config lives and what its `ProxyCommand` runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshEnv {
    pub channel: ChannelTag,
    /// `SSHFiles.Dir`: `GOAT2_PEN_SSH_DIR`, else `~/.ssh` for the user's own node ([`dirs::uses_user_ssh_dir`]) and
    /// `<state folder>/ssh` for any other.
    pub dir: String,
    /// `SSHFiles.KnownHosts`: `GOAT2_PEN_SSH_DIR/known_hosts`, else `~/.ssh/goat2-pen/known_hosts` for the user's own
    /// node ("" without a home) and `<state folder>/ssh/known_hosts` for any other.
    pub known_hosts: String,
    /// `GOAT2_PEN_HOME` as set ("" when unset): a home other than the default travels in the `ProxyCommand`.
    pub home_env: String,
    /// This binary, symlinks resolved (`exePath`).
    pub exe: String,
}

impl SshEnv {
    /// The settings `goat2-pen ssh-config` and the daemon read from the environment, this binary included.
    pub fn from_env(ch: ChannelTag) -> Result<SshEnv, String> {
        Ok(SshEnv {
            exe: exe_path()?.to_string_lossy().into_owned(),
            ..SshEnv::paths(ch)?
        })
    }

    /// The paths from the environment, with no binary (`--uninstall` needs none). A folder name that is not UTF-8 is
    /// refused before anything is written: read as unset or rewritten, it would send the edits to another folder.
    pub fn paths(ch: ChannelTag) -> Result<SshEnv, String> {
        SshEnv::paths_from(ch, &|k| std::env::var_os(k), user_home())
    }

    /// [`SshEnv::paths`] with the environment and the user's home folder passed in.
    pub fn paths_from(
        ch: ChannelTag,
        var: &dyn Fn(&str) -> Option<std::ffi::OsString>,
        user_home: Option<PathBuf>,
    ) -> Result<SshEnv, String> {
        let text = |name: &str, v: Option<std::ffi::OsString>| -> Result<String, String> {
            v.map_or(Ok(String::new()), |v| {
                v.into_string().map_err(|_| {
                    format!("{name} is not valid UTF-8; this ssh config cannot name it")
                })
            })
        };
        let ssh_dir = text(&env_name(ch, "SSH_DIR"), var(&env_name(ch, "SSH_DIR")))?;
        let home_var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
        let home = text(home_var, user_home.map(PathBuf::into_os_string))?;
        let home_env = text(&env_name(ch, "HOME"), var(&env_name(ch, "HOME")))?;
        let own_dir = if ssh_dir.is_empty() {
            own_ssh_dir(ch, &home_env, &home)?
        } else {
            None
        };
        let dir = if ssh_dir.is_empty() {
            own_dir
                .clone()
                .unwrap_or_else(|| gopath::join(&home, ".ssh"))
        } else {
            ssh_dir.clone()
        };
        let known_hosts = if !ssh_dir.is_empty() {
            gopath::join(&ssh_dir, "known_hosts")
        } else if let Some(own) = &own_dir {
            gopath::join(own, "known_hosts")
        } else if home.is_empty() {
            String::new()
        } else {
            gopath::join(
                &gopath::join(&gopath::join(&home, ".ssh"), &ssh_dir_name(ch)),
                "known_hosts",
            )
        };
        Ok(SshEnv {
            channel: ch,
            dir,
            known_hosts,
            home_env,
            exe: String::new(),
        })
    }

    /// The settings of the `ssh-config` verb, and the node's state folder when its daemon does not keep the file it
    /// writes current. A person may point ssh at a node of their own in another state folder, so the verb writes ~/.ssh then; from a
    /// temporary folder it would leave ~/.ssh with a node that is about to go, or without the default node's config
    /// (P0 2026-12-22), so a command that `changes` files is refused there.
    pub fn for_command(ch: ChannelTag, changes: bool) -> Result<(SshEnv, Option<String>), String> {
        SshEnv::for_command_from(ch, changes, &|k| std::env::var_os(k), user_home())
    }

    /// [`SshEnv::for_command`] with the environment and the user's home folder passed in.
    pub fn for_command_from(
        ch: ChannelTag,
        changes: bool,
        var: &dyn Fn(&str) -> Option<std::ffi::OsString>,
        user_home: Option<PathBuf>,
    ) -> Result<(SshEnv, Option<String>), String> {
        let env = SshEnv::paths_from(ch, var, user_home.clone())?;
        if var(&env_name(ch, "SSH_DIR")).is_some_and(|d| !d.is_empty()) {
            return Ok((env, None));
        }
        let home = user_home
            .map(|h| h.to_string_lossy().into_owned())
            .unwrap_or_default();
        if own_ssh_dir(ch, &env.home_env, &home)?.is_none() {
            return Ok((env, None));
        }
        let users = gopath::join(&home, ".ssh");
        let state = dirs::absolute(Path::new(&env.home_env)).map_err(|e| e.to_string())?;
        if changes && dirs::is_temporary(&state) {
            return Err(format!(
                "{} is in a temporary folder, so its ssh config never replaces or removes the one in {users}; set {} to a folder for it",
                state.display(),
                env_name(ch, "SSH_DIR")
            ));
        }
        Ok((
            SshEnv { dir: users, ..env },
            Some(state.display().to_string()),
        ))
    }

    /// `<ssh dir>/goat2-pen`.
    pub fn own_dir(&self) -> String {
        gopath::join(&self.dir, &ssh_dir_name(self.channel))
    }

    /// `<ssh dir>/goat2-pen/config`.
    pub fn config_file(&self) -> String {
        gopath::join(&self.own_dir(), "config")
    }

    /// `<ssh dir>/config`.
    pub fn user_config(&self) -> String {
        gopath::join(&self.dir, "config")
    }

    /// The config text for `v` (none: the fallback block alone).
    pub fn text(&self, v: Option<&View>) -> String {
        config_text(
            self.channel,
            &proxy_prefix(self.channel, &self.exe, &self.home_env),
            &self.known_hosts,
            &self.own_dir(),
            &hosts_of(v),
        )
    }

    /// `includeLine`: the path quoted; `Include` takes no `%` tokens, so none are escaped.
    pub fn include_line(&self) -> String {
        format!("Include \"{}\"", config_path(&self.config_file()))
    }
}

/// `<state folder>/ssh` when the node `home_env` names is not the user's own; None for the user's (and without a
/// `GOAT2_PEN_HOME`, which is the default node).
fn own_ssh_dir(ch: ChannelTag, home_env: &str, home: &str) -> Result<Option<String>, String> {
    if home_env.is_empty() {
        return Ok(None);
    }
    let state = dirs::absolute(Path::new(home_env)).map_err(|e| e.to_string())?;
    let home = Some(Path::new(home)).filter(|h| !h.as_os_str().is_empty());
    if dirs::uses_user_ssh_dir(ch, &state, home) {
        return Ok(None);
    }
    Ok(Some(
        dirs::own_ssh_dir(&state).to_string_lossy().into_owned(),
    ))
}

/// `exePath`: this binary, symlinks resolved. Releases also ship these bytes as `goat2-pen`, the name installed commands
/// use; a service, a daemon or an ssh config started from that copy names the `goat2-pen-rust` beside it, because the host
/// and the CLI tell a Go service from ours by that name.
pub fn exe_path() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(own_program(fs::canonicalize(&exe).unwrap_or(exe)))
}

fn own_program(exe: PathBuf) -> PathBuf {
    let own = exe
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| matches!(*s, "goat2-pen" | "goat2-dev-pen"))
        .map(|s| exe.with_file_name(format!("{s}-rust{}", std::env::consts::EXE_SUFFIX)))
        .filter(|p| p.is_file());
    own.unwrap_or(exe)
}

/// `sshHost`: one member's concrete Host block; `user` is empty when the member published none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SshHost {
    pub name: String,
    pub user: String,
    pub node_id: String,
    pub noise_pub: String,
}

/// `hostsOf`.
pub fn hosts_of(v: Option<&View>) -> Vec<SshHost> {
    v.map(|v| {
        v.sorted_members()
            .into_iter()
            .map(|m| SshHost {
                name: m.name,
                user: m.user,
                node_id: m.node_id,
                noise_pub: m.noise_pub,
            })
            .collect()
    })
    .unwrap_or_default()
}

/// `shellQuote` for the `sh -c` that runs `ProxyCommand`.
pub fn shell_quote(s: &str) -> String {
    super::hostkeys::shell_quote(s)
}

/// `sshArg`: double-quoted for ssh_config, with ssh's `%` tokens kept literal.
pub fn ssh_arg(s: &str) -> String {
    format!("\"{}\"", s.replace('%', "%%"))
}

/// `proxyPrefix`: the `ProxyCommand` through `pipe` for ssh's `sh -c`; a home other than the default travels in
/// `GOAT2_PEN_HOME`.
#[cfg(not(windows))]
pub fn proxy_prefix(ch: ChannelTag, exe: &str, home: &str) -> String {
    let cmd = format!("{} pipe", shell_quote(exe));
    if home.is_empty() {
        return cmd;
    }
    format!("env {}={} {cmd}", env_name(ch, "HOME"), shell_quote(home))
}

/// `quoteArg`: double-quoted for `CommandLineToArgvW` (backslashes before a quote, and before the closing one,
/// doubled).
pub fn quote_arg(s: &str) -> String {
    let mut b = String::from("\"");
    let mut slashes = 0usize;
    for c in s.chars() {
        match c {
            '\\' => {
                slashes += 1;
                continue;
            }
            '"' => b.push_str(&"\\".repeat(2 * slashes + 1)),
            _ => b.push_str(&"\\".repeat(slashes)),
        }
        slashes = 0;
        b.push(c);
    }
    b.push_str(&"\\".repeat(2 * slashes));
    b.push('"');
    b
}

/// `proxyPrefix` for Win32-OpenSSH, which starts it without a shell: each argument quoted for
/// `CommandLineToArgvW`, and a home other than the default as `pipe --home`.
#[cfg(windows)]
pub fn proxy_prefix(_ch: ChannelTag, exe: &str, home: &str) -> String {
    let mut cmd = format!("{} pipe", quote_arg(exe));
    if !home.is_empty() {
        cmd.push_str(&format!(" --home {}", quote_arg(home)));
    }
    cmd
}

/// The fallback block's node argument: in single quotes a typed name reaches pen as one word (Windows: no shell).
const FALLBACK_NODE: &str = if cfg!(windows) { "%n" } else { "'%n'" };
/// OpenSSH on unix has ControlMaster; Win32-OpenSSH has none.
const CONNECTION_REUSE: bool = !cfg!(windows);

/// `fallbackHost`: every alias without a quote in it (unix), every alias (Windows).
fn fallback_host(ch: ChannelTag) -> String {
    if cfg!(windows) {
        format!("{}*", ssh_alias(ch))
    } else {
        format!("{}* \"!*'*\"", ssh_alias(ch))
    }
}

/// `configPath`: forward slashes on Windows (ssh_config treats a backslash before a quote, space or backslash as an
/// escape).
pub fn config_path(p: &str) -> String {
    if cfg!(windows) {
        p.replace('\\', "/")
    } else {
        p.to_owned()
    }
}

/// `sshConfigText`: one Host block per member name, one exact `<alias><nodeId>` block per member whose id no member
/// uses as a name, then the fallback. `cmd` is the quoted command through `pipe`.
pub fn config_text(
    ch: ChannelTag,
    cmd: &str,
    known_hosts: &str,
    control_dir: &str,
    hosts: &[SshHost],
) -> String {
    let mut b = String::from(
        "# Written by goat2-pen ssh-config. goat2-pen ssh-config --uninstall removes it.\n",
    );
    let control_prefix = gopath::join(control_dir, "cm-");
    let reuse = CONNECTION_REUSE && control_prefix.len() + 40 + 17 < CONTROL_SOCKET_MAX;
    let cmd = cmd.replace('%', "%%");
    let known = ssh_arg(&config_path(known_hosts));
    let block = |b: &mut String, pattern: &str, user: &str, node: &str| {
        b.push_str(&format!("Host {pattern}\n"));
        if !user.is_empty() {
            b.push_str(&format!("    User {user}\n"));
        }
        b.push_str(&format!("    ProxyCommand {cmd} {node} 22\n"));
        b.push_str(&format!("    UserKnownHostsFile {known}\n"));
        b.push_str("    StrictHostKeyChecking yes\n");
        if !reuse {
            return;
        }
        b.push_str("    ControlMaster auto\n");
        let quoted = ssh_arg(&control_prefix);
        b.push_str(&format!(
            "    ControlPath {}%C\"\n",
            quoted.strip_suffix('"').unwrap_or(&quoted)
        ));
        b.push_str("    ControlPersist 10m\n");
    };
    let alias = ssh_alias(ch);
    for h in hosts {
        block(&mut b, &format!("{alias}{}", h.name), &h.user, "%n");
    }
    let names: std::collections::HashSet<&str> = hosts.iter().map(|h| h.name.as_str()).collect();
    for h in hosts {
        if h.node_id.is_empty() || names.contains(h.node_id.as_str()) {
            continue;
        }
        b.push_str(&format!("Host {alias}{}\n", h.node_id));
        if !h.user.is_empty() {
            b.push_str(&format!("    User {}\n", h.user));
        }
        b.push_str(&format!(
            "    ProxyCommand {cmd} --node {} --noise {} 22\n",
            h.node_id, h.noise_pub
        ));
        b.push_str(&format!("    UserKnownHostsFile {known}\n"));
        b.push_str("    StrictHostKeyChecking yes\n");
        if CONNECTION_REUSE {
            b.push_str("    ControlMaster no\n    ControlPath none\n");
        }
    }
    block(&mut b, &fallback_host(ch), "", FALLBACK_NODE);
    b
}

/// `writeSSHConfig`: `text` to `<ssh dir>/goat2-pen/config` (folder 0700, file owner-only); its path.
pub fn write_config(env: &SshEnv, text: &str) -> Result<String, String> {
    let own = env.own_dir();
    mkdir_private(Path::new(&own)).map_err(|e| path_error("mkdir", &own, &e))?;
    let path = env.config_file();
    replace_with(Path::new(&path), ".config.tmp", text.as_bytes(), |tmp| {
        goat2_pen_store::dirs::restrict_file(tmp)
    })
    .map_err(|e| path_error("write", &path, &e))?;
    Ok(path)
}

/// `lockSSHConfig`: edits of `~/.ssh/config` by the release and the Dev build take one lock.
fn lock_config(env: &SshEnv) -> Result<goat2_pen_store::lock::LockGuard, String> {
    mkdir_private(Path::new(&env.dir)).map_err(|e| path_error("mkdir", &env.dir, &e))?;
    goat2_pen_store::lock::wait_lock(Path::new(&gopath::join(&env.dir, ".goat2-pen-config.lock")))
        .map_err(|e| e.to_string())
}

/// Lines of `cfg` with their LF (the last one may have none).
fn lines(cfg: &[u8]) -> impl Iterator<Item = &[u8]> {
    cfg.split_inclusive(|&b| b == b'\n')
}

fn trimmed(line: &[u8]) -> &[u8] {
    let mut l = line;
    while let Some(r) = l.strip_suffix(b"\n").or_else(|| l.strip_suffix(b"\r")) {
        l = r;
    }
    l
}

/// `withoutOwnInclude`: `cfg` without this build's Include lines (today's, or an older unquoted or native-separator
/// one), wherever they stand, and how many it removed.
pub fn without_own_include(env: &SshEnv, cfg: &[u8]) -> (Vec<u8>, usize) {
    let path = env.config_file();
    let own = [
        env.include_line(),
        format!("Include \"{path}\""),
        format!("Include {path}"),
    ];
    let mut out = Vec::with_capacity(cfg.len());
    let mut n = 0;
    for line in lines(cfg) {
        if own.iter().any(|o| o.as_bytes() == trimmed(line)) {
            n += 1;
            continue;
        }
        out.extend_from_slice(line);
    }
    (out, n)
}

/// `leadingV1Include`: how many leading bytes of `cfg` are v1 Pen's Include lines.
fn leading_v1_include(env: &SshEnv, cfg: &[u8]) -> usize {
    let path = gopath::join(&gopath::join(&env.dir, "pen"), "config");
    let v1 = [
        format!("Include \"{}\"", config_path(&path)),
        format!("Include \"{path}\""),
        format!("Include {path}"),
    ];
    let mut k = 0;
    for line in lines(cfg) {
        if !v1.iter().any(|v| v.as_bytes() == trimmed(line)) {
            break;
        }
        k += line.len();
    }
    k
}

/// `replaceFile`: writes through a symlinked config (dotfile managers link it) by replacing the link's target.
fn replace_file(path: &str, data: &[u8], ch: ChannelTag) -> Result<(), String> {
    let target = fs::canonicalize(path).unwrap_or_else(|_| PathBuf::from(path));
    let base = target
        .file_name()
        .map(|b| b.to_string_lossy().into_owned())
        .unwrap_or_default();
    let prefix = format!("{base}.{}-tmp-", ssh_dir_name(ch));
    replace_with(&target, &prefix, data, |_| Ok(())).map_err(|e| path_error("write", path, &e))
}

/// `installInclude`: the Include line first in `<ssh dir>/config` (after v1 Pen's own), with a backup of an existing
/// file; the backup's path, "" when none was made (or the line already stood there, once).
pub fn install_include(env: &SshEnv) -> Result<String, String> {
    let _lock = lock_config(env)?;
    let cfg = env.user_config();
    let (old, existed) = match fs::read(&cfg) {
        Ok(b) => (b, true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (Vec::new(), false),
        Err(e) => return Err(path_error("open", &cfg, &e)),
    };
    let (rest, _) = without_own_include(env, &old);
    let k = leading_v1_include(env, &rest);
    let mut want = rest[..k].to_vec();
    want.extend_from_slice(env.include_line().as_bytes());
    want.push(b'\n');
    want.extend_from_slice(&rest[k..]);
    if existed && want == old {
        return Ok(String::new());
    }
    let mut backup = String::new();
    if existed {
        // A new private file renamed over the backup: an existing backup that is a symlink or a hard link is replaced,
        // never written through (Go's os.WriteFile follows it, sshconfig.go:281-288).
        backup = format!("{cfg}.{}-backup", ssh_dir_name(env.channel));
        let prefix = format!("config.{}-backup-tmp-", ssh_dir_name(env.channel));
        replace_with(Path::new(&backup), &prefix, &rest, |tmp| {
            goat2_pen_store::dirs::restrict_file(tmp)
        })
        .map_err(|e| path_error("write", &backup, &e))?;
    }
    replace_file(&cfg, &want, env.channel)?;
    Ok(backup)
}

/// `uninstallSSHConfig`: removes exactly the Include line `install_include` added and the config Pen wrote; the
/// daemon's `known_hosts` stays.
pub fn uninstall(env: &SshEnv) -> Result<(), String> {
    let _lock = lock_config(env)?;
    let cfg = env.user_config();
    match fs::read(&cfg) {
        Ok(old) => {
            let (rest, n) = without_own_include(env, &old);
            if n > 0 {
                replace_file(&cfg, &rest, env.channel)?;
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(path_error("open", &cfg, &e)),
    }
    let file = env.config_file();
    match fs::remove_file(&file) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(path_error("remove", &file, &e)),
    }
}

/// `refreshSSHConfig`: rewrites `<ssh dir>/goat2-pen/config` from a new view, only once `--write` or `--install`
/// created it.
pub fn refresh(env: &SshEnv, v: &View) -> Result<(), String> {
    let file = env.config_file();
    match fs::metadata(&file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(path_error("stat", &file, &e)),
        Ok(_) => {}
    }
    write_config(env, &env.text(Some(v))).map(|_| ())
}

#[cfg(test)]
mod own_program_tests {
    use super::*;

    #[test]
    fn the_copy_named_goat2_pen_names_the_rust_program_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| {
            dir.path()
                .join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
        };
        let copy = file("goat2-pen");
        assert_eq!(own_program(copy.clone()), copy, "nothing beside it");
        fs::write(file("goat2-pen-rust"), b"").unwrap();
        assert_eq!(own_program(copy), file("goat2-pen-rust"));
        assert_eq!(own_program(file("goat2-pen-rust")), file("goat2-pen-rust"));
        assert_eq!(own_program(file("other")), file("other"));
    }
}
