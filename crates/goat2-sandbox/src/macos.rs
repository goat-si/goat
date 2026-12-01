//! macOS Seatbelt (SBPL) profile compiler and runtime enforcer.
//!
//! Profile compilation is available on all target platforms so unit tests and
//! tooling can validate generated SBPL profiles everywhere. Runtime enforcement
//! via `sandbox_init` is compiled on macOS only.

use std::collections::BTreeSet;
use std::path::Path;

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

/// Normalize a Unix path and expand macOS firmlink/symlink prefixes (`/var`,
/// `/tmp`, `/etc` -> `/private/var`, `/private/tmp`, `/private/etc`) so
/// Seatbelt kernel path matching works with paths such as `tempfile::tempdir()`.
fn expand_macos_subpaths(field: &'static str, path: &Path) -> Result<Vec<String>, SandboxError> {
    let Some(raw) = path.to_str() else {
        return Err(SandboxError::InvalidPath {
            field,
            path: path.to_string_lossy().into_owned(),
            reason: "path must be valid UTF-8",
        });
    };
    if !is_unix_absolute(raw) {
        return Err(SandboxError::InvalidPath {
            field,
            path: raw.to_string(),
            reason: "macOS Seatbelt paths must be Unix absolute paths starting with '/'",
        });
    }

    let normalized = if raw == "/" {
        "/".to_string()
    } else {
        let trimmed = raw.trim_end_matches('/');
        if trimmed.is_empty() {
            "/".to_string()
        } else {
            trimmed.to_string()
        }
    };

    let mut expanded = vec![normalized.clone()];
    for prefix in ["/var", "/tmp", "/etc"] {
        if normalized == prefix {
            expanded.push(format!("/private{prefix}"));
        } else if let Some(rest) = normalized.strip_prefix(&format!("{prefix}/")) {
            expanded.push(format!("/private{prefix}/{rest}"));
        }
    }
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
}
