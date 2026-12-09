//! The approved setup script store (`approved-setup-scripts.json`): its in-memory form, loading,
//! saving and the one-time import.

use super::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ApprovedScriptDigestsFile {
    version: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    goat_json_seeded: bool,
    /// True ONLY on a brand-new host whose one-time startup migration wrote a 0-entry file with
    /// no prior store and no seeded projects. Any approval, revocation, edit, or Dev import clears
    /// this to `false` so revoked approvals can never be restored by a later Dev import.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    startup_seeded_empty: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    projects: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    scripts: BTreeMap<String, String>,
}

impl ApprovedScriptDigests {
    pub fn new() -> Self {
        Self::default()
    }

    /// Computes and approves the SHA-256 digest of `script` scoped to `project_root` (including
    /// any referenced local script files inside `worktree`), returning the digest.
    pub fn approve_project_script(
        &mut self,
        project_root: &Path,
        worktree: &Path,
        script: &ProjectScriptSpec,
    ) -> Result<String, ScriptDigestError> {
        let digest = compute_script_sha256_in_worktree(script, worktree)?;
        self.approve_project_digest(project_root, script.name.clone(), digest.clone());
        Ok(digest)
    }

    /// Approves an explicit SHA-256 hex digest for `(project_root, script_name)`.
    pub fn approve_project_digest(
        &mut self,
        project_root: &Path,
        script_name: impl Into<String>,
        sha256_hex: impl Into<String>,
    ) {
        self.startup_seeded_empty = false;
        let key = project_root_key(project_root);
        self.projects
            .entry(key)
            .or_default()
            .insert(script_name.into(), sha256_hex.into().to_ascii_lowercase());
    }

    /// Removes approval for `(project_root, script_name)`.
    pub fn revoke_project_script(&mut self, project_root: &Path, script_name: &str) -> bool {
        let key = project_root_key(project_root);
        let removed = self
            .projects
            .get_mut(&key)
            .is_some_and(|scripts| scripts.remove(script_name).is_some());
        if self.projects.get(&key).is_some_and(BTreeMap::is_empty) {
            self.projects.remove(&key);
        }
        if removed {
            self.startup_seeded_empty = false;
        }
        removed
    }

    /// Returns the approved digest for `(project_root, script_name)`, if present.
    pub fn expected_project_digest(&self, project_root: &Path, script_name: &str) -> Option<&str> {
        let key = project_root_key(project_root);
        self.projects
            .get(&key)
            .and_then(|scripts| scripts.get(script_name))
            .map(String::as_str)
    }

    /// Computes and approves the SHA-256 digest of a repository hook (e.g. `"post-checkout"`)
    /// scoped to `project_root`, returning the digest.
    pub fn approve_project_hook(
        &mut self,
        project_root: &Path,
        hook_name: &str,
        hook_path: &Path,
    ) -> Result<String, ScriptDigestError> {
        let digest =
            compute_file_sha256(hook_path).map_err(|err| ScriptDigestError::StoreUnreadable {
                detail: format!("could not read hook {}: {err}", hook_path.display()),
            })?;
        self.approve_project_digest(project_root, hook_approval_key(hook_name), digest.clone());
        Ok(digest)
    }

    /// Returns the approved digest for a repository hook scoped to `project_root`, if present.
    pub fn expected_project_hook_digest(
        &self,
        project_root: &Path,
        hook_name: &str,
    ) -> Option<&str> {
        self.expected_project_digest(project_root, &hook_approval_key(hook_name))
    }

    /// Computes and approves the command-only SHA-256 digest of `script`, returning the digest.
    pub fn approve_script(&mut self, script: &ProjectScriptSpec) -> String {
        self.startup_seeded_empty = false;
        let digest = compute_script_sha256(script);
        self.scripts.insert(script.name.clone(), digest.clone());
        digest
    }

    /// Approves an explicit command-only SHA-256 hex digest for `script_name`.
    pub fn approve_digest(
        &mut self,
        script_name: impl Into<String>,
        sha256_hex: impl Into<String>,
    ) {
        self.startup_seeded_empty = false;
        self.scripts
            .insert(script_name.into(), sha256_hex.into().to_ascii_lowercase());
    }

    /// Removes command-only approval for `script_name`.
    pub fn revoke_script(&mut self, script_name: &str) -> bool {
        let removed = self.scripts.remove(script_name).is_some();
        if removed {
            self.startup_seeded_empty = false;
        }
        removed
    }

    /// Returns the command-only approved digest for `script_name`, if present.
    pub fn expected_digest(&self, script_name: &str) -> Option<&str> {
        self.scripts.get(script_name).map(String::as_str)
    }

