//! GOAT's own aliases for hosts a person approved: `~/.ssh/goat2-hosts/<alias>.conf` and a one-line
//! `<alias>.known_hosts` pin, reached through one `Include ~/.ssh/goat2-hosts/*.conf` at the top of `~/.ssh/config`.
//!
//! Adapted from GOAT 1 `apps/server/src/cloudMachines/sshConfig.ts:39-111, 213-391`,
//! `apps/server/src/sshRemote/SshHostSetup.ts:146-154, 311-339, 384-404` and `packages/ssh/src/managedTrust.ts:17-155`
//! @ 916b5ccc1b2 (alias name, pin and config text, refusals, `ssh -G` check with rollback, a check before every
//! use). GOAT 2 uses `goat2-hosts` and `goat2-` aliases so it never touches GOAT 1's `goat-hosts`. A pin is never
//! replaced: a different key for an existing alias is refused. Callers serialize writes ([crate::ssh::connect]).

use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};

use super::config_hosts::{GOAT_ALIAS_PREFIX, GOAT_HOSTS_DIR, ResolvedSsh, split_config_line};
use super::destination::SshDestination;
use super::host_key::{CollectedKey, write_private, write_user_file};

/// The Include line GOAT puts first in `~/.ssh/config`.
pub const INCLUDE_LINE: &str = "Include ~/.ssh/goat2-hosts/*.conf";

/// Why GOAT could not write, keep or use a pin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinError {
    /// The alias already holds a different key: GOAT never replaces one.
    KeyChanged,
    /// `~/.ssh/config`, the folder or a pin file is not a plain file/folder, the user's own config defines the alias,
    /// or the config overrides what GOAT wrote. The sentence says which.
    Conflict(String),
    Io(String),
}

/// `goat2-<address, 38 chars>-<8 hex of sha256(user, host, port)>` (v1 SshHostSetup.ts:146-154).
pub fn managed_alias(dest: &SshDestination) -> String {
    let mut slug: String = dest
        .hostname
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    slug = slug
        .trim_matches('-')
        .chars()
        .take(38)
        .collect::<String>()
        .trim_end_matches('-')
        .to_owned();
    if slug.is_empty() {
        slug = "host".into();
    }
    let identity = format!(
        "{}\n{}\n{}",
        dest.user.as_deref().unwrap_or(""),
        dest.hostname,
        dest.port.map(|p| p.to_string()).unwrap_or_default()
    );
    let digest = Sha256::digest(identity.as_bytes());
    let hex: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!("{GOAT_ALIAS_PREFIX}{slug}-{hex}")
}

/// Whether `alias` is one GOAT makes (never a Pen alias, never a path).
pub fn is_goat_alias(alias: &str) -> bool {
    alias.starts_with(GOAT_ALIAS_PREFIX)
        && !alias.starts_with("goat2-pen-")
        && !alias.starts_with("goat2-dev-pen-")
        && super::config_hosts::is_listable_alias(alias)
        && !alias.contains(['/', '\\'])
}

/// Whether GOAT has files for `alias` (a pin or a conf, even a broken one): the alias is then GOAT's, whatever an
/// earlier `Host` stanza in `~/.ssh/config` says, and every use goes through [verify_managed].
pub fn has_managed_files(home: &Path, alias: &str) -> bool {
    is_goat_alias(alias)
        && [pin_path(home, alias), conf_path(home, alias)]
            .iter()
            .any(|p| std::fs::symlink_metadata(p).is_ok())
}

/// Holds GOAT's lock on `~/.ssh/goat2-hosts` (an OS file lock on `.lock`), so separate GOAT processes (a Nightly and
/// a Dev host) never publish, check or forget pins at the same time. Released when dropped.
pub struct PinLock {
    _file: std::fs::File,
}

impl PinLock {
    /// Waits for the lock (blocking: call from a blocking thread).
    pub fn acquire(home: &Path) -> Result<Self, PinError> {
        let file = Self::open(home)?;
        file.lock()
            .map_err(|e| PinError::Io(format!("could not lock ~/.ssh/goat2-hosts: {e}")))?;
        Ok(Self { _file: file })
    }

