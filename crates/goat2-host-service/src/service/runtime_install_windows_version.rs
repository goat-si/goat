//! A native Windows CLI's `--version`, read as the POSIX probe and `version_command` read it.

use std::ffi::OsStr;
use std::path::Path;

use super::{extension_of, read_output};

/// Lines of `--version` stdout the probe keeps, as the POSIX probe's `head -n 5` (#4796).
const VERSION_LINES: usize = 5;

/// The POSIX probe's transform of a `--version` stdout (`head -n 5 | tr '\t\r\n' '   '`, then the
/// record's trim): the first [VERSION_LINES] lines, blank ones counted, on one line.
pub(super) fn version_lines(out: &str) -> String {
    out.split('\n')
        .take(VERSION_LINES)
        .collect::<Vec<_>>()
        .join(" ")
        .replace(['\t', '\r'], " ")
        .trim()
        .to_owned()
}

/// Stdout of `<exe> --version` (an exe or com only) when it exits 0.
pub(super) async fn native_output(command: &Path, path: &OsStr) -> Option<String> {
    if !matches!(extension_of(command).as_str(), "exe" | "com") {
        return None;
    }
    read_output(command, &[OsStr::new("--version")], path).await
}

/// [version_lines] of `<exe> --version` (an exe or com only), else empty: the probe's version text.
pub async fn native_version(command: &Path, path: &OsStr) -> String {
    native_output(command, path)
        .await
        .map(|out| version_lines(&out))
        .unwrap_or_default()
}
