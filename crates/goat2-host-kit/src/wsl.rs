//! WSL2 distribution discovery and bidirectional Windows/WSL path normalization.
//!
//! Pure decoding, list parsing, and path translation run on every platform for deterministic
//! testing. Windows hosts additionally expose [`probe_wsl_distros`], which executes
//! `System32\wsl.exe` with console suppression, process-tree ownership, spawn-guard locking,
//! bounded stdout capture, and a hard timeout (`<= 3s`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

mod locality;
mod registry;

pub use locality::{
    ADAPTIVE_GIT_TIMEOUT_ENV, CROSS_MOUNT_GIT_TIMEOUT, PathHost, WslPathLocality,
    classify_path_locality, classify_path_locality_on, slow_git_path,
};
pub use registry::{
    LxssRegistryEntry, MAX_LXSS_ENTRIES, discover_wsl_distros_passive, parse_lxss_registry_entries,
};

/// Default WSL automount root for Windows drive letters (`/mnt/c`, `/mnt/d`, ...).
pub const DEFAULT_WSL_MOUNT_ROOT: &str = "/mnt";

/// Maximum permitted duration for a `wsl.exe` discovery probe.
pub const MAX_WSL_PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// Maximum stdout bytes captured from a `wsl.exe` probe before aborting fail-closed.
pub const MAX_WSL_PROBE_OUTPUT_BYTES: usize = 256 * 1024;

/// Maximum accepted length of a WSL distribution name in bytes.
pub const MAX_DISTRO_NAME_LEN: usize = 128;

const MIN_WSL_PROBE_TIMEOUT: Duration = Duration::from_millis(1);
const NO_DISTROS_NOTICE_PREFIX: &str = "Windows Subsystem for Linux has no installed distributions";

/// Reported lifecycle state of a WSL distribution from `wsl.exe --list --verbose`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WslDistroState {
    Running,
    Stopped,
    Installing,
    Uninstalling,
    Converting,
}

impl WslDistroState {
    /// Returns `true` when the distribution is currently running.
    #[must_use]
    pub fn is_running(self) -> bool {
        matches!(self, Self::Running)
    }

    /// Canonical lowercase snake_case representation.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Stopped => "stopped",
            Self::Installing => "installing",
            Self::Uninstalling => "uninstalling",
            Self::Converting => "converting",
        }
    }

    fn parse(token: &str) -> Option<Self> {
        if token.eq_ignore_ascii_case("running") {
            Some(Self::Running)
        } else if token.eq_ignore_ascii_case("stopped") {
            Some(Self::Stopped)
        } else if token.eq_ignore_ascii_case("installing") {
            Some(Self::Installing)
        } else if token.eq_ignore_ascii_case("uninstalling") {
            Some(Self::Uninstalling)
        } else if token.eq_ignore_ascii_case("converting") {
            Some(Self::Converting)
        } else {
            None
        }
    }
}

/// WSL architecture version reported by `wsl.exe --list --verbose`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum WslVersion {
    V1 = 1,
    V2 = 2,
}

impl WslVersion {
    /// Numeric WSL version (`1` or `2`).
    #[must_use]
    pub fn as_u8(self) -> u8 {
        match self {
            Self::V1 => 1,
            Self::V2 => 2,
        }
    }

    /// Returns `true` only for WSL2 distributions.
    #[must_use]
    pub fn is_wsl2(self) -> bool {
        matches!(self, Self::V2)
    }

    fn parse(token: &str) -> Option<Self> {
        match token {
            "1" => Some(Self::V1),
            "2" => Some(Self::V2),
            _ => None,
        }
    }
}

/// Parsed WSL distribution entry from `wsl.exe --list --verbose` or `--list --quiet`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WslDistro {
    pub name: String,
    pub state: Option<WslDistroState>,
    pub version: Option<WslVersion>,
    pub is_default: bool,
}

/// Parsed components of a Windows WSL UNC path (`\\wsl$\...` or `\\wsl.localhost\...`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WslUncPath {
    pub distro: String,
    pub linux_path: String,
}

