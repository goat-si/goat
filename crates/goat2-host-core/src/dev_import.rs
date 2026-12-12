//! Person-only import of non-secret configuration from a local GOAT 2 (Dev) data directory into a
//! Nightly or Release host (`~/.goat2`).
//!
//! Safety and read-only containment checks (`O_NOFOLLOW`, `realpath` inside `source_root`,
//! regular-file check, `(ino, dev)` match) are adapted from GOAT v1
//! `apps/desktop/src/app/DesktopChannelStateMigration.ts:199-231` @ `916b5ccc1b2`.
//!
//! Unlike v1's automatic pre-boot directory copy, GOAT 2 runs this only on explicit owner request
//! (local UI or owner-paired Pen device under v1 `AuthStandardClientScopes` -> `settings:write`,
//! plus `providers:manage` for provider-instance writes; never exposed to MCP agents or below-owner
//! trust levels):
//! - Never modifies, locks, or touches any file in the Dev source directory.
//! - Never overwrites an existing target file (`settings.json`, `provider-instances.json`,
//!   `projects.json`, `approved-setup-scripts.json`).
//! - Never copies secrets (`secrets/`, `provider-secrets.json`, `mcp-keys/`), provider login homes
//!   (`provider-homes/`), Pen state (`pen/`, `mesh-cache.json`, `phones.json`, `device-id`), or
//!   threads (`threads/`, `cards.sqlite`, `search.sqlite`, `bots/`).

use std::collections::HashSet;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use goat2_contracts::{
    DevImportReport, DevImportSectionStatus, DevImportStatus, HostSettings, HostSettingsFile,
    McpServerConfig, Project, ProjectId, ProjectText, ProjectsFile,
};
use goat2_mesh::pen::PenChannel;
use serde::{Deserialize, Serialize};

use crate::core::Host;
use crate::pen_service::pen_channel;
use crate::projects::{PROJECTS_FILE_NAME, paths as project_paths};
use crate::providers::settings as provider_settings;
use crate::providers::{ProviderInstance, valid_instance_id};
use crate::worktree::setup_script::{
    APPROVED_SETUP_SCRIPTS_FILE, ApprovedScriptDigests, has_existing_approved_setup_scripts,
    import_approved_setup_scripts_if_absent,
};

/// Environment override for locating the GOAT 2 (Dev) source data directory (used by tests and
/// custom local setups; unset auto-discovers `~/.goat2-dev` only for the default `~/.goat2` home).
pub const DEV_DATA_DIR_ENV: &str = "GOAT2_DEV_DATA_DIR";

/// Target-side marker file tracking whether the one-time first-run offer was dismissed or imported.
pub const DEV_IMPORT_STATE_FILE: &str = "dev-import-state.json";

const DEV_IMPORT_STATE_VERSION: u32 = 1;
const SETTINGS_FILE_NAME: &str = "settings.json";
const PROVIDER_INSTANCES_FILE_NAME: &str = "provider-instances.json";
const MAX_IMPORT_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_STATE_FILE_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DevImportStateFile {
    version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dismissed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    imported_at: Option<String>,
    /// Legacy single source dir field (kept for compatibility with earlier state files).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_data_dir: Option<String>,
    /// Append-only list of canonical Dev source data dirs imported into this home, persisted
    /// BEFORE publishing `projects.json` so cross-home snapshot cleanup never loses prior homes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    source_data_dirs: Vec<String>,
}

impl DevImportStateFile {
    fn empty() -> Self {
        Self {
            version: DEV_IMPORT_STATE_VERSION,
            dismissed_at: None,
            imported_at: None,
            source_data_dir: None,
            source_data_dirs: Vec::new(),
        }
    }

    fn record_source_dir(&mut self, source_root: &Path) {
        let recorded = source_root.to_string_lossy().into_owned();
        if !self.source_data_dirs.iter().any(|s| s == &recorded) {
            self.source_data_dirs.push(recorded);
        }
        if let Some(legacy) = self.source_data_dir.take()
            && !legacy.trim().is_empty()
            && !self.source_data_dirs.iter().any(|s| s == &legacy)
        {
            self.source_data_dirs.push(legacy);
        }
    }
}

/// Errors from dev-import operations. Messages are fixed strings and never echo secrets or raw
/// file values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DevImportError {
    Unavailable(String),
    Internal(String),
}

impl std::fmt::Display for DevImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(msg) | Self::Internal(msg) => f.write_str(msg),
        }
    }
}

