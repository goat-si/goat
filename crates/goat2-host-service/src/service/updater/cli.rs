//! `goat2-host update` signed-update arguments, keyring loading and the CLI entry points.

use super::*;

/// CLI options for applying an Ed25519-signed atomic host binary update via `goat2-host update`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedUpdateCliOptions {
    pub data_dir: PathBuf,
    pub manifest_path: PathBuf,
    pub candidate_path: PathBuf,
    pub target_path: PathBuf,
    pub keyring_path: Option<PathBuf>,
    pub inline_public_keys: Vec<(String, String)>,
    pub current_version: String,
    pub expected_target_triple: String,
    pub skip_health_check: bool,
    pub allow_untrusted_keys: bool,
    /// `--mldsa65-policy` or `GOAT2_RELEASE_MLDSA65_POLICY` (the flag wins); None = the build's
    /// default ([crate::update::pq::policy_for]).
    pub mldsa65_policy: Option<crate::update::pq::Policy>,
}

/// Compile-time host target triple used as the default `expected_target_triple` for signed updates.
pub fn current_target_triple() -> String {
    let arch = std::env::consts::ARCH;
    #[cfg(target_os = "macos")]
    let os_abi = "apple-darwin";
    #[cfg(all(target_os = "linux", target_env = "musl"))]
    let os_abi = "unknown-linux-musl";
    #[cfg(all(target_os = "linux", not(target_env = "musl")))]
    let os_abi = "unknown-linux-gnu";
    #[cfg(all(target_os = "windows", target_env = "gnu"))]
    let os_abi = "pc-windows-gnu";
    #[cfg(all(target_os = "windows", not(target_env = "gnu")))]
    let os_abi = "pc-windows-msvc";
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    let os_abi = std::env::consts::OS;
    format!("{arch}-{os_abi}")
}

/// Returns `true` when any `goat2-host update` CLI argument is exclusive to the archive-based
/// release staging pipeline (`crate::update::Options::parse`).
pub fn has_archive_update_args(args: &[String]) -> bool {
    args.iter().any(|arg| {
        matches!(
            arg.as_str(),
            "--archive"
                | "--base-url"
                | "--sha256"
                | "--signature"
                | "--version"
                | "--prefix"
                | "--yes"
                | "--stage-only"
                | "--allow-downgrade"
                | "--allow-channel-switch"
                | "--no-delta"
        )
    })
}

pub(super) fn has_exclusive_signed_update_args(args: &[String]) -> bool {
    args.iter().any(|arg| {
        matches!(
            arg.as_str(),
            "--manifest"
                | "--candidate"
                | "--target"
                | "--keyring"
                | "--current-version"
                | "--target-triple"
                | "--skip-health-check"
        )
    })
}

/// Returns `true` when any `goat2-host update` CLI argument invokes the Ed25519-signed binary
/// updater pipeline rather than archive staging.
///
/// `--public-key` is shared between both pipelines: when combined with archive-update flags
/// (such as `--archive` or `--base-url`) without signed-only flags, it routes to archive staging;
/// when passed with signed-only flags or without archive flags, it routes to the signed updater
/// pipeline (which fails closed by default unless `GOAT2_ALLOW_UNTRUSTED_UPDATE_KEYS=1`).
pub fn has_signed_update_args(args: &[String]) -> bool {
    if has_exclusive_signed_update_args(args) {
        return true;
    }
    if has_archive_update_args(args) {
        return false;
    }
    args.iter().any(|arg| arg == "--public-key")
}

pub(super) fn allow_untrusted_update_keys_from_env() -> bool {
    std::env::var(ALLOW_UNTRUSTED_UPDATE_KEYS_ENV).as_deref() == Ok("1")
}