/// UNC host prefix used when formatting a WSL path for Windows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WslUncPrefix {
    /// Modern Windows 11 / WSL2 prefix (`\\wsl.localhost\<distro>\...`).
    #[default]
    WslLocalhost,
    /// Legacy WSL UNC prefix (`\\wsl$\<distro>\...`).
    WslDollar,
}

impl WslUncPrefix {
    /// Canonical UNC host name (`wsl.localhost` or `wsl$`).
    #[must_use]
    pub fn host(self) -> &'static str {
        match self {
            Self::WslLocalhost => "wsl.localhost",
            Self::WslDollar => "wsl$",
        }
    }
}

/// Result of translating an arbitrary Windows path into its WSL representation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum WindowsToWslResult {
    MountPath(String),
    DistroPath(WslUncPath),
}

/// Fail-closed validation, parsing, translation, and probe errors.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WslError {
    #[error("input must not be empty")]
    EmptyInput,
    #[error("input contains a NUL byte")]
    ContainsNulByte,
    #[error("input contains a forbidden control character")]
    ControlCharacter,
    #[error("invalid WSL distribution name: {0}")]
    InvalidDistroName(String),
    #[error("invalid WSL mount root: {0}")]
    InvalidMountRoot(String),
    #[error("invalid Windows path: {0}")]
    InvalidWindowsPath(String),
    #[error("invalid WSL path: {0}")]
    InvalidWslPath(String),
    #[error("path traversal segments ('..') are forbidden")]
    PathTraversal,
    #[error("unsupported or non-WSL UNC path: {0}")]
    UnsupportedUncPath(String),
    #[error("malformed wsl.exe list output at line {line}: {detail}")]
    MalformedListLine { line: usize, detail: String },
    #[error("invalid or unsupported UTF-16 encoding in wsl.exe output")]
    InvalidUtf16Encoding,
    #[error("invalid UTF-8 encoding in wsl.exe output")]
    InvalidUtf8Encoding,
    #[error("wsl.exe probe timed out after {timeout_ms}ms")]
    ProbeTimeout { timeout_ms: u64 },
    #[error("wsl.exe probe failed: {0}")]
    ProbeFailed(String),
}

/// Clamps a requested probe timeout into `[1ms, MAX_WSL_PROBE_TIMEOUT]`.
#[must_use]
pub fn effective_probe_timeout(timeout: Duration) -> Duration {
    timeout.clamp(MIN_WSL_PROBE_TIMEOUT, MAX_WSL_PROBE_TIMEOUT)
}

/// Resolves `wsl.exe` inside a known Windows `System32` directory without consulting `PATH`.
#[must_use]
pub fn resolve_wsl_exe_for(system_dir: &Path) -> PathBuf {
    system_dir.join("wsl.exe")
}

/// Validates a WSL distribution name fail-closed.
///
/// Accepts ASCII alphanumeric leaders with `[A-Za-z0-9._+-]` body up to [`MAX_DISTRO_NAME_LEN`]
/// bytes; rejects NUL bytes, control characters, separators (`/`, `\`, `:`), whitespace, leading
/// `-` (CLI flag injection), and `..`.
pub fn validate_distro_name(name: &str) -> Result<(), WslError> {
    if name.contains('\0') {
        return Err(WslError::ContainsNulByte);
    }
    if name.chars().any(char::is_control) {
        return Err(WslError::ControlCharacter);
    }
    if name.is_empty() {
        return Err(WslError::InvalidDistroName(
            "distribution name must not be empty".to_owned(),
        ));
    }
    if name.len() > MAX_DISTRO_NAME_LEN {
        return Err(WslError::InvalidDistroName(format!(
            "distribution name exceeds {MAX_DISTRO_NAME_LEN} bytes"
        )));
    }
    if name.contains("..") {
        return Err(WslError::InvalidDistroName(
            "distribution name must not contain '..'".to_owned(),
        ));
    }
    let Some(first) = name.bytes().next() else {
        return Err(WslError::InvalidDistroName(
            "distribution name must not be empty".to_owned(),
        ));
    };
    if !first.is_ascii_alphanumeric() {
        return Err(WslError::InvalidDistroName(
            "distribution name must start with an ASCII letter or digit".to_owned(),
        ));
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'+'))
    {
        return Err(WslError::InvalidDistroName(
            "distribution name contains forbidden characters".to_owned(),
        ));
    }
    Ok(())
}

