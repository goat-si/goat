//! Attachments of a sender behind the Vault fence.

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use goat2_engine_api::vault_fence::FolderList;
use goat2_host_kit::fenced_files::{FenceRule, FencedFiles};

use super::{AdmitError, BoundaryPolicy, RootCandidate, RootKind, Roots, admit};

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
}

fn hold(path: &Path, kind: RootKind) -> Roots {
    let policy = BoundaryPolicy {
        home: None,
        data_dirs: &[],
        managed_worktrees: &[],
        is_raw_tmp: &|_| false,
    };
    let path = path.to_path_buf();
    Roots::hold(&[RootCandidate { path, kind }], &policy)
}

#[test]
fn a_hidden_file_is_not_attached_and_an_own_one_is() {
    let home = Home::new();
    let files = FencedFiles::new(home.folders()).unwrap();
    let hidden = home.put(".goat2-release/notes.txt", CANARY);
    let own = home.put("ws/notes.txt", "notes");
    let admit = |roots: &Roots, path: &Path| admit(path.to_str().unwrap(), roots, None);

    // The whole home as the work folder, and the data folder itself.
    for root in [home.path.clone(), home.path.join(".goat2-release")] {
        let open = || hold(&root, RootKind::Workspace);
        assert_eq!(
            admit(&open(), &hidden).unwrap().size_bytes,
            CANARY.len() as u64
        );
        let missing = home.path.join(".goat2-release/other.txt");
        for path in [&hidden, &missing] {
            let refused = admit(&open().behind_fence(&files), path).unwrap_err();
            assert_eq!(
                refused,
                AdmitError::Fence(FenceRule::DataFolder),
                "{path:?}"
            );
            assert_eq!(refused.reason(), "vault_fence");
        }
    }
    let roots = hold(&home.path, RootKind::Workspace).behind_fence(&files);
    assert_eq!(admit(&roots, &own).unwrap().size_bytes, 5);
    let link = home.path.join("ws/link.txt");
    symlink(&own, &link).unwrap();
    assert_eq!(admit(&roots, &link).unwrap_err(), AdmitError::Symlink);
    let gone = home.path.join("ws/gone.txt");
    assert_eq!(admit(&roots, &gone).unwrap_err(), AdmitError::NotFound);
}

/// A fenced agent can read its thread folder itself, so what it may send from there stays as it is.
#[test]
fn the_threads_own_folder_still_works() {
    let home = Home::new();
    let files = FencedFiles::new(home.folders()).unwrap();
    let made = home.put(".goat2/threads/t1/artifacts/report.txt", "report");
    let card = home.put(".goat2/threads/t1/card.json", CANARY);
    let threads = home.path.join(".goat2/threads");
    let own = threads.join("t1");
    let roots = hold(&own, RootKind::ThreadFolder { threads }).behind_fence(&files);
    assert_eq!(
        admit(made.to_str().unwrap(), &roots, None)
            .unwrap()
            .size_bytes,
        6
    );
    let refused = admit(card.to_str().unwrap(), &roots, None).unwrap_err();
    assert_eq!(refused, AdmitError::HostFile);
}
