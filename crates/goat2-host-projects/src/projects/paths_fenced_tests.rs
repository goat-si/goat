//! The folder of a project that an agent behind the Vault fence makes or changes.

use std::os::unix::fs::symlink;
use std::path::PathBuf;

use goat2_engine_api::vault_fence::FolderList;
use goat2_host_kit::fenced_files::{FenceRule, FencedCaller};

use super::{WorkspaceRootError, normalize_workspace_root, normalize_workspace_root_for};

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

#[test]
fn a_project_is_not_made_in_a_data_folder() {
    let home = Home::new();
    home.put(".goat2/keys/vault.json", CANARY);
    let caller = FencedCaller::hiding(home.folders());
    symlink(home.path.join(".goat2/keys"), home.path.join("ws/link")).unwrap();
    symlink(home.path.join(".goat2/new"), home.path.join("ws/broken")).unwrap();
    for (path, create) in [
        (".goat2", false),
        (".goat2/keys", false),
        ("ws/link", false),
        (".goat2/none", false),
        (".goat2/new", true),
        ("ws/broken", true),
        ("ws/link/new", true),
    ] {
        let raw = home.path.join(path).display().to_string();
        let refused = normalize_workspace_root_for(&raw, None, create, Some(&caller)).unwrap_err();
        let is_rule = matches!(refused, WorkspaceRootError::Fence(FenceRule::DataFolder));
        assert!(is_rule, "{path}: {refused:?}");
    }
    assert!(!home.path.join(".goat2/new").exists());
    assert!(!home.path.join(".goat2/keys/new").exists());
    // The same folder without the fence.
    let raw = home.path.join("ws/link").display().to_string();
    let real = normalize_workspace_root(&raw, None, false).unwrap();
    assert_eq!(PathBuf::from(real), home.path.join(".goat2/keys"));
}

/// A folder that holds a data folder is no secret. What is in it stays hidden.
#[test]
fn other_folders_are_the_same_for_everybody() {
    let home = Home::new();
    let caller = FencedCaller::hiding(home.folders());
    std::fs::create_dir_all(home.path.join(".goat2/worktrees/p/w")).unwrap();
    symlink("ws", home.path.join("link")).unwrap();
    home.put("ws/file", "text");
    for raw in [
        "~",
        "~/ws",
        "~/link",
        "~/ws/../ws",
        "~/.goat2/worktrees/p/w",
        "~/none",
        "~/ws/file",
    ] {
        let of = |fenced| {
            let root = normalize_workspace_root_for(raw, Some(&home.path), false, fenced);
            root.map_err(|error| error.to_string())
        };
        assert_eq!(of(Some(&caller)), of(None), "{raw}");
    }
    let made = normalize_workspace_root_for("~/ws/a/b", Some(&home.path), true, Some(&caller));
    assert_eq!(PathBuf::from(made.unwrap()), home.path.join("ws/a/b"));
    let entries = std::fs::read_dir(home.path.join("ws/a/b")).unwrap();
    assert_eq!(entries.count(), 0);
}
