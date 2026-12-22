//! Host keys: this node publishes its sshd public keys and its ssh login in a signed `hostkeys` record whenever they
//! differ from what the view holds (at start and every hour), and writes every member's keys to a `known_hosts` file
//! as `goat2-pen-<name>,goat2-pen-<nodeId> <key>` lines (`goat2-dev-pen-` in a Dev build) on every new view, so
//! `ssh goat2-pen-<name>` checks the host key. Keys Pen cannot read are reported in `ls` (`hostKeysError`) with the fix,
//! never fetched from the local sshd instead (another local user could answer on its port).
//!
//! Owner: lane P2-I (dashboard). Ports `pen/internal/daemon/hostkeys.go` (`DefaultKnownHosts`, `ReadHostKeys`,
//! `pathCause`, `hostKeysLoop`, `LoginUser`, `localAccountName`, `checkHostKeys`, `noteHostKeys`, `writeKnownHosts`),
//! `hostkeys_unix.go` and `hostkeys_windows.go` (`defaultHostKeyGlob`, `hostKeysFix`, `hostKeysDirFix`, `loginName`).

use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use goat2_pen_proto::mesh::view::View;
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::dirs::{self, product, user_home};

use super::gopath::{self, cause};

/// The most keys a record carries.
pub const MAX_KEYS: usize = 8;

/// `state.SSHDirName`: the folder under `~/.ssh` for the ssh config and `known_hosts`.
pub fn ssh_dir_name(ch: ChannelTag) -> String {
    format!("{}-pen", product(ch))
}

/// `state.SSHAlias`: the host alias prefix.
pub fn ssh_alias(ch: ChannelTag) -> String {
    format!("{}-pen-", product(ch))
}

/// `DefaultKnownHosts`: `~/.ssh/goat2-pen/known_hosts` (`goat2-dev-pen` in a Dev build).
pub fn default_known_hosts(ch: ChannelTag) -> Option<PathBuf> {
    user_home().map(|h| h.join(".ssh").join(ssh_dir_name(ch)).join("known_hosts"))
}

/// The `known_hosts` the daemon writes: `<GOAT2_PEN_SSH_DIR>/known_hosts` joined lexically as Go's
/// `filepath.Join` and the ssh config's `UserKnownHostsFile` do (a `..` after a symlink is not followed). Without it,
/// [`default_known_hosts`] for the user's own node ([`dirs::uses_user_ssh_dir`]) and `<state folder>/ssh/known_hosts`
/// for any other. The folder's name is taken as the OS gives it, UTF-8 or not.
pub fn known_hosts_in(ssh_dir: Option<std::ffi::OsString>, ch: ChannelTag) -> Option<PathBuf> {
    match ssh_dir.filter(|d| !d.is_empty()) {
        Some(d) => Some(gopath::clean_path(&PathBuf::from(d).join("known_hosts"))),
        None => {
            let state = dirs::dir(ch).ok()?;
            if dirs::uses_user_ssh_dir(ch, &state, user_home().as_deref()) {
                default_known_hosts(ch)
            } else {
                Some(dirs::own_ssh_dir(&state).join("known_hosts"))
            }
        }
    }
}

/// `defaultHostKeyGlob`.
#[cfg(not(windows))]
pub fn default_host_key_glob() -> String {
    "/etc/ssh/ssh_host_*_key.pub".into()
}

/// `defaultHostKeyGlob`: the keys of Windows's OpenSSH Server under `%ProgramData%\ssh`.
#[cfg(windows)]
pub fn default_host_key_glob() -> String {
    let dir = std::env::var("ProgramData")
        .ok()
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| r"C:\ProgramData".into());
    gopath::join(&gopath::join(&dir, "ssh"), "ssh_host_*_key.pub")
}

