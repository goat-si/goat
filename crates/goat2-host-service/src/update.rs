//! Verified staging for host updates.
pub mod activation;
mod delta_apply;
mod delta_base;
pub mod delta_manifest;
pub mod end_sessions;
#[cfg(windows)]
mod old_versions;
pub mod pq;
pub mod release_source;
pub mod relocation;
mod server_archive;
pub use server_archive::{required_entries, required_entries_here, write_test_server_pieces};
mod publish;
mod release;
mod release_asset;
mod run;
mod serial;
mod signature;
mod stage;
mod volume_guard;
pub use delta_apply::{DISABLE_DELTA_ENV, delta_disabled_by_env};
pub use delta_base::DELTA_BASE_DIR;
pub use publish::*;
pub use release::*;
pub use release_asset::fetch_release_asset;
pub use run::*;
pub(crate) use serial::{FEED_SERIAL_FILE, FEED_SERIAL_LOCK};
pub use signature::*;
pub use stage::*;

use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

#[derive(Debug, Clone)]
pub struct Options {
    pub archive: Option<PathBuf>,
    pub sha256: Option<String>,
    pub signature: Option<PathBuf>,
    pub public_key: Option<PathBuf>,
    /// `--mldsa65-signature`: the ML-DSA-65 signature of the SHA256SUMS beside `--archive`
    /// (default: `SHA256SUMS.mldsa65.sig` beside it). See [pq].
    pub mldsa65_signature: Option<PathBuf>,
    /// `--mldsa65-public-key` (or [pq::PUBLIC_KEY_PATH_ENV]): local builds only; release builds trust
    /// their built-in key ([pq::resolve_trust]).
    pub mldsa65_public_key: Option<PathBuf>,
    /// `--mldsa65-policy prefer|require` (or [pq::POLICY_ENV]); None = the build's default
    /// ([pq::policy_for]: stable requires, nightly and local builds prefer).
    pub mldsa65_policy: Option<pq::Policy>,
    pub base_url: Option<String>,
    pub version: String,
    pub prefix: PathBuf,
    pub data_dir: PathBuf,
    pub yes: bool,
    /// Download/verify/unpack/publish to `<prefix>/versions/<version>` without switching launchers
    /// or restarting any running service.
    pub stage_only: bool,
    /// With `--yes`: when no service manager runs this data dir's server but a service-owned
    /// server answers for it (a keepalive loop or a plain `serve` on a cloud VM), stop it and start
    /// the new version in its place. The automatic server update passes it
    /// (crate::service::auto_update::server_update_argv); GOAT 1 replaced its client-launched SSH
    /// runtime the same way (apps/server/src/cloud/sshRuntimeAutoUpdate.ts:604-665).
    pub restart_unmanaged: bool,
    /// `--not-after-ms <unix ms>`: past this time the update never starts stopping or restarting
    /// a server (it still stages and switches launchers). The automatic update passes it so the
    /// host's admission hold, which outlasts this deadline, never lapses while this process may
    /// still stop the server.
    pub not_after_ms: Option<u64>,
    /// `--go-file <path>`: the update switches launchers or stops or restarts a server only once this
    /// file exists (it waits, at most [GO_FILE_MAX_WAIT]). The Update dialog's apply passes it and its
    /// host writes the file only after the apply answered, so that answer leaves this host before the
    /// restart it reports.
    pub go_file: Option<PathBuf>,
    /// `--fence-file <path>`: right before it stops or restarts a server the update commits to this
    /// fence ([crate::service::updater_fence::commit]); when its host revoked it first (it stopped
    /// waiting), nothing is stopped or restarted (#4768). Every detached updater a host starts passes it.
    pub fence_file: Option<PathBuf>,
    /// `--allow-downgrade` / `--allow-channel-switch`: what this update may install beyond a
    /// same-channel release that is not older than the running build
    /// ([release_source::check_update_target]). Automatic and fleet updates never pass them.
    pub target_policy: release_source::TargetPolicy,
    /// `--interrupt-running` (with `--restart-unmanaged`): restart the unmanaged server even while
    /// threads are working on it. Only a person's explicit "Force update now" passes it (#4750);
    /// without it the restart waits for no working thread.
    pub interrupt_running: bool,
    /// `--no-delta` (or [DISABLE_DELTA_ENV]): always download the full archive, and keep no base for
    /// later delta updates.
    pub no_delta: bool,
}

/// The install prefix `update` uses without `--prefix`.
pub fn default_prefix() -> Result<PathBuf, String> {
    #[cfg(not(windows))]
    {
        let home = crate::config::home_dir().ok_or("no HOME for the default prefix")?;
        Ok(home.join(".local/share/goat2-host"))
    }
    #[cfg(windows)]
    {
        Ok(std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .ok_or("no LOCALAPPDATA for the default prefix")?
            .join("goat2-host"))
    }
}

/// The install prefix `exe` runs from (`<prefix>/versions/<v>/<name>`, or the macOS service's own copy
/// `<prefix>/current/<label>/<name>`), links resolved; None for any other binary (the desktop app's, a build).
#[must_use]
pub fn prefix_of(exe: &Path) -> Option<PathBuf> {
    let exe = fs::canonicalize(exe).ok()?;
    let holder = exe.parent()?.parent()?;
    matches!(holder.file_name()?.to_str()?, "versions" | "current")
        .then(|| holder.parent().map(Path::to_path_buf))
        .flatten()
}