pub(crate) fn user_home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Strip Windows verbatim prefix (`\\?\`) while preserving UNC roots (`\\?\UNC\server\share` ->
/// `\\server\share`) so canonicalized and lexically-normalized paths compare consistently across
/// platforms.
fn strip_verbatim(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(s) = path.to_str() {
            if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
                return PathBuf::from(format!(r"\\{unc}"));
            }
            if let Some(rest) = s.strip_prefix(r"\\?\") {
                return PathBuf::from(rest);
            }
        }
    }
    path
}

/// Resolve symlinks on the nearest existing ancestor of `path` and append remaining normalized
/// components, so non-existent paths under a symlinked parent (such as `/var` -> `/private/var`
/// on macOS or a symlinked `~/.goat2-dev`) compare cleanly against a canonicalized `source_root`.
fn canonical_nearest_ancestor(path: &Path) -> PathBuf {
    let normalized = crate::worktree::directory::normalize(path);
    if let Ok(real) = std::fs::canonicalize(&normalized) {
        return strip_verbatim(real);
    }
    let mut tail = Vec::new();
    let mut cur = normalized.as_path();
    while let Some(parent) = cur.parent() {
        if let Some(name) = cur.file_name() {
            tail.push(name.to_os_string());
        }
        if let Ok(real_parent) = std::fs::canonicalize(parent) {
            let mut out = strip_verbatim(real_parent);
            for comp in tail.into_iter().rev() {
                out.push(comp);
            }
            return out;
        }
        cur = parent;
    }
    strip_verbatim(normalized)
}

fn path_inside(root: &Path, candidate: &Path) -> bool {
    candidate == root || candidate.starts_with(root)
}

/// Whether `target_data_dir` is a default Nightly (`~/.goat2`) or Stable (`~/.goat2-release`) home.
fn is_default_release_data_dir(target_data_dir: &Path) -> bool {
    let Some(home) = user_home_dir() else {
        return false;
    };
    let target = canonical_nearest_ancestor(target_data_dir);
    [".goat2", ".goat2-release"]
        .into_iter()
        .any(|dir| target == canonical_nearest_ancestor(&home.join(dir)))
}

/// Whether `target_data_dir` is the default Dev home (`~/.goat2-dev`).
fn is_default_dev_data_dir(target_data_dir: &Path) -> bool {
    let Some(home) = user_home_dir() else {
        return false;
    };
    let default_dir = canonical_nearest_ancestor(&home.join(".goat2-dev"));
    canonical_nearest_ancestor(target_data_dir) == default_dir
}

/// Discover sibling GOAT 2 data dirs for cross-home fork snapshot protection (v1 `otherGoatHomes.ts`).
fn sibling_snapshot_homes(
    target_data_dir: &Path,
    explicit_dev_dir: Option<&Path>,
) -> Result<Vec<PathBuf>, ()> {
    let target_root = canonical_nearest_ancestor(target_data_dir);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut push_distinct = |candidate: PathBuf| {
        let resolved = canonical_nearest_ancestor(&candidate);
        if path_inside(&resolved, &target_root) || path_inside(&target_root, &resolved) {
            return;
        }
        if seen.insert(resolved.clone()) {
            out.push(resolved);
        }
    };

    if let Some(dev_dir) = resolve_dev_source_dir(target_data_dir, explicit_dev_dir) {
        push_distinct(dev_dir);
    }
    if pen_channel(target_data_dir) == PenChannel::Dev
        && is_default_dev_data_dir(target_data_dir)
        && let Some(home) = user_home_dir()
    {
        for dir_name in [".goat2", ".goat2-release"] {
            let release_dir = home.join(dir_name);
            if let Ok(real) = std::fs::canonicalize(&release_dir) {
                let real = strip_verbatim(real);
                if real.is_dir() {
                    push_distinct(real);
                }
            }
        }
    }
    let state = read_state_file(target_data_dir)?;
    if let Some(recorded) = state.source_data_dir
        && !recorded.trim().is_empty()
    {
        push_distinct(PathBuf::from(recorded));
    }
    for recorded in state.source_data_dirs {
        if !recorded.trim().is_empty() {
            push_distinct(PathBuf::from(recorded));
        }
    }
    Ok(out)
}

/// True only when `reference` is absent from `target_data_dir` and every sibling GOAT 2 home;
/// fails closed (`false`) if state or any home's launches cannot be read.
pub(crate) fn snapshot_ref_unreferenced_across_homes<E>(
    target_data_dir: &Path,
    explicit_dev_dir: Option<&Path>,
    reference: &str,
    read_refs: impl Fn(&Path) -> Result<HashSet<String>, E>,
) -> bool {
    let Ok(own_refs) = read_refs(target_data_dir) else {
        return false;
    };
    if own_refs.contains(reference) {
        return false;
    }
    let Ok(siblings) = sibling_snapshot_homes(target_data_dir, explicit_dev_dir) else {
        return false;
    };
    siblings
        .iter()
        .all(|sibling| read_refs(sibling).is_ok_and(|refs| !refs.contains(reference)))
}

/// Resolve the local GOAT 2 (Dev) source data directory for a Nightly or Release host.
///
/// Returns `None` when:
/// - `target_data_dir` is itself a Dev data directory (`.goat2-dev`),
/// - no explicit override / `GOAT2_DEV_DATA_DIR` is set and `target_data_dir` is not the default
///   `~/.goat2` home (matching v1 `DesktopChannelStateMigration.ts:125`: custom/scratch data dirs
///   never implicitly probe a user's real `~/.goat2-dev`),
/// - the Dev data directory does not exist on this machine, or
/// - the resolved Dev directory equals or overlaps with `target_data_dir`.
pub fn resolve_dev_source_dir(
    target_data_dir: &Path,
    explicit_override: Option<&Path>,
) -> Option<PathBuf> {
    if pen_channel(target_data_dir) == PenChannel::Dev {
        return None;
    }
    let candidate = explicit_override
        .map(Path::to_path_buf)
        .or_else(|| {
            std::env::var_os(DEV_DATA_DIR_ENV)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| {
            if is_default_release_data_dir(target_data_dir) {
                user_home_dir().map(|home| home.join(".goat2-dev"))
            } else {
                None
            }
        })?;

    let source_root = strip_verbatim(std::fs::canonicalize(&candidate).ok()?);
    if !source_root.is_dir() {
        return None;
    }
    let target_root = canonical_nearest_ancestor(target_data_dir);
    if path_inside(&source_root, &target_root) || path_inside(&target_root, &source_root) {
        return None;
    }
    Some(source_root)
}

fn is_single_file_name(name: &str) -> bool {
    let mut comps = Path::new(name).components();
    matches!(comps.next(), Some(Component::Normal(_))) && comps.next().is_none()
}

fn is_regular_source_file(source_root: &Path, file_name: &str) -> bool {
    if !is_single_file_name(file_name) {
        return false;
    }
    let path = source_root.join(file_name);
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return false;
    }
    std::fs::canonicalize(&path)
        .ok()
        .map(strip_verbatim)
        .is_some_and(|resolved| resolved.starts_with(source_root))
}

/// Read one regular file directly inside `root` without following any symlink
/// (adapted from v1 `DesktopChannelStateMigration.ts:199-231` `copyFileWithin`).
fn read_regular_file_within(
    root: &Path,
    file_name: &str,
    max_bytes: u64,
    label: &str,
) -> Result<Option<Vec<u8>>, String> {
    if !is_single_file_name(file_name) {
        return Err(format!("invalid file name: {file_name}"));
    }
    let path = root.join(file_name);
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(format!("could not inspect {file_name} in {label}")),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(format!(
            "{file_name} in {label} is a link or not a regular file"
        ));
    }

    let mut open_opts = std::fs::OpenOptions::new();
    open_opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open_opts.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = open_opts
        .open(&path)
        .map_err(|_| format!("could not open {file_name} in {label}"))?;
    let opened = file
        .metadata()
        .map_err(|_| format!("could not stat {file_name} in {label}"))?;
    if !opened.is_file() {
        return Err(format!("{file_name} in {label} is not a regular file"));
    }
    if opened.len() > max_bytes {
        return Err(format!("{file_name} in {label} exceeds the maximum size"));
    }
    let resolved = strip_verbatim(
        std::fs::canonicalize(&path)
            .map_err(|_| format!("could not resolve {file_name} in {label}"))?,
    );
    if !resolved.starts_with(root) {
        return Err(format!("{file_name} resolves outside the {label} folder"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let at_resolved = std::fs::metadata(&resolved)
            .map_err(|_| format!("could not stat resolved {file_name} in {label}"))?;
        if at_resolved.ino() != opened.ino() || at_resolved.dev() != opened.dev() {
            return Err(format!("{file_name} changed while being read"));
        }
    }

    let mut buf = Vec::new();
    let mut limited = file.by_ref().take(max_bytes + 1);
    limited
        .read_to_end(&mut buf)
        .map_err(|_| format!("could not read {file_name} in {label}"))?;
    if buf.len() as u64 > max_bytes {
        return Err(format!("{file_name} in {label} exceeds the maximum size"));
    }
    Ok(Some(buf))
}

fn read_source_file_within(source_root: &Path, file_name: &str) -> Result<Option<Vec<u8>>, String> {
    read_regular_file_within(
        source_root,
        file_name,
        MAX_IMPORT_FILE_BYTES,
        "GOAT 2 (Dev)",
    )
}

fn source_has_usable_approved_scripts(source_root: &Path) -> bool {
    let Ok(Some(bytes)) = read_source_file_within(source_root, APPROVED_SETUP_SCRIPTS_FILE) else {
        return false;
    };
    let source_path = source_root.join(APPROVED_SETUP_SCRIPTS_FILE);
    let Ok(mut parsed) = ApprovedScriptDigests::parse_bytes(&bytes, &source_path) else {
        return false;
    };
    parsed.retain_projects(|project_key| !path_points_into_source(project_key, source_root));
    parsed.entry_count() > 0
}

fn source_has_importable_files(source_root: &Path) -> bool {
    [
        SETTINGS_FILE_NAME,
        PROVIDER_INSTANCES_FILE_NAME,
        PROJECTS_FILE_NAME,
    ]
    .iter()
    .any(|name| is_regular_source_file(source_root, name))
        || source_has_usable_approved_scripts(source_root)
}

fn target_has_existing_config(target_data_dir: &Path) -> bool {
    [
        SETTINGS_FILE_NAME,
        PROVIDER_INSTANCES_FILE_NAME,
        PROJECTS_FILE_NAME,
    ]
    .iter()
    .any(|name| std::fs::symlink_metadata(target_data_dir.join(name)).is_ok())
        || has_existing_approved_setup_scripts(target_data_dir)
}

fn read_state_file(target_data_dir: &Path) -> Result<DevImportStateFile, ()> {
    let canonical_target = match std::fs::canonicalize(target_data_dir) {
        Ok(dir) => strip_verbatim(dir),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(DevImportStateFile::empty());
        }
        Err(_) => return Err(()),
    };
    match read_regular_file_within(
        &canonical_target,
        DEV_IMPORT_STATE_FILE,
        MAX_STATE_FILE_BYTES,
        "target data dir",
    ) {
        Ok(Some(bytes)) => match serde_json::from_slice::<DevImportStateFile>(&bytes) {
            Ok(state) if state.version == DEV_IMPORT_STATE_VERSION => Ok(state),
            _ => Err(()),
        },
        Ok(None) => Ok(DevImportStateFile::empty()),
        Err(_) => Err(()),
    }
}

fn save_state_file(target_data_dir: &Path, state: &DevImportStateFile) -> Result<(), String> {
    let path = target_data_dir.join(DEV_IMPORT_STATE_FILE);
    std::fs::create_dir_all(target_data_dir)
        .map_err(|_| "could not create data directory for dev import state".to_owned())?;
    let mut payload = state.clone();
    payload.version = DEV_IMPORT_STATE_VERSION;
    provider_settings::save_private(&path, &payload)
        .map_err(|_| "could not save dev import state".to_owned())
}

/// Compute the live `host_status.devImport` value for this host.
pub fn status(
    target_data_dir: &Path,
    explicit_dev_dir: Option<&Path>,
    has_threads: bool,
) -> Option<DevImportStatus> {
    let source_root = resolve_dev_source_dir(target_data_dir, explicit_dev_dir)?;
    if !source_has_importable_files(&source_root) {
        return None;
    }
    let offer_prompt = match read_state_file(target_data_dir) {
        Ok(state) => {
            state.dismissed_at.is_none()
                && state.imported_at.is_none()
                && !has_threads
                && !target_has_existing_config(target_data_dir)
        }
        // Fail quiet on an unreadable state file: never spam the first-run prompt.
        Err(()) => false,
    };
    Some(DevImportStatus {
        available: true,
        offer_prompt,
    })
}

/// Dismiss the one-time first-run offer without importing anything.
pub fn dismiss_offer(
    target_data_dir: &Path,
    explicit_dev_dir: Option<&Path>,
) -> Result<(), DevImportError> {
    if resolve_dev_source_dir(target_data_dir, explicit_dev_dir).is_none() {
        return Err(DevImportError::Unavailable(
            "No GOAT 2 (Dev) data directory is available on this machine.".into(),
        ));
    }
    let mut state = read_state_file(target_data_dir).map_err(|()| {
        DevImportError::Internal("Could not read existing dev import state.".into())
    })?;
    if state.dismissed_at.is_none() {
        state.dismissed_at = Some(crate::util::now_rfc3339());
    }
    save_state_file(target_data_dir, &state).map_err(DevImportError::Internal)
}

fn http_mcp_url_is_credential_safe(raw: &str) -> bool {
    let Ok(parsed) = url::Url::parse(raw) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    // Reject userinfo (`user:pass@host`), query strings (`?api_key=...`), and fragments (`#token=...`)
    // because HTTP MCP endpoints frequently embed credentials in URL parameters.
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return false;
    }
    goat2_secret_redaction::redact_text(raw) == raw
}