fn is_ascii_text_byte(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | b'\r' | 0x20..=0x7E)
}

fn normalize_newlines_and_trailing_nul(text: &str) -> Result<String, WslError> {
    let trimmed = text.trim_end_matches('\0');
    if trimmed.contains('\0') {
        return Err(WslError::ContainsNulByte);
    }
    Ok(trimmed.replace("\r\n", "\n").replace('\r', "\n"))
}

fn decode_utf16le_strict(bytes: &[u8]) -> Result<String, WslError> {
    if !bytes.len().is_multiple_of(2) {
        return Err(WslError::InvalidUtf16Encoding);
    }
    let units = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]));
    let mut decoded = String::with_capacity(bytes.len() / 2);
    for ch in char::decode_utf16(units) {
        let c = ch.map_err(|_| WslError::InvalidUtf16Encoding)?;
        decoded.push(c);
    }
    normalize_newlines_and_trailing_nul(&decoded)
}

fn decode_utf8_strict(bytes: &[u8]) -> Result<String, WslError> {
    let text = std::str::from_utf8(bytes).map_err(|_| WslError::InvalidUtf8Encoding)?;
    normalize_newlines_and_trailing_nul(text)
}

fn strip_trailing_zero_bytes(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1] == 0 {
        end -= 1;
    }
    &bytes[..end]
}

/// Decodes raw stdout bytes from `wsl.exe` (UTF-16LE with/without BOM or UTF-8), stripping
/// trailing NUL padding, normalizing CRLF/CR to LF, and rejecting interior NUL bytes or
/// invalid encodings.
pub fn decode_wsl_output(raw: &[u8]) -> Result<String, WslError> {
    if raw.is_empty() {
        return Ok(String::new());
    }
    if let Some(rest) = raw.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16le_strict(rest);
    }
    if raw.starts_with(&[0xFE, 0xFF]) {
        return Err(WslError::InvalidUtf16Encoding);
    }
    if let Some(rest) = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return decode_utf8_strict(rest);
    }
    if !raw.contains(&0) {
        return decode_utf8_strict(raw);
    }

    let without_trailing_nuls = strip_trailing_zero_bytes(raw);
    if without_trailing_nuls.is_empty() {
        return Ok(String::new());
    }
    // UTF-8 output with only trailing NUL padding (more than a single UTF-16LE code unit).
    if raw.len() > 2 && !without_trailing_nuls.contains(&0) {
        return decode_utf8_strict(without_trailing_nuls);
    }

    if !raw.len().is_multiple_of(2) {
        return if std::str::from_utf8(raw).is_ok() {
            Err(WslError::ContainsNulByte)
        } else {
            Err(WslError::InvalidUtf16Encoding)
        };
    }

    let mut le_ascii = 0usize;
    let mut be_ascii = 0usize;
    for pair in raw.chunks_exact(2) {
        if pair[1] == 0 && is_ascii_text_byte(pair[0]) {
            le_ascii += 1;
        } else if pair[0] == 0 && is_ascii_text_byte(pair[1]) {
            be_ascii += 1;
        }
    }

    let total_pairs = raw.len() / 2;
    let is_valid_utf8 = std::str::from_utf8(raw).is_ok();
    let looks_like_utf16le = if is_valid_utf8 {
        le_ascii > be_ascii && le_ascii * 2 > total_pairs
    } else {
        le_ascii > be_ascii
    };

    if looks_like_utf16le {
        decode_utf16le_strict(raw)
    } else if is_valid_utf8 {
        Err(WslError::ContainsNulByte)
    } else {
        Err(WslError::InvalidUtf16Encoding)
    }
}

fn trim_horizontal_spaces(line: &str) -> &str {
    line.trim_matches([' ', '\t'])
}

