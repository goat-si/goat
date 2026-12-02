//! macOS Seatbelt (SBPL) profile compiler and runtime enforcer.
//!
//! Profile compilation is available on all target platforms so unit tests and
//! tooling can validate generated SBPL profiles everywhere. Runtime enforcement
//! via `sandbox_init` is compiled on macOS only.

use std::collections::BTreeSet;
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::error::SandboxError;
use crate::policy::{NetworkPolicy, SandboxPolicy, is_unix_absolute};

/// Escape a string for inclusion inside an SBPL double-quoted string literal.
///
/// Rejects NUL bytes and ASCII control characters (`< 0x20` or `0x7f`) so
/// S-expression injection or malformed profile lines are impossible.
pub fn escape_sbpl_string(input: &str) -> Result<String, SandboxError> {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        let code = ch as u32;
        if code < 0x20 || code == 0x7f {
            return Err(SandboxError::SbplEscapeError(format!(
                "forbidden control character U+{code:04X} in SBPL string"
            )));
        }
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            other => out.push(other),
        }
    }
    Ok(out)
}

/// Maximum symlink indirections followed when resolving dangling symlinks.
const MAX_SYMLINK_HOPS: usize = 16;

/// Lexically normalize a validated Unix absolute path by collapsing redundant
/// slashes and `.` segments.
fn normalize_lexical_unix(raw: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for seg in raw.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", parts.join("/"))
    }
}

/// Resolve a symlink target (which may be relative and may contain `..`)
/// against `link_parent`, returning a normalized Unix absolute path.
fn resolve_symlink_target_lexically(link_parent: &Path, target: &Path) -> Option<String> {
    let combined = if target.is_absolute() {
        target.to_path_buf()
    } else {
        link_parent.join(target)
    };
    let raw = combined.to_str()?;
    if !is_unix_absolute(raw) {
        return None;
    }
    let mut stack: Vec<&str> = Vec::new();
    for seg in raw.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            other => stack.push(other),
        }
    }
    if stack.is_empty() {
        Some("/".to_string())
    } else {
        Some(format!("/{}", stack.join("/")))
    }
}

fn is_symlink_loop_error(err: &io::Error) -> bool {
    #[cfg(unix)]
    if err.raw_os_error() == Some(libc::ELOOP) {
        return true;
    }
    #[cfg(not(unix))]
    let _ = err;
    false
}

