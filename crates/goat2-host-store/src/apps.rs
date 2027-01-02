//! Installed GOAT apps under `<dataDir>/apps/`: the registry (`apps.sqlite`), their files and their
//! storage. The files of the pinned commit are the `base` layer. A person's own changes are the
//! `overlay` layer over it, so an update moves the base and keeps them, and neither layer ever holds what
//! the app stored: that is in `kv/`.

pub mod assets;
mod files;
mod record;
mod settings;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use goat2_contracts::goat_app::GoatAppOrigin;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use crate::artifacts::{Clock, blobs, kv, sqlite};
pub use assets::{
    AppAssetError, AppAssetGcReport, AppAssetLimits, AppAssetMeta, AppAssetStore, AppAssetUsage,
    DEFAULT_APP_ASSET_QUOTA_BYTES, OpenedAppAsset,
};
pub use files::AppFile;
use files::Files;
pub use record::{AppRecord, StoredFile, bundle_id, folders, storage_id};
use record::{check_bundle, check_kind, checked, json, load};
pub use settings::{AppSettings, PinSlot, Runner};

const SCHEMA_VERSION: u32 = 1;
/// A canvas saves while a person draws, which an artifact's 30 writes a minute do not allow.
const KV_WRITES_PER_MINUTE: u32 = 240;

const SCHEMA: &str = "
CREATE TABLE apps (
  app_id TEXT PRIMARY KEY NOT NULL,
  slug TEXT NOT NULL UNIQUE,
  manifest TEXT NOT NULL,
  source TEXT NOT NULL,
  permissions TEXT NOT NULL,
  sidecar_consent TEXT,
  installed_at_ms INTEGER NOT NULL,
  updated_at_ms INTEGER NOT NULL
) STRICT;
CREATE TABLE app_files (
  app_id TEXT NOT NULL REFERENCES apps(app_id) ON DELETE CASCADE,
  layer TEXT NOT NULL CHECK (layer IN ('base', 'overlay')),
  path TEXT NOT NULL,
  sha256 TEXT,
  size INTEGER NOT NULL,
  PRIMARY KEY (app_id, layer, path)
) STRICT;
CREATE INDEX idx_app_files_sha ON app_files(sha256);
PRAGMA user_version = 1;
";