fn is_no_distros_notice(decoded: &str) -> bool {
    decoded
        .lines()
        .map(trim_horizontal_spaces)
        .find(|line| !line.is_empty())
        .is_some_and(|first| first.starts_with(NO_DISTROS_NOTICE_PREFIX))
}

fn is_verbose_header(tokens: &[&str]) -> bool {
    tokens.len() == 3
        && tokens[0].eq_ignore_ascii_case("NAME")
        && tokens[1].eq_ignore_ascii_case("STATE")
        && tokens[2].eq_ignore_ascii_case("VERSION")
}

/// Parses `wsl.exe --list --verbose` output bytes into validated [`WslDistro`] records.
pub fn parse_wsl_list_verbose(raw: &[u8]) -> Result<Vec<WslDistro>, WslError> {
    let decoded = decode_wsl_output(raw)?;
    if is_no_distros_notice(&decoded) {
        return Ok(Vec::new());
    }

    let mut distros = Vec::new();
    let mut seen_header = false;
    let mut seen_default = false;
    let mut seen_names = HashSet::new();

    for (idx, raw_line) in decoded.lines().enumerate() {
        let line_no = idx + 1;
        let line = trim_horizontal_spaces(raw_line);
        if line.is_empty() {
            continue;
        }
        if line.chars().any(|c| c.is_control() && c != '\t') {
            return Err(WslError::ControlCharacter);
        }

        let (is_default, remainder) = if let Some(after_star) = line.strip_prefix('*') {
            if !after_star.starts_with([' ', '\t']) {
                return Err(WslError::MalformedListLine {
                    line: line_no,
                    detail: "default marker '*' must be followed by whitespace".to_owned(),
                });
            }
            if seen_default {
                return Err(WslError::MalformedListLine {
                    line: line_no,
                    detail: "multiple default distributions marked with '*'".to_owned(),
                });
            }
            seen_default = true;
            (true, trim_horizontal_spaces(after_star))
        } else {
            (false, line)
        };

        let tokens: Vec<&str> = remainder
            .split([' ', '\t'])
            .filter(|t| !t.is_empty())
            .collect();

        if !seen_header && !is_default && distros.is_empty() && is_verbose_header(&tokens) {
            seen_header = true;
            continue;
        }
        if tokens.len() != 3 {
            return Err(WslError::MalformedListLine {
                line: line_no,
                detail: format!(
                    "expected 3 columns (NAME STATE VERSION), found {}",
                    tokens.len()
                ),
            });
        }

        let name = tokens[0];
        validate_distro_name(name)?;
        if !seen_names.insert(name.to_ascii_lowercase()) {
            return Err(WslError::MalformedListLine {
                line: line_no,
                detail: format!("duplicate distribution name '{name}'"),
            });
        }

        let state =
            WslDistroState::parse(tokens[1]).ok_or_else(|| WslError::MalformedListLine {
                line: line_no,
                detail: format!("unknown distribution state '{}'", tokens[1]),
            })?;
        let version = WslVersion::parse(tokens[2]).ok_or_else(|| WslError::MalformedListLine {
            line: line_no,
            detail: format!("unsupported WSL version '{}'", tokens[2]),
        })?;

        distros.push(WslDistro {
            name: name.to_owned(),
            state: Some(state),
            version: Some(version),
            is_default,
        });
    }

    Ok(distros)
}

/// Parses `wsl.exe --list --quiet` output bytes into validated [`WslDistro`] records.
pub fn parse_wsl_list_quiet(raw: &[u8]) -> Result<Vec<WslDistro>, WslError> {
    let decoded = decode_wsl_output(raw)?;
    if is_no_distros_notice(&decoded) {
        return Ok(Vec::new());
    }

    let mut distros = Vec::new();
    let mut seen_names = HashSet::new();

    for (idx, raw_line) in decoded.lines().enumerate() {
        let line_no = idx + 1;
        let line = trim_horizontal_spaces(raw_line);
        if line.is_empty() {
            continue;
        }
        validate_distro_name(line)?;
        if !seen_names.insert(line.to_ascii_lowercase()) {
            return Err(WslError::MalformedListLine {
                line: line_no,
                detail: format!("duplicate distribution name '{line}'"),
            });
        }
        distros.push(WslDistro {
            name: line.to_owned(),
            state: None,
            version: None,
            is_default: false,
        });
    }

    Ok(distros)
}