/// Resolve `normalized` to its real canonical path using `std::fs::canonicalize`
/// (`realpath`). When the leaf does not yet exist, walk up to the deepest
/// existing ancestor, canonicalize that ancestor, and re-append the normalized
/// relative tail.
fn canonicalize_unix_path(
    field: &'static str,
    raw: &str,
    normalized: &str,
) -> Result<String, SandboxError> {
    let mut current = PathBuf::from(normalized);

    for _hop in 0..=MAX_SYMLINK_HOPS {
        match std::fs::canonicalize(&current) {
            Ok(canon) => {
                let Some(s) = canon.to_str() else {
                    return Err(SandboxError::InvalidPath {
                        field,
                        path: raw.to_string(),
                        reason: "canonicalized path must be valid UTF-8",
                    });
                };
                return Ok(normalize_lexical_unix(s));
            }
            Err(err) if is_symlink_loop_error(&err) => {
                return Err(SandboxError::InvalidPath {
                    field,
                    path: raw.to_string(),
                    reason: "symlink loop detected during path canonicalization",
                });
            }
            Err(_) => {}
        }

        // Walk up ancestors until we find either a canonicalizable existing
        // ancestor or a dangling symlink whose target we can follow.
        let mut cursor = current.clone();
        let mut tail: Vec<String> = Vec::new();
        let mut followed_dangling = false;

        loop {
            if let Ok(meta) = std::fs::symlink_metadata(&cursor)
                && meta.file_type().is_symlink()
            {
                let link_target =
                    std::fs::read_link(&cursor).map_err(|_| SandboxError::InvalidPath {
                        field,
                        path: raw.to_string(),
                        reason: "failed to read symlink target during path canonicalization",
                    })?;
                let raw_parent = cursor.parent().unwrap_or_else(|| Path::new("/"));
                let canonical_parent = match std::fs::canonicalize(raw_parent) {
                    Ok(canon) => canon,
                    Err(err) if is_symlink_loop_error(&err) => {
                        return Err(SandboxError::InvalidPath {
                            field,
                            path: raw.to_string(),
                            reason: "symlink loop detected during path canonicalization",
                        });
                    }
                    Err(_) => raw_parent.to_path_buf(),
                };
                let Some(mut resolved) =
                    resolve_symlink_target_lexically(&canonical_parent, &link_target)
                else {
                    return Err(SandboxError::InvalidPath {
                        field,
                        path: raw.to_string(),
                        reason: "symlink target must resolve to a valid UTF-8 Unix path",
                    });
                };
                for seg in tail.iter().rev() {
                    if resolved == "/" {
                        resolved.push_str(seg);
                    } else {
                        resolved.push('/');
                        resolved.push_str(seg);
                    }
                }
                current = PathBuf::from(normalize_lexical_unix(&resolved));
                followed_dangling = true;
                break;
            }

            let Some(name) = cursor.file_name() else {
                // Reached root without canonicalizing (e.g. non-Unix host).
                let Some(s) = current.to_str() else {
                    return Err(SandboxError::InvalidPath {
                        field,
                        path: raw.to_string(),
                        reason: "path must be valid UTF-8",
                    });
                };
                return Ok(normalize_lexical_unix(s));
            };
            let Some(name_str) = name.to_str() else {
                return Err(SandboxError::InvalidPath {
                    field,
                    path: raw.to_string(),
                    reason: "path must be valid UTF-8",
                });
            };
            tail.push(name_str.to_string());

            let Some(parent) = cursor.parent() else {
                break;
            };
            cursor = parent.to_path_buf();

            match std::fs::canonicalize(&cursor) {
                Ok(canon_parent) => {
                    let Some(parent_str) = canon_parent.to_str() else {
                        return Err(SandboxError::InvalidPath {
                            field,
                            path: raw.to_string(),
                            reason: "canonicalized ancestor path must be valid UTF-8",
                        });
                    };
                    let mut rebuilt = normalize_lexical_unix(parent_str);
                    for seg in tail.iter().rev() {
                        if rebuilt == "/" {
                            rebuilt.push_str(seg);
                        } else {
                            rebuilt.push('/');
                            rebuilt.push_str(seg);
                        }
                    }
                    return Ok(normalize_lexical_unix(&rebuilt));
                }
                Err(err) if is_symlink_loop_error(&err) => {
                    return Err(SandboxError::InvalidPath {
                        field,
                        path: raw.to_string(),
                        reason: "symlink loop detected during path canonicalization",
                    });
                }
                Err(_) => continue,
            }
        }

        if !followed_dangling {
            break;
        }
    }

    Err(SandboxError::InvalidPath {
        field,
        path: raw.to_string(),
        reason: "exceeded maximum symlink resolution depth",
    })
}

fn push_with_macos_firmlinks(out: &mut Vec<String>, seen: &mut BTreeSet<String>, path: &str) {
    if seen.insert(path.to_string()) {
        out.push(path.to_string());
    }
    for prefix in ["/var", "/tmp", "/etc"] {
        if path == prefix {
            let private = format!("/private{prefix}");
            if seen.insert(private.clone()) {
                out.push(private);
            }
        } else if let Some(rest) = path.strip_prefix(&format!("{prefix}/")) {
            let private = format!("/private{prefix}/{rest}");
            if seen.insert(private.clone()) {
                out.push(private);
            }
        }
    }
}

/// Critical system and top-level roots that must never be granted broad write access via
/// `write_paths` (directly or through symlink resolution).
const FORBIDDEN_WRITE_ROOTS: &[&str] = &[
    "/",
    "/System",
    "/Library",
    "/usr",
    "/bin",
    "/sbin",
    "/etc",
    "/private",
    "/private/etc",
    "/Users",
    "/home",
    "/Volumes",
    "/Applications",
];

