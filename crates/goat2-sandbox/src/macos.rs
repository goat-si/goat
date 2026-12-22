//! macOS Seatbelt (SBPL) profile compiler and runtime enforcer.
//!
//! Profile compilation is available on all target platforms so unit tests and
//! tooling can validate generated SBPL profiles everywhere. Runtime enforcement
//! via `sandbox_init` is compiled on macOS only.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use crate::credentials::{CredentialMaskKind, unix_credential_targets_for_home};
use crate::error::SandboxError;
use crate::policy::{NetworkPolicy, SandboxPolicy, is_unix_absolute};
use crate::safety_gate::ImmutableSafetyGate;
use crate::unix_paths::{
    candidate_home_dirs_with_policy, canonicalize_unix_path, normalize_lexical_unix,
    validate_unix_write_path,
};
use crate::workspace_protect::{ProtectedKind, ProtectedState, resolve_workspace_protection};

/// One resolved macOS Seatbelt credential-masking rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeatbeltCredentialRule {
    /// Escaped SBPL path literal (safe inside double quotes).
    pub escaped_path: String,
    /// `true` for directories (`(subpath ...)`), `false` for files (`(literal ...)`).
    pub is_dir: bool,
}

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

fn push_with_macos_firmlinks(out: &mut Vec<String>, seen: &mut BTreeSet<String>, path: &str) {
    if seen.insert(path.to_string()) {
        out.push(path.to_string());
    }
    if let Some(rest) = path.strip_prefix("/System/Volumes/Data") {
        let stripped = if rest.is_empty() { "/" } else { rest };
        if stripped.starts_with('/') && seen.insert(stripped.to_string()) {
            out.push(stripped.to_string());
        }
    } else if path != "/" {
        let data_vol = format!("/System/Volumes/Data{path}");
        if seen.insert(data_vol.clone()) {
            out.push(data_vol);
        }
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

/// Compile the explicit macOS Seatbelt credential-masking rules for `homes` plus any caller-supplied
/// `extra_masked` paths.
///
/// Non-Unix-absolute `homes` (such as Windows drive paths when running cross-OS tests) are
/// ignored. Every rule is expanded with canonical symlink targets, macOS `/private/*` firmlinks,
/// and `/System/Volumes/Data` variants so Seatbelt cannot be bypassed via firmlink aliases.
pub fn seatbelt_credential_files(
    homes: &[String],
    extra_masked: &[PathBuf],
) -> Result<Vec<SeatbeltCredentialRule>, SandboxError> {
    let mut rules = Vec::new();
    let mut seen: BTreeSet<(String, bool)> = BTreeSet::new();

    let mut add_target = |raw_path: &Path, is_dir: bool| -> Result<(), SandboxError> {
        let Some(raw) = raw_path.to_str() else {
            return Err(SandboxError::InvalidPath {
                field: "masked_paths",
                path: raw_path.to_string_lossy().into_owned(),
                reason: "masked path must be valid UTF-8",
            });
        };
        if !is_unix_absolute(raw) {
            return Ok(());
        }
        let normalized = normalize_lexical_unix(raw);
        let canonical = canonicalize_unix_path("masked_paths", raw, &normalized)?;
        let mut expanded = Vec::new();
        let mut exp_seen = BTreeSet::new();
        push_with_macos_firmlinks(&mut expanded, &mut exp_seen, &normalized);
        push_with_macos_firmlinks(&mut expanded, &mut exp_seen, &canonical);
        for candidate in expanded {
            let escaped = escape_sbpl_string(&candidate)?;
            if seen.insert((escaped.clone(), is_dir)) {
                rules.push(SeatbeltCredentialRule {
                    escaped_path: escaped,
                    is_dir,
                });
            }
        }
        Ok(())
    };

    for home in homes {
        if !is_unix_absolute(home) {
            continue;
        }
        let norm_home = normalize_lexical_unix(home);
        for target in unix_credential_targets_for_home(&norm_home, true) {
            let is_dir = matches!(target.kind, CredentialMaskKind::Directory);
            add_target(&target.path, is_dir)?;
        }
    }

    for extra in extra_masked {
        let Some(raw) = extra.to_str() else {
            return Err(SandboxError::InvalidPath {
                field: "masked_paths",
                path: extra.to_string_lossy().into_owned(),
                reason: "masked path must be valid UTF-8",
            });
        };
        if !is_unix_absolute(raw) {
            return Err(SandboxError::InvalidPath {
                field: "masked_paths",
                path: raw.to_string(),
                reason: "macOS Seatbelt masked_paths must be Unix absolute paths starting with '/'",
            });
        }
        let is_dir = raw.ends_with('/') || extra.is_dir();
        add_target(extra, is_dir)?;
    }

    Ok(rules)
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

    if field == "write_paths" {
        validate_unix_write_path(field, raw, &normalized, &canonical)?;
    }

    let mut expanded = Vec::new();
    let mut seen = BTreeSet::new();
    push_with_macos_firmlinks(&mut expanded, &mut seen, &normalized);
    push_with_macos_firmlinks(&mut expanded, &mut seen, &canonical);
    Ok(expanded)
}

/// A Seatbelt regex matching `path` and, for a folder, everything in it, without regard to ASCII case.
/// macOS file systems usually ignore case, so a missing `.goat2` could otherwise be made as `.GOAT2`.
fn sbpl_caseless_regex(path: &str, kind: ProtectedKind) -> Result<String, SandboxError> {
    let mut out = String::from("^");
    for ch in path.chars() {
        if ch.is_control() {
            return Err(SandboxError::SbplEscapeError(format!(
                "forbidden control character U+{:04X} in SBPL regex",
                ch as u32
            )));
        }
        match ch {
            'a'..='z' | 'A'..='Z' => {
                let (lower, upper) = (ch.to_ascii_lowercase(), ch.to_ascii_uppercase());
                out.push_str(&format!("[{lower}{upper}]"));
            }
            // A quote would end the literal, so any character matches in its place.
            '"' => out.push('.'),
            '0'..='9' | '/' | '-' | '_' | ' ' => out.push(ch),
            ch if ch.is_ascii() => {
                out.push('\\');
                out.push(ch);
            }
            ch => out.push(ch),
        }
    }
    out.push_str(match kind {
        ProtectedKind::File => "$",
        ProtectedKind::Directory => "(/|$)",
    });
    Ok(out)
}

/// Deny rules for repository control files and agent settings folders in writable roots, present or
/// not. They must follow every allow rule, since the last matching rule decides.
fn workspace_protection_rules(policy: &SandboxPolicy) -> Result<String, SandboxError> {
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
                let alias = root.join(rest);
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
        for name in names(&entry.path)? {
            let escaped = escape_sbpl_string(&name)?;
            for operation in ["file-write*", "file-link", "file-clone"] {
                out.push_str(&format!("(deny {operation} ({matcher} \"{escaped}\"))\n"));
            }
        }
        if matches!(
            entry.state,
            ProtectedState::Missing(_) | ProtectedState::DanglingTarget
        ) && let Some(path) = entry.path.to_str()
        {
            let regex = sbpl_caseless_regex(path, entry.kind)?;
            for operation in ["file-write*", "file-link", "file-clone"] {
                out.push_str(&format!("(deny {operation} (regex #\"{regex}\"))\n"));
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

/// Compile a validated [`SandboxPolicy`] into a fail-closed macOS Seatbelt
/// (SBPL) profile string using the current process's candidate home directories.
///
/// The generated profile starts with `(version 1)` and `(deny default)` and
/// only opens the minimal dyld/system baseline plus the paths, process
/// operations, and network destinations explicitly authorized by `policy`,
/// followed by explicit credential-masking deny rules (last-match-wins).
pub fn compile_seatbelt_profile(policy: &SandboxPolicy) -> Result<String, SandboxError> {
    let homes = candidate_home_dirs_with_policy(policy);
    compile_seatbelt_profile_for_homes(policy, &homes)
}

/// Compile a validated [`SandboxPolicy`] into a fail-closed macOS Seatbelt
/// (SBPL) profile string with explicit `homes` for credential masking.
pub fn compile_seatbelt_profile_for_homes(
    policy: &SandboxPolicy,
    homes: &[String],
) -> Result<String, SandboxError> {
    policy.validate()?;
    crate::policy::verify_approved_paths(policy)?;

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

    // Enforce immutable safety gate AFTER path validation so path errors keep their exact type.
    ImmutableSafetyGate::global().enforce_sandbox_policy(policy)?;

    // Fail closed on network modes Seatbelt SBPL cannot strictly enforce.
    if let NetworkPolicy::Allowlist { .. } = &policy.network {
        return Err(SandboxError::EnforcementFailed {
            stage: "macos_seatbelt_network",
            detail: "macOS Seatbelt cannot enforce host-level egress allowlists; \
                     use network mode `deny`, `loopback_only`, or `proxy_only`"
                .to_string(),
        });
    }

    // Pre-expand proxy Unix domain socket paths (if any) before emitting SBPL.
    let mut proxy_socket_literals: Vec<String> = Vec::new();
    if let NetworkPolicy::ProxyOnly {
        proxy_socket: Some(sock),
        ..
    } = &policy.network
    {
        for candidate in expand_macos_subpaths("network.proxy_socket", sock)? {
            proxy_socket_literals.push(escape_sbpl_string(&candidate)?);
        }
    }

    let credential_rules = if policy.mask_credentials {
        seatbelt_credential_files(homes, &policy.masked_paths)?
    } else {
        Vec::new()
    };

    let mut out = String::with_capacity(2048);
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

    // Explicitly block hardlinks (`file-link`) and APFS clones (`file-clone`) outside allowed
    // writable paths so read-only files and host roots cannot be hardlinked/cloned into a
    // writable directory (or out of it), while keeping normal git/package-manager link/clone
    // operations intact inside explicit `write_paths`. Trailing credential-masking denies below
    // override these allows via Seatbelt's last-match-wins semantics.
    out.push_str("(deny file-link)\n");
    out.push_str("(deny file-clone)\n");
    for escaped in &write_set {
        out.push_str(&format!("(allow file-link (subpath \"{escaped}\"))\n"));
        out.push_str(&format!("(allow file-clone (subpath \"{escaped}\"))\n"));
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

    // Explicit credential-masking deny rules emitted AFTER all allow rules (Seatbelt
    // last-match-wins) so credential stores remain inaccessible even when a parent read path
    // covers `$HOME` or `/Users/...`.
    for rule in &credential_rules {
        let matcher = if rule.is_dir { "subpath" } else { "literal" };
        out.push_str(&format!(
            "(deny file-read* ({matcher} \"{}\"))\n",
            rule.escaped_path
        ));
        out.push_str(&format!(
            "(deny file-write* ({matcher} \"{}\"))\n",
            rule.escaped_path
        ));
        out.push_str(&format!(
            "(deny file-link ({matcher} \"{}\"))\n",
            rule.escaped_path
        ));
        out.push_str(&format!(
            "(deny file-clone ({matcher} \"{}\"))\n",
            rule.escaped_path
        ));
        out.push_str(&format!(
            "(deny file-map-executable ({matcher} \"{}\"))\n",
            rule.escaped_path
        ));
    }

    out.push_str(&workspace_protection_rules(policy)?);

    // Child process creation.
    if policy.allow_fork {
        out.push_str("(allow process-fork)\n");
    } else {
        out.push_str("(deny process-fork)\n");
    }

    // Network policy (fail-closed; directional loopback or proxy-only rules).
    match &policy.network {
        NetworkPolicy::Deny => {
            out.push_str("(deny network*)\n");
        }
        NetworkPolicy::LoopbackOnly { allow_local_ports } if !allow_local_ports.is_empty() => {
            out.push_str(&local_port_rules(allow_local_ports));
        }
        NetworkPolicy::LoopbackOnly { .. } => {
            out.push_str("(allow network-outbound (remote ip \"localhost:*\"))\n");
            out.push_str("(allow network-bind (local ip \"localhost:*\"))\n");
            out.push_str("(allow network-inbound (local ip \"localhost:*\"))\n");
        }
        NetworkPolicy::ProxyOnly {
            proxy_port,
            allow_local_ports,
            ..
        } => {
            out.push_str("(deny network*)\n");
            if let Some(port) = proxy_port {
                out.push_str(&format!(
                    "(allow network-outbound (remote tcp \"localhost:{port}\"))\n"
                ));
            }
            out.push_str(&local_port_rules(allow_local_ports));
            for escaped_sock in &proxy_socket_literals {
                out.push_str(&format!(
                    "(allow network-outbound (remote unix-socket (path-literal \"{escaped_sock}\")))\n"
                ));
            }
        }
        NetworkPolicy::Allowlist { .. } => unreachable!("rejected fail-closed above"),
    }

    Ok(out)
}

/// Loopback TCP to and on exactly `ports`.
fn local_port_rules(ports: &[u16]) -> String {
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

/// Apply the compiled Seatbelt profile to the current macOS process.
///
/// This is a one-way restriction. Fails closed on any compilation or kernel
/// error.
#[cfg(target_os = "macos")]
pub fn apply_seatbelt(policy: &SandboxPolicy) -> Result<(), SandboxError> {
    let homes = candidate_home_dirs_with_policy(policy);
    apply_seatbelt_for_homes(policy, &homes)
}

/// Apply the compiled Seatbelt profile using pre-captured `homes` (called by `goat2-sandbox-exec`
/// after `clear_process_environment()` so `$HOME` captured pre-clear is still masked).
#[cfg(target_os = "macos")]
pub fn apply_seatbelt_for_homes(
    policy: &SandboxPolicy,
    homes: &[String],
) -> Result<(), SandboxError> {
    use std::ffi::CString;

    unsafe extern "C" {
        fn sandbox_init(
            profile: *const libc::c_char,
            flags: u64,
            errorbuf: *mut *mut libc::c_char,
        ) -> libc::c_int;
        fn sandbox_free_error(errorbuf: *mut libc::c_char);
    }

    let profile = compile_seatbelt_profile_for_homes(policy, homes)?;
    let c_profile = CString::new(profile).map_err(|_| {
        SandboxError::SbplEscapeError("compiled SBPL profile contained an interior NUL".to_string())
    })?;

    let mut errorbuf: *mut libc::c_char = std::ptr::null_mut();
    let rc = unsafe { sandbox_init(c_profile.as_ptr(), 0, &mut errorbuf) };
    if rc != 0 {
        // SAFETY: only sandbox_init supplies this buffer. Release it once on failure.
        return Err(seatbelt_init_failure(rc, errorbuf, |buf| unsafe {
            sandbox_free_error(buf)
        }));
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn seatbelt_init_failure(
    rc: i32,
    errorbuf: *mut std::ffi::c_char,
    release: impl FnOnce(*mut std::ffi::c_char),
) -> SandboxError {
    // Attribute only this process's call. Free-form text can contain paths
    // or extra lines and cannot establish which process a denial belongs to.
    if !errorbuf.is_null() {
        release(errorbuf);
    }
    SandboxError::EnforcementFailed {
        stage: "macos_seatbelt",
        detail: format!(
            "sandbox_init failed for pid {} (code {rc})",
            std::process::id()
        ),
    }
}

#[cfg(test)]
#[path = "macos_hardening_tests.rs"]
mod hardening_tests;

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn seatbelt_failure_reports_only_the_calling_process_and_result() {
        let pid = std::process::id();
        let mut foreign = format!("Sandbox: other({pid}0) deny(1) file-read-data\nSandbox: local({pid}) deny(1) file-write-data\0").into_bytes();
        for buf in [foreign.as_mut_ptr().cast(), std::ptr::null_mut()] {
            let mut released = false;
            let err = seatbelt_init_failure(-1, buf, |ptr| {
                assert_eq!(ptr, buf);
                released = true;
            });
            assert_eq!(released, !buf.is_null());
            let SandboxError::EnforcementFailed { stage, detail } = err else {
                panic!("expected Seatbelt enforcement failure")
            };
            assert_eq!(stage, "macos_seatbelt");
            assert_eq!(
                detail,
                format!("sandbox_init failed for pid {pid} (code -1)")
            );
        }
    }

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
    fn seatbelt_credential_files_masks_secrets_after_allows_and_preserves_worktrees() {
        let mut policy = SandboxPolicy::default();
        policy.read_paths.push(PathBuf::from("/Users/alice"));
        policy
            .write_paths
            .push(PathBuf::from("/Users/alice/.goat2/worktrees/proj/lane-1"));
        policy
            .masked_paths
            .push(PathBuf::from("/etc/custom-secret.key"));

        let homes = vec!["/Users/alice".to_string(), r"C:\Users\ignored".to_string()];
        let profile = compile_seatbelt_profile_for_homes(&policy, &homes).unwrap();

        let allow_pos = profile
            .find("(allow file-read* (subpath \"/Users/alice\"))\n")
            .expect("parent read allow rule");
        let deny_ssh_pos = profile
            .find("(deny file-read* (subpath \"/Users/alice/.ssh\"))\n")
            .expect("ssh credential deny rule");
        let deny_keychain_pos = profile
            .find("(deny file-read* (subpath \"/Users/alice/Library/Keychains\"))\n")
            .expect("keychain deny rule");
        let deny_netrc_pos = profile
            .find("(deny file-read* (literal \"/Users/alice/.netrc\"))\n")
            .expect("netrc literal deny rule");
        let deny_data_vol = profile
            .find("(deny file-read* (subpath \"/System/Volumes/Data/Users/alice/.ssh\"))\n")
            .expect("APFS Data volume firmlink deny rule");
        let deny_extra = profile
            .find("(deny file-read* (literal \"/etc/custom-secret.key\"))\n")
            .expect("extra masked path deny rule");

        assert!(deny_ssh_pos > allow_pos);
        assert!(deny_keychain_pos > allow_pos);
        assert!(deny_netrc_pos > allow_pos);
        assert!(deny_data_vol > allow_pos);
        assert!(deny_extra > allow_pos);

        // Worktrees under `.goat2/worktrees` and `.cargo` root are NOT blanket-denied.
        assert!(!profile.contains("(deny file-read* (subpath \"/Users/alice/.goat2\"))\n"));
        assert!(!profile.contains("(deny file-read* (subpath \"/Users/alice/.cargo\"))\n"));
        assert!(
            profile
                .contains("(deny file-read* (literal \"/Users/alice/.cargo/credentials.toml\"))\n")
        );
        assert!(profile.contains("(deny file-read* (subpath \"/Users/alice/.goat2/secrets\"))\n"));
    }

    #[test]
    fn compile_proxy_only_emits_tcp_and_unix_socket_outbound_only() {
        let proxy = SandboxPolicy {
            network: NetworkPolicy::ProxyOnly {
                proxy_port: Some(8899),
                proxy_socket: Some(PathBuf::from("/var/run/goat2-proxy.sock")),
                allow_local_ports: Vec::new(),
            },
            ..Default::default()
        };
        let profile = compile_seatbelt_profile_for_homes(&proxy, &[]).unwrap();
        assert!(profile.contains("(deny network*)\n"));
        assert!(profile.contains("(allow network-outbound (remote tcp \"localhost:8899\"))\n"));
        assert!(profile.contains(
            "(allow network-outbound (remote unix-socket (path-literal \"/var/run/goat2-proxy.sock\")))\n"
        ));
        assert!(profile.contains(
            "(allow network-outbound (remote unix-socket (path-literal \"/private/var/run/goat2-proxy.sock\")))\n"
        ));
        assert!(!profile.contains("network-bind"));
        assert!(!profile.contains("network-inbound"));
        assert!(!profile.contains("localhost:*"));
    }

    #[test]
    fn compile_network_modes_and_prevents_sbpl_injection() {
        let loopback = SandboxPolicy {
            network: NetworkPolicy::LoopbackOnly {
                allow_local_ports: Vec::new(),
            },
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
