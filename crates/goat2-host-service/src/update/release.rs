//! Downloading a release over strict curl hops, verifying it and staging it.
use super::*;
use goat2_host_kit::checksums::{expected_checksum_from_sums, validate_sha256_hex};

/// The largest release file a download accepts (a full server archive is a few hundred MiB).
pub(super) const MAX_DOWNLOAD_BYTES: &str = "2147483648";

/// Builds strict `curl` arguments for ONE request to a release URL (https, or http on loopback).
/// curl follows no redirect itself: `-w` prints the status and the redirect target, and [fetch]
/// checks each hop against the first URL ([release_source::target_allowed]) before requesting it,
/// so a release URL can never lead the host to a service on its own loopback or to plain http.
/// Every download stops past [MAX_DOWNLOAD_BYTES] (`--max-filesize`). `-q` (it must come first)
/// keeps a `.curlrc` from turning redirects back on (`location`), and `--max-redirs 0` stops any
/// that would still be followed.
#[cfg(all(test, unix))]
pub(crate) fn curl_args_for_url(url: &url::Url, output_path: &str) -> Result<Vec<String>, String> {
    curl_args_for_url_capped(url, output_path, MAX_DOWNLOAD_BYTES, true)
}

/// [curl_args_for_url] with a smaller `--max-filesize` for one small release file. `fail_http`
/// false drops `-f` so curl exits 0 on an HTTP error and `-w` reports the status (used only by
/// [fetch_optional_small], which still refuses every status but 2xx, an allowed redirect and 404).
pub(super) fn curl_args_for_url_capped(
    url: &url::Url,
    output_path: &str,
    max_bytes: &str,
    fail_http: bool,
) -> Result<Vec<String>, String> {
    if !release_source::target_allowed(url, url) {
        return Err("release URL must use https:// (http:// only on this machine)".into());
    }
    let proto = if url.scheme() == "https" {
        "=https"
    } else {
        "=http,https"
    };
    let args = [
        "-q",
        if fail_http { "-fsS" } else { "-sS" },
        "--proto",
        proto,
        "--max-redirs",
        "0",
        "--max-filesize",
        max_bytes,
        "--speed-time",
        "30",
        "--speed-limit",
        "1024",
        "-w",
        "%{http_code} %{redirect_url}",
        "-o",
        output_path,
        url.as_str(),
    ];
    Ok(args.into_iter().map(str::to_owned).collect())
}

/// Why a release download failed. Only the delta path tells the two apart ([delta_apply]).
#[derive(Debug)]
pub(super) enum FetchError {
    /// The URL or a redirect leads where this release may not send the host.
    Disallowed(String),
    Failed(String),
}

impl From<FetchError> for String {
    fn from(error: FetchError) -> Self {
        match error {
            FetchError::Disallowed(why) | FetchError::Failed(why) => why,
        }
    }
}

/// What one curl request answered (`%{http_code} %{redirect_url}`): None when the body arrived, or
/// the next URL to request when it is a redirect [release_source::target_allowed] from `origin`.
pub(super) fn next_hop(origin: &url::Url, written: &str) -> Result<Option<url::Url>, FetchError> {
    let written = written.trim();
    let (code, location) = written.split_once(' ').unwrap_or((written, ""));
    match code.parse::<u16>() {
        Ok(200..=299) => Ok(None),
        Ok(300..=399) => {
            let next = url::Url::parse(location.trim()).map_err(|_| {
                FetchError::Failed("release download redirected without a target".into())
            })?;
            if !release_source::target_allowed(origin, &next) {
                return Err(FetchError::Disallowed(
                    "release download redirected to a URL that is not https on another host".into(),
                ));
            }
            Ok(Some(next))
        }
        _ => Err(FetchError::Failed(format!(
            "release download answered HTTP {code}"
        ))),
    }
}

pub(super) fn fetch(url: &url::Url, output: &Path) -> Result<(), String> {
    fetch_capped(url, output, MAX_DOWNLOAD_BYTES.parse().unwrap_or(u64::MAX))
}

/// Downloads `SHA256SUMS.mldsa65.sig` into `stage`: Some(path) when published, None only when the
/// release answered HTTP 404 for it ([fetch_optional_small]). Whether None is acceptable is
/// [pq::check]'s decision under the host's policy. curl stops past the 8 KiB bound
/// (`--max-filesize`) and the written file is checked again, so a refusal never leaves a partial
/// file trusted.
pub(super) fn fetch_mldsa_signature(
    url: &url::Url,
    stage: &Stage,
) -> Result<Option<PathBuf>, String> {
    let path = stage.root.join(pq::SIGNATURE_FILE);
    let present = fetch_optional_small(
        url,
        &path,
        pq::MAX_SIGNATURE_FILE_BYTES,
        "release ML-DSA-65 signature",
    )?;
    Ok(present.then_some(path))
}