/// Parse `goat2-host update` arguments for the Ed25519-signed atomic updater pipeline.
///
/// Fails closed if required flags (`--manifest`, `--candidate`, `--target`) are missing, if
/// incompatible/unknown flags are provided, or if production CLI attempts to supply inline
/// `--public-key` or an arbitrary `--keyring` path outside the owner-only pinned keyring at
/// `<data_dir>/release-keyring.json` (unless `GOAT2_ALLOW_UNTRUSTED_UPDATE_KEYS=1` is set for
/// dev/testing).
pub fn parse_signed_update_args(args: Vec<String>) -> Result<SignedUpdateCliOptions, String> {
    parse_signed_update_args_with_policy(args, allow_untrusted_update_keys_from_env())
}

/// Parse `goat2-host update` signed arguments with an explicit `allow_untrusted_keys` policy flag.
pub fn parse_signed_update_args_with_policy(
    args: Vec<String>,
    allow_untrusted_keys: bool,
) -> Result<SignedUpdateCliOptions, String> {
    let mut data_dir: Option<PathBuf> = None;
    let mut manifest_path: Option<PathBuf> = None;
    let mut candidate_path: Option<PathBuf> = None;
    let mut target_path: Option<PathBuf> = None;
    let mut keyring_path: Option<PathBuf> = None;
    let mut inline_public_keys: Vec<(String, String)> = Vec::new();
    let mut current_version: Option<String> = None;
    let mut expected_target_triple: Option<String> = None;
    let mut skip_health_check = false;
    let mut mldsa65_policy = crate::update::pq::policy_from_env()?;

    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--data-dir" => {
                data_dir = Some(iter.next().ok_or("--data-dir needs a value")?.into());
            }
            "--manifest" => {
                manifest_path = Some(iter.next().ok_or("--manifest needs a value")?.into());
            }
            "--candidate" => {
                candidate_path = Some(iter.next().ok_or("--candidate needs a value")?.into());
            }
            "--target" => {
                target_path = Some(iter.next().ok_or("--target needs a value")?.into());
            }
            "--keyring" => {
                keyring_path = Some(iter.next().ok_or("--keyring needs a value")?.into());
            }
            "--public-key" => {
                let raw = iter.next().ok_or("--public-key needs a value")?;
                let (key_id, encoded) = raw
                    .split_once('=')
                    .ok_or("--public-key must be formatted as <key_id>=<hex_or_base64>")?;
                if key_id.is_empty() || encoded.is_empty() {
                    return Err(
                        "--public-key must be formatted as <key_id>=<hex_or_base64>".to_owned()
                    );
                }
                inline_public_keys.push((key_id.to_owned(), encoded.to_owned()));
            }
            "--current-version" => {
                current_version = Some(iter.next().ok_or("--current-version needs a value")?);
            }
            "--target-triple" => {
                expected_target_triple = Some(iter.next().ok_or("--target-triple needs a value")?);
            }
            "--skip-health-check" => {
                skip_health_check = true;
            }
            "--mldsa65-policy" => {
                mldsa65_policy = Some(crate::update::pq::Policy::parse(
                    &iter.next().ok_or("--mldsa65-policy needs a value")?,
                )?);
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }

    let data_dir = crate::config::resolve_data_dir(data_dir)?;
    let manifest_path = manifest_path.ok_or("signed update requires --manifest <path>")?;
    let candidate_path = candidate_path.ok_or("signed update requires --candidate <path>")?;
    let target_path = target_path.ok_or("signed update requires --target <path>")?;

    let trusted_keyring = default_trusted_keyring_path(&data_dir);
    if !inline_public_keys.is_empty() && !allow_untrusted_keys {
        return Err(format!(
            "--public-key is disabled by default; install an owner-only trusted keyring at {} \
             (or set {ALLOW_UNTRUSTED_UPDATE_KEYS_ENV}=1 for dev/testing only)",
            trusted_keyring.display()
        ));
    }

    let resolved_keyring_path = match keyring_path {
        Some(path) => {
            let abs = std::path::absolute(&path).map_err(|e| format!("keyring path: {e}"))?;
            if !allow_untrusted_keys && abs != trusted_keyring {
                return Err(format!(
                    "--keyring must point to the pinned trusted keyring {} \
                     (set {ALLOW_UNTRUSTED_UPDATE_KEYS_ENV}=1 for dev/testing overrides)",
                    trusted_keyring.display()
                ));
            }
            Some(abs)
        }
        None if inline_public_keys.is_empty() => {
            if fs::symlink_metadata(&trusted_keyring).is_ok() {
                Some(trusted_keyring)
            } else {
                return Err(format!(
                    "signed update requires an owner-only trusted keyring at {}",
                    trusted_keyring.display()
                ));
            }
        }
        None => None,
    };

    let current_version = current_version.unwrap_or_else(|| {
        let host_ver = goat2_host_kit::build_info::version();
        let candidate = host_ver
            .strip_prefix("goat2-v")
            .or_else(|| host_ver.strip_prefix("goat2-dryrun-v"))
            .unwrap_or(&host_ver);
        if SemVer::parse(candidate).is_ok() {
            candidate.to_owned()
        } else {
            "0.0.0".to_owned()
        }
    });
    let expected_target_triple = expected_target_triple.unwrap_or_else(current_target_triple);

    Ok(SignedUpdateCliOptions {
        data_dir,
        manifest_path: std::path::absolute(&manifest_path)
            .map_err(|e| format!("manifest path: {e}"))?,
        candidate_path: std::path::absolute(&candidate_path)
            .map_err(|e| format!("candidate path: {e}"))?,
        target_path: std::path::absolute(&target_path).map_err(|e| format!("target path: {e}"))?,
        keyring_path: resolved_keyring_path,
        inline_public_keys,
        current_version,
        expected_target_triple,
        skip_health_check,
        allow_untrusted_keys,
        mldsa65_policy,
    })
}

