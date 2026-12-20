//! Where a GOAT 2 host finds its releases: the default per build channel, the host feed, and the
//! version documents under a release base. Shared by `goat2 update` (download), `goat2 update
//! check` and the fleet updater, so all three resolve a release the same way.
//!
//! The release workflow (scripts/release/publish-release.ts `requiredAssetNames` and
//! `repositorySyncTargets`) attaches `latest` (the tag), `host-<feed>.json` and the archives to
//! each GitHub release of goat-si/goat2-releases, and syncs `feeds/host-<feed>.json` (and, for
//! stable, `latest`) into that repository's main branch. GitHub's `releases/latest` skips
//! prereleases, so a nightly build follows the synced nightly host feed; a stable build follows
//! `releases/latest/download/`. GOAT 1 followed its releases repository the same way: the desktop
//! updater reads goat-si/goat-releases (v1 scripts/build-desktop-artifact.ts:149) and the server
//! installer finds a release there by channel, plain releases through `releases/latest` and
//! nightlies by listing the repository's releases (v1 scripts/install.sh:196-228).

use url::Url;

/// Overrides the release source of every update path (a base folder, or a host feed ending in
/// `.json`).
pub const RELEASE_BASE_ENV: &str = "GOAT2_RELEASE_BASE_URL";
/// A stable build's default release base: `latest` there names the newest stable tag.
pub const DEFAULT_STABLE_RELEASE_BASE: &str =
    "https://github.com/goat-si/goat2-releases/releases/latest/download/";
/// A nightly build's default release source: the host feed the release workflow syncs.
pub const DEFAULT_NIGHTLY_HOST_FEED: &str =
    "https://raw.githubusercontent.com/goat-si/goat2-releases/main/feeds/host-nightly.json";
/// Version documents under a release base, in the order they are tried: `latest` (the tag, one
/// line), then the JSON manifests older mirrors serve.
pub const VERSION_DOCUMENTS: [&str; 3] = ["latest", "manifest.json", "latest.json"];
/// A host feed is a few KiB; anything larger is not one.
pub const MAX_HOST_FEED_BYTES: u64 = 1024 * 1024;

/// A release train.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Stable,
    Nightly,
}

/// The train a build belongs to, from its version (the release tag the release workflow builds
/// with, `GOAT2_BUILD_VERSION=goat2-v<semver>`; publish-release.ts STABLE_VERSION_PATTERN and
/// NIGHTLY_VERSION_PATTERN). None for any other build (local and dev builds).
pub fn channel_of(build_version: &str) -> Option<Channel> {
    let semver = build_version.strip_prefix("goat2-v")?;
    let (core, pre) = match semver.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (semver, None),
    };
    let number = |part: &str| {
        !part.is_empty()
            && part.bytes().all(|b| b.is_ascii_digit())
            && (part == "0" || !part.starts_with('0'))
    };
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3 || !parts.iter().all(|part| number(part)) {
        return None;
    }
    match pre {
        None => Some(Channel::Stable),
        Some(pre) => {
            let rest: Vec<&str> = pre.strip_prefix("nightly.")?.split('.').collect();
            let ok = match rest.as_slice() {
                [n] => number(n),
                [date, n] => {
                    date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) && number(n)
                }
                _ => false,
            };
            ok.then_some(Channel::Nightly)
        }
    }
}

/// The release source a build follows when nothing overrides it.
pub fn default_release_base(build_version: &str) -> Option<&'static str> {
    match channel_of(build_version)? {
        Channel::Stable => Some(DEFAULT_STABLE_RELEASE_BASE),
        Channel::Nightly => Some(DEFAULT_NIGHTLY_HOST_FEED),
    }
}

/// The release source to use: an explicit one (`--base-url`), else [RELEASE_BASE_ENV], else the
/// build's default. Blank values count as unset.
pub fn release_base(
    explicit: Option<&str>,
    env: Option<String>,
    build_version: &str,
) -> Option<String> {
    explicit
        .map(str::to_owned)
        .filter(|value| !value.trim().is_empty())
        .or_else(|| env.filter(|value| !value.trim().is_empty()))
        .or_else(|| default_release_base(build_version).map(str::to_owned))
}