fn is_credential_flag_name(flag: &str) -> bool {
    let lowered = flag.to_ascii_lowercase();
    let trimmed = lowered.trim_start_matches('-');
    if goat2_secret_redaction::is_secret_name(trimmed) {
        return true;
    }
    const CREDENTIAL_NEEDLES: &str = "token|secret|password|passwd|auth|credential|apikey|api-key|api_key|bearer|cookie|proxy-user|proxy-header|private-key|access-key|signing-key";
    matches!(
        trimmed,
        "header" | "pass" | "pat" | "user" | "key" | "netrc-file" | "cookie-jar"
    ) || CREDENTIAL_NEEDLES
        .split('|')
        .any(|needle| trimmed.contains(needle))
}

fn arg_looks_credential_bearing(token: &str) -> bool {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return false;
    }
    if goat2_secret_redaction::redact_text(trimmed) != trimmed {
        return true;
    }
    if let Ok(parsed) = url::Url::parse(trimmed)
        && (!parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some())
    {
        return true;
    }
    if let Some(short) = trimmed.strip_prefix('-')
        && !short.starts_with('-')
        && short
            .bytes()
            .any(|b| matches!(b, b'H' | b'u' | b'U' | b'b'))
    {
        return true;
    }
    if let Some((lhs, _rhs)) = trimmed.split_once('=') {
        if is_credential_flag_name(lhs) {
            return true;
        }
    } else if trimmed.starts_with("--") && is_credential_flag_name(trimmed) {
        return true;
    }
    let lowered = trimmed.to_ascii_lowercase();
    lowered.starts_with("authorization:")
        || lowered.starts_with("bearer ")
        || lowered.starts_with("basic ")
}

