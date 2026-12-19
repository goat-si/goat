//! Diagnostics for an `agent-iphone` sidecar that cannot be provisioned or started (#5820).
//!
//! These failures happen before any request reaches a device, so the host can refuse a bind
//! with "nothing was sent" instead of an uncertain outcome. The diagnostic travels inside
//! [`PhoneError::Transport`] behind a fixed marker, so the shared error enum (and every match
//! on it) stays unchanged and input calls keep treating transport errors as uncertain. Only
//! safe `[a-z0-9_]` tokens are recorded: never raw loader output, paths or environment values.

use crate::PhoneError;

/// Prefix that marks a [`PhoneError::Transport`] message as a pre-dispatch sidecar failure.
const MARKER: &str = "agent-iphone sidecar unavailable [";
/// Longest detail token kept; longer input is cut at this length.
const MAX_DETAIL_LEN: usize = 48;

/// Why the sidecar could not run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidecarFailureKind {
    /// The binary cannot load on this OS: C library or shared library too old or missing,
    /// or the wrong executable format.
    HostAbi,
    /// The binary started but failed (bad exit, wrong version, no readiness), or could not
    /// be spawned for another reason.
    Launch,
    /// Download, verification, extraction or install of the pinned release failed.
    Provision,
}

impl SidecarFailureKind {
    /// Stable refusal token for this kind.
    pub fn code(self) -> &'static str {
        match self {
            Self::HostAbi => "sidecar_abi_unsupported",
            Self::Launch => "sidecar_launch_failed",
            Self::Provision => "sidecar_provision_failed",
        }
    }

    fn from_code(code: &str) -> Option<Self> {
        match code {
            "sidecar_abi_unsupported" => Some(Self::HostAbi),
            "sidecar_launch_failed" => Some(Self::Launch),
            "sidecar_provision_failed" => Some(Self::Provision),
            _ => None,
        }
    }
}

/// A classified pre-dispatch sidecar failure with one safe detail token
/// (for example `glibc_2_39_required`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidecarFailure {
    pub kind: SidecarFailureKind,
    detail: String,
}

impl SidecarFailure {
    /// Builds a failure; `detail` is reduced to a `[a-z0-9_]` token.
    pub fn new(kind: SidecarFailureKind, detail: &str) -> Self {
        Self {
            kind,
            detail: safe_token(detail),
        }
    }

    /// The safe detail token.
    pub fn detail(&self) -> &str {
        &self.detail
    }

    /// Encodes the failure as a transport error message that [`Self::parse`] reads back.
    pub fn to_message(&self) -> String {
        format!(
            "{MARKER}{}:{}] the sidecar could not start before any request was sent",
            self.kind.code(),
            self.detail
        )
    }

    /// Wraps the failure in [`PhoneError::Transport`].
    pub fn into_phone_error(self) -> PhoneError {
        PhoneError::Transport(self.to_message())
    }

    /// Reads an encoded failure from the start of `text`: a transport message, or a discovery
    /// error string `"transport error: agent-iphone sidecar unavailable [...]"`. The marker is
    /// accepted only there, so text a sidecar sends inside its own error cannot forge one.
    pub fn parse(text: &str) -> Option<Self> {
        let rest = text.strip_prefix("transport error: ").unwrap_or(text);
        let rest = rest.strip_prefix(MARKER)?;
        let body = &rest[..rest.find(']')?];
        let (code, detail) = body.split_once(':')?;
        let kind = SidecarFailureKind::from_code(code)?;
        let valid = is_safe_token(detail);
        valid.then(|| Self {
            kind,
            detail: detail.to_owned(),
        })
    }

    /// Reads an encoded failure from a [`PhoneError::Transport`].
    pub fn from_phone_error(err: &PhoneError) -> Option<Self> {
        match err {
            PhoneError::Transport(message) => Self::parse(message),
            _ => None,
        }
    }
}