/// Decode a 32-byte Ed25519 public key from 64-char hex or base64 (standard or URL-safe).
pub fn decode_ed25519_public_key(
    encoded: &str,
) -> Result<[u8; ED25519_PUBLIC_KEY_LEN], UpdaterError> {
    if encoded.is_empty() || encoded.len() > 128 || !encoded.is_ascii() {
        return Err(UpdaterError::InvalidKeyring(
            "malformed Ed25519 public key encoding",
        ));
    }
    if encoded.len() == ED25519_PUBLIC_KEY_LEN * 2
        && encoded.bytes().all(|b| b.is_ascii_hexdigit())
        && let Some(bytes) = decode_hex_fixed::<ED25519_PUBLIC_KEY_LEN>(encoded)
    {
        return Ok(bytes);
    }
    for engine in [&STANDARD, &STANDARD_NO_PAD, &URL_SAFE, &URL_SAFE_NO_PAD] {
        if let Ok(decoded) = engine.decode(encoded)
            && decoded.len() == ED25519_PUBLIC_KEY_LEN
        {
            let mut out = [0u8; ED25519_PUBLIC_KEY_LEN];
            out.copy_from_slice(&decoded);
            return Ok(out);
        }
    }
    Err(UpdaterError::InvalidKeyring(
        "malformed Ed25519 public key encoding",
    ))
}

pub(super) fn read_regular_metadata_file(
    path: &Path,
    action: &'static str,
) -> Result<Vec<u8>, UpdaterError> {
    let meta = fs::symlink_metadata(path).map_err(|source| UpdaterError::Io { action, source })?;
    if meta.file_type().is_symlink() {
        return Err(UpdaterError::UnsafePath {
            path: path.to_path_buf(),
            reason: "symlink metadata file rejected",
        });
    }
    if !meta.file_type().is_file() {
        return Err(UpdaterError::UnsafePath {
            path: path.to_path_buf(),
            reason: "metadata path is not a regular file",
        });
    }
    let file = open_regular_readonly_nofollow(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_METADATA_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| UpdaterError::Io { action, source })?;
    if bytes.len() as u64 > MAX_METADATA_FILE_BYTES {
        return Err(UpdaterError::SizeMismatch {
            expected: MAX_METADATA_FILE_BYTES,
            actual: bytes.len() as u64,
        });
    }
    Ok(bytes)
}