/// `shellQuote`.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// `psQuote`: a PowerShell single-quoted string.
pub fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// `hostKeysFix`: quotes each path whole (a glob can match names with shell syntax).
#[cfg(not(windows))]
pub fn host_keys_fix(paths: &[String]) -> String {
    let quoted: Vec<String> = paths.iter().map(|p| shell_quote(p)).collect();
    format!(
        "make them readable (sudo chmod a+r {}), then run goat2-pen down and goat2-pen up, or wait up to an hour",
        quoted.join(" ")
    )
}

/// `hostKeysFix`: grants Authenticated Users read access to the public keys that failed.
#[cfg(windows)]
pub fn host_keys_fix(paths: &[String]) -> String {
    let cmds: Vec<String> = paths
        .iter()
        .map(|p| format!("icacls {} /grant '*S-1-5-11:(R)'", ps_quote(p)))
        .collect();
    format!(
        "in an administrator PowerShell run {}, then goat2-pen down and goat2-pen up, or wait up to an hour",
        cmds.join("; ")
    )
}

/// `hostKeysDirFix`: names the access Pen needs without a command that would widen it for others.
#[cfg(not(windows))]
pub fn host_keys_dir_fix(dir: &str) -> String {
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    format!(
        "ask an administrator to give this account (uid {uid}) read and search access to {} in a way that fits its existing permissions, then run goat2-pen down and goat2-pen up, or wait up to an hour",
        shell_quote(dir)
    )
}

/// `hostKeysDirFix`: list and traverse on the folder itself, inherited by nothing.
#[cfg(windows)]
pub fn host_keys_dir_fix(dir: &str) -> String {
    format!(
        "in an administrator PowerShell run icacls {} /grant '*S-1-5-11:(RX)', then goat2-pen down and goat2-pen up, or wait up to an hour",
        ps_quote(dir)
    )
}

/// `ReadHostKeys`: the public keys matching `glob` as sorted `type base64` lines (at most 8), and, when the key
/// folder or some key files could not be read, what failed and how to fix it.
pub fn read_host_keys(glob: &str, ch: ChannelTag) -> (Vec<String>, String) {
    let effect = format!(
        ": those keys are not published, so ssh {}<name> from other members can fail host key checking; ",
        ssh_alias(ch)
    );
    let paths = gopath::glob(glob);
    if paths.is_empty() {
        // Glob hides a folder it cannot list; a missing folder only means no sshd here.
        let dir = gopath::dir(glob);
        if let Err(e) = fs::read_dir(&dir).and_then(|rd| rd.collect::<io::Result<Vec<_>>>())
            && e.kind() != io::ErrorKind::NotFound
        {
            let problem = format!(
                "cannot list {dir} ({}){effect}{}",
                cause(&e),
                host_keys_dir_fix(&dir)
            );
            return (Vec::new(), problem);
        }
    }
    let mut keys = Vec::new();
    let (mut unreadable, mut failed) = (Vec::new(), Vec::new());
    for p in paths {
        match fs::read(&p) {
            Ok(b) => {
                let text = String::from_utf8_lossy(&b);
                let mut f = text.split_whitespace();
                if let (Some(t), Some(k)) = (f.next(), f.next()) {
                    keys.push(format!("{t} {k}"));
                }
            }
            Err(e) => {
                unreadable.push(format!("{p} ({})", cause(&e)));
                failed.push(p);
            }
        }
    }
    keys.sort();
    keys.dedup();
    keys.truncate(MAX_KEYS);
    let problem = if unreadable.is_empty() {
        String::new()
    } else {
        format!(
            "cannot read {}{effect}{}",
            unreadable.join("; "),
            host_keys_fix(&failed)
        )
    };
    (keys, problem)
}

/// `localAccountName`: the ssh login of a Windows account (`COMPUTER\name`), lowercased, when the account belongs to
/// this computer; "" for a domain account, whose login would need `name@domain`.
pub fn local_account_name(account: &str, computer: &str) -> String {
    let Some(i) = account.rfind('\\') else {
        return String::new();
    };
    if account[..i].to_lowercase() != computer.to_lowercase() {
        return String::new();
    }
    account[i + 1..].to_lowercase()
}