/// Returns only distributions explicitly confirmed as WSL2.
#[must_use]
pub fn filter_wsl2_distros(distros: &[WslDistro]) -> Vec<&WslDistro> {
    distros
        .iter()
        .filter(|d| d.version.is_some_and(WslVersion::is_wsl2))
        .collect()
}

/// Returns the default distribution marked with `*`, if any.
#[must_use]
pub fn default_distro(distros: &[WslDistro]) -> Option<&WslDistro> {
    distros.iter().find(|d| d.is_default)
}

fn validate_raw_path_chars(path: &str) -> Result<(), WslError> {
    if path.is_empty() {
        return Err(WslError::EmptyInput);
    }
    if path.contains('\0') {
        return Err(WslError::ContainsNulByte);
    }
    if path.chars().any(char::is_control) {
        return Err(WslError::ControlCharacter);
    }
    Ok(())
}

fn contains_forbidden_win32_char(segment: &str) -> bool {
    segment
        .chars()
        .any(|c| matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
}

fn normalize_mount_root(mount_root: &str) -> Result<String, WslError> {
    validate_raw_path_chars(mount_root)?;
    if !mount_root.starts_with('/') {
        return Err(WslError::InvalidMountRoot(
            "mount root must be an absolute POSIX path".to_owned(),
        ));
    }
    if mount_root.contains('\\')
        || mount_root.contains(':')
        || contains_forbidden_win32_char(mount_root)
    {
        return Err(WslError::InvalidMountRoot(
            "mount root contains forbidden characters".to_owned(),
        ));
    }
    if mount_root == "/" {
        return Ok("/".to_owned());
    }
    let trimmed = mount_root.trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(WslError::InvalidMountRoot(
            "mount root must not consist solely of repeated slashes".to_owned(),
        ));
    }
    let mut segments = Vec::new();
    for seg in trimmed[1..].split('/') {
        if seg.is_empty() || seg == "." {
            return Err(WslError::InvalidMountRoot(
                "mount root must be normalized without empty or '.' segments".to_owned(),
            ));
        }
        if seg == ".." {
            return Err(WslError::PathTraversal);
        }
        segments.push(seg);
    }
    Ok(format!("/{}", segments.join("/")))
}

fn collect_windows_tail_segments(
    tail: &str,
    err_kind: fn(String) -> WslError,
) -> Result<Vec<&str>, WslError> {
    let mut segments = Vec::new();
    for seg in tail.split(['\\', '/']) {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(WslError::PathTraversal);
        }
        if seg.contains(':') {
            return Err(err_kind(
                "colon in path segment is forbidden (potential ADS)".to_owned(),
            ));
        }
        if contains_forbidden_win32_char(seg) {
            return Err(err_kind(
                "path segment contains forbidden Win32 character (<, >, \", |, ?, *)".to_owned(),
            ));
        }
        segments.push(seg);
    }
    Ok(segments)
}

fn collect_posix_segments(tail: &str) -> Result<Vec<&str>, WslError> {
    let mut segments = Vec::new();
    for seg in tail.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(WslError::PathTraversal);
        }
        if seg.contains(':') {
            return Err(WslError::InvalidWslPath(
                "colon in path segment is forbidden".to_owned(),
            ));
        }
        if contains_forbidden_win32_char(seg) {
            return Err(WslError::InvalidWslPath(
                "path segment contains forbidden Win32 character (<, >, \", |, ?, *)".to_owned(),
            ));
        }
        segments.push(seg);
    }
    Ok(segments)
}