    /// The lock if nobody holds it now.
    pub fn try_acquire(home: &Path) -> Result<Option<Self>, PinError> {
        let file = Self::open(home)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Self { _file: file })),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(e)) => Err(PinError::Io(format!(
                "could not lock ~/.ssh/goat2-hosts: {e}"
            ))),
        }
    }

    fn open(home: &Path) -> Result<std::fs::File, PinError> {
        let dir = hosts_dir(home);
        make_hosts_dir(home)?;
        let path = dir.join(".lock");
        refuse_symlink(&path)?;
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        options
            .open(&path)
            .map_err(|e| PinError::Io(format!("could not open {}: {e}", path.display())))
    }
}

/// `~/.ssh/goat2-hosts`.
pub fn hosts_dir(home: &Path) -> PathBuf {
    home.join(".ssh").join(GOAT_HOSTS_DIR)
}

/// Creates `~/.ssh` and `~/.ssh/goat2-hosts` private to this user. On Unix both get mode 0700 (as GOAT 1 does). On
/// Windows a folder GOAT creates gets an owner-only protected DACL (goat2_host_kit::owner_acl), and an existing
/// goat2-hosts (GOAT's own folder) is made owner-only on its handle when it is not, so no other account can add,
/// rename or delete a pin in it. An existing `~/.ssh` is the person's and keeps its permissions on Windows.
fn make_hosts_dir(home: &Path) -> Result<(), PinError> {
    let ssh = home.join(".ssh");
    let dir = hosts_dir(home);
    refuse_symlink(&ssh)?;
    refuse_symlink(&dir)?;
    let create_err = |e: std::io::Error, path: &Path| {
        PinError::Io(format!("could not create {}: {e}", path.display()))
    };
    #[cfg(windows)]
    {
        use goat2_host_kit::owner_acl::{Kind, Pinned, Verdict};
        std::fs::create_dir_all(home).map_err(|e| create_err(e, home))?;
        for (path, ours) in [(&ssh, false), (&dir, true)] {
            match Pinned::create(path, Kind::Dir) {
                Ok(_) => continue,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(create_err(e, path)),
            }
            if ours {
                let pinned = Pinned::open(path, Kind::Dir).map_err(|e| {
                    PinError::Conflict(format!(
                        "GOAT cannot use {} as its folder: {e}",
                        path.display()
                    ))
                })?;
                if pinned.verdict().map_err(|e| create_err(e, path))? != Verdict::Exact {
                    pinned.make_exact().map_err(|e| {
                        PinError::Io(format!(
                            "could not make {} private to this Windows account: {e}",
                            path.display()
                        ))
                    })?;
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        std::fs::create_dir_all(&dir).map_err(|e| create_err(e, &dir))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o700));
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
    }
    Ok(())
}

/// Writes one file of a [PinTxn]: `~/.ssh/config` is the person's file ([write_user_file]), the rest are GOAT's.
fn write_txn_file(home: &Path, path: &Path, text: &str) -> Result<(), String> {
    if path == home.join(".ssh").join("config") {
        write_user_file(path, text)
    } else {
        write_private(path, text)
    }
}

/// `~/.ssh/goat2-hosts/<alias>.known_hosts`.
pub fn pin_path(home: &Path, alias: &str) -> PathBuf {
    hosts_dir(home).join(format!("{alias}.known_hosts"))
}

fn conf_path(home: &Path, alias: &str) -> PathBuf {
    hosts_dir(home).join(format!("{alias}.conf"))
}

fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

fn refuse_symlink(path: &Path) -> Result<(), PinError> {
    if is_symlink(path) {
        return Err(PinError::Conflict(format!(
            "GOAT does not write through the link at {}; make it a plain file.",
            path.display()
        )));
    }
    Ok(())
}

fn quote(value: &str) -> String {
    if value.contains([' ', '\t']) {
        format!("\"{value}\"")
    } else {
        value.to_owned()
    }
}

/// The pinned key's algorithms (rsa keys sign with sha2, as v1 sshConfig.ts does).
fn host_key_algorithms(algorithm: &str) -> String {
    if algorithm == "ssh-rsa" {
        "rsa-sha2-512,rsa-sha2-256".into()
    } else {
        algorithm.to_owned()
    }
}

/// The `<alias>.conf` text: where to connect and how to sign in (from `ssh -G` of what the person picked, identity
/// files included as resolved) and the pin.
pub fn conf_text(home: &Path, alias: &str, resolved: &ResolvedSsh, key: &CollectedKey) -> String {
    let mut text = format!(
        "# Written by GOAT when you approved this host's key. Forget the host in GOAT to remove it.\nHost {alias}\n"
    );
    text.push_str(&format!(
        "  HostName {}\n  Port {}\n",
        resolved.hostname, resolved.port
    ));
    if !resolved.user.is_empty() {
        text.push_str(&format!("  User {}\n", resolved.user));
    }
    if let Some(jump) = &resolved.proxy_jump {
        text.push_str(&format!("  ProxyJump {jump}\n"));
    }
    if let Some(command) = &resolved.proxy_command {
        text.push_str(&format!("  ProxyCommand {command}\n"));
    }
    for file in &resolved.identity_files {
        text.push_str(&format!("  IdentityFile {}\n", quote(file)));
    }
    if resolved.identities_only {
        text.push_str("  IdentitiesOnly yes\n");
    }
    text.push_str(&format!(
        "  HostKeyAlias {alias}\n  UserKnownHostsFile {}\n  GlobalKnownHostsFile {}\n  StrictHostKeyChecking yes\n  UpdateHostKeys no\n  HostKeyAlgorithms {}\n",
        quote(&pin_path(home, alias).to_string_lossy()),
        super::host_key::NULL_FILE,
        host_key_algorithms(&key.algorithm),
    ));
    text
}

fn read_plain(path: &Path) -> Result<Option<String>, PinError> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(PinError::Io(format!(
            "could not read {}: {e}",
            path.display()
        ))),
        Ok(m) if !m.file_type().is_file() => Err(PinError::Conflict(format!(
            "{} is not a plain file; GOAT does not use it.",
            path.display()
        ))),
        Ok(_) => std::fs::read_to_string(path)
            .map(Some)
            .map_err(|e| PinError::Io(format!("could not read {}: {e}", path.display()))),
    }
}

