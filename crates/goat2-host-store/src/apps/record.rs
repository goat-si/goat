//! One installed app: its manifest, its pin, its grants and the files that run.

use std::collections::{BTreeMap, HashSet};

use goat2_contracts::ArtifactId;
use goat2_contracts::goat_app::{
    GOAT_APP_MAX_BUNDLE_BYTES, GOAT_APP_MAX_FILES, GoatAppBridge, GoatAppInfo, GoatAppManifest,
    GoatAppOrigin, GoatAppPermissions, GoatAppRemix,
};
use goat2_host_kit::primitives::sha256_hex;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::{AppFile, AppSettings, AppStoreError, invalid};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredFile {
    pub path: String,
    pub sha256: String,
    pub size: u64,
}

/// One installed app.
#[derive(Debug, Clone, PartialEq)]
pub struct AppRecord {
    pub manifest: GoatAppManifest,
    /// The manifest as its author wrote it.
    pub manifest_text: String,
    pub source: GoatAppOrigin,
    pub permissions: GoatAppPermissions,
    pub settings: AppSettings,
    /// The files that run, by path, the person's own changes included.
    pub files: BTreeMap<String, StoredFile>,
    /// The paths the person changed or removed.
    pub modified: Vec<String>,
    /// SHA-256 over the manifest and [Self::files].
    pub bundle_id: String,
    /// The bundle whose program a person allowed.
    pub(super) consented_bundle: Option<String>,
    /// The number of its last change. 0: an older GOAT made it.
    pub revision: u64,
    pub installed_at_ms: u64,
    pub updated_at_ms: u64,
}

/// The key of an app's storage. No artifact has it: artifact ids are random, and apps keep their storage
/// in a folder of their own.
pub fn storage_id(app_id: &str) -> ArtifactId {
    let digest = sha256_hex(format!("goat-app:{app_id}").as_bytes());
    ArtifactId::new(format!("{}{}", ArtifactId::PREFIX, &digest[..32]))
}

impl AppRecord {
    pub fn app_id(&self) -> &str {
        &self.manifest.id
    }

    /// Consent is for one exact bundle: other code, or another command, needs a new one.
    pub fn sidecar_consented(&self) -> bool {
        self.consented_bundle.as_deref() == Some(self.bundle_id.as_str())
    }

    pub fn bundle_bytes(&self) -> u64 {
        self.files.values().map(|file| file.size).sum()
    }

    /// Where the app would connect with another manifest. What the owner set stays.
    pub fn bridge_after(&self, manifest: &GoatAppManifest) -> GoatAppBridge {
        let mut then = self.clone();
        then.manifest = manifest.clone();
        then.bridge()
    }

    /// The grants after an update to `manifest`.
    pub fn grants_after(&self, manifest: &GoatAppManifest) -> GoatAppPermissions {
        let same_reach = self.bridge_after(manifest).is_within(&self.bridge());
        (self.permissions).after_update(&self.manifest, manifest, same_reach)
    }

    fn not_granted(&self) -> Vec<&'static str> {
        let (asked, granted) = (&self.manifest.permissions, &self.permissions);
        let sidecar = self.manifest.runtime.sidecar.is_some();
        // Bots get what agents get when an app is installed, whatever the manifest says about them.
        let bots = asked.bots || asked.local_agent;
        [
            ("storage", asked.storage, granted.storage),
            ("composerChip", asked.composer_chip, granted.composer_chip),
            ("localAgent", asked.local_agent, granted.local_agent),
            ("bots", bots, granted.bots),
            ("externalAcp", asked.external_acp, granted.external_acp),
            ("network", !self.bridge().is_empty(), granted.network),
            ("sidecar", sidecar, self.sidecar_consented()),
        ]
        .into_iter()
        .filter(|(_, asked, granted)| *asked && !granted)
        .map(|(name, ..)| name)
        .collect()
    }

    pub fn info(&self) -> GoatAppInfo {
        let changed = self.modified.len();
        GoatAppInfo {
            manifest: self.manifest.clone().for_window(&self.bridge()),
            source: self.source.info(),
            permissions: self.permissions,
            sidecar_consent_accepted: self.sidecar_consented(),
            not_granted: self.not_granted(),
            rail_pinned: self.settings.rail_pinned,
            sidebar_pinned: self.settings.sidebar_pinned,
            sidebar_items: self.sidebar_items().cloned(),
            secret_bindings: self.secret_bindings(),
            webhook_bindings: self.webhook_bindings(),
            remix: (changed > 0 || self.settings.remixing).then(|| GoatAppRemix {
                active: true,
                modified_files: self.modified.clone(),
                diff_summary: format!("{changed} changed on this machine"),
                updated_at_ms: self.updated_at_ms,
            }),
            bundle_id: self.bundle_id.clone(),
            bundle_bytes: self.bundle_bytes(),
            revision: self.revision,
            installed_at_ms: self.installed_at_ms,
            updated_at_ms: self.updated_at_ms,
        }
    }
}

pub(super) fn json(value: &impl Serialize) -> Result<String, AppStoreError> {
    serde_json::to_string(value).map_err(|_| AppStoreError::Corrupt)
}

fn parsed<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, AppStoreError> {
    serde_json::from_str(text).map_err(|_| AppStoreError::Corrupt)
}