/// The order of a release tag: `goat2-v<x.y.z>` after every `goat2-v<x.y.z>-nightly.[date.]n`,
/// nightlies by date then number. None for any other version (dev builds).
fn release_order(tag: &str) -> Option<(u64, u64, u64, bool, u64, u64)> {
    channel_of(tag)?;
    let semver = tag.strip_prefix("goat2-v")?;
    let (core, pre) = match semver.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (semver, None),
    };
    let mut parts = core.split('.').map(|part| part.parse::<u64>().ok());
    let (major, minor, patch) = (parts.next()??, parts.next()??, parts.next()??);
    let (date, number) = match pre.and_then(|pre| pre.strip_prefix("nightly.")) {
        None => (0, 0),
        Some(rest) => match rest.split_once('.') {
            Some((date, n)) => (date.parse().ok()?, n.parse().ok()?),
            None => (0, rest.parse().ok()?),
        },
    };
    Some((major, minor, patch, pre.is_none(), date, number))
}

/// An automatic replacement (or the desktop's Restart Host action) may reinstall exactly
/// this build or advance within its train. Commit hashes and unknown tags cannot be ordered.
pub fn can_replace_running_host(current: &str, target: &str) -> bool {
    if current.is_empty() || target.is_empty() {
        return false;
    }
    current == target
        || (channel_of(current) == channel_of(target)
            && release_order(current)
                .zip(release_order(target))
                .is_some_and(|(old, next)| next > old))
}

/// A `latest` release older than the running build is refused: an unsigned feed or `latest`
/// pointer could otherwise replay an older signed release. Versions that are not release tags are
/// not compared. The fleet updater's offer filter uses it; an update itself goes through
/// [check_update_target].
pub fn refuse_rollback(resolved: &str, current: &str) -> Result<(), String> {
    match (release_order(resolved), release_order(current)) {
        (Some(new), Some(now)) if new < now => Err(format!(
            "the release source names {resolved}, older than this build ({current}); pass --version {resolved} to install it on purpose"
        )),
        _ => Ok(()),
    }
}

/// What an operator allowed beyond a same-channel release that is not older than the running build
/// (`goat2-host update --allow-downgrade` / `--allow-channel-switch`). Automatic and fleet updates
/// never pass either.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TargetPolicy {
    pub allow_downgrade: bool,
    pub allow_channel_switch: bool,
}

/// The policy every update applies to the release it is about to install, whether it came from
/// `latest`, a feed or an explicit `--version` (issue #4762): a release build installs only a release
/// tag (anything else is refused), only of its own channel (unless [TargetPolicy::allow_channel_switch])
/// and never an older one (unless [TargetPolicy::allow_downgrade]). Stable and nightly share one signing
/// key, so the signature alone cannot keep a stable host off a nightly. Local and dev builds (no
/// channel) are not limited.
pub fn check_update_target(
    resolved: &str,
    current: &str,
    policy: TargetPolicy,
) -> Result<(), String> {
    let Some(current_channel) = channel_of(current) else {
        return Ok(());
    };
    let Some(target_channel) = channel_of(resolved) else {
        return Err(format!(
            "{resolved} is not a GOAT 2 release tag; this build ({current}) installs release tags only"
        ));
    };
    if target_channel != current_channel && !policy.allow_channel_switch {
        return Err(format!(
            "{resolved} is a {} release and this build ({current}) follows {}; pass --allow-channel-switch to change channel on purpose",
            target_channel.name(),
            current_channel.name()
        ));
    }
    if !policy.allow_downgrade && release_order(resolved) < release_order(current) {
        return Err(format!(
            "{resolved} is older than this build ({current}); pass --allow-downgrade to install it on purpose"
        ));
    }
    Ok(())
}

impl Channel {
    /// The name a host feed's `channel` field uses (release-types.ts ReleaseChannel).
    pub fn name(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Nightly => "nightly",
        }
    }
}

/// [release_base] with this process's environment and build version.
pub fn release_base_here(explicit: Option<&str>) -> Option<String> {
    release_base(
        explicit,
        std::env::var(RELEASE_BASE_ENV).ok(),
        &goat2_host_kit::build_info::version(),
    )
}

/// A release source that is a host feed (`host-<feed>.json`) rather than a base folder.
pub fn is_host_feed(url: &Url) -> bool {
    url.path().ends_with(".json")
}

