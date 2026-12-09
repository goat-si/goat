//! Where the fleet updater learns each runtime's latest published version, and why it could not.
//!
//! - npm CLIs (codex, claude, opencode, pi): the registry's `<package>/latest` document.
//! - OpenCodex: the `latest.json` its GitHub release publishes, the feed `ocx` itself reads.
//!   (The probe used to run `ocx update --check --json`; ocx accepts `--check` only with
//!   `--desktop`, so it exited 64 and every OpenCodex row read "Could not check".)
//! - Antigravity (`agy`): Google's CLI manifest per platform, as GOAT 1 reads it
//!   (apps/server/src/provider/antigravityCliRelease.ts:16 and :99 @ origin/dev).
//! - Cursor (`agent`): the release its installer script (https://cursor.com/install) downloads, the
//!   same one `agent update` installs (#4749).

/// Why a runtime row has no latest version; the wire `reason` the Update dialog words plainly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LatestVersionMiss {
    /// The runtime publishes no feed GOAT can read.
    NoFeed,
    /// The feed exists but did not answer with a usable version.
    FeedUnreachable,
    /// The feed is per platform and the machine's platform is unknown.
    PlatformUnknown,
}

impl LatestVersionMiss {
    #[must_use]
    pub fn reason(self) -> &'static str {
        match self {
            Self::NoFeed => "latest_version_no_feed",
            Self::FeedUnreachable => "latest_version_feed_unreachable",
            Self::PlatformUnknown => "latest_version_platform_unknown",
        }
    }
}

pub const DEFAULT_OPENCODEX_LATEST_URL: &str =
    "https://github.com/lidge-jun/opencodex/releases/latest/download/latest.json";
pub const DEFAULT_AGY_MANIFEST_BASE_URL: &str =
    "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests";
pub const DEFAULT_CURSOR_INSTALL_URL: &str = "https://cursor.com/install";

/// The feed a runtime's latest version comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LatestVersionSource {
    Npm(&'static str),
    OpenCodexRelease,
    AgyManifest,
    CursorInstaller,
    None,
}

#[must_use]
pub fn latest_version_source(runtime: &str) -> LatestVersionSource {
    match runtime {
        "codex" => LatestVersionSource::Npm("@openai/codex"),
        "claude" => LatestVersionSource::Npm("@anthropic-ai/claude-code"),
        "opencode" => LatestVersionSource::Npm("opencode-ai"),
        "pi" => LatestVersionSource::Npm("@earendil-works/pi-coding-agent"),
        "opencodex" => LatestVersionSource::OpenCodexRelease,
        "agy" => LatestVersionSource::AgyManifest,
        "cursor" => LatestVersionSource::CursorInstaller,
        _ => LatestVersionSource::None,
    }
}

/// A machine's operating system and CPU, as far as per-platform feeds care.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RuntimePlatform {
    pub os: &'static str,
    pub arch: &'static str,
    pub musl: bool,
}

/// Reads `uname -s` / `uname -m` output (and whether a musl libc is present).
#[must_use]
pub fn platform_from_uname(system: &str, machine: &str, musl: bool) -> Option<RuntimePlatform> {
    let os = match system.trim().to_ascii_lowercase().as_str() {
        "darwin" => "darwin",
        "linux" => "linux",
        s if s.starts_with("mingw") || s.starts_with("msys") || s.starts_with("cygwin") => {
            "windows"
        }
        _ => return None,
    };
    let arch = match machine.trim().to_ascii_lowercase().as_str() {
        "x86_64" | "amd64" => "x64",
        "arm64" | "aarch64" => "arm64",
        _ => return None,
    };
    Some(RuntimePlatform {
        os,
        arch,
        musl: os == "linux" && musl,
    })
}

/// This machine's platform.
#[must_use]
pub fn local_platform() -> Option<RuntimePlatform> {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        "linux" => "linux",
        "windows" => "windows",
        _ => return None,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => return None,
    };
    let musl = os == "linux"
        && ["/lib/libc.musl-x86_64.so.1", "/lib/libc.musl-aarch64.so.1"]
            .iter()
            .any(|path| std::path::Path::new(path).exists());
    Some(RuntimePlatform { os, arch, musl })
}