/// `loginName` of `user.Current()`: the account name from the password database.
#[cfg(unix)]
fn login_name() -> String {
    // SAFETY: getpwuid_r writes only into the buffers it is given; the result pointer is checked before use and the
    // name it points to lives in buf, which outlives the read.
    unsafe {
        let uid = libc::getuid();
        let mut pw: libc::passwd = std::mem::zeroed();
        let mut out: *mut libc::passwd = std::ptr::null_mut();
        let mut buf = vec![0 as libc::c_char; 16 << 10];
        let rc = libc::getpwuid_r(uid, &raw mut pw, buf.as_mut_ptr(), buf.len(), &raw mut out);
        if rc != 0 || out.is_null() || pw.pw_name.is_null() {
            return String::new();
        }
        std::ffi::CStr::from_ptr(pw.pw_name)
            .to_string_lossy()
            .into_owned()
    }
}

/// `loginName`: `COMPUTER\name` to `name` for a local account. The account and the NetBIOS computer name come from
/// the logon environment (`USERDOMAIN`, `USERNAME`, `COMPUTERNAME`), which Windows sets from the same token Go reads.
#[cfg(windows)]
fn login_name() -> String {
    let var = |k: &str| std::env::var(k).unwrap_or_default();
    let (domain, user, computer) = (var("USERDOMAIN"), var("USERNAME"), var("COMPUTERNAME"));
    if user.is_empty() || computer.is_empty() {
        return String::new();
    }
    local_account_name(&format!("{domain}\\{user}"), &computer)
}

/// `LoginUser`: this process's login name when it is a valid hostkeys user, else "".
pub fn login_user() -> String {
    let name = login_name();
    if goat2_pen_proto::mesh::record::valid_user(&name) {
        name
    } else {
        String::new()
    }
}

/// The `known_hosts` lines of `v`: every member's keys under both of its aliases.
pub fn known_hosts_text(v: &View, ch: ChannelTag) -> String {
    let alias = ssh_alias(ch);
    let mut b = String::new();
    for m in v.sorted_members() {
        for k in m.host_keys.as_deref().unwrap_or(&[]) {
            b.push_str(&format!("{alias}{},{alias}{} {k}\n", m.name, m.node_id));
        }
    }
    b
}

/// `os.MkdirAll(dir, 0o700)`.
pub fn mkdir_private(dir: &Path) -> io::Result<()> {
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
}