fn is_forbidden_write_root(path: &str) -> bool {
    if FORBIDDEN_WRITE_ROOTS.contains(&path) {
        return true;
    }
    // macOS firmlinks: canonical paths on the data volume (e.g. the autofs `/home` resolves to
    // `/System/Volumes/Data/home`) name the same roots and must be refused too.
    if let Some(rest) = path.strip_prefix("/System/Volumes/Data")
        && (rest.is_empty() || rest.starts_with('/'))
    {
        let mapped = if rest.is_empty() { "/" } else { rest };
        if FORBIDDEN_WRITE_ROOTS.contains(&mapped) {
            return true;
        }
    }
    if let Some(home_os) = std::env::var_os("HOME")
        && let Some(home_str) = home_os.to_str()
        && is_unix_absolute(home_str)
    {
        let norm_home = normalize_lexical_unix(home_str);
        if path == norm_home {
            return true;
        }
        if let Ok(canon_home) = std::fs::canonicalize(home_str)
            && let Some(canon_str) = canon_home.to_str()
            && path == normalize_lexical_unix(canon_str)
        {
            return true;
        }
    }
    false
}

/// Normalize a Unix path, resolve symlinks via `realpath` (`std::fs::canonicalize`
/// with deepest-existing-ancestor fallback for non-existent leaves), and expand
/// macOS firmlink/symlink prefixes (`/var`, `/tmp`, `/etc` -> `/private/var`,
/// `/private/tmp`, `/private/etc`) so Seatbelt kernel path matching cannot be
/// broken or bypassed by symlink indirection.
fn expand_macos_subpaths(field: &'static str, path: &Path) -> Result<Vec<String>, SandboxError> {
    let Some(raw) = path.to_str() else {
        return Err(SandboxError::InvalidPath {
            field,
            path: path.to_string_lossy().into_owned(),
            reason: "path must be valid UTF-8",
        });
    };
    if raw.contains('\0') {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "path must not contain NUL bytes",
        });
    }
    if !is_unix_absolute(raw) {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "macOS Seatbelt paths must be Unix absolute paths starting with '/'",
        });
    }
    if path.components().any(|c| matches!(c, Component::ParentDir))
        || raw[1..].split(['/', '\\']).any(|seg| seg == "..")
    {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "path must not contain parent-directory traversal (`..`)",
        });
    }

    let normalized = normalize_lexical_unix(raw);
    let canonical = canonicalize_unix_path(field, raw, &normalized)?;

    if field == "write_paths"
        && (is_forbidden_write_root(&normalized) || is_forbidden_write_root(&canonical))
    {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "resolved path targets a forbidden system or home root for write access",
        });
    }

    let mut expanded = Vec::new();
    let mut seen = BTreeSet::new();
    push_with_macos_firmlinks(&mut expanded, &mut seen, &normalized);
    push_with_macos_firmlinks(&mut expanded, &mut seen, &canonical);
    Ok(expanded)
}

