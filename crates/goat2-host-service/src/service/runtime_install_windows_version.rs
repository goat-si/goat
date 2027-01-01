//! A native Windows CLI's `--version`, read as the POSIX probe and `version_command` read it.

use std::ffi::OsStr;
use std::path::Path;

use super::super::runtime_install::NoVersion;
use super::{Instant, extension_of, read_output};

/// Lines of `--version` stdout the probe keeps, as the POSIX probe's `head -n 5` (#4796).
const VERSION_LINES: usize = 5;

/// The POSIX probe's transform of a `--version` stdout (`head -n 5 | tr '\t\r\n' '   '`, then the
/// record's trim): the first [VERSION_LINES] lines, blank ones counted, on one line, with ANSI
/// escape codes stripped.
pub(super) fn version_lines(out: &str) -> String {
    let clean = super::super::runtime_install::strip_ansi(out);
    clean
        .split('\n')
        .take(VERSION_LINES)
        .collect::<Vec<_>>()
        .join(" ")
        .replace(['\t', '\r'], " ")
        .trim()
        .to_owned()
}

/// Stdout of `<exe> --version` (an exe or com only) when it exits 0.
pub(super) async fn native_output(command: &Path, path: &OsStr, by: Instant) -> Option<String> {
    if !matches!(extension_of(command).as_str(), "exe" | "com") {
        return None;
    }
    read_output(command, &[OsStr::new("--version")], path, by).await
}

/// The [version_lines] of `<exe> --version`, and why there are none.
pub(super) async fn native_version_probe(
    command: &Path,
    path: &OsStr,
    by: Instant,
) -> (String, NoVersion) {
    let version = native_output(command, path, by).await;
    let why = match version.as_deref().map(version_lines) {
        Some(version) if !version.is_empty() => return (version, NoVersion::Unsaid),
        Some(_) => NoVersion::Empty,
        None if Instant::now() >= by => NoVersion::Late,
        None => NoVersion::Unsaid,
    };
    (String::new(), why)
}