    /// Loads `<data_dir>/approved-setup-scripts.json`, distinguishing a missing file (`Ok(None)`)
    /// from a present file (`Ok(Some(_))`). Any unreadable or malformed file fails closed with
    /// [`ScriptDigestError::StoreUnreadable`].
    pub fn load_from_data_dir_optional(data_dir: &Path) -> Result<Option<Self>, ScriptDigestError> {
        let path = data_dir.join(APPROVED_SETUP_SCRIPTS_FILE);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => {
                return Err(ScriptDigestError::StoreUnreadable {
                    detail: format!("could not read {}: {err}", path.display()),
                });
            }
        };
        Self::parse_bytes(&bytes, &path).map(Some)
    }

    /// Parses and validates the JSON contents of an `approved-setup-scripts.json` file.
    pub fn parse_bytes(bytes: &[u8], path: &Path) -> Result<Self, ScriptDigestError> {
        let parsed: ApprovedScriptDigestsFile =
            serde_json::from_slice(bytes).map_err(|err| ScriptDigestError::StoreUnreadable {
                detail: format!("invalid JSON in {}: {err}", path.display()),
            })?;
        if parsed.version != APPROVED_SETUP_SCRIPTS_VERSION {
            return Err(ScriptDigestError::StoreUnreadable {
                detail: format!(
                    "unsupported version {} in {}",
                    parsed.version,
                    path.display()
                ),
            });
        }
        let mut projects = BTreeMap::new();
        for (project_key, script_map) in parsed.projects {
            let mut validated = BTreeMap::new();
            for (name, digest) in script_map {
                let normalized = digest.to_ascii_lowercase();
                if !is_valid_sha256_hex(&normalized) {
                    return Err(ScriptDigestError::StoreUnreadable {
                        detail: format!(
                            "invalid SHA-256 digest for project \"{project_key}\" script \"{name}\" in {}",
                            path.display()
                        ),
                    });
                }
                validated.insert(name, normalized);
            }
            if !validated.is_empty() {
                projects.insert(project_key, validated);
            }
        }
        let mut scripts = BTreeMap::new();
        for (name, digest) in parsed.scripts {
            let normalized = digest.to_ascii_lowercase();
            if !is_valid_sha256_hex(&normalized) {
                return Err(ScriptDigestError::StoreUnreadable {
                    detail: format!(
                        "invalid SHA-256 digest for script \"{name}\" in {}",
                        path.display()
                    ),
                });
            }
            scripts.insert(name, normalized);
        }
        Ok(Self {
            goat_json_seeded: parsed.goat_json_seeded,
            startup_seeded_empty: parsed.startup_seeded_empty
                && projects.is_empty()
                && scripts.is_empty(),
            projects,
            scripts,
        })
    }

    /// Retains only project approvals whose key satisfies `predicate`.
    pub fn retain_projects(&mut self, mut predicate: impl FnMut(&str) -> bool) {
        self.projects.retain(|key, _| predicate(key));
    }

    /// Total number of approved project script/hook digests and global script digests.
    pub fn entry_count(&self) -> usize {
        self.projects.values().map(BTreeMap::len).sum::<usize>() + self.scripts.len()
    }

    /// Loads `<data_dir>/approved-setup-scripts.json`. A missing file yields an empty approval
    /// table (which fails closed on any setup script); any unreadable or malformed file fails
    /// closed with [`ScriptDigestError::StoreUnreadable`].
    pub fn load_from_data_dir(data_dir: &Path) -> Result<Self, ScriptDigestError> {
        Ok(Self::load_from_data_dir_optional(data_dir)?.unwrap_or_default())
    }

    /// Atomically persists `<data_dir>/approved-setup-scripts.json` via write-and-rename (0600 on Unix).
    pub fn save_to_data_dir(&self, data_dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(data_dir)?;
        let path = data_dir.join(APPROVED_SETUP_SCRIPTS_FILE);
        let tmp = data_dir.join(format!(
            ".{APPROVED_SETUP_SCRIPTS_FILE}.tmp-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let payload = ApprovedScriptDigestsFile {
            version: APPROVED_SETUP_SCRIPTS_VERSION,
            goat_json_seeded: self.goat_json_seeded,
            startup_seeded_empty: self.startup_seeded_empty && self.entry_count() == 0,
            projects: self.projects.clone(),
            scripts: self.scripts.clone(),
        };
        let mut bytes = serde_json::to_vec_pretty(&payload)?;
        bytes.push(b'\n');
        let result = (|| -> std::io::Result<()> {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&tmp)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp, &path)?;
            #[cfg(unix)]
            std::fs::File::open(data_dir)?.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }

    /// Atomically persists `<data_dir>/approved-setup-scripts.json` (0600 on Unix) only if it does
    /// not already exist on disk. Returns `Ok(true)` if written, `Ok(false)` if the file already existed.
    pub fn save_to_data_dir_if_absent(&self, data_dir: &Path) -> std::io::Result<bool> {
        std::fs::create_dir_all(data_dir)?;
        let path = data_dir.join(APPROVED_SETUP_SCRIPTS_FILE);
        if std::fs::symlink_metadata(&path).is_ok() {
            return Ok(false);
        }
        let tmp = data_dir.join(format!(
            ".{APPROVED_SETUP_SCRIPTS_FILE}.tmp-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let payload = ApprovedScriptDigestsFile {
            version: APPROVED_SETUP_SCRIPTS_VERSION,
            goat_json_seeded: self.goat_json_seeded,
            startup_seeded_empty: self.startup_seeded_empty && self.entry_count() == 0,
            projects: self.projects.clone(),
            scripts: self.scripts.clone(),
        };
        let mut bytes = serde_json::to_vec_pretty(&payload)?;
        bytes.push(b'\n');
        let write_new = |dest: &Path| -> std::io::Result<()> {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(dest)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
            if let Err(err) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
                drop(file);
                let _ = std::fs::remove_file(dest);
                return Err(err);
            }
            Ok(())
        };
        if let Err(err) = write_new(&tmp) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }
        match std::fs::hard_link(&tmp, &path) {
            Ok(()) => {
                let _ = std::fs::remove_file(&tmp);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let _ = std::fs::remove_file(&tmp);
                return Ok(false);
            }
            Err(err) => {
                let _ = std::fs::remove_file(&tmp);
                return Err(err);
            }
        }
        #[cfg(unix)]
        if let Err(error) = std::fs::File::open(data_dir).and_then(|d| d.sync_all()) {
            tracing::warn!(target: "goat2_host_worktree::worktree::setup_script", %error, "approved setup scripts imported, but the folder sync failed");
        }
        Ok(true)
    }
}

