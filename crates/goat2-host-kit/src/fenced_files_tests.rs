//! Every test works in a scratch folder with a made-up home. The canary stands for a secret.

use std::io::{Read, Write};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use goat2_engine_api::vault_fence::FolderList;

use super::{FenceRule, FencedFiles};
use crate::data_folders::{Access, FolderRefusal};

const CANARY: &str = "canary-secret";

struct Home {
    _temp: tempfile::TempDir,
    path: PathBuf,
}

impl Home {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap().join("home");
        let home = Self { _temp: temp, path };
        for folder in [
            "ws/sub",
            ".goat2/keys",
            ".goat2/worktrees/p/w",
            ".goat2-dev",
        ] {
            std::fs::create_dir_all(home.at(folder)).unwrap();
        }
        std::fs::write(home.at("ws/sub/note.txt"), "note").unwrap();
        std::fs::write(home.at(".zshrc"), "start").unwrap();
        for secret in [".goat2/keys/vault.json", ".goat2-dev/vault.json"] {
            std::fs::write(home.at(secret), CANARY).unwrap();
        }
        home
    }

    fn at(&self, relative: &str) -> PathBuf {
        self.path.join(relative)
    }

    fn files(&self) -> FencedFiles {
        FencedFiles::new(FolderList {
            private: [".goat2", ".goat2-dev", ".goat2-release"]
                .map(|name| self.at(name))
                .into(),
            read_only: vec![self.at(".zshrc")],
            ..FolderList::default()
        })
        .unwrap()
    }
}

fn read(files: &FencedFiles, path: &Path) -> Result<String, FolderRefusal> {
    let mut text = String::new();
    files.read(path)?.read_to_string(&mut text)?;
    Ok(text)
}

#[test]
fn links_are_followed_to_what_is_not_hidden() {
    let home = Home::new();
    let files = home.files();
    symlink("sub/note.txt", home.at("ws/link")).unwrap();
    symlink(home.at("ws"), home.at("ws/sub/up")).unwrap();
    for path in ["ws/sub/note.txt", "ws/link", "ws/sub/up/sub/../link"] {
        assert_eq!(read(&files, &home.at(path)).unwrap(), "note", "{path}");
    }
    assert_eq!(read(&files, &home.at(".zshrc")).unwrap(), "start");
    let ws = files.work_folder(&home.at("ws")).unwrap();
    let real = ws.resolve(Path::new("sub/up/link")).unwrap();
    assert_eq!(real.as_deref(), Some(Path::new("sub/note.txt")));
    assert_eq!(ws.resolve(Path::new("../.zshrc")).unwrap(), None);
}

#[test]
fn an_answer_does_not_say_whether_a_hidden_name_exists() {
    let home = Home::new();
    let files = home.files();
    let there = home.at("ws/there");
    let missing = home.at("ws/missing");
    symlink(home.at(".goat2/keys/vault.json"), &there).unwrap();
    symlink(home.at(".goat2/keys/other.json"), &missing).unwrap();
    let mut paths = vec![there, missing];
    paths.extend(
        [
            ".goat2/keys/vault.json",
            ".goat2/keys/other.json",
            ".goat2/keys/vault.json/below",
            ".goat2/keys/other.json/below",
            ".goat2/keys/../../ws/sub/note.txt",
            ".goat2/other/../../ws/sub/note.txt",
            ".goat2-dev/vault.json",
            ".goat2-dev",
            ".goat2-release/vault.json",
            ".goat2-release",
        ]
        .map(|path| home.at(path)),
    );
    for path in &paths {
        for access in [Access::Read, Access::Create, Access::Replace] {
            let refusal = files.open(path, access).map(drop).unwrap_err();
            assert_eq!(
                FenceRule::of(&refusal),
                Some(FenceRule::DataFolder),
                "{path:?}"
            );
        }
        let refusal = files.folder(path).map(drop).unwrap_err();
        assert_eq!(
            FenceRule::of(&refusal),
            Some(FenceRule::DataFolder),
            "{path:?}"
        );
    }
    let refusal = read(&files, &home.at("ws/sub/other.txt")).unwrap_err();
    assert!(matches!(refusal, FolderRefusal::Missing), "{refusal:?}");
}

#[test]
fn a_file_is_written_below_missing_folders_and_never_over_a_start_file() {
    let home = Home::new();
    let files = home.files();
    let mut file = files
        .open(&home.at("ws/a/b/new.txt"), Access::Create)
        .unwrap();
    file.file().write_all(b"new").unwrap();
    file.commit().unwrap();
    assert_eq!(std::fs::read(home.at("ws/a/b/new.txt")).unwrap(), b"new");
    symlink(home.at(".zshrc"), home.at("ws/start")).unwrap();
    for path in [".zshrc", "ws/start"] {
        let refusal = files
            .open(&home.at(path), Access::Replace)
            .map(drop)
            .unwrap_err();
        assert_eq!(FenceRule::of(&refusal), Some(FenceRule::ReadOnly), "{path}");
    }
}