/// `os.CreateTemp(dir, prefix+"*")`: a new file, mode 0600, with a random suffix.
pub fn create_temp(dir: &Path, prefix: &str) -> io::Result<(PathBuf, fs::File)> {
    for _ in 0..10_000 {
        let n: u32 = rand::random();
        let path = dir.join(format!("{prefix}{n}"));
        let mut o = fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        match o.open(&path) {
            Ok(f) => return Ok((path, f)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no unused temporary file name",
    ))
}

/// Writes `data` to a new temporary file beside `path` named `prefix*`, lets `prepare` adjust it, then renames it over
/// `path`; the temporary file is removed on any failure.
pub fn replace_with(
    path: &Path,
    prefix: &str,
    data: &[u8],
    prepare: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let (tmp, mut f) = create_temp(dir, prefix)?;
    let res = f
        .write_all(data)
        .and_then(|()| f.sync_all())
        .and_then(|()| {
            drop(f);
            prepare(&tmp)
        })
        .and_then(|()| goat2_pen_store::atomic::replace(&tmp, path));
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

/// `writeKnownHosts`'s file part: `text` to `path` (its folder made 0700), through a temporary file.
pub fn write_known_hosts(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        mkdir_private(dir)?;
    }
    replace_with(path, ".known_hosts.tmp", text.as_bytes(), |_| Ok(()))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    fn running_as_root() -> bool {
        // SAFETY: getuid has no preconditions.
        unsafe { libc::getuid() == 0 }
    }

    #[test]
    fn an_unreadable_key_is_reported_and_the_readable_ones_are_published() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().to_str().unwrap();
        fs::write(
            d.path().join("ssh_host_ed25519_key.pub"),
            "ssh-ed25519 AAAA comment\n",
        )
        .unwrap();
        fs::write(d.path().join("ssh_host_rsa_key.pub"), "ssh-rsa BBBB\n").unwrap();
        fs::write(d.path().join("ssh_host_ecdsa_key.pub"), "ecdsa CCCC\n").unwrap();
        let glob = format!("{p}/ssh_host_*_key.pub");
        let (keys, problem) = read_host_keys(&glob, ChannelTag::Release);
        assert_eq!(keys, ["ecdsa CCCC", "ssh-ed25519 AAAA", "ssh-rsa BBBB"]);
        assert_eq!(problem, "");
        if running_as_root() {
            return;
        }
        let bad = d.path().join("ssh_host_rsa_key.pub");
        fs::set_permissions(&bad, fs::Permissions::from_mode(0o000)).unwrap();
        let (keys, problem) = read_host_keys(&glob, ChannelTag::Release);
        assert_eq!(keys, ["ecdsa CCCC", "ssh-ed25519 AAAA"]);
        let b = bad.to_str().unwrap();
        assert_eq!(
            problem,
            format!(
                "cannot read {b} (permission denied): those keys are not published, so ssh goat2-pen-<name> from other members can fail host key checking; make them readable (sudo chmod a+r '{b}'), then run goat2-pen down and goat2-pen up, or wait up to an hour"
            )
        );
    }

    #[test]
    fn a_folder_that_cannot_be_listed_is_reported_and_a_missing_one_is_not() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().to_str().unwrap();
        let (keys, problem) =
            read_host_keys(&format!("{p}/missing/ssh_host_*_key.pub"), ChannelTag::Dev);
        assert!(keys.is_empty() && problem.is_empty());
        if running_as_root() {
            return;
        }
        let locked = d.path().join("locked");
        fs::create_dir(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let (keys, problem) =
            read_host_keys(&format!("{p}/locked/ssh_host_*_key.pub"), ChannelTag::Dev);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(keys.is_empty());
        let l = locked.to_str().unwrap();
        assert!(
            problem.starts_with(&format!(
                "cannot list {l} (permission denied): those keys are not published, so ssh goat2-dev-pen-<name> from"
            )),
            "{problem}"
        );
        assert!(problem.ends_with(&format!("read and search access to '{l}' in a way that fits its existing permissions, then run goat2-pen down and goat2-pen up, or wait up to an hour")), "{problem}");
    }

    #[test]
    fn host_key_fixes_quote_the_path() {
        assert_eq!(shell_quote("/a b/it's"), r"'/a b/it'\''s'");
        assert_eq!(ps_quote("C:\\it's"), "'C:\\it''s'");
        assert_eq!(
            host_keys_fix(&["/k/a'b".into(), "/k/c".into()]),
            r"make them readable (sudo chmod a+r '/k/a'\''b' '/k/c'), then run goat2-pen down and goat2-pen up, or wait up to an hour"
        );
    }

    #[test]
    fn local_account_names_follow_go() {
        assert_eq!(local_account_name(r"STUDIO\Jun", "studio"), "jun");
        assert_eq!(local_account_name(r"CORP\jun", "studio"), "");
        assert_eq!(local_account_name("jun", "studio"), "");
    }

    #[test]
    fn known_hosts_are_written_privately_through_a_temporary_file() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("ssh/goat2-pen/known_hosts");
        write_known_hosts(&path, "goat2-pen-a,goat2-pen-x ssh-ed25519 AAAA\n").unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "goat2-pen-a,goat2-pen-x ssh-ed25519 AAAA\n"
        );
        let mode = fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode & 0o077, 0, "folder mode {mode:o}");
        assert_eq!(
            fs::read_dir(path.parent().unwrap()).unwrap().count(),
            1,
            "no temporary file is left"
        );
    }
}