pub(super) fn fetch_capped(url: &url::Url, output: &Path, max_bytes: u64) -> Result<(), String> {
    match fetch_hops(url, output, max_bytes, true)? {
        Fetched::Body => Ok(()),
        // Unreachable with -f (curl fails on a 404), kept an error all the same.
        Fetched::NotFound => Err("release download answered HTTP 404".into()),
    }
}

/// [fetch_small] for a release file that may legitimately not exist: Ok(false) only when a request
/// (the first or an allowed redirect) answered exactly HTTP 404, and then no file is left behind.
/// Every other failure (curl, any other status, a disallowed redirect, an empty or oversized body)
/// stays an error, so a broken download never reads as "not published".
pub(super) fn fetch_optional_small(
    url: &url::Url,
    output: &Path,
    max_bytes: u64,
    label: &str,
) -> Result<bool, String> {
    let fetched = fetch_hops(url, output, max_bytes, false);
    match fetched {
        Ok(Fetched::Body) => {}
        Ok(Fetched::NotFound) => {
            let _ = fs::remove_file(output);
            return Ok(false);
        }
        Err(e) => {
            let _ = fs::remove_file(output);
            return Err(e.into());
        }
    }
    let len = fs::symlink_metadata(output)
        .map_err(|_| format!("{label} is missing"))?
        .len();
    if len == 0 || len > max_bytes {
        let _ = fs::remove_file(output);
        return Err(format!("{label} is empty or too large"));
    }
    Ok(true)
}

/// What a release download ended with ([fetch_hops]).
pub(super) enum Fetched {
    Body,
    /// HTTP 404, reported only when curl ran without `-f`.
    NotFound,
}

pub(super) fn fetch_hops(
    url: &url::Url,
    output: &Path,
    max_bytes: u64,
    fail_http: bool,
) -> Result<Fetched, FetchError> {
    let max_arg = max_bytes.to_string();
    use crate::service::systemd::{ManagerRunner, ProcessRunner};
    let path = output
        .to_str()
        .ok_or_else(|| FetchError::Failed("non-UTF-8 download path".into()))?;
    let origin = validate_release_base_url(url.as_str()).map_err(FetchError::Disallowed)?;
    let mut current = origin.clone();
    // The first request and at most 3 redirects.
    for _ in 0..4 {
        let owned_args = curl_args_for_url_capped(&current, path, &max_arg, fail_http)
            .map_err(FetchError::Disallowed)?;
        let arg_refs: Vec<&str> = owned_args.iter().map(String::as_str).collect();
        let timeout = std::time::Duration::from_secs(3600);
        // System32 curl.exe on Windows (Schannel, the Windows certificate store), never a curl
        // that the current folder or PATH puts first (#4763).
        let curl = crate::windows_system::system_tool("curl");
        let written = ProcessRunner
            .run(&curl, &arg_refs, timeout)
            .map(|out| out.stdout)
            .map_err(|_| {
                FetchError::Failed("release download failed (curl unavailable or failed)".into())
            })?;
        if !fail_http && written.trim().split(' ').next() == Some("404") {
            return Ok(Fetched::NotFound);
        }
        match next_hop(&origin, &written)? {
            None => return Ok(Fetched::Body),
            Some(next) => current = next,
        }
    }
    Err(FetchError::Failed("too many release redirects".into()))
}

/// A release's small signed files, downloaded. Its archive comes later, once they verified
/// ([DownloadedRelease::obtain_archive]).
pub(super) struct DownloadedRelease {
    _stage: Stage,
    /// Where the archive goes, under its published name (SHA256SUMS lists it by that name).
    archive: PathBuf,
    archive_url: url::Url,
    sums_url: url::Url,
    version: String,
    sums_path: PathBuf,
    sig_path: PathBuf,
    /// `SHA256SUMS.mldsa65.sig`, fetched only when this host requires ML-DSA-65.
    mldsa_sig_path: Option<PathBuf>,
    /// The host feed this release was found through, saved under its published name
    /// (`host-<feed>.json`): its exact bytes must be listed in the signed SHA256SUMS.
    feed_path: Option<PathBuf>,
    /// Monotonic serial from a host feed, recorded only after the signed sums verify.
    feed_serial: Option<u64>,
    /// Channel the serial belongs to (`stable` or `nightly`).
    feed_channel: Option<String>,
}