impl Options {
    pub fn parse(args: Vec<String>) -> Result<Self, String> {
        let prefix = default_prefix()?;
        let mut o = Self {
            archive: None,
            sha256: None,
            signature: None,
            public_key: std::env::var("GOAT2_RELEASE_PUBLIC_KEY_PATH")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from),
            mldsa65_signature: None,
            mldsa65_public_key: std::env::var(pq::PUBLIC_KEY_PATH_ENV)
                .ok()
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from),
            // The command line wins over the variable (parsed below); stable refuses prefer from
            // either ([pq::policy_for]).
            mldsa65_policy: pq::policy_from_env()?,
            // GOAT2_RELEASE_BASE_URL, else this build's channel default (release_source).
            base_url: release_source::release_base_here(None),
            version: "latest".into(),
            prefix,
            data_dir: crate::config::HostConfig::from_env_and_args(Vec::<String>::new())?.data_dir,
            yes: false,
            stage_only: false,
            restart_unmanaged: false,
            interrupt_running: false,
            no_delta: delta_disabled_by_env(),
            not_after_ms: None,
            go_file: None,
            fence_file: None,
            target_policy: Default::default(),
        };
        let mut explicit_base = false;
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--yes" => o.yes = true,
                "--stage-only" => o.stage_only = true,
                "--allow-downgrade" => o.target_policy.allow_downgrade = true,
                "--allow-channel-switch" => o.target_policy.allow_channel_switch = true,
                "--restart-unmanaged" => o.restart_unmanaged = true,
                "--interrupt-running" => o.interrupt_running = true,
                "--no-delta" => o.no_delta = true,
                "--not-after-ms" => {
                    let raw = args.next().ok_or("--not-after-ms needs a value")?;
                    o.not_after_ms = Some(
                        raw.parse()
                            .map_err(|_| format!("--not-after-ms: not a time: {raw}"))?,
                    );
                }
                "--go-file" => {
                    o.go_file = Some(args.next().ok_or("--go-file needs a value")?.into());
                }
                "--fence-file" => {
                    o.fence_file = Some(args.next().ok_or("--fence-file needs a value")?.into());
                }
                "--archive" => {
                    o.archive = Some(args.next().ok_or("--archive needs a value")?.into())
                }
                "--sha256" => o.sha256 = Some(args.next().ok_or("--sha256 needs a value")?),
                "--signature" => {
                    o.signature = Some(args.next().ok_or("--signature needs a value")?.into())
                }
                "--mldsa65-signature" => {
                    o.mldsa65_signature = Some(
                        args.next()
                            .ok_or("--mldsa65-signature needs a value")?
                            .into(),
                    )
                }
                "--mldsa65-public-key" => {
                    o.mldsa65_public_key = Some(
                        args.next()
                            .ok_or("--mldsa65-public-key needs a value")?
                            .into(),
                    )
                }
                "--mldsa65-policy" => {
                    o.mldsa65_policy = Some(pq::Policy::parse(
                        &args.next().ok_or("--mldsa65-policy needs a value")?,
                    )?)
                }
                "--public-key" => {
                    o.public_key = Some(args.next().ok_or("--public-key needs a value")?.into())
                }
                "--base-url" => {
                    explicit_base = true;
                    o.base_url = Some(args.next().ok_or("--base-url needs a value")?);
                }
                "--version" => o.version = args.next().ok_or("--version needs a value")?,
                "--prefix" => o.prefix = args.next().ok_or("--prefix needs a value")?.into(),
                "--data-dir" => o.data_dir = args.next().ok_or("--data-dir needs a value")?.into(),
                _ => return Err(format!("unknown argument {arg}")),
            }
        }
        if o.stage_only && o.yes {
            return Err("cannot combine --stage-only with --yes".into());
        }
        if o.restart_unmanaged && !o.yes {
            return Err("--restart-unmanaged needs --yes".into());
        }
        if o.interrupt_running && !o.restart_unmanaged {
            return Err("--interrupt-running needs --restart-unmanaged".into());
        }
        if o.archive.is_some() && explicit_base {
            return Err("choose --archive or --base-url".into());
        }
        if o.archive.is_none() && o.base_url.as_deref().is_none_or(str::is_empty) {
            return Err(
                "provide --archive or --base-url (or GOAT2_RELEASE_BASE_URL): this build has no default release source"
                    .into(),
            );
        }
        if o.archive.is_none()
            && let Some(ref base) = o.base_url
        {
            validate_release_base_url(base)?;
        }
        if !valid_version(&o.version) {
            return Err("invalid version".into());
        }
        o.prefix = std::path::absolute(&o.prefix).map_err(|e| format!("prefix: {e}"))?;
        o.data_dir = std::path::absolute(&o.data_dir).map_err(|e| format!("data dir: {e}"))?;
        Ok(o)
    }
}

/// Validates a release base URL: requires `https://` for any remote host, permitting `http://`
/// strictly for loopback targets (`localhost`, `127.0.0.1`, `::1`). Rejects credentials, query
/// strings, fragments, and all other schemes.
pub fn validate_release_base_url(raw: &str) -> Result<url::Url, String> {
    let trimmed = raw.trim();
    let url = url::Url::parse(trimmed).map_err(|_| "invalid release base URL")?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("invalid release base URL".into());
    }
    match url.scheme() {
        "https" => {
            if url.host().is_none() {
                return Err("invalid release base URL".into());
            }
            Ok(url)
        }
        "http" => {
            let is_loopback = match url.host() {
                Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
                None => false,
            };
            if is_loopback {
                Ok(url)
            } else {
                Err("non-loopback http:// release URLs are not allowed; use https://".into())
            }
        }
        _ => Err("release URL must use https://".into()),
    }
}

#[cfg(test)]
mod unmanaged_tests;

#[cfg(all(test, unix))]
mod tests;

#[cfg(all(test, windows))]
#[path = "update/windows_tests.rs"]
mod windows_tests;
