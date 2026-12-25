//! Media files of a caller behind the Vault fence. The canary stands for a secret.

use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use goat2_contracts::RuntimeMode;
use goat2_engine_api::vault_fence::FolderList;
use goat2_host_kit::fenced_files::{FenceRule, FencedCaller};

use crate::inputs::{InputRoots, read_image_input};
use crate::save_path::{SavePathPolicy, validate_output_path, write_output};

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

    fn caller(&self) -> FencedCaller {
        FencedCaller::hiding(self.folders())
    }
}

/// An image with the canary in it.
const IMAGE: &[u8] = b"\x89PNG\r\n\x1a\ncanary-secret";

fn policy(home: &Home, fenced: Option<FencedCaller>) -> SavePathPolicy {
    SavePathPolicy {
        workspace_root: Some(home.path.clone()),
        data_dir: Some(home.path.join(".goat2")),
        runtime_mode: RuntimeMode::FullAccess,
        is_plan_mode: false,
        is_phone_caller: false,
        fenced,
    }
}

#[test]
fn media_is_not_saved_over_a_start_file_or_into_a_data_folder() {
    let home = Home::new();
    let caller = home.caller();
    let open = policy(&home, None);
    let fenced = policy(&home, Some(caller.clone()));
    for (path, rule) in [
        (".zshrc", FenceRule::ReadOnly),
        (".goat2-release/new.png", FenceRule::DataFolder),
        (".goat2-release/sub/new.png", FenceRule::DataFolder),
    ] {
        for path in [path.to_owned(), home.path.join(path).display().to_string()] {
            let dest = validate_output_path(&path, &open).unwrap();
            let refused = validate_output_path(&path, &fenced).unwrap_err();
            assert_eq!(refused.to_string(), rule.to_string(), "{path}");
            // Also when the path was fine at first, and became this one while the image was made.
            let refused = write_output(&dest, IMAGE, None, Some(&caller)).unwrap_err();
            assert_eq!(refused.to_string(), rule.to_string(), "{path}");
        }
    }
    assert_eq!(std::fs::read(home.path.join(".zshrc")).unwrap(), b"start");
    assert!(!home.path.join(".goat2-release/sub").exists());
}

#[test]
fn a_folder_exchanged_while_the_image_was_made_does_not_win() {
    let home = Home::new();
    let caller = home.caller();
    let dest =
        validate_output_path("ws/out/new.png", &policy(&home, Some(caller.clone()))).unwrap();
    assert!(
        !home.path.join("ws/out").exists(),
        "a check leaves nothing behind"
    );
    symlink(home.path.join(".goat2-release"), home.path.join("ws/out")).unwrap();
    write_output(&dest, IMAGE, None, Some(&caller)).unwrap_err();
    assert!(!home.path.join(".goat2-release/new.png").exists());
}

#[test]
fn media_in_the_work_folder_is_saved_as_without_the_fence() {
    let home = Home::new();
    let caller = home.caller();
    let mut saved = Vec::new();
    for (name, fenced) in [("a", None), ("b", Some(&caller))] {
        let path = format!("ws/{name}/new.png");
        let dest = validate_output_path(&path, &policy(&home, fenced.cloned())).unwrap();
        assert_eq!(dest, home.path.join(&path));
        write_output(&dest, b"old", Some(&home.path), fenced).unwrap();
        saved.push(write_output(&dest, IMAGE, Some(&home.path), fenced).unwrap());
        assert_eq!(std::fs::read(&dest).unwrap(), IMAGE);
        assert_eq!(
            std::fs::read_dir(dest.parent().unwrap()).unwrap().count(),
            1
        );
    }
    assert_eq!(saved[0], saved[1]);
}

#[test]
fn an_input_is_not_read_from_a_hidden_folder() {
    let home = Home::new();
    home.put(".goat2-release/shot.png", IMAGE);
    home.put("ws/shot.png", IMAGE);
    let blob = home.put(".goat2/threads/t1/blobs/own.png", IMAGE);
    let read = |path: &str, fenced: Option<FencedCaller>| {
        let roots = InputRoots {
            workspace_root: Some(home.path.clone()),
            thread_blobs_dir: Some(home.path.join(".goat2/threads/t1/blobs")),
            data_dir: Some(home.path.join(".goat2")),
            fenced,
        };
        let input = read_image_input(path, &roots, 1024);
        input
            .map(|input| input.sha256)
            .map_err(|error| error.to_string())
    };
    let hidden = ".goat2-release/shot.png";
    assert!(read(hidden, None).is_ok());
    for path in [hidden, ".goat2-release/other.png"] {
        let refused = read(path, Some(home.caller())).unwrap_err();
        assert_eq!(refused, FenceRule::DataFolder.to_string(), "{path}");
    }
    // The thread's own media stays readable, as it is for the agent itself.
    for path in ["ws/shot.png", blob.to_str().unwrap()] {
        assert_eq!(read(path, Some(home.caller())), read(path, None), "{path}");
        assert!(read(path, None).is_ok(), "{path}");
    }
    assert!(Path::new(&blob).is_file());
}