impl DownloadedRelease {
    /// The channel of the release: the one its tag names, the feed's own text only on a local build.
    fn channel_name(&self, version: &str) -> String {
        release_source::channel_of(version)
            .map(|channel| channel.name().to_owned())
            .or_else(|| self.feed_channel.clone().filter(|name| !name.is_empty()))
            .unwrap_or_else(|| "host".to_owned())
    }

    /// Puts the archive, whose digest the signed SHA256SUMS lists as `sha256`, at [Self::archive]:
    /// rebuilt from a signed delta when the running version's archive is cached, else downloaded.
    fn obtain_archive(
        &self,
        options: &Options,
        current: &str,
        sha256: &str,
        keys: &[Vec<u8>],
        trust: &pq::Trust,
    ) -> Result<(), String> {
        let (platform, asset) = release_source::host_platform().ok_or("unsupported platform")?;
        // Sums published under another name (a custom feed) leave no place for a delta manifest.
        let manifest_url =
            release_file_beside(&self.sums_url, &format!("delta-manifest-{platform}.json"));
        if let (false, Ok(manifest_url)) = (options.no_delta, manifest_url) {
            let versions = options.prefix.join("versions");
            let request = delta_apply::DeltaRequest {
                prefix: &options.prefix,
                manifest_url: &manifest_url,
                current,
                version: &self.version,
                platform: &platform,
                asset: &asset,
                signed_sha256: sha256,
                keys,
                trust,
                min_serial: super::serial::feed_serial_floor(
                    &versions,
                    &self.channel_name(&self.version),
                )?,
                policy: options.target_policy,
            };
            if delta_apply::rebuild_archive(&request, &self.archive)? {
                return Ok(());
            }
        }
        fetch(&self.archive_url, &self.archive)
    }

    /// Another file of this release, once the signed SHA256SUMS vouched for its exact bytes.
    pub(super) fn obtain_asset(
        &self,
        name: &str,
        max_bytes: u64,
        keys: &[Vec<u8>],
        trust: &pq::Trust,
    ) -> Result<Vec<u8>, String> {
        let file = self._stage.root.join(name);
        let signatures = (self.sig_path.as_path(), self.mldsa_sig_path.as_deref());
        let sums = &self.sums_path;
        let signed = verify_signed_sums_once(sums, signatures, &file, None, keys, trust, None)?;
        fetch_capped(
            &release_file_beside(&self.sums_url, name)?,
            &file,
            max_bytes,
        )?;
        let bytes = read_regular_bounded(&file, max_bytes, name)?;
        if format!("{:x}", Sha256::digest(&bytes)) != signed {
            return Err(format!(
                "{name} differs from the one the signed SHA256SUMS lists"
            ));
        }
        Ok(bytes)
    }
}

/// The ML-DSA-65 signature URL beside a SHA256SUMS URL.
pub(super) fn mldsa_signature_url_beside(sums_url: &url::Url) -> Result<url::Url, String> {
    release_file_beside(sums_url, pq::SIGNATURE_FILE)
}

/// The URL of the release file `name` beside a SHA256SUMS URL: the last path segment replaced, so a
/// query or fragment can never end up in the middle of the name.
pub(super) fn release_file_beside(sums_url: &url::Url, name: &str) -> Result<url::Url, String> {
    if sums_url.query().is_some() || sums_url.fragment().is_some() {
        return Err("release SHA256SUMS URL must not carry a query or fragment".into());
    }
    let path = sums_url.path();
    let dir = path
        .strip_suffix("SHA256SUMS")
        .filter(|dir| dir.ends_with('/'))
        .ok_or("release SHA256SUMS URL must end with /SHA256SUMS")?;
    let mut url = sums_url.clone();
    url.set_path(&format!("{dir}{name}"));
    validate_release_base_url(url.as_str())
}

/// A private 0700 download folder under `versions` (removed with the [Stage]).
pub(super) fn download_stage(versions: &Path) -> Result<Stage, String> {
    fs::create_dir_all(versions).map_err(|e| e.to_string())?;
    let root = versions.join(format!(".update.{}", uuid::Uuid::new_v4().simple()));
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut mkdir = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        mkdir.mode(0o700);
    }
    mkdir.create(&root).map_err(|e| e.to_string())?;
    // Windows has no 0700 mode: an owner-only DACL before anything is downloaded into it (issue #4762).
    #[cfg(windows)]
    goat2_host_kit::staging::make_staging_private(&root).map_err(|e| {
        let _ = fs::remove_dir_all(&root);
        format!("cannot make the update download folder private: {e}")
    })?;
    Ok(Stage {
        root,
        host_binary_sha256: None,
    })
}