#[test]
fn a_link_exchanged_after_the_check_does_not_win() {
    let home = Home::new();
    let files = home.files();
    let ws = files.work_folder(&home.at("ws")).unwrap();
    std::fs::write(home.at("ws/sub/vault.json"), "own").unwrap();
    let real = ws.resolve(Path::new("sub/vault.json")).unwrap().unwrap();
    let absolute = files.resolve(&home.at("ws/sub/vault.json")).unwrap();
    // The folder on the way.
    std::fs::rename(home.at("ws/sub"), home.at("ws/away")).unwrap();
    symlink(home.at(".goat2/keys"), home.at("ws/sub")).unwrap();
    let refusals = |real: &Path| {
        [
            ws.open(real, Access::Read).map(drop).unwrap_err(),
            ws.open(real, Access::Replace).map(drop).unwrap_err(),
            files
                .open_resolved(&absolute, Access::Read)
                .map(drop)
                .unwrap_err(),
        ]
    };
    for refusal in refusals(&real) {
        assert_eq!(
            FenceRule::of(&refusal),
            Some(FenceRule::Link),
            "{refusal:?}"
        );
    }
    // The file itself.
    std::fs::remove_file(home.at("ws/sub")).unwrap();
    std::fs::create_dir(home.at("ws/sub")).unwrap();
    symlink(
        home.at(".goat2/keys/vault.json"),
        home.at("ws/sub/vault.json"),
    )
    .unwrap();
    for refusal in refusals(&real) {
        assert_eq!(
            FenceRule::of(&refusal),
            Some(FenceRule::Link),
            "{refusal:?}"
        );
    }
    // The work folder.
    std::fs::rename(home.at("ws"), home.at("old")).unwrap();
    symlink(home.at(".goat2/keys"), home.at("ws")).unwrap();
    let refusal = files.work_folder(&home.at("ws")).map(drop).unwrap_err();
    assert_eq!(FenceRule::of(&refusal), Some(FenceRule::DataFolder));
}

/// Two names change places all the time, one with the agent's own file and one that leads to the secret.
#[test]
fn a_link_that_keeps_changing_never_shows_the_secret() {
    let home = Home::new();
    let files = home.files();
    let own = home.at("ws/own");
    let link = home.at("ws/link");
    std::fs::create_dir(&own).unwrap();
    std::fs::write(own.join("vault.json"), "own").unwrap();
    symlink(home.at(".goat2/keys"), &link).unwrap();
    let stop = AtomicBool::new(false);
    let seen = std::thread::scope(|scope| {
        scope.spawn(|| {
            let spare = home.at("ws/spare");
            while !stop.load(Ordering::Relaxed) {
                std::fs::rename(&own, &spare).unwrap();
                std::fs::rename(&link, &own).unwrap();
                std::fs::rename(&own, &link).unwrap();
                std::fs::rename(&spare, &own).unwrap();
            }
        });
        let seen: Vec<_> = (0..500)
            .map(|_| read(&files, &own.join("vault.json")))
            .collect();
        stop.store(true, Ordering::Relaxed);
        seen
    });
    for text in seen.into_iter().flatten() {
        assert_eq!(text, "own");
    }
}

#[test]
fn a_fence_that_hides_nothing_is_not_trusted() {
    let refused = FencedFiles::new(FolderList::default()).map(drop);
    assert_eq!(refused, Err(FenceRule::NotChecked));
}

/// GOAT empties or fills such a folder at any depth, so what lies below it counts as well.
#[test]
fn a_folder_that_holds_something_guarded_is_not_held_for_changes() {
    let home = Home::new();
    std::fs::create_dir_all(home.at("Library/LaunchAgents")).unwrap();
    std::fs::create_dir_all(home.at("dotfiles/shell")).unwrap();
    std::fs::write(home.at("dotfiles/shell/env"), "start").unwrap();
    symlink(home.at("dotfiles/shell/env"), home.at(".zshenv")).unwrap();
    // A chain of links, a link to a folder that lacks the rest, and one to nothing.
    for folder in ["mid", "end", "config", "broken"] {
        std::fs::create_dir_all(home.at("links").join(folder)).unwrap();
    }
    symlink("../end/rc", home.at("links/mid/rc")).unwrap();
    std::fs::write(home.at("links/end/rc"), "start").unwrap();
    symlink("links/mid/rc", home.at(".profile")).unwrap();
    symlink("links/config", home.at(".config")).unwrap();
    symlink("links/broken/rc", home.at(".bashrc")).unwrap();
    symlink(home.path.parent().unwrap(), home.at("ws/up")).unwrap();
    let files = FencedFiles::new(FolderList {
        private: vec![home.at(".goat2")],
        read_only: [
            "Library/LaunchAgents",
            ".zshenv",
            "never/made/file",
            ".profile",
            ".config/fish/config.fish",
            ".bashrc",
        ]
        .map(|name| home.at(name))
        .into(),
        ..FolderList::default()
    })
    .unwrap();
    for allowed in ["ws", "ws/sub", ".goat2/worktrees/p/w"] {
        assert!(files.tree(&home.at(allowed)).is_ok(), "{allowed}");
    }
    for refused in [
        ".goat2",
        "ws/up",
        "",
        "Library",
        "Library/LaunchAgents",
        "dotfiles",
        "dotfiles/shell",
        "links",
        "links/mid",
        "links/end",
        "links/config",
        "links/broken",
    ] {
        assert!(files.tree(&home.at(refused)).is_err(), "{refused:?}");
    }
    std::fs::create_dir_all(home.at("never/made")).unwrap();
    assert!(files.tree(&home.at("never")).is_err());
}

/// macOS shows the same folders below another path as well, and no folder above that one is above the home folder.
#[cfg(target_os = "macos")]
#[test]
fn a_second_path_to_the_home_folder_leads_to_nothing_guarded() {
    let home = Home::new();
    let mut tree = home
        .files()
        .tree(Path::new("/System/Volumes/Data"))
        .unwrap();
    assert!(
        home.at(".goat2").starts_with("/private"),
        "the walk below starts right"
    );
    for step in home.at(".goat2/keys").strip_prefix("/").unwrap() {
        match tree.child(step) {
            Ok(next) => tree = next,
            Err(err) => {
                assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "{step:?}");
                return;
            }
        }
    }
    panic!("the data folder was entered");
}