fn parse_pin(alias: &str, text: &str) -> Option<CollectedKey> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let line = lines.next()?;
    if lines.next().is_some() {
        return None;
    }
    let mut parts = line.split_whitespace();
    let (Some(name), Some(algorithm), Some(key), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    (name == alias && super::host_key::fingerprint(key).is_some()).then(|| CollectedKey {
        algorithm: algorithm.to_owned(),
        key_base64: key.to_owned(),
    })
}

/// The key pinned for `alias`, if GOAT pinned exactly one in a plain file.
pub fn pinned_key(home: &Path, alias: &str) -> Option<CollectedKey> {
    read_plain(&pin_path(home, alias))
        .ok()
        .flatten()
        .and_then(|t| parse_pin(alias, &t))
}

/// Whether the user's own config (outside goat2-hosts) names `alias` in a Host line.
fn user_config_names(home: &Path, alias: &str) -> bool {
    super::config_hosts::list_ssh_hosts(home).iter().any(|e| {
        e.target == alias
            && e.source != goat2_contracts::SshHostSource::Goat
            && e.source != goat2_contracts::SshHostSource::KnownHosts
    })
}

fn has_include(text: &str) -> bool {
    text.lines().any(|line| {
        split_config_line(line).is_some_and(|(k, args)| {
            k == "include"
                && args.is_some_and(|a| a.iter().any(|p| p == "~/.ssh/goat2-hosts/*.conf"))
        })
    })
}

/// What one [write_pin] changed, so [rollback] undoes exactly that and nothing a later writer made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinTxn {
    home: PathBuf,
    alias: String,
    /// (path, content before or None when absent, content GOAT wrote).
    writes: Vec<(PathBuf, Option<String>, String)>,
}

/// Takes [PinLock] (blocking) and writes the pin like [write_pin]. The caller keeps the lock through its `ssh -G` check
/// and any [rollback], so no other GOAT thread or process publishes, checks or forgets a pin meanwhile.
pub fn publish_pin(
    home: &Path,
    alias: &str,
    resolved: &ResolvedSsh,
    key: &CollectedKey,
) -> Result<(PinLock, PinTxn), PinError> {
    let lock = PinLock::acquire(home)?;
    let txn = write_pin(home, alias, resolved, key)?;
    Ok((lock, txn))
}

