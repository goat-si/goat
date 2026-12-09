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

/// `x.y.z` and whether a prerelease suffix (`-preview.3`, `-beta`) follows it.
fn release_triple(raw: &str) -> Option<([u64; 3], bool)> {
    let raw = raw.trim();
    let raw = raw.strip_prefix('v').unwrap_or(raw);
    let end = raw
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(raw.len());
    let (core, rest) = raw.split_at(end);
    let mut parts = core.split('.');
    let mut triple = [0u64; 3];
    for slot in &mut triple {
        *slot = parts.next()?.parse().ok()?;
    }
    if parts.next().is_some() {
        return None;
    }
    Some((triple, !rest.is_empty()))
}

/// Whether `latest` is newer than the installed `current` runtime version. A machine ahead of
/// the feed (a preview such as `2.101.0-preview.3` against stable `2.100.14`) is never moved
/// back; a prerelease of the same `x.y.z` counts as older than that release. Versions that are
/// not `x.y.z` fall back to "differs".
#[must_use]
pub fn runtime_update_available(current: Option<&str>, latest: Option<&str>) -> bool {
    let Some(latest) = latest.map(str::trim).filter(|v| !v.is_empty()) else {
        return false;
    };
    let Some(current) = current.map(str::trim).filter(|v| !v.is_empty()) else {
        return true;
    };
    match (release_triple(current), release_triple(latest)) {
        (Some((cur, cur_pre)), Some((new, new_pre))) => {
            new > cur || (new == cur && cur_pre && !new_pre)
        }
        _ => {
            current.strip_prefix('v').unwrap_or(current)
                != latest.strip_prefix('v').unwrap_or(latest)
        }
    }
}

#[cfg(test)]
#[path = "fleet_latest_tests.rs"]
mod tests;