/// Translates an absolute Windows drive path (`C:\Users\dev\repo`) into a WSL mount path
/// (`/mnt/c/Users/dev/repo`) under `mount_root`.
pub fn windows_drive_to_wsl_path(windows_path: &str, mount_root: &str) -> Result<String, WslError> {
    validate_raw_path_chars(windows_path)?;
    let root = normalize_mount_root(mount_root)?;

    if windows_path.starts_with(r"\\") || windows_path.starts_with("//") {
        return Err(WslError::UnsupportedUncPath(windows_path.to_owned()));
    }

    let bytes = windows_path.as_bytes();
    if bytes.len() < 3
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || !matches!(bytes[2], b'\\' | b'/')
    {
        return Err(WslError::InvalidWindowsPath(
            "expected absolute Windows drive path like 'C:\\...'".to_owned(),
        ));
    }

    let drive = bytes[0].to_ascii_lowercase() as char;
    let segments = collect_windows_tail_segments(&windows_path[3..], WslError::InvalidWindowsPath)?;

    let mut out = if root == "/" {
        format!("/{drive}")
    } else {
        format!("{root}/{drive}")
    };
    for seg in segments {
        out.push('/');
        out.push_str(seg);
    }
    Ok(out)
}

/// Translates a WSL mount path (`/mnt/c/Users/dev/repo`) under `mount_root` into a Windows drive
/// path (`C:\Users\dev\repo`).
pub fn wsl_mount_to_windows_path(wsl_path: &str, mount_root: &str) -> Result<String, WslError> {
    validate_raw_path_chars(wsl_path)?;
    let root = normalize_mount_root(mount_root)?;

    if !wsl_path.starts_with('/') {
        return Err(WslError::InvalidWslPath(
            "WSL path must start with '/'".to_owned(),
        ));
    }
    if wsl_path.contains('\\') {
        return Err(WslError::InvalidWslPath(
            "WSL path must not contain backslashes".to_owned(),
        ));
    }

    let after_root = if root == "/" {
        &wsl_path[1..]
    } else {
        let rest = wsl_path.strip_prefix(&root).ok_or_else(|| {
            WslError::InvalidWslPath(format!("WSL path is outside mount root '{root}'"))
        })?;
        rest.strip_prefix('/').ok_or_else(|| {
            WslError::InvalidWslPath(format!("WSL path is outside mount root '{root}'"))
        })?
    };

    let (drive_seg, tail) = match after_root.split_once('/') {
        Some((drive_seg, tail)) => (drive_seg, tail),
        None => (after_root, ""),
    };
    if drive_seg.len() != 1 || !drive_seg.as_bytes()[0].is_ascii_alphabetic() {
        return Err(WslError::InvalidWslPath(format!(
            "invalid Windows drive segment '{drive_seg}' under mount root '{root}'"
        )));
    }
    let drive = drive_seg.as_bytes()[0].to_ascii_uppercase() as char;
    let segments = collect_posix_segments(tail)?;

    if segments.is_empty() {
        Ok(format!("{drive}:\\"))
    } else {
        Ok(format!("{drive}:\\{}", segments.join("\\")))
    }
}