fn sanitize_settings(mut settings: HostSettings) -> HostSettings {
    // External MCP server secret bytes live in `<devDataDir>/secrets/`, which is never copied.
    // Clear redacted secret-slot metadata so Nightly/Release never claims a secret exists when
    // none was copied, and drop any HTTP or stdio MCP server whose URL or arguments could carry
    // credentials across channels (requiring explicit re-entry on the target host).
    settings.mcp_servers.retain(|_, config| match config {
        McpServerConfig::Stdio {
            command, args, env, ..
        } => {
            env.clear();
            !arg_looks_credential_bearing(command)
                && !args.iter().any(|arg| arg_looks_credential_bearing(arg))
        }
        McpServerConfig::Http { url, headers, .. } => {
            headers.clear();
            http_mcp_url_is_credential_safe(url)
        }
    });
    settings
}

fn path_points_into_source(raw: &str, source_root: &Path) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let expanded = crate::worktree::home_path::expand_home_path(trimmed);
    let resolved = canonical_nearest_ancestor(&expanded);
    path_inside(source_root, &resolved)
}

fn sanitize_provider_instances(
    raw_instances: Vec<ProviderInstance>,
    source_root: &Path,
) -> Vec<ProviderInstance> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for mut inst in raw_instances {
        if !valid_instance_id(&inst.instance_id) || !seen.insert(inst.instance_id.clone()) {
            continue;
        }
        // Secrets and provider login homes are never copied.
        inst.secret_config.clear();
        inst.environment.clear();
        inst.sign_in_environment.clear();
        inst.config.retain(|key, value| {
            if provider_settings::is_secret_config_key(&inst.driver, key) {
                return false;
            }
            if matches!(
                key.as_str(),
                provider_settings::HOME_PATH
                    | provider_settings::SHADOW_HOME_PATH
                    | provider_settings::BINARY_PATH
                    | provider_settings::COMMAND_PATH
            ) && path_points_into_source(value, source_root)
            {
                return false;
            }
            if inst.driver == "opencode"
                && key == provider_settings::SERVER_URL
                && (provider_settings::validate_opencode_server_url(value).is_err()
                    || !http_mcp_url_is_credential_safe(value))
            {
                return false;
            }
            if key == provider_settings::LAUNCH_ARGS
                && provider_settings::tokenize_launch_args(value)
                    .iter()
                    .any(|arg| arg_looks_credential_bearing(arg))
            {
                return false;
            }
            if key == provider_settings::COMMAND_ARGS
                && provider_settings::parse_command_args(value)
                    .iter()
                    .any(|arg| arg_looks_credential_bearing(arg))
            {
                return false;
            }
            if goat2_secret_redaction::redact_text(value) != *value {
                return false;
            }
            true
        });
        out.push(inst);
    }
    out
}