/// Writes the pin and conf for `alias` and the Include line. An existing pin for the same key is kept as it is, a
/// different one is refused. The caller holds the pin lock, then checks the result with `ssh -G`
/// ([check_effective]) and calls [rollback] on a mismatch.
pub fn write_pin(
    home: &Path,
    alias: &str,
    resolved: &ResolvedSsh,
    key: &CollectedKey,
) -> Result<PinTxn, PinError> {
    if !is_goat_alias(alias) {
        return Err(PinError::Conflict(format!(
            "{alias} is not a name GOAT makes for an approved host."
        )));
    }
    let ssh = home.join(".ssh");
    let dir = hosts_dir(home);
    let config = ssh.join("config");
    for path in [
        &ssh,
        &dir,
        &pin_path(home, alias),
        &conf_path(home, alias),
        &config,
    ] {
        refuse_symlink(path)?;
    }
    let pin_before = read_plain(&pin_path(home, alias))?;
    if let Some(text) = &pin_before {
        match parse_pin(alias, text) {
            Some(existing) if existing == *key => {}
            _ => return Err(PinError::KeyChanged),
        }
    }
    if user_config_names(home, alias) {
        return Err(PinError::Conflict(format!(
            "Your ~/.ssh/config already defines {alias}; GOAT does not change it."
        )));
    }
    make_hosts_dir(home)?;
    // A pin kept as it is (same key) was written by GOAT: on Windows it is made owner-only like a new one.
    #[cfg(windows)]
    if pin_before.is_some() {
        make_owner_only(&pin_path(home, alias))?;
    }
    let mut txn = PinTxn {
        home: home.to_owned(),
        alias: alias.to_owned(),
        writes: Vec::new(),
    };
    let mut plan: Vec<(PathBuf, Option<String>, String)> = Vec::new();
    if pin_before.is_none() {
        plan.push((
            pin_path(home, alias),
            None,
            format!("{alias} {} {}\n", key.algorithm, key.key_base64),
        ));
    }
    let conf = conf_text(home, alias, resolved, key);
    let conf_before = read_plain(&conf_path(home, alias))?;
    if conf_before.as_deref() != Some(conf.as_str()) {
        plan.push((conf_path(home, alias), conf_before, conf));
    }
    let config_before = read_plain(&config)?;
    if !config_before.as_deref().is_some_and(has_include) {
        let text = format!(
            "# Added by GOAT: hosts you approved in GOAT (Forget the host in GOAT to remove one).\n{INCLUDE_LINE}\n\n{}",
            config_before.as_deref().unwrap_or("")
        );
        plan.push((config, config_before, text));
    }
    for (path, before, text) in plan {
        if let Err(e) = write_txn_file(home, &path, &text) {
            rollback(&txn);
            return Err(PinError::Io(e));
        }
        txn.writes.push((path, before, text));
    }
    Ok(txn)
}

/// Makes one of GOAT's own files owner-only on its handle (Windows), when it is not already.
#[cfg(windows)]
fn make_owner_only(path: &Path) -> Result<(), PinError> {
    use goat2_host_kit::owner_acl::{Kind, Pinned, Verdict};
    let fail = |e: std::io::Error| {
        PinError::Io(format!(
            "could not make {} private to this Windows account: {e}",
            path.display()
        ))
    };
    let pinned = Pinned::open(path, Kind::File).map_err(fail)?;
    if pinned.verdict().map_err(fail)? != Verdict::Exact {
        pinned.make_exact().map_err(fail)?;
    }
    Ok(())
}

/// Undoes one [write_pin]: each file goes back to what it held, but only while it still holds what GOAT wrote.
pub fn rollback(txn: &PinTxn) {
    let home = txn.home.as_path();
    for (path, before, written) in txn.writes.iter().rev() {
        if read_plain(path).ok().flatten().as_deref() != Some(written.as_str()) {
            continue;
        }
        let _ = match before {
            Some(text) => write_txn_file(home, path, text).map_err(|_| ()),
            None => std::fs::remove_file(path).map_err(|_| ()),
        };
    }
    let _ = &txn.alias;
}