/// Added without a new version, because an older GOAT works with the file as before. Its removal of an app takes the
/// settings with it. A delivery stays until its time is over, so removing an app does not open the way for it again.
/// A revision stays as well, so the number of a removed app is never the newest one of an app installed later.
/// A removal stays until what the app stored is gone.
const SETTINGS_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS app_settings (
  app_id TEXT PRIMARY KEY NOT NULL REFERENCES apps(app_id) ON DELETE CASCADE,
  settings TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS app_webhook_requests (
  delivery TEXT PRIMARY KEY NOT NULL,
  webhook TEXT NOT NULL,
  until_ms INTEGER NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS app_revisions (
  revision INTEGER PRIMARY KEY AUTOINCREMENT,
  app_id TEXT NOT NULL UNIQUE
) STRICT;
CREATE TABLE IF NOT EXISTS app_removals (app_id TEXT PRIMARY KEY NOT NULL) STRICT;
";

#[derive(Debug, thiserror::Error)]
pub enum AppStoreError {
    #[error("the app is not installed")]
    NotFound,
    /// The id or the slug belongs to an installed app.
    #[error("{app_id} from {place} is already installed under this id or slug")]
    AlreadyInstalled { app_id: String, place: String },
    #[error("{0}")]
    Invalid(String),
    #[error("the app store holds damaged data")]
    Corrupt,
    #[error("the app store could not read or write its files")]
    Io(#[from] std::io::Error),
    #[error("the app database failed")]
    Database,
}

impl From<rusqlite::Error> for AppStoreError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Database
    }
}

impl From<AppAssetError> for AppStoreError {
    fn from(err: AppAssetError) -> Self {
        match err {
            AppAssetError::Io(io) => Self::Io(io),
            AppAssetError::Corrupt { .. } => Self::Corrupt,
            other => Self::Invalid(other.to_string()),
        }
    }
}

fn invalid<T>(message: impl Into<String>) -> Result<T, AppStoreError> {
    Err(AppStoreError::Invalid(message.into()))
}

/// What a person changes in their copy of an app. `None` takes the file away.
pub type Remix = BTreeMap<String, Option<Vec<u8>>>;

pub struct AppStore {
    /// Held by one change from its first file to its last, so that it never waits with the database.
    changing: Mutex<()>,
    db: Mutex<Connection>,
    files: Files,
    kv: kv::ArtifactKv,
    assets: AppAssetStore,
    clock: Clock,
}

impl AppStore {
    pub fn open(data_dir: &Path, clock: Clock) -> Result<Self, AppStoreError> {
        let root = std::fs::canonicalize(data_dir)?.join("apps");
        blobs::ensure_dir_durable(&root)?;
        let path = root.join("apps.sqlite");
        let database = |_| AppStoreError::Database;
        let mut conn = sqlite::open_raw(&path, true).map_err(database)?;
        let version = sqlite::user_version(&conn).map_err(database)?;
        if version > SCHEMA_VERSION {
            return invalid("the app database was written by a newer GOAT");
        }
        sqlite::configure(&conn).map_err(database)?;
        if version == 0 {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute_batch(SCHEMA)?;
            tx.commit()?;
        }
        conn.execute_batch(SETTINGS_SCHEMA)?;
        sqlite::harden_files(&path).map_err(database)?;
        let limits = kv::KvLimits {
            max_writes_per_minute: KV_WRITES_PER_MINUTE,
            ..kv::KvLimits::default()
        };
        let files = Files::open(&root)?;
        files.sweep(&named_files(&conn)?)?;
        let assets = AppAssetStore::open(root.join(assets::ASSETS_DIR), AppAssetLimits::default())?;
        let store = Self {
            changing: Mutex::default(),
            db: Mutex::new(conn),
            files,
            kv: kv::ArtifactKv::new(root.join(kv::KV_DIR), limits, clock.clone()),
            assets,
            clock,
        };
        let left: Vec<String> = {
            let db = store.db();
            let mut left = db.prepare("SELECT app_id FROM app_removals")?;
            left.query_map([], |row| row.get(0))?
                .collect::<Result<_, _>>()?
        };
        for app_id in &left {
            store.forget_stored(app_id);
        }
        Ok(store)
    }

    /// The storage of every app, by [storage_id].
    pub fn kv(&self) -> &kv::ArtifactKv {
        &self.kv
    }

    /// The streaming SHA-256 disk blob store for app binary assets.
    pub fn assets(&self) -> &AppAssetStore {
        &self.assets
    }

    fn db(&self) -> MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Every app, and the revision of the last change of any app.
    pub fn list(&self) -> Result<(Vec<AppRecord>, u64), AppStoreError> {
        let db = self.db();
        let latest = "SELECT coalesce(max(revision), 0) FROM app_revisions";
        let latest: i64 = db.query_row(latest, [], |row| row.get(0))?;
        let mut ids = db.prepare_cached("SELECT app_id FROM apps ORDER BY app_id")?;
        let ids: Vec<String> = ids
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        let mut apps = Vec::with_capacity(ids.len());
        for id in &ids {
            match load(&db, id) {
                Ok(app) => apps.push(app),
                // Written by a newer build. The other apps are still there, and this one can be removed.
                Err(AppStoreError::Corrupt) => {
                    tracing::warn!(app = %id, "an installed app cannot be read");
                }
                Err(error) => return Err(error),
            }
        }
        Ok((apps, latest.unsigned_abs()))
    }

    pub fn get(&self, app_id: &str) -> Result<AppRecord, AppStoreError> {
        load(&self.db(), app_id)
    }

    /// Adds an app nobody has installed yet. It never takes the place of another one.
    pub fn install(
        &self,
        manifest_text: &str,
        source: &GoatAppOrigin,
        files: &[AppFile],
    ) -> Result<AppRecord, AppStoreError> {
        let manifest = &check_bundle(manifest_text, files)?;
        self.write(files, |tx, stored| {
            let taken: Option<String> = tx
                .query_row(
                    "SELECT app_id FROM apps WHERE app_id = ?1 OR slug = ?2",
                    [&manifest.id, &manifest.slug],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(app_id) = taken {
                let place = load(tx, &app_id)?.source.name();
                return Err(AppStoreError::AlreadyInstalled { app_id, place });
            }
            self.finish_removal(tx, &manifest.id)?;
            let now = self.now();
            tx.execute(
                "INSERT INTO apps VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, ?6)",
                params![
                    manifest.id,
                    manifest.slug,
                    manifest_text,
                    json(source)?,
                    json(&manifest.permissions.granted_at_install())?,
                    now
                ],
            )?;
            put_base(tx, &manifest.id, stored)?;
            checked(changed(tx, &manifest.id)?)
        })
    }

    /// Takes another version from the same repository or folder. The person's changes stay, and so do
    /// their grants, but for what the new version adds ([GoatAppPermissions::after_update]).
    ///
    /// [GoatAppPermissions::after_update]: goat2_contracts::goat_app::GoatAppPermissions::after_update
    pub fn update(
        &self,
        manifest_text: &str,
        source: &GoatAppOrigin,
        files: &[AppFile],
    ) -> Result<AppRecord, AppStoreError> {
        let manifest = &check_bundle(manifest_text, files)?;
        self.write(files, |tx, stored| {
            let old = load(tx, &manifest.id)?;
            if old.manifest.slug != manifest.slug || !old.source.is_same_place(source) {
                return invalid("an update must keep the app's id, slug and repository or folder");
            }
            let grants = old.grants_after(manifest);
            tx.execute(
                "UPDATE apps SET manifest = ?2, source = ?3, permissions = ?4, updated_at_ms = ?5 WHERE app_id = ?1",
                params![manifest.id, manifest_text, json(source)?, json(&grants)?, self.now()],
            )?;
            tx.execute(
                "DELETE FROM app_files WHERE app_id = ?1 AND layer = 'base'",
                [&manifest.id],
            )?;
            put_base(tx, &manifest.id, stored)?;
            // A person who takes an earlier version again is asked about its program again.
            if load(tx, &manifest.id)?.bundle_id != old.bundle_id {
                tx.execute(
                    "UPDATE apps SET sidecar_consent = NULL WHERE app_id = ?1",
                    [&manifest.id],
                )?;
            }
            checked(changed(tx, &manifest.id)?)
        })
    }

    /// One change of what the owner decides about an app: its grants and its settings. One that changes nothing writes
    /// nothing.
    pub fn configure(
        &self,
        app_id: &str,
        change: impl FnOnce(&mut AppRecord) -> Result<(), AppStoreError>,
    ) -> Result<AppRecord, AppStoreError> {
        self.write(&[], |tx, _| {
            let before = load(tx, app_id)?;
            let mut app = before.clone();
            change(&mut app)?;
            if app == before {
                return Ok(app);
            }
            let decided = |app: &AppRecord| (app.permissions, app.consented_bundle.clone());
            let updated_at = if decided(&app) == decided(&before) {
                before.updated_at_ms as i64
            } else {
                self.now()
            };
            tx.execute(
                "UPDATE apps SET permissions = ?2, sidecar_consent = ?3, updated_at_ms = ?4 WHERE app_id = ?1",
                params![app_id, json(&app.permissions)?, app.consented_bundle, updated_at],
            )?;
            save_settings(tx, &app)?;
            changed(tx, app_id)
        })
    }

    /// Lays `remix` over the person's earlier changes; `None` drops all of them. The pin stays.
    pub fn remix(&self, app_id: &str, remix: Option<&Remix>) -> Result<AppRecord, AppStoreError> {
        let manifest = self.get(app_id)?.manifest;
        let folders = folders(&manifest);
        let mut files = Vec::new();
        let mut removed = Vec::new();
        for (path, bytes) in remix.into_iter().flatten() {
            check_kind(&manifest, path)?;
            // An import leaves every other file out, so a published copy would come back without this one.
            if !folders.iter().any(|folder| path.starts_with(folder)) {
                return invalid(
                    "an app without a program holds files only in the folders of its pages",
                );
            }
            match bytes {
                Some(bytes) => files.push(AppFile {
                    path: path.clone(),
                    bytes: bytes.clone(),
                }),
                None => removed.push(path),
            }
        }
        self.write(&files, |tx, stored| {
            let mut app = load(tx, app_id)?;
            app.settings.remixing = remix.is_some();
            save_settings(tx, &app)?;
            if remix.is_none() {
                tx.execute(
                    "DELETE FROM app_files WHERE app_id = ?1 AND layer = 'overlay'",
                    [app_id],
                )?;
            }
            let mut lay =
                tx.prepare("INSERT OR REPLACE INTO app_files VALUES (?1, 'overlay', ?2, ?3, ?4)")?;
            for file in stored {
                lay.execute(params![app_id, file.path, file.sha256, file.size as i64])?;
            }
            for path in &removed {
                lay.execute(params![app_id, path, None::<&str>, 0])?;
            }
            tx.execute(
                "UPDATE apps SET updated_at_ms = ?2 WHERE app_id = ?1",
                params![app_id, self.now()],
            )?;
            checked(changed(tx, app_id)?)
        })
    }

    /// Takes the app away, and then what it stored, so that no app is still installed without its data. What cannot be
    /// deleted now goes at the next start, or before the app is installed again. Answers the revision of the removal, and
    /// whether everything is gone.
    pub fn uninstall(&self, app_id: &str) -> Result<(u64, bool), AppStoreError> {
        let revision = self.write(&[], |tx, _| {
            if tx.execute("DELETE FROM apps WHERE app_id = ?1", [app_id])? == 0 {
                return Err(AppStoreError::NotFound);
            }
            tx.execute("INSERT OR REPLACE INTO app_removals VALUES (?1)", [app_id])?;
            count_change(tx, app_id)
        })?;
        Ok((revision, self.forget_stored(app_id)))
    }

    fn forget_stored(&self, app_id: &str) -> bool {
        let program = self.files.remove_unpacked(app_id);
        if let Err(error) = &program {
            tracing::warn!(app = %app_id, %error, "the program of a removed app is still there");
        }
        let stored = self.write(&[], |tx, _| self.finish_removal(tx, app_id));
        if let Err(error) = &stored {
            tracing::warn!(app = %app_id, %error, "what a removed app stored is still there");
        }
        program.is_ok() && stored.is_ok()
    }

    /// Deletes what the app stored, if it was removed and that is still to be done. An older GOAT can have installed it
    /// again meanwhile. What is stored is that app's then.
    fn finish_removal(&self, tx: &Transaction<'_>, app_id: &str) -> Result<(), AppStoreError> {
        let left =
            "SELECT app_id NOT IN (SELECT app_id FROM apps) FROM app_removals WHERE app_id = ?1";
        let is_gone: Option<bool> = tx.query_row(left, [app_id], |row| row.get(0)).optional()?;
        if is_gone == Some(true) {
            let removed = self.kv.remove_artifact(&storage_id(app_id));
            removed.map_err(|error| {
                let code = error.code.as_str();
                tracing::warn!(app = %app_id, code, "the storage of a removed app cannot be deleted");
                AppStoreError::Database
            })?;
            self.assets.remove_app(app_id)?;
        }
        tx.execute("DELETE FROM app_removals WHERE app_id = ?1", [app_id])?;
        Ok(())
    }

    /// Writes the files of `app` into a fresh folder for its program. The one before it must have ended.
    pub fn unpack(&self, app: &AppRecord) -> Result<PathBuf, AppStoreError> {
        (self.files).unpack(app.app_id(), &app.bundle_id, app.files.values())
    }

    pub fn read_file(&self, file: &StoredFile) -> Result<Vec<u8>, AppStoreError> {
        self.files.read(file)
    }

    /// The webhook that took the request `delivery` before, while the request could still be sent again.
    pub fn taken_by(&self, delivery: &str) -> Result<Option<String>, AppStoreError> {
        let taken =
            "SELECT webhook FROM app_webhook_requests WHERE delivery = ?1 AND until_ms > ?2";
        let of = params![delivery, self.now()];
        Ok(self
            .db()
            .query_row(taken, of, |row| row.get(0))
            .optional()?)
    }

    /// Remembers that `webhook` took `delivery` for as long as it could be sent again, and forgets the older ones.
    pub fn keep_delivery(
        &self,
        delivery: &str,
        webhook: &str,
        repeatable_for: Duration,
    ) -> Result<(), AppStoreError> {
        let now = self.now();
        let until = i64::try_from(repeatable_for.as_millis()).unwrap_or(i64::MAX);
        let db = self.db();
        db.execute(
            "DELETE FROM app_webhook_requests WHERE until_ms <= ?1",
            [now],
        )?;
        db.execute(
            "INSERT OR REPLACE INTO app_webhook_requests VALUES (?1, ?2, ?3)",
            params![delivery, webhook, now.saturating_add(until)],
        )?;
        Ok(())
    }

    fn now(&self) -> i64 {
        i64::try_from((self.clock)()).unwrap_or(i64::MAX)
    }

    /// Stores `files`, then makes one change of the registry with them, then removes the files that nothing
    /// names any more. Changes run one after another, so none removes a file another one is about to name.
    fn write<T>(
        &self,
        files: &[AppFile],
        change: impl FnOnce(&Transaction<'_>, &[StoredFile]) -> Result<T, AppStoreError>,
    ) -> Result<T, AppStoreError> {
        let _changing = self.changing.lock().unwrap_or_else(|p| p.into_inner());
        let files = files.iter().map(|file| self.files.put(file));
        let files = files.collect::<Result<Vec<_>, _>>()?;
        let (changed, before, after) = {
            let mut db = self.db();
            let before = named_files(&db)?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let changed = change(&tx, &files)?;
            tx.commit()?;
            (changed, before, named_files(&db)?)
        };
        for sha256 in before.difference(&after) {
            if let Err(error) = self.files.remove(sha256) {
                tracing::warn!(kind = %error.kind(), "an unused app file could not be removed");
            }
        }
        Ok(changed)
    }
}

/// Gives the app the next revision. It takes the place of the one before.
fn count_change(tx: &Transaction<'_>, app_id: &str) -> Result<u64, AppStoreError> {
    let count = "INSERT OR REPLACE INTO app_revisions (app_id) VALUES (?1)";
    tx.execute(count, [app_id])?;
    Ok(tx.last_insert_rowid().unsigned_abs())
}

/// The app as a change left it.
fn changed(tx: &Transaction<'_>, app_id: &str) -> Result<AppRecord, AppStoreError> {
    count_change(tx, app_id)?;
    load(tx, app_id)
}

fn save_settings(tx: &Transaction<'_>, app: &AppRecord) -> Result<(), AppStoreError> {
    tx.execute(
        "INSERT OR REPLACE INTO app_settings VALUES (?1, ?2)",
        params![app.app_id(), json(&app.settings)?],
    )?;
    Ok(())
}

fn put_base(tx: &Transaction<'_>, app_id: &str, files: &[StoredFile]) -> Result<(), AppStoreError> {
    let mut put = tx.prepare("INSERT INTO app_files VALUES (?1, 'base', ?2, ?3, ?4)")?;
    for file in files {
        put.execute(params![app_id, file.path, file.sha256, file.size as i64])?;
    }
    Ok(())
}

fn named_files(conn: &Connection) -> Result<BTreeSet<String>, AppStoreError> {
    let mut named =
        conn.prepare_cached("SELECT DISTINCT sha256 FROM app_files WHERE sha256 IS NOT NULL")?;
    Ok(named
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?)
}

#[cfg(test)]
#[path = "apps_tests.rs"]
mod tests;
