//! GOAT's own aliases for hosts a person approved: `~/.ssh/goat2-hosts/<alias>.conf` and a one-line
//! `<alias>.known_hosts` pin, reached through one `Include ~/.ssh/goat2-hosts/*.conf` at the top of `~/.ssh/config`.
//!
//! Adapted from GOAT 1 `apps/server/src/cloudMachines/sshConfig.ts:39-111, 213-391` and
//! `apps/server/src/sshRemote/SshHostSetup.ts:146-154, 311-339` @ 916b5ccc1b2 (alias name, pin and config text,
//! refusals, `ssh -G` check with rollback). GOAT 2 uses `goat2-hosts` and `goat2-` aliases so it never touches
//! GOAT 1's `goat-hosts`. A pin is never replaced: a different key for an existing alias is refused.

use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};

use super::config_hosts::{GOAT_ALIAS_PREFIX, GOAT_HOSTS_DIR, ResolvedSsh, split_config_line};
use super::destination::SshDestination;
use super::host_key::{CollectedKey, write_private};

/// The Include line GOAT puts first in `~/.ssh/config`.
pub const INCLUDE_LINE: &str = "Include ~/.ssh/goat2-hosts/*.conf";

/// Why GOAT could not write or keep a pin.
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

/// `~/.ssh/goat2-hosts`.
pub fn hosts_dir(home: &Path) -> PathBuf {
    home.join(".ssh").join(GOAT_HOSTS_DIR)
}

fn pin_path(home: &Path, alias: &str) -> PathBuf {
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

/// The `<alias>.conf` text: where to connect (from `ssh -G` of what the person picked) and the pin.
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
    if resolved.identities_only {
        for file in &resolved.identity_files {
            text.push_str(&format!("  IdentityFile {}\n", quote(file)));
        }
        text.push_str("  IdentitiesOnly yes\n");
    }
    text.push_str(&format!(
        "  HostKeyAlias {alias}\n  UserKnownHostsFile {}\n  GlobalKnownHostsFile /dev/null\n  StrictHostKeyChecking yes\n  UpdateHostKeys no\n  HostKeyAlgorithms {}\n",
        quote(&pin_path(home, alias).to_string_lossy()),
        host_key_algorithms(&key.algorithm),
    ));
    text
}

/// The key pinned for `alias`, if GOAT pinned one.
pub fn pinned_key(home: &Path, alias: &str) -> Option<CollectedKey> {
    let text = std::fs::read_to_string(pin_path(home, alias)).ok()?;
    let mut parts = text.split_whitespace();
    let (Some(name), Some(algorithm), Some(key)) = (parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    (name == alias).then(|| CollectedKey {
        algorithm: algorithm.to_owned(),
        key_base64: key.to_owned(),
    })
}

/// Whether the user's own config (outside goat2-hosts) names `alias` in a Host line.
fn user_config_names(home: &Path, alias: &str) -> bool {
    super::config_hosts::list_ssh_hosts(home).iter().any(|e| {
        e.target == alias
            && e.source != goat2_contracts::SshHostSource::Goat
            && e.source != goat2_contracts::SshHostSource::KnownHosts
    })
}

/// Puts [INCLUDE_LINE] first in `~/.ssh/config` (creating it, private) unless it is already there.
fn ensure_include(home: &Path) -> Result<(), PinError> {
    let ssh = home.join(".ssh");
    let config = ssh.join("config");
    refuse_symlink(&config)?;
    let existing = match std::fs::read_to_string(&config) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(PinError::Io(format!("could not read ~/.ssh/config: {e}"))),
    };
    let has = existing.lines().any(|line| {
        split_config_line(line).is_some_and(|(k, args)| {
            k == "include"
                && args.is_some_and(|a| a.iter().any(|p| p == "~/.ssh/goat2-hosts/*.conf"))
        })
    });
    if has {
        return Ok(());
    }
    let text = format!(
        "# Added by GOAT: hosts you approved in GOAT (Forget the host in GOAT to remove one).\n{INCLUDE_LINE}\n\n{existing}"
    );
    write_private(&config, &text).map_err(PinError::Io)
}

/// Writes the pin and conf for `alias` (or keeps an identical existing pin) and the Include line. The caller then
/// checks the result with `ssh -G` ([check_effective]) and calls [forget] on a mismatch.
pub fn write_pin(
    home: &Path,
    alias: &str,
    resolved: &ResolvedSsh,
    key: &CollectedKey,
) -> Result<(), PinError> {
    if !alias.starts_with(GOAT_ALIAS_PREFIX)
        || alias.starts_with("goat2-pen-")
        || alias.starts_with("goat2-dev-pen-")
    {
        return Err(PinError::Conflict(format!(
            "{alias} is not a name GOAT makes for an approved host."
        )));
    }
    let ssh = home.join(".ssh");
    let dir = hosts_dir(home);
    for path in [&ssh, &dir, &pin_path(home, alias), &conf_path(home, alias)] {
        refuse_symlink(path)?;
    }
    if let Some(existing) = pinned_key(home, alias)
        && existing != *key
    {
        return Err(PinError::KeyChanged);
    }
    if user_config_names(home, alias) {
        return Err(PinError::Conflict(format!(
            "Your ~/.ssh/config already defines {alias}; GOAT does not change it."
        )));
    }
    std::fs::create_dir_all(&dir)
        .map_err(|e| PinError::Io(format!("could not create ~/.ssh/goat2-hosts: {e}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o700));
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    write_private(
        &pin_path(home, alias),
        &format!("{alias} {} {}\n", key.algorithm, key.key_base64),
    )
    .map_err(PinError::Io)?;
    write_private(
        &conf_path(home, alias),
        &conf_text(home, alias, resolved, key),
    )
    .map_err(PinError::Io)?;
    ensure_include(home)
}

/// Whether `ssh -G <alias>` shows exactly what GOAT pinned (the user's config cannot override it: ssh takes the
/// first value, and GOAT's Include comes first).
pub fn check_effective(home: &Path, alias: &str, effective: &ResolvedSsh) -> Result<(), PinError> {
    let pin = pin_path(home, alias);
    let pin_ok = effective.user_known_hosts_files.len() == 1
        && Path::new(&effective.user_known_hosts_files[0]) == pin;
    let ok = effective.host_key_alias.as_deref() == Some(alias)
        && pin_ok
        && effective.global_known_hosts_files == ["/dev/null"]
        && matches!(effective.strict_host_key_checking.as_str(), "true" | "yes")
        && matches!(effective.update_host_keys.as_str(), "false" | "no");
    if ok {
        Ok(())
    } else {
        Err(PinError::Conflict(format!(
            "~/.ssh/config overrides the host key settings GOAT saved for {alias}; GOAT removed them again."
        )))
    }
}

/// Removes GOAT's conf and pin for `alias` (only `goat2-` aliases in `~/.ssh/goat2-hosts`). True when one existed.
pub fn forget(home: &Path, alias: &str) -> Result<bool, PinError> {
    if !alias.starts_with(GOAT_ALIAS_PREFIX)
        || alias.contains(['/', '\\'])
        || alias.starts_with("goat2-pen-")
    {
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