/// Download the release a host feed names (`host-<feed>.json`, [release_source]): SHA256SUMS and its
/// signature (`SHA256SUMS.sig` beside it). The feed itself is not
/// signed: the signed SHA256SUMS and the staged goat2-host reporting the tag are what is trusted.
pub(super) fn download_from_host_feed(
    options: &Options,
    versions: &Path,
    feed_url: &url::Url,
    want_mldsa: bool,
) -> Result<DownloadedRelease, String> {
    let (key, asset) = release_source::host_platform().ok_or("unsupported platform")?;
    let stage = download_stage(versions)?;
    // The release lists its host feed in SHA256SUMS under this name (verify-release-artifacts.ts
    // hostFeedFileName; publish-release.ts syncs the same bytes to feeds/), so the feed is saved
    // under it and checked against the signed sums before anything it names is trusted.
    let feed_name = feed_url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .filter(|name| {
            name.ends_with(".json")
                && !name.starts_with('.')
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
        .ok_or("release feed URL must end with a plain file name such as host-nightly.json")?
        .to_owned();
    let feed_path = stage.root.join(&feed_name);
    fetch_capped(feed_url, &feed_path, release_source::MAX_HOST_FEED_BYTES)?;
    let feed_bytes = read_regular_bounded(
        &feed_path,
        release_source::MAX_HOST_FEED_BYTES,
        "release feed",
    )?;
    let release = release_source::parse_host_feed(&feed_bytes, feed_url, Some((&key, &asset)))?;
    if options.version != "latest" && options.version != release.tag {
        return Err(format!(
            "the release feed names {} only; for {} use a release base URL (--base-url https://github.com/goat-si/goat2-releases/releases/download/)",
            release.tag, options.version
        ));
    }
    let (file_name, archive_url) = release.archive.ok_or("release feed names no archive")?;
    let archive = stage.root.join(&file_name);
    let sums = stage.root.join("SHA256SUMS");
    fetch_capped(&release.sums_url, &sums, MAX_SUMS_BYTES)?;
    if fs::metadata(&sums).map_err(|e| e.to_string())?.len() > 1048576 {
        return Err("release checksums are too large".into());
    }
    let sig_url = validate_release_base_url(&format!("{}.sig", release.sums_url))?;
    let sig = stage.root.join("SHA256SUMS.sig");
    fetch_capped(&sig_url, &sig, MAX_SIGNATURE_BYTES)?;
    let sig_len = fs::metadata(&sig).map_err(|e| e.to_string())?.len();
    if sig_len == 0 || sig_len > MAX_SIGNATURE_BYTES {
        return Err("release signature is empty or too large".into());
    }
    let mldsa_sig_path = if want_mldsa {
        fetch_mldsa_signature(&mldsa_signature_url_beside(&release.sums_url)?, &stage)?
    } else {
        None
    };
    Ok(DownloadedRelease {
        _stage: stage,
        archive,
        archive_url,
        sums_url: release.sums_url,
        version: release.tag,
        sums_path: sums,
        sig_path: sig,
        mldsa_sig_path,
        feed_path: Some(feed_path),
        feed_serial: release.serial,
        feed_channel: release.channel,
    })
}

/// Rewrites a GitHub Releases `.../releases/latest/download/` base URL to the immutable
/// tag-pinned `.../releases/download/` base URL so `{version}/{asset}`, `{version}/SHA256SUMS`,
/// and `{version}/SHA256SUMS.sig` resolve to `.../releases/download/<version>/...` with no
/// TOCTOU race after reading `latest`. Generic custom mirror URLs are returned unchanged.
pub(super) fn release_tag_download_base(base_url: &url::Url) -> Result<url::Url, String> {
    let mut download_base = base_url.clone();
    if let Some(prefix) = base_url.path().strip_suffix("/releases/latest/download/") {
        download_base.set_path(&format!("{prefix}/releases/download/"));
    }
    validate_release_base_url(download_base.as_str())
}

/// Normalizes a release base URL for remote installer scripts (`install-goat2-server.{sh,ps1}`).
///
/// Nightly builds use `https://raw.githubusercontent.com/<owner>/<repo>/<ref>/feeds/host-nightly.json`
/// as `release_base_url`. Passing that `.json` feed URL into directory-style `<base>/<version>/<asset>`
/// resolution yields HTTP 404; rewrite GitHub raw host-feed URLs to the concrete GitHub Releases
/// download base (`https://github.com/<owner>/<repo>/releases/download`). Other URLs (including
/// custom mirrors and loopback test feeds) are preserved cleanly without trailing slash.
pub(crate) fn resolve_installer_base_url(raw: &str) -> Result<String, String> {
    let parsed = validate_release_base_url(raw)?;
    if release_source::is_host_feed(&parsed)
        && parsed
            .host_str()
            .is_some_and(|h| h.eq_ignore_ascii_case("raw.githubusercontent.com"))
    {
        let segs: Vec<&str> = parsed
            .path_segments()
            .map(|it| it.filter(|s| !s.is_empty()).collect())
            .unwrap_or_default();
        if segs.len() >= 4 {
            let owner = segs[0];
            let repo = segs[1];
            let rewritten = format!("https://github.com/{owner}/{repo}/releases/download");
            let validated = validate_release_base_url(&rewritten)?;
            return Ok(validated.as_str().trim_end_matches('/').to_owned());
        }
    }
    Ok(parsed.as_str().trim_end_matches('/').to_owned())
}

pub(super) fn download(
    options: &Options,
    versions: &Path,
    want_mldsa: bool,
) -> Result<DownloadedRelease, String> {
    let base = options.base_url.as_deref().ok_or("no release base URL")?;
    let mut url = validate_release_base_url(base)?;
    if release_source::is_host_feed(&url) {
        return download_from_host_feed(options, versions, &url, want_mldsa);
    }
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    let download_base = release_tag_download_base(&url)?;
    let stage = download_stage(versions)?;
    let version = if options.version == "latest" {
        let path = stage.root.join("latest");
        fetch_capped(
            &url.join("latest").map_err(|_| "invalid release URL")?,
            &path,
            1024,
        )?;
        if fs::metadata(&path).map_err(|e| e.to_string())?.len() > 1024 {
            return Err("release version is too large".into());
        }
        fs::read_to_string(path)
            .map_err(|_| "invalid release version")?
            .trim()
            .to_owned()
    } else {
        options.version.clone()
    };
    if !valid_version(&version) {
        return Err("invalid release version".into());
    }
    let os = match std::env::consts::OS {
        "linux" => "linux",
        "macos" => "darwin",
        "windows" => "windows",
        _ => return Err("unsupported OS".into()),
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        _ => return Err("unsupported architecture".into()),
    };
    let extension = if cfg!(windows) { "zip" } else { "tar.gz" };
    let asset = format!("goat2-host-{os}-{arch}.{extension}");
    let archive = stage.root.join(&asset);
    let archive_url = download_base
        .join(&format!("{version}/{asset}"))
        .map_err(|_| "invalid release URL")?;
    let sums = stage.root.join("SHA256SUMS");
    let sums_url = download_base
        .join(&format!("{version}/SHA256SUMS"))
        .map_err(|_| "invalid release URL")?;
    fetch_capped(&sums_url, &sums, MAX_SUMS_BYTES)?;
    if fs::metadata(&sums).map_err(|e| e.to_string())?.len() > 1048576 {
        return Err("release checksums are too large".into());
    }
    let sig = stage.root.join("SHA256SUMS.sig");
    fetch_capped(
        &download_base
            .join(&format!("{version}/SHA256SUMS.sig"))
            .map_err(|_| "invalid release URL")?,
        &sig,
        MAX_SIGNATURE_BYTES,
    )?;
    let sig_len = fs::metadata(&sig).map_err(|e| e.to_string())?.len();
    if sig_len == 0 || sig_len > MAX_SIGNATURE_BYTES {
        return Err("release signature is empty or too large".into());
    }
    let mldsa_sig_path = if want_mldsa {
        fetch_mldsa_signature(
            &download_base
                .join(&format!("{version}/{}", pq::SIGNATURE_FILE))
                .map_err(|_| "invalid release URL")?,
            &stage,
        )?
    } else {
        None
    };
    Ok(DownloadedRelease {
        _stage: stage,
        archive,
        archive_url,
        sums_url,
        version,
        sums_path: sums,
        sig_path: sig,
        mldsa_sig_path,
        feed_path: None,
        feed_serial: None,
        feed_channel: None,
    })
}

/// A verified host release published to `<prefix>/versions/<version>` without switching launchers
/// or restarting any running service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedRelease {
    pub version: String,
    pub target: PathBuf,
    /// On Windows, the content-addressed relocated copy at
    /// `<prefix>/relocated/<version>/goat2-host-<sha256[:16]>.exe`.
    pub relocated_host: Option<relocation::RelocatedBinary>,
}

pub(super) fn verify_signed_sums_once(
    sums_path: &Path,
    // The Ed25519 signature of SHA256SUMS and, when this host wants it, the ML-DSA-65 one.
    (sig_path, mldsa_sig_path): (&Path, Option<&Path>),
    archive: &Path,
    explicit_sha256: Option<&str>,
    public_keys: &[Vec<u8>],
    trust: &pq::Trust,
    listed_feed: Option<&Path>,
) -> Result<String, String> {
    // Read SHA256SUMS ONCE into memory, verify its Ed25519 signature, then the ML-DSA-65 decision
    // ([pq::check]: a signature that is there must verify under either policy) over those exact
    // bytes, and parse the expected archive SHA-256 directly from those verified bytes (zero TOCTOU).
    let sums_bytes = read_regular_bounded(sums_path, MAX_SUMS_BYTES, "SHA256SUMS")?;
    let sig_bytes = read_regular_bounded(sig_path, MAX_SIGNATURE_BYTES, "release signature file")?;
    verify_release_signature_any(&sums_bytes, &sig_bytes, public_keys)?;
    let mldsa_sig = match (trust.wants_signature(), mldsa_sig_path) {
        (true, Some(path)) => Some(read_regular_bounded(
            path,
            pq::MAX_SIGNATURE_FILE_BYTES,
            "release ML-DSA-65 signature file",
        )?),
        _ => None,
    };
    pq::check(trust, &sums_bytes, mldsa_sig.as_deref())?;
    let sums_text =
        std::str::from_utf8(&sums_bytes).map_err(|_| "signed SHA256SUMS is not valid UTF-8")?;
    let from_sums = expected_checksum_from_sums(archive, sums_text)?;
    // A host feed is only as trusted as the signed sums that list its exact bytes (issue #4762):
    // otherwise the network could rewrite which release, channel or URLs it names.
    if let Some(feed) = listed_feed {
        let listed = expected_checksum_from_sums(feed, sums_text)
            .map_err(|_| "the release feed is not listed in the signed SHA256SUMS")?;
        if digest(feed)? != listed {
            return Err("the release feed differs from the one the signed SHA256SUMS lists".into());
        }
    }
    if let Some(explicit) = explicit_sha256 {
        let normalized = validate_sha256_hex(explicit)?;
        if normalized != from_sums {
            return Err("checksum mismatch between --sha256 and signed SHA256SUMS".into());
        }
    }
    Ok(from_sums)
}

/// Download (if needed), cryptographically verify signature + SHA-256 in-process via `ring`,
/// unpack, verify staged binary digest, version-check, and publish a host release into
/// `<prefix>/versions/<version>` without touching launchers or any running service.
///
/// Security invariant: `stage.version()` is NEVER executed unless Ed25519 signature verification,
/// archive SHA-256 verification, and staged host binary SHA-256 verification all succeed first.
pub fn stage_and_publish(options: &Options) -> Result<StagedRelease, String> {
    stage_and_publish_keeping_stage(options).map(|(staged, _)| staged)
}

/// [stage_and_publish], handing back the private stage too: its `archive` file is the verified copy the
/// version was unpacked from, which [run] keeps as the next delta base.
pub(super) fn stage_and_publish_keeping_stage(
    options: &Options,
) -> Result<(StagedRelease, Stage), String> {
    let current = goat2_host_kit::build_info::version();
    let channel = release_source::channel_of(&current);
    stage_and_publish_with(
        options,
        &BuildTrust {
            current: &current,
            channel,
            mldsa65: pq::EMBEDDED_RELEASE_MLDSA65_PUBLIC_KEY_PEM,
            // Release builds trust their compiled-in Ed25519 ring only; local builds look a key up.
            ed25519_ring: channel.map(|_| EMBEDDED_RELEASE_ED25519_PUBLIC_KEYS),
        },
    )
}

/// What the running build trusts and is, for [stage_and_publish_as].
pub(super) struct BuildTrust<'a> {
    /// The running build's version: the update target policy compares against it
    /// ([release_source::check_update_target]).
    pub current: &'a str,
    /// The running build's channel (ML-DSA-65 policy, [pq::resolve_trust]).
    pub channel: Option<release_source::Channel>,
    /// The built-in ML-DSA-65 key.
    pub mldsa65: Option<&'a str>,
    /// The built-in Ed25519 ring of a release build ([resolve_public_keys]); None on local builds.
    pub ed25519_ring: Option<&'a [&'a str]>,
}