/// Parses a Windows WSL UNC path (`\\wsl$\<distro>\...` or `\\wsl.localhost\<distro>\...`) into
/// `(distro, linux_path)`. Rejects all non-WSL UNC paths fail-closed.
pub fn windows_unc_to_wsl_path(unc_path: &str) -> Result<WslUncPath, WslError> {
    validate_raw_path_chars(unc_path)?;
    let Some(rest) = unc_path.strip_prefix(r"\\") else {
        return Err(WslError::UnsupportedUncPath(unc_path.to_owned()));
    };
    // Windows returns verbatim UNC paths after resolving a link.
    let rest = match rest.get(..6) {
        Some(prefix) if prefix.eq_ignore_ascii_case(r"?\UNC\") => &rest[6..],
        _ => rest,
    };
    let Some((host, after_host)) = rest.split_once('\\') else {
        return Err(WslError::UnsupportedUncPath(unc_path.to_owned()));
    };
    if !host.eq_ignore_ascii_case("wsl$") && !host.eq_ignore_ascii_case("wsl.localhost") {
        return Err(WslError::UnsupportedUncPath(unc_path.to_owned()));
    }

    let (distro, tail) = match after_host.split_once('\\') {
        Some((distro, tail)) => (distro, tail),
        None => (after_host, ""),
    };
    validate_distro_name(distro)?;
    let segments = collect_windows_tail_segments(tail, WslError::InvalidWindowsPath)?;
    let linux_path = if segments.is_empty() {
        "/".to_owned()
    } else {
        format!("/{}", segments.join("/"))
    };

    Ok(WslUncPath {
        distro: distro.to_owned(),
        linux_path,
    })
}

/// Formats a WSL `(distro, linux_path)` pair as a Windows WSL UNC path.
pub fn wsl_path_to_windows_unc(
    distro: &str,
    linux_path: &str,
    prefix: WslUncPrefix,
) -> Result<String, WslError> {
    validate_distro_name(distro)?;
    validate_raw_path_chars(linux_path)?;
    if !linux_path.starts_with('/') {
        return Err(WslError::InvalidWslPath(
            "WSL path must start with '/'".to_owned(),
        ));
    }
    if linux_path.contains('\\') {
        return Err(WslError::InvalidWslPath(
            "WSL path must not contain backslashes".to_owned(),
        ));
    }
    let segments = collect_posix_segments(&linux_path[1..])?;
    if segments.is_empty() {
        Ok(format!(r"\\{}\{}\", prefix.host(), distro))
    } else {
        Ok(format!(
            r"\\{}\{}\{}",
            prefix.host(),
            distro,
            segments.join(r"\")
        ))
    }
}

/// Normalizes either a Windows drive path or a Windows WSL UNC path into a WSL representation.
pub fn normalize_windows_to_wsl(
    windows_path: &str,
    mount_root: &str,
) -> Result<WindowsToWslResult, WslError> {
    validate_raw_path_chars(windows_path)?;
    if windows_path.starts_with(r"\\") {
        Ok(WindowsToWslResult::DistroPath(windows_unc_to_wsl_path(
            windows_path,
        )?))
    } else {
        Ok(WindowsToWslResult::MountPath(windows_drive_to_wsl_path(
            windows_path,
            mount_root,
        )?))
    }
}

/// Interprets `wsl.exe --list --verbose` output alongside its exit status.
///
/// Windows 11 / Store WSL prints the "no installed distributions" notice to stdout and exits
/// non-zero (`0xFFFFFFFF`); that notice maps cleanly to `Ok(Vec::new())` while all other
/// non-zero exits fail closed.
pub fn parse_wsl_probe_result(
    stdout: &[u8],
    success: bool,
    status_desc: &str,
) -> Result<Vec<WslDistro>, WslError> {
    if !success {
        if decode_wsl_output(stdout).is_ok_and(|decoded| is_no_distros_notice(&decoded)) {
            return Ok(Vec::new());
        }
        return Err(WslError::ProbeFailed(format!(
            "wsl.exe exited with status {status_desc}"
        )));
    }
    parse_wsl_list_verbose(stdout)
}

#[cfg(windows)]
fn windows_system_dir() -> PathBuf {
    use std::os::windows::ffi::OsStringExt;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
    }

    let mut buffer = vec![0u16; 260];
    loop {
        // SAFETY: `buffer` is writable for `buffer.len()` UTF-16 code units.
        let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
        if len == 0 {
            return PathBuf::from(r"C:\Windows\System32");
        }
        if len < buffer.len() {
            return PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len]));
        }
        buffer.resize(len + 1, 0);
    }
}