enum Staged<T> {
    SkippedExisting,
    NotFound,
    Ready(T),
}

struct StagedProjects {
    rows: Vec<Project>,
    imported: u32,
    skipped: u32,
}

fn stage_settings(
    target_data_dir: &Path,
    source_root: &Path,
) -> Result<Staged<HostSettings>, DevImportError> {
    if std::fs::symlink_metadata(target_data_dir.join(SETTINGS_FILE_NAME)).is_ok() {
        return Ok(Staged::SkippedExisting);
    }
    let Some(bytes) = read_source_file_within(source_root, SETTINGS_FILE_NAME)
        .map_err(DevImportError::Internal)?
    else {
        return Ok(Staged::NotFound);
    };
    let parsed: HostSettingsFile = serde_json::from_slice(&bytes).map_err(|_| {
        DevImportError::Internal("GOAT 2 (Dev) settings.json could not be parsed.".into())
    })?;
    Ok(Staged::Ready(sanitize_settings(parsed.settings)))
}

fn stage_provider_instances(
    target_data_dir: &Path,
    source_root: &Path,
) -> Result<Staged<Vec<ProviderInstance>>, DevImportError> {
    if std::fs::symlink_metadata(target_data_dir.join(PROVIDER_INSTANCES_FILE_NAME)).is_ok() {
        return Ok(Staged::SkippedExisting);
    }
    let Some(bytes) = read_source_file_within(source_root, PROVIDER_INSTANCES_FILE_NAME)
        .map_err(DevImportError::Internal)?
    else {
        return Ok(Staged::NotFound);
    };
    let raw: Vec<ProviderInstance> = serde_json::from_slice(&bytes).map_err(|_| {
        DevImportError::Internal("GOAT 2 (Dev) provider-instances.json could not be parsed.".into())
    })?;
    Ok(Staged::Ready(sanitize_provider_instances(raw, source_root)))
}