/// The ML-DSA-65 signature beside an archive: Some(path) when anything is at `path` (a symlink, a
/// directory or an unreadable file is then refused when it is read), None only when nothing is
/// there (`NotFound`). Any other error refuses: it never reads as "not published".
pub(super) fn sibling_signature_if_present(path: &Path) -> Result<Option<PathBuf>, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(Some(path.to_path_buf())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot check {}: {e}", path.display())),
    }
}

/// [stage_and_publish] for a build of `channel` with built-in ML-DSA-65 key `embedded`
/// ([pq::resolve_trust]), compared against this process's build version and with the Ed25519 key
/// looked up as a local build does.
// Its callers are the Unix-only update tests.
#[cfg(all(test, unix))]
pub(super) fn stage_and_publish_trusting(
    options: &Options,
    channel: Option<release_source::Channel>,
    embedded: Option<&str>,
) -> Result<StagedRelease, String> {
    let current = goat2_host_kit::build_info::version();
    stage_and_publish_as(
        options,
        &BuildTrust {
            current: &current,
            channel,
            mldsa65: embedded,
            ed25519_ring: None,
        },
    )
}

/// [stage_and_publish] for the build `build` describes.
#[cfg(all(test, unix))]
pub(super) fn stage_and_publish_as(
    options: &Options,
    build: &BuildTrust<'_>,
) -> Result<StagedRelease, String> {
    stage_and_publish_with(options, build).map(|(staged, _)| staged)
}