/// This machine's key in a host feed's `archives` (release-types.ts `hostFeedPlatformKey`), and
/// the archive file the release publishes for it.
pub fn host_platform() -> Option<(String, String)> {
    let os = match std::env::consts::OS {
        "linux" => "linux",
        "macos" => "darwin",
        "windows" => "windows",
        _ => return None,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => return None,
    };
    let extension = if os == "windows" { "zip" } else { "tar.gz" };
    Some((
        format!("{os}-{arch}"),
        format!("goat2-host-{os}-{arch}.{extension}"),
    ))
}

/// One release as a host feed names it (release-types.ts `HostReleaseFeed`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostFeedRelease {
    /// The release tag: the version the release's goat2-host reports.
    pub tag: String,
    /// `SHA256SUMS` of the release (its signature is this URL with `.sig`).
    pub sums_url: Url,
    /// The archive for the requested platform, when one was asked for: its file name and URL.
    pub archive: Option<(String, Url)>,
    /// Monotonic feed serial when the feed carries a positive integer `serial`. Absent on older feeds.
    pub serial: Option<u64>,
    /// The feed's `channel` (`stable` or `nightly`) when it names one.
    pub channel: Option<String>,
}

/// Parse a host feed fetched from `origin`. With `platform` (`(key, archive file name)`,
/// [host_platform]) the feed must carry that archive under that file name. Every URL must pass
/// [super::validate_release_base_url] and [target_allowed] from `origin`: a remote feed cannot send
/// the host to a service on its own loopback.
pub fn parse_host_feed(
    body: &[u8],
    origin: &Url,
    platform: Option<(&str, &str)>,
) -> Result<HostFeedRelease, String> {
    let (feed, tag) = feed_and_tag(body)?;
    let url = |value: Option<&serde_json::Value>, what: &str| -> Result<Url, String> {
        let raw = value
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| format!("release feed has no {what}"))?;
        let url = super::validate_release_base_url(raw)
            .map_err(|e| format!("release feed {what}: {e}"))?;
        if !target_allowed(origin, &url) {
            return Err(format!(
                "release feed {what} must be https on another host than this machine"
            ));
        }
        Ok(url)
    };
    let sums_url = url(feed.get("sha256sumsUrl"), "sha256sumsUrl")?;
    let archive = match platform {
        None => None,
        Some((key, file_name)) => {
            let entry = feed
                .get("archives")
                .and_then(|archives| archives.get(key))
                .ok_or_else(|| format!("release {tag} has no server archive for {key}"))?;
            if entry.get("fileName").and_then(serde_json::Value::as_str) != Some(file_name) {
                return Err(format!("release {tag} names another archive for {key}"));
            }
            Some((file_name.to_owned(), url(entry.get("url"), "archive url")?))
        }
    };
    Ok(HostFeedRelease {
        tag,
        sums_url,
        archive,
        serial: feed_serial(feed.get("serial"))?,
        channel: feed
            .get("channel")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
    })
}

/// A feed serial is a positive JSON integer. A string is refused rather than trimmed: trimming
/// would let a non-canonical value pose as a higher floor.
fn feed_serial(value: Option<&serde_json::Value>) -> Result<Option<u64>, String> {
    match value {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::Number(number)) => {
            let serial = number
                .as_u64()
                .filter(|serial| *serial > 0)
                .ok_or("release feed serial is not a positive integer")?;
            Ok(Some(serial))
        }
        Some(_) => Err("release feed serial must be a number".into()),
    }
}

/// A host feed's JSON and its tag (size, `schemaVersion` 1 and a valid `tag` checked).
fn feed_and_tag(body: &[u8]) -> Result<(serde_json::Value, String), String> {
    if body.len() as u64 > MAX_HOST_FEED_BYTES {
        return Err("release feed is too large".into());
    }
    let feed: serde_json::Value =
        serde_json::from_slice(body).map_err(|_| "release feed is not valid JSON")?;
    if feed
        .get("schemaVersion")
        .and_then(serde_json::Value::as_u64)
        != Some(1)
    {
        return Err("release feed has an unknown schemaVersion".into());
    }
    let tag = feed
        .get("tag")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|tag| super::valid_version(tag))
        .ok_or("release feed has no valid tag")?
        .to_owned();
    // The feed names its channel (release-types.ts HostReleaseFeed); it must be the tag's own.
    if let Some(channel) = channel_of(&tag)
        && feed.get("channel").and_then(serde_json::Value::as_str) != Some(channel.name())
    {
        return Err(format!(
            "release feed names channel {}, but its tag {tag} is a {} release",
            feed.get("channel")
                .map_or_else(|| "none".to_owned(), ToString::to_string),
            channel.name()
        ));
    }
    Ok((feed, tag))
}

