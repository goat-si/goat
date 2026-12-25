//! The file that an agent behind the Vault fence uploads to a chat.
//!
//! The fence's guard opens it once. Slack's sender is reached with JSON parameters, so the open file waits here under an id
//! of its own, and the sender never opens the path again.

use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use goat2_host_kit::data_folders::{Access, CheckedFile, FolderRefusal};
use goat2_host_kit::fenced_files::{FenceRule, FencedCaller};

/// The parameter of Slack's sender that carries the id.
pub(crate) const HELD_FILE: &str = "heldFile";

static HELD: Mutex<Option<HashMap<String, File>>> = Mutex::new(None);

fn held() -> MutexGuard<'static, Option<HashMap<String, File>>> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An open file that waits for the sender. It is closed when this is dropped and nobody took it.
pub(crate) struct HeldFile {
    pub(crate) id: String,
}

impl HeldFile {
    pub(crate) fn new(file: File) -> Self {
        let id = format!("{:032x}", rand::random::<u128>());
        held().get_or_insert_default().insert(id.clone(), file);
        Self { id }
    }
}

impl Drop for HeldFile {
    fn drop(&mut self) {
        take(&self.id);
    }
}

pub(crate) fn take(id: &str) -> Option<File> {
    held().as_mut()?.remove(id)
}

/// Why there is nothing to upload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refused {
    Fence(FenceRule),
    /// What an unfenced agent is told as well, such as a missing file.
    Unreadable,
}

/// Opens the file at an absolute path, and says where it really is. Reads the disk.
pub(crate) fn open(caller: &FencedCaller, path: &Path) -> Result<(PathBuf, File), Refused> {
    let files = caller.files().map_err(Refused::Fence)?;
    let refused = |refusal: FolderRefusal| {
        FenceRule::of(&refusal).map_or(Refused::Unreadable, Refused::Fence)
    };
    let real = files.resolve(path).map_err(refused)?;
    let file = files.open_resolved(&real, Access::Read).map_err(refused)?;
    let file = CheckedFile::into_file(file);
    Ok((real, file))
}

#[cfg(all(test, unix))]
#[path = "fenced_upload_tests.rs"]
mod tests;