/// [stage_and_publish_keeping_stage] for the build `build` describes.
pub(super) fn stage_and_publish_with(
    options: &Options,
    build: &BuildTrust<'_>,
) -> Result<(StagedRelease, Stage), String> {
    super::volume_guard::ensure_update_prefix_writable(&options.prefix)?;
    let channel = build.channel;
    let embedded = build.mldsa65;
    // Trust is settled before anything is fetched: a key given by hand is read (and refused on release
    // builds), the built-in key parsed, the policy settled (stable refuses prefer), and require
    // without any key stops here.
    // A set variable is a key path even when it is not valid Unicode: ignoring it would update
    // without the key it names.
    let mldsa_path = options.mldsa65_public_key.clone().or_else(|| {
        std::env::var_os(pq::PUBLIC_KEY_PATH_ENV)
            .filter(|path| path.to_str().is_none_or(|text| !text.trim().is_empty()))
            .map(PathBuf::from)
    });
    let mldsa_override = mldsa_path
        .as_ref()
        .map(|path| {
            read_regular_bounded(
                path,
                pq::MAX_PUBLIC_KEY_FILE_BYTES,
                "trusted ML-DSA-65 release public key file",
            )
        })
        .transpose()?;
    let trust = pq::resolve_trust(
        channel,
        embedded,
        mldsa_override.as_deref(),
        options.mldsa65_policy,
    )?;
    // The Ed25519 keys too are settled before anything is fetched.
    let public_keys = resolve_public_keys(options, build.ed25519_ring)?;
    if options.mldsa65_signature.is_some() {
        if !trust.wants_signature() {
            return Err("--mldsa65-signature needs a trusted ML-DSA-65 release key".into());
        }
        if options.archive.is_none() {
            return Err(
                "--mldsa65-signature goes with --archive; downloads fetch SHA256SUMS.mldsa65.sig themselves"
                    .into(),
            );
        }
    }
    let versions = options.prefix.join("versions");
    let downloaded = if options.archive.is_none() {
        Some(download(options, &versions, trust.wants_signature())?)
    } else {
        None
    };
    // Every update, `latest` or an explicit --version alike, keeps to this build's channel and never
    // goes back unless the operator said so (issue #4762). The staged binary is checked again below.
    if let Some(release) = &downloaded {
        release_source::check_update_target(
            &release.version,
            build.current,
            options.target_policy,
        )?;
    }
    let archive = options
        .archive
        .as_ref()
        .or_else(|| downloaded.as_ref().map(|d| &d.archive))
        .ok_or("no archive")?;

    // 1. Verify Ed25519 signature + resolve signed SHA-256 BEFORE unpacking or exec.
    let (verified_sha256, direct_sig_bytes) = if let Some(ref dl) = downloaded {
        let sha = verify_signed_sums_once(
            &dl.sums_path,
            (&dl.sig_path, dl.mldsa_sig_path.as_deref()),
            &dl.archive,
            options.sha256.as_deref(),
            &public_keys,
            &trust,
            dl.feed_path.as_deref(),
        )?;
        // Only now the large part: what it must be is settled by the signed sums.
        dl.obtain_archive(options, build.current, &sha, &public_keys, &trust)?;
        (sha, None)
    } else {
        let sibling_sums = archive.with_file_name("SHA256SUMS");
        let sibling_sums_sig = archive.with_file_name("SHA256SUMS.sig");
        let sibling_archive_sig = PathBuf::from(format!("{}.sig", archive.display()));
        if sibling_sums.is_file() && (options.signature.is_some() || sibling_sums_sig.is_file()) {
            let sig_path = options.signature.as_ref().unwrap_or(&sibling_sums_sig);
            // A path given by hand must be there; the sibling may be absent (NotFound only).
            let mldsa_sig_path = match &options.mldsa65_signature {
                Some(path) => Some(path.clone()),
                None if trust.wants_signature() => {
                    sibling_signature_if_present(&archive.with_file_name(pq::SIGNATURE_FILE))?
                }
                None => None,
            };
            let sha = verify_signed_sums_once(
                &sibling_sums,
                (sig_path, mldsa_sig_path.as_deref()),
                archive,
                options.sha256.as_deref(),
                &public_keys,
                &trust,
                None,
            )?;
            (sha, None)
        } else if options.mldsa65_signature.is_some() {
            return Err(
                "--mldsa65-signature signs SHA256SUMS: put SHA256SUMS and SHA256SUMS.sig beside the archive"
                    .into(),
            );
        } else if trust.policy == pq::Policy::Require {
            return Err(
                "this host requires ML-DSA-65: install from a signed SHA256SUMS (SHA256SUMS, SHA256SUMS.sig and SHA256SUMS.mldsa65.sig beside the archive)"
                    .into(),
            );
        } else if let Some(sig_path) = options.signature.as_ref().or_else(|| {
            sibling_archive_sig
                .is_file()
                .then_some(&sibling_archive_sig)
        }) {
            let sig_bytes =
                read_regular_bounded(sig_path, MAX_SIGNATURE_BYTES, "release signature file")?;
            let sha = expected_checksum(archive, options.sha256.as_deref())?;
            (sha, Some(sig_bytes))
        } else {
            return Err(
                "release signature is required before staging or executing any binary".into(),
            );
        }
    };

    // 2. Copy archive into private 0700 stage dir, verify SHA-256 (and direct signature over the
    //    exact copied bytes when applicable), and unpack.
    let stage = stage_archive_verified(
        &versions,
        archive,
        &verified_sha256,
        direct_sig_bytes
            .as_deref()
            .map(|sig| (sig, public_keys.as_slice())),
    )?;

    // 3. Re-verify extracted host binary integrity right before invoking `stage.version()?`.
    stage.verify_host_binary()?;
    let version = stage.version()?;
    if downloaded.as_ref().is_some_and(|dl| dl.version != version) {
        return Err("staged host version differs from downloaded release".into());
    }
    if options.archive.is_some() && options.version != "latest" && options.version != version {
        return Err(format!(
            "the archive holds {version}, not {} as asked",
            options.version
        ));
    }
    // The signed binary's own version is what gets installed: `--archive` included.
    release_source::check_update_target(&version, build.current, options.target_policy)?;
    // A release found through a host feed keeps that channel's serial floor: the channel is the one the verified
    // tag names (the feed's own text only on a local build), and a feed without a serial is refused once a floor
    // exists, so a feed signed before serials cannot be replayed past one.
    if let Some(release) = &downloaded
        && release.feed_path.is_some()
    {
        super::serial::admit_feed_serial(
            &versions,
            &release.channel_name(&version),
            release.feed_serial,
        )?;
    }
    let target = publish_version(&stage, &versions, &version)?;
    #[cfg(windows)]
    let relocated_host = {
        let expected_host_sha = stage
            .host_binary_sha256
            .as_deref()
            .ok_or("staged host binary digest was not recorded")?;
        Some(relocation::relocate_staged_host_binary(
            &options.prefix,
            &version,
            &target,
            expected_host_sha,
        )?)
    };
    #[cfg(not(windows))]
    let relocated_host = None;
    // A staged release keeps its verified archive and signed checksums, so its activation verifies
    // them again offline instead of downloading the release a second time (#4768).
    if options.stage_only
        && let Some(release) = &downloaded
        && let Err(e) = activation::keep_release(
            &options.prefix,
            &version,
            &release.archive,
            &release.sums_path,
            &release.sig_path,
            release.mldsa_sig_path.as_deref(),
        )
    {
        tracing::warn!(error = %e, "update: could not keep the staged release; its activation downloads it again");
    }
    let staged = StagedRelease {
        version,
        target,
        relocated_host,
    };
    Ok((staged, stage))
}