/// The folders an app consists of, each with a `/` at its end, or an empty name for all of them. A program gets everything,
/// a web app the folders of its pages, and an app that only connects to something nothing.
pub fn folders(manifest: &GoatAppManifest) -> Vec<String> {
    if manifest.runtime.sidecar.is_some() {
        return vec![String::new()];
    }
    let folder = |page: &str| {
        let folder = page.rsplit_once('/');
        folder.map_or(String::new(), |(folder, _)| format!("{folder}/"))
    };
    manifest.pages().map(folder).collect()
}

pub(super) fn check_kind(manifest: &GoatAppManifest, path: &str) -> Result<(), AppStoreError> {
    if manifest.may_hold(path) {
        return Ok(());
    }
    invalid(
        "an app holds .html, .js, .css, .wasm, .svg, .png, .jpg, .webp, .woff2, .ttf and .otf files at relative paths, and beside a program also .py, .mjs, .cjs, .json, .toml and .sh files",
    )
}

pub(super) fn check_bundle(
    manifest_text: &str,
    files: &[AppFile],
) -> Result<GoatAppManifest, AppStoreError> {
    let manifest = GoatAppManifest::parse(manifest_text.as_bytes()).or_else(|e| invalid(e.0))?;
    (files.iter()).try_for_each(|file| check_kind(&manifest, &file.path))?;
    let sizes = files.iter().map(|file| file.bytes.len() as u64);
    check_size(&manifest, files.len(), sizes.sum())?;
    Ok(manifest)
}

fn check_size(manifest: &GoatAppManifest, count: usize, bytes: u64) -> Result<(), AppStoreError> {
    let most = manifest
        .runtime
        .bundle_max_bytes
        .min(GOAT_APP_MAX_BUNDLE_BYTES);
    if count > GOAT_APP_MAX_FILES || bytes > most {
        return invalid(format!(
            "an app has at most {GOAT_APP_MAX_FILES} files and {most} bytes"
        ));
    }
    Ok(())
}

/// The rules of a bundle, for the files that run after an update or a remix.
pub(super) fn checked(app: AppRecord) -> Result<AppRecord, AppStoreError> {
    check_size(&app.manifest, app.files.len(), app.bundle_bytes())?;
    // One file on a Mac or on Windows.
    let mut names = HashSet::new();
    if !app
        .files
        .keys()
        .all(|path| names.insert(path.to_lowercase()))
    {
        return invalid("two files differ only in upper and lower case");
    }
    if let Some(page) = (app.manifest.pages()).find(|page| !app.files.contains_key(*page)) {
        return invalid(format!("the app's page {page} is missing"));
    }
    Ok(app)
}

/// SHA-256 over the manifest and the files that run, in the order of their paths.
fn id_of(
    manifest_text: &str,
    files: &BTreeMap<String, StoredFile>,
) -> Result<String, AppStoreError> {
    let files: Vec<_> = files.values().collect();
    Ok(sha256_hex(
        format!("{manifest_text}\n{}", json(&files)?).as_bytes(),
    ))
}

/// The bundle id an app has once exactly these files are installed.
pub fn bundle_id(manifest_text: &str, files: &[AppFile]) -> Result<String, AppStoreError> {
    let stored = files.iter().map(|file| {
        let stored = StoredFile {
            path: file.path.clone(),
            sha256: sha256_hex(&file.bytes),
            size: file.bytes.len() as u64,
        };
        (file.path.clone(), stored)
    });
    id_of(manifest_text, &stored.collect())
}

pub(super) fn load(conn: &Connection, app_id: &str) -> Result<AppRecord, AppStoreError> {
    let row = conn
        .prepare_cached("SELECT manifest, source, permissions, sidecar_consent, installed_at_ms, updated_at_ms, settings, revision FROM apps LEFT JOIN app_settings USING (app_id) LEFT JOIN app_revisions USING (app_id) WHERE app_id = ?1")?
        .query_row([app_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<i64>>(7)?,
            ))
        })
        .optional()?
        .ok_or(AppStoreError::NotFound)?;
    let mut files = BTreeMap::new();
    let mut modified = Vec::new();
    // `base` sorts before `overlay`, so the person's own files win.
    let mut layers = conn.prepare_cached(
        "SELECT layer, path, sha256, size FROM app_files WHERE app_id = ?1 ORDER BY layer, path",
    )?;
    let mut rows = layers.query([app_id])?;
    while let Some(row) = rows.next()? {
        let path: String = row.get(1)?;
        if row.get_ref(0)?.as_str().ok() == Some("overlay") {
            modified.push(path.clone());
        }
        match row.get::<_, Option<String>>(2)? {
            Some(sha256) => {
                let size = row.get::<_, i64>(3)?.unsigned_abs();
                files.insert(path.clone(), StoredFile { path, sha256, size });
            }
            None => {
                files.remove(&path);
            }
        }
    }
    let (manifest, source, permissions, consented_bundle, installed, updated, settings, revision) =
        row;
    Ok(AppRecord {
        manifest: parsed(&manifest)?,
        bundle_id: id_of(&manifest, &files)?,
        manifest_text: manifest,
        source: parsed(&source)?,
        permissions: parsed(&permissions)?,
        settings: settings.map_or_else(|| Ok(AppSettings::default()), |text| parsed(&text))?,
        files,
        modified,
        consented_bundle,
        revision: revision.map_or(0, i64::unsigned_abs),
        installed_at_ms: installed.unsigned_abs(),
        updated_at_ms: updated.unsigned_abs(),
    })
}