/// Load and strictly parse an [`UpdateManifest`] JSON file (rejecting symlinks and unknown fields).
pub fn load_manifest_from_file(path: &Path) -> Result<UpdateManifest, UpdaterError> {
    let bytes = read_regular_metadata_file(path, "read update manifest")?;
    serde_json::from_slice::<UpdateManifest>(&bytes).map_err(|_| UpdaterError::InvalidManifest {
        field: "manifest",
        reason: "invalid JSON or unknown manifest fields",
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct KeyringFileEntry {
    key_id: String,
    public_key: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum KeyringFileFormat {
    List(Vec<KeyringFileEntry>),
    Wrapped { keys: Vec<KeyringFileEntry> },
}

/// Load a pinned [`TrustedKeyring`] from an owner-only regular non-symlink JSON keyring file
/// (either an array of `{ "key_id", "public_key" }` objects or `{ "keys": [...] }`).
///
/// On Unix, rejects group- or world-writable keyring files (`mode & 0o022 != 0`).
pub fn load_keyring_from_file(path: &Path) -> Result<TrustedKeyring, UpdaterError> {
    let meta = fs::symlink_metadata(path).map_err(|source| UpdaterError::Io {
        action: "stat signing keyring",
        source,
    })?;
    if meta.file_type().is_symlink() {
        return Err(UpdaterError::UnsafePath {
            path: path.to_path_buf(),
            reason: "symlink keyring file rejected",
        });
    }
    if !meta.file_type().is_file() {
        return Err(UpdaterError::UnsafePath {
            path: path.to_path_buf(),
            reason: "keyring path is not a regular file",
        });
    }
    let file = open_regular_readonly_nofollow(path)?;
    // Windows: the keyring decides which keys an update trusts, so nobody but this user, SYSTEM and
    // Administrators may be able to change it (issue #4762), the rule the Unix branch below applies with
    // the owner and mode bits. The check reads the descriptor on a pinned handle of the same file.
    #[cfg(windows)]
    {
        use goat2_host_kit::owner_acl::{Kind, Pinned};
        let pinned =
            Pinned::open_readonly(path, Kind::File).map_err(|source| UpdaterError::Io {
                action: "pin signing keyring",
                source,
            })?;
        let same = pinned.same_file(&file).map_err(|source| UpdaterError::Io {
            action: "compare signing keyring handles",
            source,
        })?;
        if !same {
            return Err(UpdaterError::UnsafePath {
                path: path.to_path_buf(),
                reason: "keyring file changed while it was opened",
            });
        }
        let writer = pinned.foreign_writer().map_err(|source| UpdaterError::Io {
            action: "read signing keyring ACL",
            source,
        })?;
        if writer.is_some() {
            return Err(UpdaterError::UnsafePath {
                path: path.to_path_buf(),
                reason: "trusted keyring file must not be writable by other accounts",
            });
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let fmeta = file.metadata().map_err(|source| UpdaterError::Io {
            action: "fstat signing keyring",
            source,
        })?;
        if !fmeta.file_type().is_file() {
            return Err(UpdaterError::UnsafePath {
                path: path.to_path_buf(),
                reason: "opened keyring descriptor is not a regular file",
            });
        }
        // SAFETY: `geteuid` is an immutable process identity query with no memory side effects.
        let current_uid = unsafe { libc::geteuid() };
        let owner_uid = fmeta.uid();
        if owner_uid != current_uid && owner_uid != 0 {
            return Err(UpdaterError::UnsafePath {
                path: path.to_path_buf(),
                reason: "trusted keyring file must be owned by the current user or root",
            });
        }
        if fmeta.permissions().mode() & 0o022 != 0 {
            return Err(UpdaterError::UnsafePath {
                path: path.to_path_buf(),
                reason: "trusted keyring file must not be group- or world-writable",
            });
        }
    }
    let mut bytes = Vec::new();
    file.take(MAX_METADATA_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| UpdaterError::Io {
            action: "read signing keyring",
            source,
        })?;
    if bytes.len() as u64 > MAX_METADATA_FILE_BYTES {
        return Err(UpdaterError::SizeMismatch {
            expected: MAX_METADATA_FILE_BYTES,
            actual: bytes.len() as u64,
        });
    }
    let parsed: KeyringFileFormat = serde_json::from_slice(&bytes)
        .map_err(|_| UpdaterError::InvalidKeyring("invalid keyring JSON"))?;
    let entries = match parsed {
        KeyringFileFormat::List(list) | KeyringFileFormat::Wrapped { keys: list } => list,
    };
    let mut keys = Vec::with_capacity(entries.len());
    for entry in entries {
        keys.push(TrustedSigningKey {
            key_id: entry.key_id,
            public_key: decode_ed25519_public_key(&entry.public_key)?,
        });
    }
    TrustedKeyring::new(keys)
}

pub(super) fn build_keyring_from_cli(
    options: &SignedUpdateCliOptions,
) -> Result<TrustedKeyring, UpdaterError> {
    if !options.allow_untrusted_keys {
        if !options.inline_public_keys.is_empty() {
            return Err(UpdaterError::InvalidKeyring(
                "inline --public-key is disabled unless GOAT2_ALLOW_UNTRUSTED_UPDATE_KEYS=1",
            ));
        }
        let trusted = default_trusted_keyring_path(&options.data_dir);
        if options.keyring_path.as_deref() != Some(trusted.as_path()) {
            return Err(UpdaterError::UnsafePath {
                path: options.keyring_path.clone().unwrap_or(trusted),
                reason: "keyring path must match pinned <data_dir>/release-keyring.json",
            });
        }
    }
    let mut keys: Vec<TrustedSigningKey> = Vec::new();
    if let Some(keyring_path) = &options.keyring_path {
        let from_file = load_keyring_from_file(keyring_path)?;
        keys.extend(from_file.keys.into_values());
    }
    for (key_id, encoded) in &options.inline_public_keys {
        keys.push(TrustedSigningKey {
            key_id: key_id.clone(),
            public_key: decode_ed25519_public_key(encoded)?,
        });
    }
    TrustedKeyring::new(keys)
}

#[cfg(unix)]
pub(super) const FORBIDDEN_TARGET_DIR_PREFIXES: &[&str] = &[
    "/etc",
    "/private/etc",
    "/System",
    "/Library",
    "/sbin",
    "/usr/sbin",
    "/bin",
    "/usr/bin",
    "/boot",
    "/proc",
    "/sys",
    "/dev",
];

pub(super) fn validate_cli_target_path(
    target_path: &Path,
    data_dir: &Path,
) -> Result<(), UpdaterError> {
    let (parent, _) = split_target_parent_and_name(target_path)?;

    let parent_meta = fs::symlink_metadata(parent).map_err(|source| UpdaterError::Io {
        action: "stat target parent directory",
        source,
    })?;
    if parent_meta.file_type().is_symlink() || !parent_meta.file_type().is_dir() {
        return Err(UpdaterError::UnsafePath {
            path: parent.to_path_buf(),
            reason: "target parent must be a real directory (not a symlink)",
        });
    }

    let target_meta = fs::symlink_metadata(target_path).map_err(|source| UpdaterError::Io {
        action: "stat target binary",
        source,
    })?;
    if target_meta.file_type().is_symlink() {
        return Err(UpdaterError::UnsafePath {
            path: target_path.to_path_buf(),
            reason: "symlink target rejected",
        });
    }
    if !target_meta.file_type().is_file() {
        return Err(UpdaterError::UnsafePath {
            path: target_path.to_path_buf(),
            reason: "target must be an existing regular file",
        });
    }

    let canon_parent = fs::canonicalize(parent).map_err(|source| UpdaterError::Io {
        action: "canonicalize target parent directory",
        source,
    })?;

    #[cfg(unix)]
    {
        if canon_parent == Path::new("/") {
            return Err(UpdaterError::UnsafePath {
                path: target_path.to_path_buf(),
                reason: "refusing to overwrite binary directly in filesystem root",
            });
        }
        for forbidden in FORBIDDEN_TARGET_DIR_PREFIXES {
            if canon_parent.starts_with(forbidden) {
                return Err(UpdaterError::UnsafePath {
                    path: target_path.to_path_buf(),
                    reason: "refusing to update target inside protected system directory",
                });
            }
        }
    }

    let mut allowed_prefixes: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(exe_dir) = exe.parent()
    {
        allowed_prefixes.push(fs::canonicalize(exe_dir).unwrap_or_else(|_| exe_dir.to_path_buf()));
    }
    allowed_prefixes.push(fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf()));
    if let Some(home) = crate::config::home_dir() {
        allowed_prefixes.push(fs::canonicalize(&home).unwrap_or(home));
    }
    #[cfg(unix)]
    {
        for prefix in ["/usr/local/bin", "/opt"] {
            let p = Path::new(prefix);
            if p.exists() {
                allowed_prefixes.push(fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()));
            }
        }
    }

    if !allowed_prefixes
        .iter()
        .any(|prefix| canon_parent.starts_with(prefix))
    {
        return Err(UpdaterError::UnsafePath {
            path: target_path.to_path_buf(),
            reason: "target binary must reside in current executable directory, data-dir, home, or an allowed install prefix",
        });
    }

    Ok(())
}

pub(super) fn default_binary_health_check(
    installed: &Path,
    expected_version: &str,
) -> Result<(), String> {
    let program = installed
        .to_str()
        .ok_or_else(|| "installed binary path is not valid UTF-8".to_owned())?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    // Windows: a scanner may hold the just-installed binary for a moment (os error 5/32/33, #4763).
    let mut lock_waits = crate::lock_retry::BACKOFF.iter();
    let output = loop {
        // std output()'s stdio; each attempt spawns under the host's spawn lock
        // (goat2_engine_api::spawn_guard), the wait and the retry sleep outside it.
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        let mut probe = std::process::Command::new(program);
        probe.no_console_window();
        probe
            .arg("version")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        match goat2_engine_api::spawn_guard::spawn_locked(|| probe.spawn())
            .and_then(std::process::Child::wait_with_output)
        {
            Err(err) if err.raw_os_error() == Some(26) && std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(err) if crate::lock_retry::is_transient_lock(&err) => match lock_waits.next() {
                Some(wait) => std::thread::sleep(*wait),
                None => return Err(format!("failed to execute updated binary: {err}")),
            },
            result => {
                break result.map_err(|err| format!("failed to execute updated binary: {err}"))?;
            }
        }
    };
    if !output.status.success() {
        return Err(format!(
            "updated binary `version` exited with status {}",
            output.status
        ));
    }
    let body: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|_| "updated binary `version` returned invalid JSON".to_owned())?;
    let reported = body["version"]
        .as_str()
        .ok_or_else(|| "updated binary `version` JSON missing `version` string".to_owned())?;
    if reported.strip_prefix("goat2-v").unwrap_or(reported)
        != expected_version
            .strip_prefix("goat2-v")
            .unwrap_or(expected_version)
    {
        return Err(format!(
            "updated binary reported version `{reported}`, expected `{expected_version}`"
        ));
    }
    Ok(())
}

/// ML-DSA-65 gate of the signed manifest pipeline. Its manifests carry an Ed25519 signature only,
/// so they are accepted only where the policy is prefer (phase 1: Ed25519 alone is acceptable);
/// stable builds and hosts set to require refuse them before anything is read or staged.
pub fn signed_manifest_mldsa_gate(
    channel: Option<crate::update::release_source::Channel>,
    requested: Option<crate::update::pq::Policy>,
) -> Result<(), UpdaterError> {
    match crate::update::pq::policy_for(channel, requested).map_err(UpdaterError::MlDsaPolicy)? {
        crate::update::pq::Policy::Prefer => Ok(()),
        crate::update::pq::Policy::Require => Err(UpdaterError::MlDsaRequired),
    }
}

pub(super) fn signed_manifest_mldsa_gate_here(
    options: &SignedUpdateCliOptions,
) -> Result<(), UpdaterError> {
    signed_manifest_mldsa_gate(
        crate::update::release_source::channel_of(&goat2_host_kit::build_info::version()),
        options.mldsa65_policy,
    )
}

/// Execute an Ed25519-signed atomic binary update from CLI options using the default post-swap
/// health check (or skipping the subprocess health check if `skip_health_check` is set). The hosts
/// in `home` end their fenced sessions first.
pub fn run_signed_cli_update(
    options: &SignedUpdateCliOptions,
    home: Option<PathBuf>,
) -> Result<UpdateReceipt, UpdaterError> {
    signed_manifest_mldsa_gate_here(options)?;
    validate_cli_target_path(&options.target_path, &options.data_dir)?;
    let skip = options.skip_health_check;
    let manifest = load_manifest_from_file(&options.manifest_path)?;
    let expected_version = manifest.version.clone();
    let keyring = build_keyring_from_cli(options)?;
    let updater = AtomicBinaryUpdater::new();
    let _ended = end_sessions_for(&updater, options, home.as_deref(), &manifest, &keyring)?;
    updater.stage_and_apply(
        &options.target_path,
        &options.candidate_path,
        &manifest,
        &keyring,
        &options.current_version,
        &options.expected_target_triple,
        |installed| {
            if skip {
                Ok(())
            } else {
                default_binary_health_check(installed, &expected_version)
            }
        },
    )
}

/// Execute an Ed25519-signed atomic binary update from CLI options with a custom post-swap
/// health-check callback.
pub fn run_signed_cli_update_with_health_check<F>(
    options: &SignedUpdateCliOptions,
    home: Option<PathBuf>,
    health_check: F,
) -> Result<UpdateReceipt, UpdaterError>
where
    F: FnOnce(&Path) -> Result<(), String>,
{
    signed_manifest_mldsa_gate_here(options)?;
    validate_cli_target_path(&options.target_path, &options.data_dir)?;
    let manifest = load_manifest_from_file(&options.manifest_path)?;
    let keyring = build_keyring_from_cli(options)?;
    let updater = AtomicBinaryUpdater::new();
    let _ended = end_sessions_for(&updater, options, home.as_deref(), &manifest, &keyring)?;
    updater.stage_and_apply(
        &options.target_path,
        &options.candidate_path,
        &manifest,
        &keyring,
        &options.current_version,
        &options.expected_target_triple,
        health_check,
    )
}

/// Only an update that is genuine ends the sessions of agents. [AtomicBinaryUpdater::stage_and_apply] checks everything again.
fn end_sessions_for(
    updater: &AtomicBinaryUpdater,
    options: &SignedUpdateCliOptions,
    home: Option<&Path>,
    manifest: &UpdateManifest,
    keyring: &TrustedKeyring,
) -> Result<crate::update::end_sessions::FencedSessionsEnded, UpdaterError> {
    updater.check_manifest(
        manifest,
        keyring,
        &options.current_version,
        &options.expected_target_triple,
    )?;
    verify_file_sha256(
        &options.candidate_path,
        &manifest.sha256,
        manifest.size_bytes,
    )?;
    crate::update::end_sessions::end_fenced_sessions(home)
        .map_err(|error| io_error("end fenced sessions", error))
}

fn io_error(action: &'static str, error: String) -> UpdaterError {
    let source = std::io::Error::other(error);
    UpdaterError::Io { action, source }
}

pub(super) fn remove_if_exists(path: &Path, action: &'static str) -> Result<(), UpdaterError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(UpdaterError::Io { action, source }),
    }
}

pub(super) fn sync_parent_dir(path: &Path) {
    #[cfg(unix)]
    if let Some(parent) = path.parent()
        && let Ok(dir) = File::open(parent)
    {
        let _ = dir.sync_all();
    }
    #[cfg(not(unix))]
    let _ = path;
}