/// Executes `System32\wsl.exe --list --verbose` on Windows with console suppression,
/// kill-on-close process-tree ownership, spawn-guard locking, bounded stdout capture, and a
/// timeout clamped to `<= 3s`.
#[cfg(windows)]
pub async fn probe_wsl_distros(timeout: Duration) -> Result<Vec<WslDistro>, WslError> {
    use std::process::Stdio;

    use goat2_engine_api::spawn_guard::{NoConsoleWindow as _, ProcessTree, spawn_locked};
    use tokio::io::AsyncReadExt as _;

    const REAP_TIMEOUT: Duration = Duration::from_millis(250);

    let effective_timeout = effective_probe_timeout(timeout);
    let wsl_exe = resolve_wsl_exe_for(&windows_system_dir());

    let mut cmd = tokio::process::Command::new(wsl_exe);
    cmd.args(["--list", "--verbose"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    cmd.no_console_window();

    let (mut child, tree) = ProcessTree::spawn(&mut cmd, |c| spawn_locked(|| c.spawn()))
        .map_err(|err| WslError::ProbeFailed(format!("failed to spawn wsl.exe: {err}")))?;

    let Some(stdout) = child.stdout.take() else {
        tree.kill(&mut child);
        let _ = tokio::time::timeout(REAP_TIMEOUT, child.wait()).await;
        return Err(WslError::ProbeFailed(
            "wsl.exe stdout pipe unavailable".to_owned(),
        ));
    };

    let read_and_wait = async {
        let mut buf = Vec::new();
        let mut reader = stdout.take((MAX_WSL_PROBE_OUTPUT_BYTES + 1) as u64);
        reader.read_to_end(&mut buf).await.map_err(|err| {
            WslError::ProbeFailed(format!("failed reading wsl.exe stdout: {err}"))
        })?;
        if buf.len() > MAX_WSL_PROBE_OUTPUT_BYTES {
            return Err(WslError::ProbeFailed(format!(
                "wsl.exe stdout exceeded {MAX_WSL_PROBE_OUTPUT_BYTES} byte cap"
            )));
        }
        let status = child
            .wait()
            .await
            .map_err(|err| WslError::ProbeFailed(format!("failed waiting for wsl.exe: {err}")))?;
        Ok((buf, status))
    };

    match tokio::time::timeout(effective_timeout, read_and_wait).await {
        Ok(Ok((buf, status))) => {
            tree.close();
            parse_wsl_probe_result(&buf, status.success(), &status.to_string())
        }
        Ok(Err(err)) => {
            tree.kill(&mut child);
            let _ = tokio::time::timeout(REAP_TIMEOUT, child.wait()).await;
            Err(err)
        }
        Err(_) => {
            tree.kill(&mut child);
            let _ = tokio::time::timeout(REAP_TIMEOUT, child.wait()).await;
            Err(WslError::ProbeTimeout {
                timeout_ms: u64::try_from(effective_timeout.as_millis()).unwrap_or(u64::MAX),
            })
        }
    }
}

/// How long one answer of the active probe is reused.
const ACTIVE_PROBE_TTL: Duration = Duration::from_secs(30);

/// The distributions with their state, from `wsl.exe` (which may start the WSL service). Only for a
/// refresh the person asked for: everything else reads [`discover_wsl_distros_passive`]. Callers at
/// the same time share one run, and its answer is kept for 30 s. Empty off Windows.
pub async fn refresh_wsl_distros(timeout: Duration) -> Result<Vec<WslDistro>, WslError> {
    static CACHE: tokio::sync::Mutex<ProbeCache> = tokio::sync::Mutex::const_new(None);
    #[cfg(windows)]
    let probe = || probe_wsl_distros(timeout);
    #[cfg(not(windows))]
    let probe = || {
        let _ = timeout;
        std::future::ready(Ok(Vec::new()))
    };
    cached_probe(&CACHE, probe).await
}

type ProbeCache = Option<(std::time::Instant, Vec<WslDistro>)>;

/// The lock is held through the probe, so a second caller waits for the first one's answer.
async fn cached_probe<F>(
    cache: &tokio::sync::Mutex<ProbeCache>,
    probe: impl FnOnce() -> F,
) -> Result<Vec<WslDistro>, WslError>
where
    F: Future<Output = Result<Vec<WslDistro>, WslError>>,
{
    let mut cache = cache.lock().await;
    if let Some((at, distros)) = cache.as_ref()
        && at.elapsed() < ACTIVE_PROBE_TTL
    {
        return Ok(distros.clone());
    }
    let distros = probe().await?;
    *cache = Some((std::time::Instant::now(), distros.clone()));
    Ok(distros)
}

#[cfg(test)]
#[path = "wsl_tests.rs"]
mod tests;