/// Classifies a sidecar process that exited unsuccessfully from its stderr and exit code.
///
/// The dynamic loader's messages are recognised so an old C library reports the exact
/// version needed (`glibc_2_39_required`); anything else reports the exit code.
pub fn classify_exit(stderr: &str, exit_code: Option<i32>) -> SidecarFailure {
    let mut glibc: Option<Vec<u32>> = None;
    let mut cxx = false;
    let mut other_version = false;
    for line in stderr.lines().filter(|l| l.contains("not found")) {
        let mut saw_glibc = false;
        for (idx, _) in line.match_indices("GLIBC_") {
            let digits: String = line[idx + "GLIBC_".len()..]
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            let parts: Vec<u32> = digits.split('.').map_while(|p| p.parse().ok()).collect();
            if parts.len() >= 2 {
                saw_glibc = true;
                if glibc.as_ref().is_none_or(|cur| parts > *cur) {
                    glibc = Some(parts);
                }
            }
        }
        if line.contains("GLIBCXX_") || line.contains("CXXABI_") {
            cxx = true;
        } else if !saw_glibc && line.contains("version `") {
            other_version = true;
        }
    }
    if let Some(parts) = glibc {
        let version = parts
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join("_");
        return SidecarFailure::new(
            SidecarFailureKind::HostAbi,
            &format!("glibc_{version}_required"),
        );
    }
    if cxx {
        return SidecarFailure::new(SidecarFailureKind::HostAbi, "libstdcxx_too_old");
    }
    if other_version {
        return SidecarFailure::new(SidecarFailureKind::HostAbi, "library_version_missing");
    }
    if stderr.contains("error while loading shared libraries") {
        return SidecarFailure::new(SidecarFailureKind::HostAbi, "shared_library_missing");
    }
    if stderr.contains("cannot execute binary file") || stderr.contains("Exec format error") {
        return SidecarFailure::new(SidecarFailureKind::HostAbi, "exec_format_error");
    }
    match exit_code {
        Some(code) => SidecarFailure::new(
            SidecarFailureKind::Launch,
            &format!("exit_status_{}", code.unsigned_abs()),
        ),
        None => SidecarFailure::new(SidecarFailureKind::Launch, "killed_by_signal"),
    }
}

/// Classifies a sidecar process that closed stdout and exited before emitting its readiness line.
///
/// Dynamic-loader ABI failures (`GLIBC_* not found`, missing shared libraries, `Exec format error`)
/// preserve their [`SidecarFailureKind::HostAbi`] diagnosis; any other early exit keeps the
/// `exited_before_ready_<N>` / `killed_before_ready` launch detail.
pub fn classify_exit_before_ready(stderr: &str, exit_code: Option<i32>) -> SidecarFailure {
    let classified = classify_exit(stderr, exit_code);
    if classified.kind == SidecarFailureKind::HostAbi {
        return classified;
    }
    let detail = match exit_code {
        Some(code) => format!("exited_before_ready_{}", code.unsigned_abs()),
        None => "killed_before_ready".to_owned(),
    };
    SidecarFailure::new(SidecarFailureKind::Launch, &detail)
}

/// Classifies an error from spawning the sidecar executable at `exe`.
pub fn classify_spawn_error(err: &std::io::Error, exe: &std::path::Path) -> SidecarFailure {
    // ENOEXEC: the kernel cannot run this executable format (wrong architecture or OS).
    #[cfg(unix)]
    if err.raw_os_error() == Some(libc::ENOEXEC) {
        return SidecarFailure::new(SidecarFailureKind::HostAbi, "exec_format_error");
    }
    // The file is there but the kernel reports "not found": its ELF interpreter (loader) is
    // missing on this host, for example a glibc binary on a musl system.
    if err.kind() == std::io::ErrorKind::NotFound && exe.is_file() {
        return SidecarFailure::new(SidecarFailureKind::HostAbi, "loader_not_found");
    }
    let detail = match err.kind() {
        std::io::ErrorKind::NotFound => "executable_not_found",
        std::io::ErrorKind::PermissionDenied => "permission_denied",
        _ => "spawn_failed",
    };
    SidecarFailure::new(SidecarFailureKind::Launch, detail)
}

/// Same shape as the host's refusal tokens: `[a-z][a-z0-9_]{1,47}`.
fn is_safe_token(token: &str) -> bool {
    let bytes = token.as_bytes();
    bytes.len() >= 2
        && bytes.len() <= MAX_DETAIL_LEN
        && bytes[0].is_ascii_lowercase()
        && bytes[1..]
            .iter()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_'))
}