fn stage_projects(
    target_data_dir: &Path,
    source_root: &Path,
) -> Result<Staged<StagedProjects>, DevImportError> {
    if std::fs::symlink_metadata(target_data_dir.join(PROJECTS_FILE_NAME)).is_ok() {
        return Ok(Staged::SkippedExisting);
    }
    let Some(bytes) = read_source_file_within(source_root, PROJECTS_FILE_NAME)
        .map_err(DevImportError::Internal)?
    else {
        return Ok(Staged::NotFound);
    };
    let parsed: ProjectsFile = serde_json::from_slice(&bytes).map_err(|_| {
        DevImportError::Internal("GOAT 2 (Dev) projects.json could not be parsed.".into())
    })?;
    let live_source_projects: Vec<_> = parsed
        .projects
        .into_iter()
        .filter(|p| p.deleted_at.is_none())
        .collect();
    if live_source_projects.is_empty() {
        return Ok(Staged::NotFound);
    }

    let now = crate::util::now_rfc3339();
    let mut rows: Vec<Project> = Vec::new();
    let mut skipped: u32 = 0;

    for src in live_source_projects {
        let expanded =
            crate::worktree::home_path::expand_home_path(src.workspace_root.as_str().trim());
        if !expanded.is_absolute() {
            skipped += 1;
            continue;
        }
        let Ok(canonical_ws) = std::fs::canonicalize(&expanded) else {
            skipped += 1;
            continue;
        };
        let canonical_ws = strip_verbatim(canonical_ws);
        if !canonical_ws.is_dir() || path_inside(source_root, &canonical_ws) {
            skipped += 1;
            continue;
        }
        let Some(ws_str) = canonical_ws.to_str() else {
            skipped += 1;
            continue;
        };
        let Ok(workspace_root) = ProjectText::parse(ws_str) else {
            skipped += 1;
            continue;
        };
        if rows
            .iter()
            .any(|existing| project_paths::same_folder(existing.workspace_root.as_str(), ws_str))
        {
            skipped += 1;
            continue;
        }

        let favicon_path = src
            .favicon_path
            .filter(|p| !path_points_into_source(p.as_str(), source_root));

        rows.push(Project {
            id: ProjectId::new(format!("project_{}", uuid::Uuid::new_v4().simple())),
            title: src.title,
            has_custom_title: src.has_custom_title,
            workspace_root,
            repository_identity: None,
            favicon_path,
            project_icon: src.project_icon,
            default_model_selection: src.default_model_selection,
            default_thread_env_mode: src.default_thread_env_mode,
            auto_pull: src.auto_pull,
            repository_actions_enabled: src.repository_actions_enabled,
            scripts: src.scripts,
            member_roots: src.member_roots,
            secrets: src.secrets,
            pinned_at: src.pinned_at,
            archived_at: src.archived_at,
            created_at: now.clone(),
            updated_at: now.clone(),
            deleted_at: None,
        });
    }

    let imported = u32::try_from(rows.len()).unwrap_or(u32::MAX);
    Ok(Staged::Ready(StagedProjects {
        rows,
        imported,
        skipped,
    }))
}

fn stage_approved_scripts(
    target_data_dir: &Path,
    source_root: &Path,
) -> Result<Staged<(ApprovedScriptDigests, u32)>, DevImportError> {
    if has_existing_approved_setup_scripts(target_data_dir) {
        return Ok(Staged::SkippedExisting);
    }
    let Some(bytes) = read_source_file_within(source_root, APPROVED_SETUP_SCRIPTS_FILE)
        .map_err(DevImportError::Internal)?
    else {
        return Ok(Staged::NotFound);
    };
    let source_path = source_root.join(APPROVED_SETUP_SCRIPTS_FILE);
    let mut parsed = ApprovedScriptDigests::parse_bytes(&bytes, &source_path).map_err(|_| {
        DevImportError::Internal(
            "GOAT 2 (Dev) approved-setup-scripts.json could not be parsed.".into(),
        )
    })?;
    // Never import approvals for paths inside Dev's own data dir (expanding `~` as well).
    parsed.retain_projects(|project_key| !path_points_into_source(project_key, source_root));
    let count = u32::try_from(parsed.entry_count()).unwrap_or(u32::MAX);
    if count == 0 {
        return Ok(Staged::NotFound);
    }
    Ok(Staged::Ready((parsed, count)))
}

/// Test pause point before an import publishes anything: (entered, release).
#[cfg(test)]
#[allow(clippy::type_complexity)]
pub(crate) static DEV_IMPORT_TEST_PAUSE: std::sync::Mutex<
    Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>,
> = std::sync::Mutex::new(None);

