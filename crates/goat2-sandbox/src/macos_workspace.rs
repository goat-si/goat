//! Seatbelt rules for repository control files in writable roots, and for named loopback ports.

use std::collections::BTreeSet;
use std::path::{Component, Path};

use super::{escape_sbpl_string, push_with_macos_firmlinks};
use crate::error::SandboxError;
use crate::policy::SandboxPolicy;
use crate::unix_paths::normalize_lexical_unix;
use crate::workspace_protect::{ProtectedKind, ProtectedState, resolve_workspace_protection};

/// The profile reader takes no string of this many bytes.
const SBPL_STRING_LIMIT: usize = 1024;

/// Seatbelt regexes matching any of `names` and, for a folder, everything in it, without regard to ASCII case.
/// macOS file systems usually ignore case, so a missing `.goat2` could otherwise be made as `.GOAT2`. One regex
/// holds as many names of a path as fit, because a policy can have hundreds of paths.
fn sbpl_caseless_regexes(
    names: &[String],
    kind: ProtectedKind,
) -> Result<Vec<String>, SandboxError> {
    let end = match kind {
        ProtectedKind::File => "$",
        ProtectedKind::Directory => "(/|$)",
    };
    let room = SBPL_STRING_LIMIT - "^()".len() - end.len();
    let mut groups: Vec<String> = Vec::new();
    for name in names {
        let name = regex_text(name, true)?;
        match groups.last_mut() {
            Some(group) if group.len() + 1 + name.len() < room => {
                group.push('|');
                group.push_str(&name);
            }
            _ => groups.push(name),
        }
    }
    Ok(groups
        .into_iter()
        .map(|group| format!("^({group}){end}"))
        .collect())
}

/// `name` as text in a Seatbelt regex, in any letter case when `ignores_case` says so.
pub(super) fn regex_text(name: &str, ignores_case: bool) -> Result<String, SandboxError> {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_control() {
            return Err(SandboxError::SbplEscapeError(format!(
                "forbidden control character U+{:04X} in SBPL regex",
                ch as u32
            )));
        }
        match ch {
            'a'..='z' | 'A'..='Z' if ignores_case => {
                let (lower, upper) = (ch.to_ascii_lowercase(), ch.to_ascii_uppercase());
                out.push_str(&format!("[{lower}{upper}]"));
            }
            // A quote would end the literal, so any character matches in its place.
            '"' => out.push('.'),
            'a'..='z' | 'A'..='Z' | '0'..='9' | '/' | '-' | '_' | ' ' => out.push(ch),
            ch if ch.is_ascii() => {
                out.push('\\');
                out.push(ch);
            }
            ch => out.push(ch),
        }
    }
    Ok(out)
}

/// Deny rules for repository control files and agent settings folders in writable roots, present or
/// not. They must follow every allow rule, since the last matching rule decides.
pub(super) fn workspace_protection_rules(policy: &SandboxPolicy) -> Result<String, SandboxError> {
    let protection = resolve_workspace_protection(policy)?;
    // The names under which `path` is reachable: itself, below each root as given, and firmlinks.
    let names = |path: &Path| -> Result<Vec<String>, SandboxError> {
        let not_utf8 = || SandboxError::InvalidPath {
            field: "write_paths",
            path: path.to_string_lossy().into_owned(),
            reason: "path must be valid UTF-8",
        };
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        push_with_macos_firmlinks(&mut out, &mut seen, path.to_str().ok_or_else(not_utf8)?);
        for root in &policy.write_paths {
            let real = crate::workspace_protect::real_root(root)?;
            if let Ok(rest) = path.strip_prefix(&real) {
                let rest = rest.to_str().ok_or_else(not_utf8)?;
                let alias = crate::workspace_protect::join(root, rest);
                let alias = normalize_lexical_unix(alias.to_str().ok_or_else(not_utf8)?);
                push_with_macos_firmlinks(&mut out, &mut seen, &alias);
            }
        }
        Ok(out)
    };
    let mut out = String::new();
    for entry in &protection.read_only {
        let matcher = match entry.kind {
            ProtectedKind::File => "literal",
            ProtectedKind::Directory => "subpath",
        };
        let names = names(&entry.path)?;
        for name in &names {
            let escaped = escape_sbpl_string(name)?;
            for operation in ["file-write*", "file-link", "file-clone"] {
                out.push_str(&format!("(deny {operation} ({matcher} \"{escaped}\"))\n"));
            }
        }
        // Existing files in `worktrees` can be many and already have their final name.
        let numbered = entry.state == ProtectedState::Present
            && entry
                .path
                .components()
                .any(|part| part == Component::Normal("worktrees".as_ref()));
        if !numbered {
            for regex in sbpl_caseless_regexes(&names, entry.kind)? {
                for operation in ["file-write*", "file-link", "file-clone"] {
                    out.push_str(&format!("(deny {operation} (regex #\"{regex}\"))\n"));
                }
            }
        }
    }
    for dir in &protection.pinned_dirs {
        for name in names(dir)? {
            let escaped = escape_sbpl_string(&name)?;
            out.push_str(&format!(
                "(deny file-write-unlink (literal \"{escaped}\"))\n"
            ));
        }
    }
    Ok(out)
}

/// Loopback TCP to and on exactly `ports`.
pub(super) fn local_port_rules(ports: &[u16]) -> String {
    let mut out = String::new();
    for port in ports {
        out.push_str(&format!(
            "(allow network-outbound (remote tcp \"localhost:{port}\"))\n\
             (allow network-bind (local tcp \"localhost:{port}\"))\n\
             (allow network-inbound (local tcp \"localhost:{port}\"))\n"
        ));
    }
    out
}
