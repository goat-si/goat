//! The files of apps, each stored once under its SHA-256 whatever app or version uses it.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use goat2_contracts::goat_app::GOAT_APP_MAX_BUNDLE_BYTES;
use goat2_host_kit::primitives::sha256_hex;

use super::{AppStoreError, StoredFile};
use crate::artifacts::blobs;

/// One file of a bundle before it is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppFile {
    pub path: String,
    pub bytes: Vec<u8>,
}

/// The folder of the programs as they run.
const PROGRAMS: &str = "run";

fn remove_folder(path: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

pub(super) struct Files {
    root: PathBuf,
}

impl Files {
    pub(super) fn open(root: &Path) -> io::Result<Self> {
        for dir in [
            blobs::blobs_dir(root),
            blobs::tmp_dir(root),
            blobs::sha_dir(root),
        ] {
            blobs::ensure_dir_durable(&dir)?;
        }
        // Nothing else writes here while the store opens, so these are leftovers of a crash.
        for entry in std::fs::read_dir(blobs::tmp_dir(root))? {
            blobs::remove_if_exists(&entry?.path())?;
        }
        // No program runs yet, and each one starts in a fresh folder.
        if let Err(error) = remove_folder(&root.join(PROGRAMS)) {
            tracing::warn!(%error, "an unpacked app program is still there");
        }
        Ok(Self { root: root.into() })
    }

    /// Removes the files no app names: a change that failed, or a crash, leaves them. What does not look
    /// like a stored file, such as a `.DS_Store`, stays.
    pub(super) fn sweep(&self, named: &BTreeSet<String>) -> io::Result<()> {
        let folders = |dir: &Path| -> io::Result<Vec<PathBuf>> {
            let entries = std::fs::read_dir(dir)?.map(|entry| Ok(entry?.path()));
            entries.collect()
        };
        for ab in folders(&blobs::sha_dir(&self.root))? {
            for cd in folders(&ab).unwrap_or_default() {
                for file in folders(&cd).unwrap_or_default() {
                    let name = file.file_name().and_then(|name| name.to_str());
                    let sha256 = name.and_then(blobs::sha_of_file_name);
                    if sha256.is_some_and(|sha256| !named.contains(sha256)) {
                        blobs::remove_if_exists(&file)?;
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn put(&self, file: &AppFile) -> Result<StoredFile, AppStoreError> {
        let sha256 = sha256_hex(&file.bytes);
        let packed = blobs::compress(&file.bytes)?;
        let tmp = blobs::tmp_path(&self.root, &uuid::Uuid::new_v4().simple().to_string());
        blobs::write_tmp(&tmp, &packed)?;
        blobs::publish(&self.root, &tmp, &sha256, false, &packed)?;
        blobs::sync_chain(&self.root, &sha256)?;
        Ok(StoredFile {
            path: file.path.clone(),
            size: file.bytes.len() as u64,
            sha256,
        })
    }

    /// The bytes of `file`, checked against its hash: a damaged file never runs.
    pub(super) fn read(&self, file: &StoredFile) -> Result<Vec<u8>, AppStoreError> {
        let packed = blobs::read_blob(&self.root, &file.sha256, GOAT_APP_MAX_BUNDLE_BYTES * 2)?;
        let bytes = blobs::decode_bounded(&packed, file.size, file.size)
            .map_err(|_| AppStoreError::Corrupt)?;
        if sha256_hex(&bytes) != file.sha256 {
            return Err(AppStoreError::Corrupt);
        }
        Ok(bytes)
    }

    fn run_dir(&self, app_id: &str) -> PathBuf {
        // The prefix keeps an id such as `con` from being a device on Windows.
        self.root.join(PROGRAMS).join(format!("app-{app_id}"))
    }

    /// The folder a program of `bundle_id` runs in, written anew from the checked files. Folders of other
    /// bundles of the app go.
    pub(super) fn unpack<'a>(
        &self,
        app_id: &str,
        bundle_id: &str,
        files: impl Iterator<Item = &'a StoredFile>,
    ) -> Result<PathBuf, AppStoreError> {
        self.remove_unpacked(app_id)?;
        let dir = self.run_dir(app_id).join(bundle_id);
        std::fs::create_dir_all(&dir)?;
        for file in files {
            let path = dir.join(&file.path);
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder)?;
            }
            blobs::write_tmp(&path, &self.read(file)?)?;
        }
        Ok(dir)
    }

    pub(super) fn remove_unpacked(&self, app_id: &str) -> io::Result<()> {
        remove_folder(&self.run_dir(app_id))
    }

    pub(super) fn remove(&self, sha256: &str) -> io::Result<()> {
        blobs::remove_if_exists(&blobs::final_path(&self.root, sha256))
    }
}