/// Run the person-only import from the local GOAT 2 (Dev) data directory into `host`.
///
/// Validates all present source files upfront before writing any target file. Never modifies any
/// file in the Dev source directory and never overwrites any existing target file. Caller holds
/// `Host::inner.dev_import_lock`.
pub fn run_import(
    host: &Host,
    target_data_dir: &Path,
    explicit_dev_dir: Option<&Path>,
) -> Result<DevImportReport, DevImportError> {
    let Some(source_root) = resolve_dev_source_dir(target_data_dir, explicit_dev_dir) else {
        return Err(DevImportError::Unavailable(
            "No GOAT 2 (Dev) data directory is available to import from on this machine.".into(),
        ));
    };

    // Phase 1: Validate existing target state and all present source files before writing anything.
    let _existing_state = read_state_file(target_data_dir).map_err(|()| {
        DevImportError::Internal("Could not read existing dev import state.".into())
    })?;
    let staged_settings = stage_settings(target_data_dir, &source_root)?;
    let staged_providers = stage_provider_instances(target_data_dir, &source_root)?;
    let staged_projects = stage_projects(target_data_dir, &source_root)?;
    let staged_scripts = stage_approved_scripts(target_data_dir, &source_root)?;

    #[cfg(test)]
    {
        let pause = DEV_IMPORT_TEST_PAUSE
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        if let Some((entered, release)) = pause {
            let _ = entered.send(());
            let _ = release.recv();
        }
    }
    // Phase 2: Publish each staged artifact without overwriting any existing target file.
    let settings_status = match staged_settings {
        Staged::SkippedExisting => DevImportSectionStatus::SkippedExisting,
        Staged::NotFound => DevImportSectionStatus::NotFound,
        Staged::Ready(sanitized) => {
            let mem_cfg = (
                sanitized.memory_enabled,
                sanitized.memory_sync_enabled,
                sanitized.memory_episodic_retention,
                sanitized.memory_dream_enabled,
                sanitized.memory_dream_require_l1_approval,
                sanitized.memory_semantic_enabled,
                sanitized.memory_dream_model.clone(),
            );
            // P0-01.8: an import that turns memory off revokes the frozen session memory
            // durably first, as the settings change does; when that cannot be recorded nothing
            // is imported.
            if !mem_cfg.0
                && host.inner.secrets.memory().is_enabled()
                && let Err(why) = host.inner.secrets.memory().revoke_frozen_memory()
            {
                return Err(DevImportError::Internal(format!(
                    "Could not turn memory off for the imported settings: {why}."
                )));
            }
            let wrote = host
                .inner
                .settings
                .import_if_absent(sanitized)
                .map_err(|_| {
                    DevImportError::Internal("Could not save imported settings.".into())
                })?;
            if wrote {
                host.inner.secrets.memory().update_settings_v2(
                    mem_cfg.0, mem_cfg.1, mem_cfg.2, mem_cfg.3, mem_cfg.4, mem_cfg.5,
                );
                host.inner.secrets.memory().update_dream_model(mem_cfg.6);
                // P0-01.8: the policy moved; each live session that carries the withdrawn
                // memory drops the engine's own copy of it. Messages only: the engine calls run on
                // the actors' tasks, never under the memory send fence this import holds.
                if !mem_cfg.0 {
                    host.withdraw_live_memory(None);
                }
                DevImportSectionStatus::Imported
            } else {
                DevImportSectionStatus::SkippedExisting
            }
        }
    };

    let (provider_instances_status, provider_instances_imported) = match staged_providers {
        Staged::SkippedExisting => (DevImportSectionStatus::SkippedExisting, 0),
        Staged::NotFound => (DevImportSectionStatus::NotFound, 0),
        Staged::Ready(sanitized) => match host
            .inner
            .providers
            .import_if_absent(host, sanitized)
            .map_err(|_| {
                DevImportError::Internal("Could not save imported provider instances.".into())
            })? {
            Some(count) => (DevImportSectionStatus::Imported, count),
            None => (DevImportSectionStatus::SkippedExisting, 0),
        },
    };

    let (projects_status, projects_imported, projects_skipped) = match staged_projects {
        Staged::SkippedExisting => (DevImportSectionStatus::SkippedExisting, 0, 0),
        Staged::NotFound => (DevImportSectionStatus::NotFound, 0, 0),
        Staged::Ready(staged) => {
            if staged.rows.is_empty() {
                (DevImportSectionStatus::NotFound, 0, staged.skipped)
            } else {
                // Persist this Dev source dir BEFORE publishing `projects.json` so a crash or
                // restart immediately after project publication still protects Dev's fork refs.
                let mut pre_state = read_state_file(target_data_dir).map_err(|()| {
                    DevImportError::Internal("Could not read existing dev import state.".into())
                })?;
                pre_state.record_source_dir(&source_root);
                save_state_file(target_data_dir, &pre_state).map_err(DevImportError::Internal)?;
                let projects = host.inner.forge.projects().as_ref().map_err(|_| {
                    DevImportError::Internal("Projects store is unavailable on this host.".into())
                })?;
                let wrote = projects.import_if_absent(staged.rows).map_err(|_| {
                    DevImportError::Internal("Could not save imported projects.".into())
                })?;
                if wrote {
                    (
                        DevImportSectionStatus::Imported,
                        staged.imported,
                        staged.skipped,
                    )
                } else {
                    (DevImportSectionStatus::SkippedExisting, 0, 0)
                }
            }
        }
    };

    let (approved_setup_scripts_status, approved_setup_scripts_imported) = match staged_scripts {
        Staged::SkippedExisting => (DevImportSectionStatus::SkippedExisting, 0),
        Staged::NotFound => (DevImportSectionStatus::NotFound, 0),
        Staged::Ready((parsed, count)) => {
            let wrote = import_approved_setup_scripts_if_absent(target_data_dir, &parsed).map_err(
                |_| {
                    DevImportError::Internal(
                        "Could not save imported approved setup scripts.".into(),
                    )
                },
            )?;
            if wrote {
                (DevImportSectionStatus::Imported, count)
            } else {
                (DevImportSectionStatus::SkippedExisting, 0)
            }
        }
    };

    // Phase 3: Mark offer handled while preserving all previously recorded Dev source dirs.
    let mut state = read_state_file(target_data_dir).map_err(|()| {
        DevImportError::Internal("Could not read existing dev import state.".into())
    })?;
    state.imported_at = Some(crate::util::now_rfc3339());
    if projects_status == DevImportSectionStatus::Imported {
        state.record_source_dir(&source_root);
    }
    save_state_file(target_data_dir, &state).map_err(DevImportError::Internal)?;

    Ok(DevImportReport {
        settings: settings_status,
        provider_instances: provider_instances_status,
        provider_instances_imported,
        projects: projects_status,
        projects_imported,
        projects_skipped,
        approved_setup_scripts: approved_setup_scripts_status,
        approved_setup_scripts_imported,
    })
}

