//! Whether folders are there (#7315). A drive that does not answer is told apart from a folder that is
//! gone: the import leaves such a conversation for a later run.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Folder {
    Present,
    Missing,
    /// It did not answer in time, or was not asked because others already took too long.
    Silent,
}

/// The answers of one list or one import, each folder asked once.
pub struct Folders<'a> {
    probe: &'a dyn Fn(&Path) -> Option<bool>,
    /// Ask no more folders after this long without an answer.
    patience: Option<Duration>,
    waited: Cell<Duration>,
    seen: RefCell<HashMap<PathBuf, Folder>>,
}

/// Whether `path` is a folder; nothing when its drive did not answer within five seconds.
pub fn answers(path: &Path) -> Option<bool> {
    let folder = path.to_owned();
    goat2_engine_api::fs_gate::probe_blocking(path, move || folder.is_dir()).ok()
}

impl<'a> Folders<'a> {
    pub fn new(probe: &'a dyn Fn(&Path) -> Option<bool>, patience: Option<Duration>) -> Self {
        Self {
            probe,
            patience,
            waited: Cell::default(),
            seen: RefCell::default(),
        }
    }

    /// How long folders kept this run waiting without an answer.
    pub fn waited(&self) -> Duration {
        self.waited.get()
    }

    pub fn look(&self, path: &Path) -> Folder {
        if let Some(known) = self.seen.borrow().get(path) {
            return *known;
        }
        if self.patience.is_some_and(|most| self.waited() >= most) {
            return Folder::Silent;
        }
        let asked = Instant::now();
        let folder = match (self.probe)(path) {
            Some(true) => Folder::Present,
            Some(false) => Folder::Missing,
            None => {
                self.waited.set(self.waited() + asked.elapsed());
                Folder::Silent
            }
        };
        self.seen.borrow_mut().insert(path.to_owned(), folder);
        folder
    }
}
