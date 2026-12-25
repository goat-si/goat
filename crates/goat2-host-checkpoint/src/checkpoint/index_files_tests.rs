//! The index that a checkpoint copies. The canary stands for a secret.

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use goat2_engine_api::vault_fence::FolderList;
use goat2_host_kit::fenced_files::FencedCaller;

use super::IndexFiles;

const CANARY: &str = "canary-secret";

/// A made-up home with a work folder, GOAT's data folder and one of another release channel.
struct Home {
    _temp: tempfile::TempDir,
    path: PathBuf,
}

impl Home {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap().join("home");
        for folder in ["ws", ".goat2/keys", ".goat2-release"] {
            std::fs::create_dir_all(path.join(folder)).unwrap();
        }
        std::fs::write(path.join(".zshrc"), "start").unwrap();
        Self { _temp: temp, path }
    }

    fn put(&self, relative: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.path.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn folders(&self) -> FolderList {
        FolderList {
            private: [".goat2", ".goat2-release"]
                .map(|name| self.path.join(name))
                .into(),
            read_only: vec![self.path.join(".zshrc")],
            ..FolderList::default()
        }
    }

    fn files(&self, private: Option<&str>) -> IndexFiles {
        IndexFiles {
            fence: Some(FencedCaller::hiding(self.folders())),
            private: private.map(|private| self.path.join(private)),
        }
    }
}

/// Copies and says what the copy holds. None when there is none.
fn copy(files: &IndexFiles, from: &Path, to: &Path) -> Option<Vec<u8>> {
    let done = files.metadata(from).is_ok() && files.copy(from, to).is_ok();
    let copied = std::fs::read(to).ok();
    let _ = std::fs::remove_file(to);
    assert_eq!(done, copied.is_some());
    copied
}

#[test]
fn an_index_that_leads_to_a_hidden_file_is_not_copied() {
    let home = Home::new();
    let secret = home.put(".goat2/keys/vault.json", CANARY);
    let index = home.path.join("ws/.git/index");
    let to = home.path.join("ws/.git/copy");
    home.put("ws/.git/HEAD", "ref");
    symlink(&secret, &index).unwrap();
    for from in [&index, &secret] {
        assert_eq!(
            copy(&IndexFiles::default(), from, &to).unwrap(),
            CANARY.as_bytes()
        );
        assert_eq!(copy(&home.files(None), from, &to), None, "{from:?}");
    }
    // The copy is not put into a hidden folder either.
    std::fs::remove_file(&index).unwrap();
    home.put("ws/.git/index", "index");
    let hidden = home.path.join(".goat2/keys/copy");
    assert_eq!(
        copy(&IndexFiles::default(), &index, &hidden).unwrap(),
        b"index"
    );
    assert_eq!(copy(&home.files(None), &index, &hidden), None);
}

#[test]
fn an_ordinary_index_is_copied_as_without_the_fence() {
    let home = Home::new();
    let index = home.put("ws/.git/index", "index");
    let to = home.path.join("ws/.git/copy");
    for files in [IndexFiles::default(), home.files(None)] {
        files.copy(&index, &to).unwrap();
        files.set_mtime(&to, 1000).unwrap();
        let at = std::fs::metadata(&to).unwrap().modified().unwrap();
        assert_eq!(
            at.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs(),
            1000
        );
        assert_eq!(std::fs::read(&to).unwrap(), b"index");
        std::fs::remove_file(&to).unwrap();
        let missing = files.metadata(&home.path.join("ws/.git/none")).unwrap_err();
        assert_eq!(missing.kind(), std::io::ErrorKind::NotFound);
    }
}

/// Git's filters run beside the private folder, so a link can be left in it too.
#[test]
fn the_private_folder_works_and_its_links_are_not_followed() {
    let home = Home::new();
    let private = ".goat2/checkpoints/shadow/one";
    let index = home.put(&format!("{private}/index"), "index");
    let secret = home.put(".goat2/keys/vault.json", CANARY);
    let to = home.path.join(private).join("copy");
    let files = home.files(Some(private));
    assert_eq!(copy(&files, &index, &to).unwrap(), b"index");
    files.copy(&index, &to).unwrap();
    files.set_mtime(&to, 1000).unwrap();
    std::fs::remove_file(&to).unwrap();
    std::fs::remove_file(&index).unwrap();
    symlink(&secret, &index).unwrap();
    assert_eq!(
        copy(&IndexFiles::default(), &index, &to).unwrap(),
        CANARY.as_bytes()
    );
    assert_eq!(copy(&files, &index, &to), None);
    // Another folder beside it is not opened for this work folder.
    let other = home.put(".goat2/checkpoints/shadow/two/index", CANARY);
    assert_eq!(copy(&files, &other, &to), None);
}