/// Read `<data_dir>/approved-setup-scripts.json` without following symlinks and with a bounded
/// size cap, returning `Ok(None)` if absent, `Ok(Some(digests))` if a regular valid file, or
/// `Err(())` if symlink, non-regular, oversized, or unreadable (failing closed).
pub(super) fn load_existing_approvals_nofollow(
    data_dir: &Path,
) -> Result<Option<ApprovedScriptDigests>, ()> {
    const MAX_BYTES: u64 = 16 * 1024 * 1024;
    let path = data_dir.join(APPROVED_SETUP_SCRIPTS_FILE);
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(());
    }
    let mut open_opts = std::fs::OpenOptions::new();
    open_opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open_opts.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = open_opts.open(&path).map_err(|_| ())?;
    let opened = file.metadata().map_err(|_| ())?;
    if !opened.is_file() || opened.len() > MAX_BYTES {
        return Err(());
    }
    let mut buf = Vec::new();
    std::io::Read::by_ref(&mut file)
        .take(MAX_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|_| ())?;
    if buf.len() as u64 > MAX_BYTES {
        return Err(());
    }
    ApprovedScriptDigests::parse_bytes(&buf, &path)
        .map(Some)
        .map_err(|_| ())
}

/// Whether `<data_dir>/approved-setup-scripts.json` has already been configured, edited, imported,
/// or had approvals revoked (or is non-regular / unreadable, failing closed).
/// Only a missing file or a pristine empty startup seed (`startup_seeded_empty && entry_count == 0`)
/// counts as unconfigured.
pub fn has_existing_approved_setup_scripts(data_dir: &Path) -> bool {
    match load_existing_approvals_nofollow(data_dir) {
        Ok(None) => false,
        Ok(Some(existing)) => !(existing.startup_seeded_empty && existing.entry_count() == 0),
        Err(()) => true,
    }
}

/// Persists validated approved setup scripts into `data_dir` only if
/// `<data_dir>/approved-setup-scripts.json` is missing or is still a pristine startup-seeded empty
/// file (`startup_seeded_empty && entry_count == 0`). Never overwrites user-configured, imported,
/// edited, revoked-to-empty, unreadable, or symlink targets. Serialized with `APPROVAL_STORE_LOCK`.
pub fn import_approved_setup_scripts_if_absent(
    data_dir: &Path,
    approved: &ApprovedScriptDigests,
) -> Result<bool, ScriptDigestError> {
    let _guard = APPROVAL_STORE_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let path = data_dir.join(APPROVED_SETUP_SCRIPTS_FILE);
    let mut payload = approved.clone();
    payload.goat_json_seeded = true;
    payload.startup_seeded_empty = false;
    match load_existing_approvals_nofollow(data_dir) {
        Ok(None) => payload.save_to_data_dir_if_absent(data_dir).map_err(|err| {
            ScriptDigestError::StoreUnreadable {
                detail: format!("could not persist {}: {err}", path.display()),
            }
        }),
        Ok(Some(existing)) if existing.startup_seeded_empty && existing.entry_count() == 0 => {
            payload.save_to_data_dir(data_dir).map_err(|err| {
                ScriptDigestError::StoreUnreadable {
                    detail: format!("could not persist {}: {err}", path.display()),
                }
            })?;
            Ok(true)
        }
        Ok(Some(_)) | Err(()) => Ok(false),
    }
}