/// Where GOAT's conf for `alias` says the host is (HostName, Port, User, ProxyJump, ProxyCommand).
pub fn conf_endpoint(home: &Path, alias: &str) -> Result<ResolvedSsh, PinError> {
    let text = read_plain(&conf_path(home, alias))?.ok_or_else(|| {
        PinError::Conflict(format!(
            "GOAT's settings for {alias} are missing; add the host again."
        ))
    })?;
    let mut r = ResolvedSsh::default();
    for line in text.lines() {
        let Some((key, Some(args))) = split_config_line(line) else {
            continue;
        };
        let value = args.join(" ");
        match key.as_str() {
            "hostname" => r.hostname = value,
            "port" => r.port = value.parse().unwrap_or(0),
            "user" => r.user = value,
            "proxyjump" => r.proxy_jump = Some(value),
            // ssh -G keeps the command's words as written.
            "proxycommand" => {
                r.proxy_command = line
                    .trim_start()
                    .split_once(char::is_whitespace)
                    .map(|(_, v)| v.trim().to_owned())
            }
            _ => {}
        }
    }
    Ok(r)
}

/// Whether `ssh -G <alias>` shows exactly what GOAT pinned (the user's config cannot override it: ssh takes the
/// first value, and GOAT's Include comes first).
pub fn check_effective(home: &Path, alias: &str, effective: &ResolvedSsh) -> Result<(), PinError> {
    let pin = pin_path(home, alias);
    let pin_ok = effective.user_known_hosts_files.len() == 1
        && Path::new(effective.user_known_hosts_files[0].trim_matches('"')) == pin;
    let ok = effective.host_key_alias.as_deref() == Some(alias)
        && pin_ok
        && effective.global_known_hosts_files == [super::host_key::NULL_FILE]
        && matches!(effective.strict_host_key_checking.as_str(), "true" | "yes")
        && matches!(effective.update_host_keys.as_str(), "false" | "no");
    if ok {
        Ok(())
    } else {
        Err(PinError::Conflict(format!(
            "~/.ssh/config overrides the host key settings GOAT saved for {alias}."
        )))
    }
}

/// Before every use of a GOAT alias: plain pin and conf files, exactly one pinned key, and `ssh -G` (run with the pin
/// options) resolving to the host, port, user and route GOAT saved. Returns the pinned key.
pub fn verify_managed(
    home: &Path,
    alias: &str,
    effective: &ResolvedSsh,
) -> Result<CollectedKey, PinError> {
    for path in [
        hosts_dir(home),
        pin_path(home, alias),
        conf_path(home, alias),
    ] {
        refuse_symlink(&path)?;
    }
    let key = pinned_key(home, alias).ok_or_else(|| {
        PinError::Conflict(format!(
            "The saved key for {alias} is missing or unreadable; add the host again."
        ))
    })?;
    let saved = conf_endpoint(home, alias)?;
    let same = saved.hostname == effective.hostname
        && saved.port == effective.port
        && saved.user == effective.user
        && saved.proxy_jump == effective.proxy_jump
        && saved.proxy_command == effective.proxy_command;
    if !same {
        return Err(PinError::Conflict(format!(
            "~/.ssh/config changes where {alias} connects; GOAT does not use it. Forget the host and add it again."
        )));
    }
    check_effective(home, alias, effective)?;
    Ok(key)
}

/// Removes GOAT's conf and pin for `alias` (only GOAT aliases in `~/.ssh/goat2-hosts`). True when one existed.
pub fn forget(home: &Path, alias: &str) -> Result<bool, PinError> {
    if !is_goat_alias(alias) {
        return Ok(false);
    }
    let mut removed = false;
    for path in [conf_path(home, alias), pin_path(home, alias)] {
        refuse_symlink(&path)?;
        match std::fs::remove_file(&path) {
            Ok(()) => removed = true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(PinError::Io(format!(
                    "could not remove {}: {e}",
                    path.display()
                )));
            }
        }
    }
    Ok(removed)
}

#[cfg(test)]
#[path = "pin_tests.rs"]
mod tests;