#[cfg(test)]
mod memory_turn_off_path_tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                rust_sources(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    /// The production part of a source file: up to its first inline top-level
    /// `#[cfg(test)] mod name {` (a `mod name;` declaration does not end it).
    fn production(source: &str) -> &str {
        let mut at = 0;
        let mut lines = source.split_inclusive('\n').peekable();
        while let Some(line) = lines.next() {
            if line.trim_end() == "#[cfg(test)]"
                && lines
                    .peek()
                    .is_some_and(|next| next.starts_with("mod ") && next.trim_end().ends_with('{'))
            {
                return &source[..at];
            }
            at += line.len();
        }
        source
    }

    /// P0-01.8 (light check R2 P1): the import holds the memory send fence until it has finished,
    /// also when the caller that awaits it is cancelled while it runs: no memory write is admitted
    /// in between.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_cancelled_import_keeps_the_memory_send_fence_until_it_finishes() {
        use crate::core::{Host, HostOptions};
        use std::sync::Arc;
        use std::time::Duration;
        let root = tempfile::tempdir().unwrap();
        let dev_dir = root.path().join(".goat2-dev");
        let target = root.path().join(".goat2");
        std::fs::create_dir_all(&dev_dir).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(
            dev_dir.join("settings.json"),
            serde_json::to_vec(&goat2_contracts::HostSettingsFile {
                version: goat2_contracts::HOST_SETTINGS_FILE_VERSION,
                settings: goat2_contracts::HostSettings {
                    memory_enabled: false,
                    ..Default::default()
                },
            })
            .unwrap(),
        )
        .unwrap();
        let mut opts = HostOptions::new(target.clone(), 1, "t".into(), "/tmp".into());
        opts.dev_data_dir = Some(dev_dir);
        let (store, _) = crate::store::LaneAStore::open(&target).unwrap();
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(&target).unwrap(),
        )
        .unwrap();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        *super::DEV_IMPORT_TEST_PAUSE.lock().unwrap() = Some((entered_tx, release_rx));
        let caller = {
            let host = host.clone();
            tokio::spawn(async move { host.import_from_dev().await })
        };
        tokio::task::spawn_blocking(move || entered_rx.recv_timeout(Duration::from_secs(10)))
            .await
            .unwrap()
            .expect("the import runs");
        // The caller goes away while the import runs.
        caller.abort();
        let _ = caller.await;
        assert!(
            tokio::time::timeout(
                Duration::from_millis(300),
                host.inner.secrets.memory().send_fence_read()
            )
            .await
            .is_err(),
            "a memory write was admitted while the cancelled import still runs"
        );
        release_tx.send(()).unwrap();
        tokio::time::timeout(
            Duration::from_secs(10),
            host.inner.secrets.memory().send_fence_read(),
        )
        .await
        .expect("admitted once the import finished");
        assert!(
            !host.inner.secrets.memory().is_enabled(),
            "the import finished"
        );
        host.shutdown().await;
    }

    /// P0-01.8 (coordinator P2): every production path that sets the memory service's settings
    /// is listed here. One that can turn memory off revokes the frozen session memory durably
    /// first (`revoke_frozen_memory`) and refuses the change when that cannot be recorded; the
    /// startup call applies the settings the service was opened with, so it turns nothing off. A
    /// new caller fails this test until it is added here, with its revocation.
    #[test]
    fn every_memory_turn_off_path_revokes_first() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("crates dir");
        let mut sources = Vec::new();
        for krate in std::fs::read_dir(crates).expect("crates").flatten() {
            rust_sources(&krate.path().join("src"), &mut sources);
        }
        let mut callers: BTreeMap<String, usize> = BTreeMap::new();
        let mut revoking: Vec<String> = Vec::new();
        for path in sources {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            if name == "tests.rs" || name.ends_with("_tests.rs") {
                continue;
            }
            let Ok(source) = std::fs::read_to_string(&path) else {
                continue;
            };
            let code: String = production(&source)
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            let calls = code.matches("memory.update_settings(").count()
                + code.matches("memory.update_settings_v2(").count()
                + code.matches("memory().update_settings(").count()
                + code.matches("memory().update_settings_v2(").count();
            if calls == 0 {
                continue;
            }
            let rel = path
                .strip_prefix(crates)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if code.contains(".revoke_frozen_memory()") {
                revoking.push(rel.clone());
            }
            callers.insert(rel, calls);
        }
        assert_eq!(
            callers,
            BTreeMap::from([
                // Settings change (execute_9): revokes under the memory send fence, or refuses.
                (
                    "goat2-host-core/src/core/commands/execute_8_9_14.rs".to_owned(),
                    1
                ),
                // Host startup: the settings the service was opened with (no turn-off).
                ("goat2-host-core/src/core/host_open.rs".to_owned(), 1),
                // Dev import: revokes before it writes, or refuses the import.
                ("goat2-host-core/src/dev_import.rs".to_owned(), 1),
            ]),
            "a production path sets the memory settings: list it, and revoke first if it can turn memory off"
        );
        for path in [
            "goat2-host-core/src/core/commands/execute_8_9_14.rs",
            "goat2-host-core/src/dev_import.rs",
        ] {
            assert!(
                revoking.iter().any(|p| p == path),
                "{path} can turn memory off but does not revoke the frozen session memory first"
            );
        }
    }
}