/// Compile a validated [`SandboxPolicy`] into a fail-closed macOS Seatbelt
/// (SBPL) profile string.
///
/// The generated profile starts with `(version 1)` and `(deny default)` and
/// only opens the minimal dyld/system baseline plus the paths, process
/// operations, and network destinations explicitly authorized by `policy`.
pub fn compile_seatbelt_profile(policy: &SandboxPolicy) -> Result<String, SandboxError> {
    policy.validate()?;

    let mut read_set: Vec<String> = Vec::new();
    let mut read_seen: BTreeSet<String> = BTreeSet::new();
    let mut exec_set: Vec<String> = Vec::new();
    let mut exec_seen: BTreeSet<String> = BTreeSet::new();
    let mut write_set: Vec<String> = Vec::new();
    let mut write_seen: BTreeSet<String> = BTreeSet::new();

    for path in &policy.read_paths {
        for candidate in expand_macos_subpaths("read_paths", path)? {
            let escaped = escape_sbpl_string(&candidate)?;
            if read_seen.insert(escaped.clone()) {
                read_set.push(escaped.clone());
            }
            if exec_seen.insert(escaped.clone()) {
                exec_set.push(escaped);
            }
        }
    }

    for path in &policy.write_paths {
        for candidate in expand_macos_subpaths("write_paths", path)? {
            let escaped = escape_sbpl_string(&candidate)?;
            if read_seen.insert(escaped.clone()) {
                read_set.push(escaped.clone());
            }
            if write_seen.insert(escaped.clone()) {
                write_set.push(escaped);
            }
        }
    }

    // Fail closed on network modes Seatbelt SBPL cannot strictly enforce.
    if let NetworkPolicy::Allowlist { .. } = &policy.network {
        return Err(SandboxError::EnforcementFailed {
            stage: "macos_seatbelt_network",
            detail: "macOS Seatbelt cannot enforce host-level egress allowlists; \
                     use network mode `deny` or `loopback_only`, or route through an enforcing egress proxy"
                .to_string(),
        });
    }

    let mut out = String::with_capacity(1024);
    out.push_str("(version 1)\n");
    out.push_str("(deny default)\n");

    // Minimal baseline required for dynamic binaries to start and run safely.
    out.push_str("(allow process-info* (target self))\n");
    out.push_str("(allow signal (target self))\n");
    out.push_str("(allow sysctl-read)\n");
    out.push_str("(allow mach-lookup (global-name \"com.apple.system.logger\"))\n");
    out.push_str("(allow file-read-metadata)\n");
    out.push_str(
        "(allow file-read*\n\
         \x20\x20(literal \"/\")\n\
         \x20\x20(subpath \"/usr/lib\")\n\
         \x20\x20(subpath \"/System/Library\")\n\
         \x20\x20(subpath \"/System/Cryptexes\")\n\
         \x20\x20(subpath \"/System/Volumes/Preboot/Cryptexes\")\n\
         \x20\x20(subpath \"/Library/Apple/System/Library\")\n\
         \x20\x20(literal \"/dev/null\")\n\
         \x20\x20(literal \"/dev/urandom\")\n\
         \x20\x20(literal \"/dev/random\")\n\
         \x20\x20(literal \"/dev/zero\")\n\
         \x20\x20(subpath \"/private/var/db/dyld\"))\n",
    );
    out.push_str("(allow file-write-data (literal \"/dev/null\"))\n");

    // Explicit filesystem read rules (includes write_paths).
    for escaped in &read_set {
        out.push_str(&format!("(allow file-read* (subpath \"{escaped}\"))\n"));
    }

    // Explicit filesystem write rules (write_paths only).
    for escaped in &write_set {
        out.push_str(&format!("(allow file-write* (subpath \"{escaped}\"))\n"));
    }

    // Process execution and executable memory mapping.
    if policy.allow_exec {
        out.push_str("(allow process-exec)\n");
        out.push_str(
            "(allow file-map-executable\n\
             \x20\x20(subpath \"/usr/lib\")\n\
             \x20\x20(subpath \"/System/Library\")\n\
             \x20\x20(subpath \"/System/Cryptexes\")\n\
             \x20\x20(subpath \"/System/Volumes/Preboot/Cryptexes\")\n\
             \x20\x20(subpath \"/Library/Apple/System/Library\")\n\
             \x20\x20(subpath \"/private/var/db/dyld\"))\n",
        );
        // Only `read_paths` (not write-only paths) are allowed to map executables (W^X).
        // Explicit `(deny file-map-executable ...)` rules for `write_paths` come last so
        // Seatbelt's last-match-wins semantics also block exec mapping in write dirs nested
        // beneath a read path.
        for escaped in &exec_set {
            if !write_seen.contains(escaped) {
                out.push_str(&format!(
                    "(allow file-map-executable (subpath \"{escaped}\"))\n"
                ));
            }
        }
        for escaped in &write_set {
            out.push_str(&format!(
                "(deny file-map-executable (subpath \"{escaped}\"))\n"
            ));
        }
    } else {
        out.push_str("(deny process-exec)\n");
    }

    // Child process creation.
    if policy.allow_fork {
        out.push_str("(allow process-fork)\n");
    } else {
        out.push_str("(deny process-fork)\n");
    }

    // Network policy (fail-closed; directional loopback rules so public remotes stay blocked).
    match &policy.network {
        NetworkPolicy::Deny => {
            out.push_str("(deny network*)\n");
        }
        NetworkPolicy::LoopbackOnly => {
            out.push_str("(allow network-outbound (remote ip \"localhost:*\"))\n");
            out.push_str("(allow network-bind (local ip \"localhost:*\"))\n");
            out.push_str("(allow network-inbound (local ip \"localhost:*\"))\n");
        }
        NetworkPolicy::Allowlist { .. } => unreachable!("rejected fail-closed above"),
    }

    Ok(out)
}