/// The manifest name Google's CLI updater serves for a platform (`darwin_arm64`, `linux_amd64_musl`).
#[must_use]
pub fn agy_manifest_target(platform: RuntimePlatform) -> String {
    let arch = if platform.arch == "x64" {
        "amd64"
    } else {
        platform.arch
    };
    let musl = if platform.musl { "_musl" } else { "" };
    format!("{}_{arch}{musl}", platform.os)
}

fn plain_release_version(raw: Option<&str>) -> Option<String> {
    let version = raw?.trim();
    let version = version.strip_prefix('v').unwrap_or(version);
    let mut parts = version.split('.');
    let ok = (0..3).all(|_| {
        parts
            .next()
            .is_some_and(|p| !p.is_empty() && p.len() <= 9 && p.bytes().all(|b| b.is_ascii_digit()))
    }) && parts.next().is_none();
    ok.then(|| version.to_owned())
}

/// The release Cursor's installer script downloads (`downloads.cursor.com/lab/<version>/...`,
/// a version such as `2026.12.04-3564be9`); None unless every mention names the same one.
#[must_use]
pub fn parse_cursor_install_script(body: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(body).ok()?;
    let marker = "downloads.cursor.com/lab/";
    let mut found: Option<&str> = None;
    for (at, _) in text.match_indices(marker) {
        let version = text[at + marker.len()..].split('/').next()?;
        let (date, build) = version.split_once('-')?;
        let date_ok = date.split('.').count() == 3
            && date
                .split('.')
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
        let build_ok =
            (6..=40).contains(&build.len()) && build.bytes().all(|b| b.is_ascii_hexdigit());
        if !date_ok || !build_ok || found.is_some_and(|f| f != version) {
            return None;
        }
        found = Some(version);
    }
    found.map(str::to_owned)
}

/// The version in OpenCodex's release `latest.json`; previews never count as an update.
#[must_use]
pub fn parse_opencodex_latest(body: &[u8]) -> Option<String> {
    let json: serde_json::Value = serde_json::from_slice(body).ok()?;
    plain_release_version(json.get("version").and_then(serde_json::Value::as_str))
}

/// The version in one of Google's Antigravity CLI manifests. Like GOAT 1's decoder
/// (antigravityCliRelease.ts:19-23), a manifest without an https download URL on Google's storage
/// and a 128-hex SHA-512 is not a release.
#[must_use]
pub fn parse_agy_manifest(body: &[u8]) -> Option<String> {
    let json: serde_json::Value = serde_json::from_slice(body).ok()?;
    let url = json.get("url").and_then(serde_json::Value::as_str)?;
    let sha512 = json.get("sha512").and_then(serde_json::Value::as_str)?;
    if !url.starts_with("https://storage.googleapis.com/antigravity-public/antigravity-cli/")
        || sha512.len() != 128
        || !sha512.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    plain_release_version(json.get("version").and_then(serde_json::Value::as_str))
}

/// Reads the `PLATFORM\t<uname -s>\t<uname -m>\t<musl 0|1>` line of the remote runtime probe.
#[must_use]
pub fn parse_remote_platform(stdout: &str) -> Option<RuntimePlatform> {
    stdout.lines().find_map(|line| {
        let mut fields = line.strip_prefix("PLATFORM\t")?.split('\t');
        let system = fields.next()?;
        let machine = fields.next()?;
        let musl = fields.next().is_some_and(|f| f.trim() == "1");
        platform_from_uname(system, machine, musl)
    })
}

/// Shell lines the remote probe appends to report the machine's platform.
pub const REMOTE_PLATFORM_PROBE: &str = "musl=0\n\
if [ -e /lib/libc.musl-x86_64.so.1 ] || [ -e /lib/libc.musl-aarch64.so.1 ]; then musl=1; fi\n\
printf 'PLATFORM\\t%s\\t%s\\t%s\\n' \"$(uname -s 2>/dev/null)\" \"$(uname -m 2>/dev/null)\" \"$musl\"";

/// A version GOAT can order: its numeric release parts (`1`, `1.5`, `2.100.14`, `2026.12.05`) and
/// its prerelease identifiers (`-preview.3`, `rc1`); build metadata (`+...`) is ignored.
struct Ordered<'a> {
    release: Vec<u64>,
    prerelease: Vec<&'a str>,
}