fn safe_token(raw: &str) -> String {
    let mut out: String = raw
        .chars()
        .map(|c| match c.to_ascii_lowercase() {
            c @ ('a'..='z' | '0'..='9') => c,
            _ => '_',
        })
        .take(MAX_DETAIL_LEN - 2)
        .collect();
    if out.is_empty() {
        return "unknown".to_owned();
    }
    if !out.starts_with(|c: char| c.is_ascii_lowercase()) {
        out.insert_str(0, "x_");
    }
    if is_safe_token(&out) {
        out
    } else {
        "unknown".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Loader output of the pinned v0.1.0-alpha.14 Linux binary on Ubuntu 22.04 (glibc 2.35).
    const JAMMY_STDERR: &str = "/data/tools/agent-iphone: /lib/x86_64-linux-gnu/libc.so.6: \
version `GLIBC_2.38' not found (required by /data/tools/agent-iphone)
/data/tools/agent-iphone: /lib/x86_64-linux-gnu/libc.so.6: version `GLIBC_2.39' not found \
(required by /data/tools/agent-iphone)
";

    #[test]
    fn glibc_loader_failure_names_the_highest_missing_version_without_paths() {
        let failure = classify_exit(JAMMY_STDERR, Some(1));
        assert_eq!(failure.kind, SidecarFailureKind::HostAbi);
        assert_eq!(failure.detail(), "glibc_2_39_required");
        let message = failure.to_message();
        assert!(!message.contains("/data"), "paths must not leak: {message}");
        assert_eq!(SidecarFailure::parse(&message), Some(failure));
    }

    #[test]
    fn other_loader_and_exit_failures_are_classified() {
        let cxx = "x: /lib/libstdc++.so.6: version `GLIBCXX_3.4.32' not found (required by x)";
        assert_eq!(classify_exit(cxx, Some(1)).detail(), "libstdcxx_too_old");
        let missing = "x: error while loading shared libraries: libudev.so.1: cannot open";
        assert_eq!(
            classify_exit(missing, Some(127)).detail(),
            "shared_library_missing"
        );
        let plain = classify_exit("panicked at main.rs", Some(101));
        assert_eq!(plain.kind, SidecarFailureKind::Launch);
        assert_eq!(plain.detail(), "exit_status_101");
        assert_eq!(classify_exit("", None).detail(), "killed_by_signal");
    }

    #[test]
    fn parse_finds_the_marker_inside_wrapped_errors_and_rejects_tampered_tokens() {
        let failure = SidecarFailure::new(SidecarFailureKind::Provision, "Sha256 Mismatch");
        assert_eq!(failure.detail(), "sha256_mismatch");
        let wrapped = failure.clone().into_phone_error().to_string();
        assert!(wrapped.starts_with("transport error: "));
        assert_eq!(SidecarFailure::parse(&wrapped), Some(failure));

        assert_eq!(SidecarFailure::parse("transport error: broken pipe"), None);
        assert_eq!(
            SidecarFailure::parse(&format!(
                "transport error: sidecar said: {}",
                SidecarFailure::new(SidecarFailureKind::HostAbi, "glibc_9_9_required").to_message()
            )),
            None,
            "a marker inside another error's text must not be trusted"
        );
        assert_eq!(
            SidecarFailure::parse(&format!("{MARKER}sidecar_launch_failed:Bad/Token]")),
            None
        );
        assert_eq!(
            SidecarFailure::parse(&format!("{MARKER}not_a_kind:exit_status_1]")),
            None
        );
        assert_eq!(
            SidecarFailure::parse(&format!("{MARKER}sidecar_launch_failed:1_bad]")),
            None,
            "tokens follow the host refusal-code shape"
        );
        assert_eq!(
            SidecarFailure::new(SidecarFailureKind::Launch, "127").detail(),
            "x_127"
        );
        assert_eq!(
            SidecarFailure::new(SidecarFailureKind::Launch, "").detail(),
            "unknown"
        );
        let not_transport = PhoneError::DeviceNotFound(
            SidecarFailure::new(SidecarFailureKind::Launch, "x").to_message(),
        );
        assert_eq!(
            SidecarFailure::from_phone_error(&not_transport),
            None,
            "only transport errors carry the diagnostic"
        );
    }

    #[cfg(unix)]
    #[test]
    fn spawn_errors_map_exec_format_to_host_abi() {
        let missing = std::path::Path::new("/nonexistent/agent-iphone");
        let enoexec = std::io::Error::from_raw_os_error(8);
        assert_eq!(
            classify_spawn_error(&enoexec, missing).kind,
            SidecarFailureKind::HostAbi
        );
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert_eq!(
            classify_spawn_error(&denied, missing).detail(),
            "permission_denied"
        );
        let not_found = std::io::Error::from(std::io::ErrorKind::NotFound);
        assert_eq!(
            classify_spawn_error(&not_found, missing).detail(),
            "executable_not_found"
        );
        let dir = tempfile::tempdir().unwrap();
        let present = dir.path().join("agent-iphone");
        std::fs::write(&present, b"x").unwrap();
        let loader = classify_spawn_error(&not_found, &present);
        assert_eq!(loader.kind, SidecarFailureKind::HostAbi);
        assert_eq!(loader.detail(), "loader_not_found");
    }

    #[test]
    fn exit_before_ready_preserves_host_abi_and_falls_back_to_launch_code() {
        let abi = classify_exit_before_ready(JAMMY_STDERR, Some(127));
        assert_eq!(abi.kind, SidecarFailureKind::HostAbi);
        assert_eq!(abi.detail(), "glibc_2_39_required");

        let plain = classify_exit_before_ready("bind error", Some(3));
        assert_eq!(plain.kind, SidecarFailureKind::Launch);
        assert_eq!(plain.detail(), "exited_before_ready_3");

        let killed = classify_exit_before_ready("", None);
        assert_eq!(killed.kind, SidecarFailureKind::Launch);
        assert_eq!(killed.detail(), "killed_before_ready");
    }
}