/// A document that names a release version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionDocument {
    /// A host feed: the version is its `tag`.
    HostFeed,
    /// One of [VERSION_DOCUMENTS] under a release base.
    Named(&'static str),
}

/// Where to look for the newest release version of a release source, in order: the feed itself,
/// or each of [VERSION_DOCUMENTS] under the base folder.
pub fn version_sources(source: &Url) -> Vec<(Url, VersionDocument)> {
    if is_host_feed(source) {
        return vec![(source.clone(), VersionDocument::HostFeed)];
    }
    let mut base = source.clone();
    if !base.path().ends_with('/') {
        let with_slash = format!("{}/", base.path());
        base.set_path(&with_slash);
    }
    VERSION_DOCUMENTS
        .iter()
        .filter_map(|name| Some((base.join(name).ok()?, VersionDocument::Named(name))))
        .collect()
}

/// The version `document` names: a feed's `tag`; `latest`'s first line; a JSON manifest's
/// `latestVersion`, `targetVersion`, `availableVersion`, `version`, `latest` or `tag` (the
/// fleet updater's order).
pub fn version_from(document: VersionDocument, body: &[u8]) -> Option<String> {
    let valid = |raw: &str| {
        let trimmed = raw.trim();
        (trimmed.len() <= 128 && super::valid_version(trimmed)).then(|| trimmed.to_owned())
    };
    match document {
        VersionDocument::HostFeed => feed_and_tag(body).ok().map(|(_, tag)| tag),
        VersionDocument::Named("latest") => {
            valid(String::from_utf8_lossy(body).lines().next().unwrap_or(""))
        }
        VersionDocument::Named(_) => {
            let manifest: serde_json::Value = serde_json::from_slice(body).ok()?;
            [
                "latestVersion",
                "targetVersion",
                "availableVersion",
                "version",
                "latest",
                "tag",
            ]
            .iter()
            .find_map(|key| {
                manifest
                    .get(key)
                    .and_then(serde_json::Value::as_str)
                    .and_then(valid)
            })
        }
    }
}

/// The redirect policy for release requests: at most 3 hops, each to a URL [target_allowed] from
/// the first request's URL (GitHub answers `releases/latest/download/latest` and asset downloads
/// with a redirect to a signed asset URL; `curl_args_for_url` allows the same for downloads).
pub fn redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        let origin = attempt.previous().first().cloned();
        if attempt.previous().len() >= 3 {
            attempt.error("too many release redirects")
        } else if origin.is_some_and(|origin| target_allowed(&origin, attempt.url())) {
            attempt.follow()
        } else {
            attempt.error("release redirect to a URL that is not https on another host")
        }
    })
}

/// A host on this machine: loopback or unspecified addresses and `localhost` names.
fn is_local(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback() || ip.is_unspecified(),
        Some(url::Host::Ipv6(ip)) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip
                    .to_ipv4_mapped()
                    .is_some_and(|v4| v4.is_loopback() || v4.is_unspecified())
        }
        Some(url::Host::Domain(domain)) => {
            let domain = domain.trim_end_matches('.').to_ascii_lowercase();
            domain == "localhost" || domain.ends_with(".localhost")
        }
        None => false,
    }
}

/// A URL a release source at `origin` may lead to (a feed entry or a redirect), without
/// credentials and with any query (GitHub redirects to signed asset URLs,
/// `?X-Amz-Signature=...`): from a remote origin only https to a host that is not this machine;
/// from a local origin (a mirror on this machine) also this machine, over http or https.
pub fn target_allowed(origin: &Url, target: &Url) -> bool {
    if !target.username().is_empty() || target.password().is_some() || target.host().is_none() {
        return false;
    }
    if is_local(origin) {
        return match target.scheme() {
            "https" => true,
            "http" => is_local(target),
            _ => false,
        };
    }
    target.scheme() == "https" && !is_local(target)
}

#[cfg(test)]
#[path = "release_source_tests.rs"]
mod tests;