/// Apply the compiled Seatbelt profile to the current macOS process.
///
/// This is a one-way restriction. Fails closed on any compilation or kernel
/// error.
#[cfg(target_os = "macos")]
pub fn apply_seatbelt(policy: &SandboxPolicy) -> Result<(), SandboxError> {
    use std::ffi::{CStr, CString};

    unsafe extern "C" {
        fn sandbox_init(
            profile: *const libc::c_char,
            flags: u64,
            errorbuf: *mut *mut libc::c_char,
        ) -> libc::c_int;
        fn sandbox_free_error(errorbuf: *mut libc::c_char);
    }

    let profile = compile_seatbelt_profile(policy)?;
    let c_profile = CString::new(profile).map_err(|_| {
        SandboxError::SbplEscapeError("compiled SBPL profile contained an interior NUL".to_string())
    })?;

    let mut errorbuf: *mut libc::c_char = std::ptr::null_mut();
    let rc = unsafe { sandbox_init(c_profile.as_ptr(), 0, &mut errorbuf) };
    if rc != 0 {
        let detail = if errorbuf.is_null() {
            format!("sandbox_init returned error code {rc}")
        } else {
            let msg = unsafe { CStr::from_ptr(errorbuf) }
                .to_string_lossy()
                .into_owned();
            unsafe { sandbox_free_error(errorbuf) };
            msg
        };
        return Err(SandboxError::EnforcementFailed {
            stage: "macos_seatbelt",
            detail,
        });
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn escape_sbpl_rejects_control_chars_and_escapes_quotes() {
        assert_eq!(
            escape_sbpl_string(r#"/tmp/a"b\c"#).unwrap(),
            r#"/tmp/a\"b\\c"#
        );

        for bad in ["\0", "line1\nline2", "tab\there", "cr\r", "del\x7f"] {
            assert!(matches!(
                escape_sbpl_string(bad),
                Err(SandboxError::SbplEscapeError(_))
            ));
        }
    }

    #[test]
    fn compile_default_policy_is_fail_closed() {
        let policy = SandboxPolicy::default();
        let profile = compile_seatbelt_profile(&policy).unwrap();

        assert!(profile.starts_with("(version 1)\n(deny default)\n"));
        assert!(profile.contains("(allow process-exec)\n"));
        assert!(profile.contains("(deny process-fork)\n"));
        assert!(profile.contains("(deny network*)\n"));
        assert!(!profile.contains("(allow file-write*"));
    }

    #[test]
    fn compile_expands_macos_var_and_tmp_and_separates_read_write() {
        let mut policy = SandboxPolicy::default();
        policy.read_paths.push(PathBuf::from("/usr/bin"));
        policy.write_paths.push(PathBuf::from("/var/folders/demo/"));
        policy.write_paths.push(PathBuf::from("/tmp/work"));
        policy.allow_exec = false;
        policy.allow_fork = true;

        let profile = compile_seatbelt_profile(&policy).unwrap();

        assert!(profile.contains("(allow file-read* (subpath \"/usr/bin\"))\n"));
        assert!(!profile.contains("(allow file-write* (subpath \"/usr/bin\"))\n"));

        assert!(profile.contains("(allow file-read* (subpath \"/var/folders/demo\"))\n"));
        assert!(profile.contains("(allow file-read* (subpath \"/private/var/folders/demo\"))\n"));
        assert!(profile.contains("(allow file-write* (subpath \"/var/folders/demo\"))\n"));
        assert!(profile.contains("(allow file-write* (subpath \"/private/var/folders/demo\"))\n"));

        assert!(profile.contains("(allow file-write* (subpath \"/tmp/work\"))\n"));
        assert!(profile.contains("(allow file-write* (subpath \"/private/tmp/work\"))\n"));

        assert!(profile.contains("(deny process-exec)\n"));
        assert!(profile.contains("(allow process-fork)\n"));
    }

    #[test]
    fn compile_network_modes_and_prevents_sbpl_injection() {
        let loopback = SandboxPolicy {
            network: NetworkPolicy::LoopbackOnly,
            ..Default::default()
        };
        let profile = compile_seatbelt_profile(&loopback).unwrap();
        assert!(profile.contains("(allow network-outbound (remote ip \"localhost:*\"))\n"));
        assert!(profile.contains("(allow network-bind (local ip \"localhost:*\"))\n"));
        assert!(profile.contains("(allow network-inbound (local ip \"localhost:*\"))\n"));
        assert!(!profile.contains("(allow network* (local ip \"localhost:*\"))\n"));

        // Allowlist fails closed on macOS Seatbelt (SBPL cannot enforce hostname allowlists).
        let allowlist = SandboxPolicy {
            network: NetworkPolicy::Allowlist {
                hosts: vec!["api.example.com".to_string()],
                ports: vec![443, 8443, 443],
            },
            ..Default::default()
        };
        assert!(matches!(
            compile_seatbelt_profile(&allowlist),
            Err(SandboxError::EnforcementFailed {
                stage: "macos_seatbelt_network",
                ..
            })
        ));

        // Writable paths are not granted file-map-executable (W^X).
        let mut wx = SandboxPolicy::default();
        wx.read_paths.push(PathBuf::from("/usr/bin"));
        wx.write_paths.push(PathBuf::from("/tmp/writable"));
        let wx_profile = compile_seatbelt_profile(&wx).unwrap();
        assert!(wx_profile.contains("(allow file-map-executable (subpath \"/usr/bin\"))\n"));
        assert!(!wx_profile.contains("(allow file-map-executable (subpath \"/tmp/writable\"))\n"));

        // Attempt SBPL injection through a path with quotes and parentheses.
        let mut injected = SandboxPolicy::default();
        injected
            .read_paths
            .push(PathBuf::from(r#"/tmp/x")(allow default)(subpath ""#));
        let profile = compile_seatbelt_profile(&injected).unwrap();
        // Quotes are escaped so no top-level `(allow default)` rule can be formed.
        assert!(!profile.contains("\n(allow default)"));
        assert!(
            profile
                .contains(r#"(allow file-read* (subpath "/tmp/x\")(allow default)(subpath \""))"#)
        );

        // Attempt newline injection in path -> rejected outright.
        let mut nl = SandboxPolicy::default();
        nl.read_paths
            .push(PathBuf::from("/tmp/ok\n(allow default)"));
        assert!(matches!(
            compile_seatbelt_profile(&nl),
            Err(SandboxError::SbplEscapeError(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn compile_canonicalizes_symlinked_directory_and_enforces_wx_on_real_target() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let real_read = dir.path().join("real_read");
        let link_read = dir.path().join("link_read");
        let real_write = dir.path().join("real_write");
        let link_write = dir.path().join("link_write");
        std::fs::create_dir(&real_read).unwrap();
        std::fs::create_dir(&real_write).unwrap();
        symlink(&real_read, &link_read).unwrap();
        symlink(&real_write, &link_write).unwrap();

        let canon_read = std::fs::canonicalize(&real_read).unwrap();
        let canon_write = std::fs::canonicalize(&real_write).unwrap();
        let canon_read_str = canon_read.to_str().unwrap();
        let canon_write_str = canon_write.to_str().unwrap();

        let mut policy = SandboxPolicy::default();
        policy.read_paths.push(link_read);
        // Also put real_write in read_paths AND link_write in write_paths so W^X must
        // canonicalize link_write -> real_write and deny file-map-executable on real_write.
        policy.read_paths.push(real_write);
        policy.write_paths.push(link_write);

        let profile = compile_seatbelt_profile(&policy).unwrap();
        assert!(
            profile.contains(&format!(
                "(allow file-read* (subpath \"{canon_read_str}\"))\n"
            )),
            "profile must contain canonical read target {canon_read_str}:\n{profile}"
        );
        assert!(
            profile.contains(&format!(
                "(allow file-write* (subpath \"{canon_write_str}\"))\n"
            )),
            "profile must contain canonical write target {canon_write_str}:\n{profile}"
        );
        assert!(
            profile.contains(&format!(
                "(deny file-map-executable (subpath \"{canon_write_str}\"))\n"
            )),
            "W^X must deny file-map-executable on canonical write target {canon_write_str}:\n{profile}"
        );
        assert!(
            !profile.contains(&format!(
                "(allow file-map-executable (subpath \"{canon_write_str}\"))\n"
            )),
            "W^X must not allow file-map-executable on canonical write target {canon_write_str}:\n{profile}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn compile_canonicalizes_nonexistent_child_under_symlinked_parent() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let real_parent = dir.path().join("real_parent");
        let link_parent = dir.path().join("link_parent");
        std::fs::create_dir(&real_parent).unwrap();
        symlink(&real_parent, &link_parent).unwrap();

        let future_child = link_parent.join("nested/subdir/output.bin");
        let expected_canon = std::fs::canonicalize(&real_parent)
            .unwrap()
            .join("nested/subdir/output.bin");
        let expected_str = expected_canon.to_str().unwrap();

        let mut policy = SandboxPolicy::default();
        policy.write_paths.push(future_child);

        let profile = compile_seatbelt_profile(&policy).unwrap();
        assert!(
            profile.contains(&format!(
                "(allow file-write* (subpath \"{expected_str}\"))\n"
            )),
            "expected canonicalized non-existent leaf {expected_str} in profile:\n{profile}"
        );
    }

    #[test]
    fn compile_expands_etc_var_tmp_firmlinks_without_duplicates() {
        let mut policy = SandboxPolicy::default();
        policy.read_paths.push(PathBuf::from("/etc/hosts"));
        policy.read_paths.push(PathBuf::from("/var/./log/"));
        policy.read_paths.push(PathBuf::from("/tmp/cache"));

        let profile = compile_seatbelt_profile(&policy).unwrap();
        for expected in [
            "/etc/hosts",
            "/private/etc/hosts",
            "/var/log",
            "/private/var/log",
            "/tmp/cache",
            "/private/tmp/cache",
        ] {
            let rule = format!("(allow file-read* (subpath \"{expected}\"))\n");
            assert_eq!(
                profile.matches(&rule).count(),
                1,
                "expected exact single rule {rule} in:\n{profile}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn expand_rejects_parent_traversal_symlink_loops_and_root_write_escape() {
        use std::os::unix::fs::symlink;

        // Direct `..` traversal is rejected by expand_macos_subpaths.
        assert!(matches!(
            expand_macos_subpaths("read_paths", Path::new("/tmp/a/../etc")),
            Err(SandboxError::InvalidPath {
                field: "read_paths",
                ..
            })
        ));

        let dir = tempfile::tempdir().unwrap();

        // Symlink pointing to `/` in write_paths must fail closed (root write escape).
        let root_link = dir.path().join("escape_to_root");
        symlink("/", &root_link).unwrap();
        let mut write_escape = SandboxPolicy::default();
        write_escape.write_paths.push(root_link);
        assert!(matches!(
            compile_seatbelt_profile(&write_escape),
            Err(SandboxError::InvalidPath {
                field: "write_paths",
                ..
            })
        ));

        // Symlink loop fails closed instead of looping or silently accepting.
        let loop_a = dir.path().join("loop_a");
        let loop_b = dir.path().join("loop_b");
        symlink(&loop_b, &loop_a).unwrap();
        symlink(&loop_a, &loop_b).unwrap();
        let mut loop_policy = SandboxPolicy::default();
        loop_policy.read_paths.push(loop_a);
        assert!(matches!(
            compile_seatbelt_profile(&loop_policy),
            Err(SandboxError::InvalidPath {
                field: "read_paths",
                ..
            })
        ));
    }

    #[cfg(unix)]
    #[test]
    fn dangling_relative_symlink_inside_symlinked_dir_resolves_against_canonical_parent() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let nested_parent = dir.path().join("nested/deep/real_parent");
        std::fs::create_dir_all(&nested_parent).unwrap();

        // Symlink at top level pointing into the deeply nested directory.
        let link_dir = dir.path().join("alias_dir");
        symlink(&nested_parent, &link_dir).unwrap();

        // Dangling relative symlink inside `real_parent` pointing to `../sibling_target`.
        // Against the canonical parent (`.../nested/deep/real_parent`), `../sibling_target`
        // resolves to `.../nested/deep/sibling_target` — NOT `.../sibling_target`.
        let dangling = nested_parent.join("dangling");
        symlink("../sibling_target", &dangling).unwrap();

        let input = link_dir.join("dangling");
        let expanded = expand_macos_subpaths("write_paths", &input).unwrap();

        let canon_expected = std::fs::canonicalize(dir.path().join("nested/deep"))
            .unwrap()
            .join("sibling_target");
        let canon_expected_str = canon_expected.to_str().unwrap();
        let wrong_lexical = std::fs::canonicalize(dir.path())
            .unwrap()
            .join("sibling_target");
        let wrong_lexical_str = wrong_lexical.to_str().unwrap();

        assert!(
            expanded.iter().any(|p| p == canon_expected_str),
            "expected canonical parent resolution {canon_expected_str}, got {expanded:?}"
        );
        assert!(
            !expanded.iter().any(|p| p == wrong_lexical_str),
            "must NOT resolve relative to uncanonicalized lexical parent {wrong_lexical_str}, got {expanded:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn write_paths_reject_symlinks_resolving_to_system_or_home_roots() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();

        for (name, target) in [
            ("link_etc", PathBuf::from("/etc")),
            ("link_users", PathBuf::from("/Users")),
            ("link_home_root", PathBuf::from("/home")),
        ] {
            let link = dir.path().join(name);
            symlink(&target, &link).unwrap();
            let mut policy = SandboxPolicy::default();
            policy.write_paths.push(link);
            assert!(
                matches!(
                    compile_seatbelt_profile(&policy),
                    Err(SandboxError::InvalidPath {
                        field: "write_paths",
                        ..
                    })
                ),
                "expected write_paths symlink to {target:?} to be rejected fail-closed"
            );
        }

        if let Some(home_os) = std::env::var_os("HOME")
            && !home_os.is_empty()
        {
            let home_path = PathBuf::from(home_os);
            if home_path.is_absolute() {
                let link_home = dir.path().join("link_user_home");
                symlink(&home_path, &link_home).unwrap();
                let mut policy = SandboxPolicy::default();
                policy.write_paths.push(link_home);
                assert!(
                    matches!(
                        compile_seatbelt_profile(&policy),
                        Err(SandboxError::InvalidPath {
                            field: "write_paths",
                            ..
                        })
                    ),
                    "expected write_paths symlink to $HOME ({home_path:?}) to be rejected fail-closed"
                );
            }
        }
    }
}