fn ordered(raw: &str) -> Option<Ordered<'_>> {
    let raw = raw.trim();
    let raw = raw
        .strip_prefix('v')
        .or_else(|| raw.strip_prefix('V'))
        .unwrap_or(raw);
    let raw = raw.split_once('+').map_or(raw, |(version, _)| version);
    let end = raw
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(raw.len());
    let (core, rest) = raw.split_at(end);
    let release = core
        .split('.')
        .map(|part| {
            (!part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
                .then(|| part.parse::<u64>().ok())
                .flatten()
        })
        .collect::<Option<Vec<u64>>>()?;
    let rest = rest.strip_prefix('-').unwrap_or(rest);
    let prerelease: Vec<&str> = if rest.is_empty() {
        Vec::new()
    } else {
        rest.split('.').collect()
    };
    let plain =
        |id: &&str| !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    prerelease.iter().all(plain).then_some(Ordered {
        release,
        prerelease,
    })
}

/// semver's order of prerelease identifiers: numbers numerically and before words, words in
/// ASCII order, and a shorter list first when one is the start of the other.
fn prerelease_order(a: &[&str], b: &[&str]) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    for (x, y) in a.iter().zip(b) {
        let order = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(x), Ok(y)) => x.cmp(&y),
            (Ok(_), Err(_)) => Ordering::Less,
            (Err(_), Ok(_)) => Ordering::Greater,
            (Err(_), Err(_)) => x.cmp(y),
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    a.len().cmp(&b.len())
}

/// How version `a` orders against `b`, or None when either is not a version GOAT can order
/// (#4769: an update is only offered, and only counted as done, when the order is known).
/// Release parts compare numerically with missing parts as 0; a prerelease of a release comes
/// before it.
#[must_use]
pub fn compare_versions(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    use std::cmp::Ordering;
    let (a, b) = (ordered(a)?, ordered(b)?);
    let parts = a.release.len().max(b.release.len());
    let part = |v: &Ordered<'_>, i: usize| v.release.get(i).copied().unwrap_or(0);
    let release = (0..parts)
        .map(|i| part(&a, i).cmp(&part(&b, i)))
        .find(|o| *o != Ordering::Equal)
        .unwrap_or(Ordering::Equal);
    Some(match release {
        Ordering::Equal => match (a.prerelease.is_empty(), b.prerelease.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => prerelease_order(&a.prerelease, &b.prerelease),
        },
        other => other,
    })
}

/// Whether `latest` is newer than the installed `current` runtime version. A machine ahead of
/// the feed (a preview such as `2.101.0-preview.3` against stable `2.100.14`, or `10` against
/// `9`) is never moved back. An installed version GOAT cannot read counts as unknown (offered);
/// a latest version it cannot order against a readable installed one is never offered (#4769).
#[must_use]
pub fn runtime_update_available(current: Option<&str>, latest: Option<&str>) -> bool {
    let Some(latest) = latest.map(str::trim).filter(|v| !v.is_empty()) else {
        return false;
    };
    let Some(current) = current.map(str::trim).filter(|v| !v.is_empty()) else {
        return true;
    };
    if ordered(current).is_none() {
        return ordered(latest).is_some();
    }
    compare_versions(latest, current) == Some(std::cmp::Ordering::Greater)
}

#[cfg(test)]
#[path = "fleet_latest_tests.rs"]
mod tests;

#[cfg(test)]
mod order_tests {
    use super::compare_versions;
    use std::cmp::Ordering::{Equal, Greater, Less};

    #[test]
    fn versions_order_numerically_and_by_semver_prerelease() {
        assert_eq!(compare_versions("10", "9"), Some(Greater));
        assert_eq!(compare_versions("2026.12.05", "2026.11.30"), Some(Greater));
        assert_eq!(compare_versions("v1.2", "1.2.0+build.7"), Some(Equal));
        assert_eq!(
            compare_versions("2.1.0-beta.2", "2.1.0-beta.11"),
            Some(Less)
        );
        assert_eq!(compare_versions("1.0.0-alpha", "1.0.0-alpha.1"), Some(Less));
        assert_eq!(compare_versions("1.0.0-1", "1.0.0-rc"), Some(Less));
        assert_eq!(compare_versions("1.0.0-rc", "1.0.0"), Some(Less));
        assert_eq!(compare_versions("nightly", "1.0.0"), None);
        assert_eq!(compare_versions("1..2", "1.2"), None);
    }
}
