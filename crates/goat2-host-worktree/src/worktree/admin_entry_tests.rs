use super::*;
use std::path::PathBuf;

struct Places {
    _root: tempfile::TempDir,
    entries: PathBuf,
    closed: PathBuf,
}

impl Places {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap();
        let (entries, closed) = (path.join("worktrees"), path.join("closed"));
        std::fs::create_dir_all(entries.join("threads/logs")).unwrap();
        std::fs::write(
            entries.join("threads/gitdir"),
            "/work/.git
",
        )
        .unwrap();
        std::fs::create_dir_all(closed.join("threads")).unwrap();
        std::fs::write(closed.join("threads/log"), "the person's").unwrap();
        Self {
            _root: root,
            entries,
            closed,
        }
    }

    fn remove(&self, is_it: impl FnOnce(&str) -> bool) -> io::Result<Removed> {
        remove(&self.entries, OsStr::new("threads"), is_it)
    }
}

#[test]
fn only_the_entry_that_was_asked_for_goes() {
    let places = Places::new();
    let entry = places.entries.join("threads");
    assert_eq!(places.remove(|_| false).unwrap(), Removed::Other);
    std::fs::write(entry.join("locked"), "").unwrap();
    assert_eq!(places.remove(|_| true).unwrap(), Removed::Locked);
    std::fs::remove_file(entry.join("locked")).unwrap();
    assert_eq!(
        places.remove(|text| text == "/work/.git").unwrap(),
        Removed::Yes
    );
    assert!(!entry.exists() && places.entries.exists());
}

/// An agent swaps the folder of the entries for a link right after GOAT has looked at the entry.
#[test]
fn a_link_that_appears_after_the_check_leads_nowhere() {
    let places = Places::new();
    let moved = places.entries.with_file_name("moved");
    let removed = places.remove(|_| {
        std::fs::rename(&places.entries, &moved).unwrap();
        std::os::unix::fs::symlink(&places.closed, &places.entries).unwrap();
        true
    });
    assert_eq!(removed.unwrap(), Removed::Yes);
    let kept = std::fs::read_to_string(places.closed.join("threads/log")).unwrap();
    assert_eq!(kept, "the person's");
    assert!(!moved.join("threads").exists());
}

#[test]
fn an_entry_whose_file_is_a_pipe_does_not_hold_goat_up() {
    let places = Places::new();
    let gitdir = places.entries.join("threads/gitdir");
    std::fs::remove_file(&gitdir).unwrap();
    let made = std::process::Command::new("mkfifo").arg(&gitdir).status();
    assert!(made.unwrap().success());
    assert_eq!(places.remove(|_| true).unwrap(), Removed::Other);
}

/// An agent makes the folder of the entries a link to the folder above the home folder. The home folder then looks like an
/// entry, and the data folder lies in it.
#[test]
fn a_folder_that_holds_the_data_folder_is_no_entry() {
    use goat2_engine_api::vault_fence::{
        FenceDecision, FixedFence, FolderList, fence_for_this_thread,
    };

    let places = Places::new();
    let home = places.closed.join("jun");
    let data = home.join(".goat2");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("settings.json"), "the person's").unwrap();
    std::fs::write(home.join("gitdir"), "/work/.git").unwrap();
    let _fence = fence_for_this_thread(
        FixedFence {
            folders: Some(FolderList {
                private: vec![data.clone()],
                ..FolderList::default()
            }),
            ..FixedFence::new(FenceDecision::Plain)
        }
        .shared(),
    );
    assert_eq!(
        places.remove(|_| true).unwrap(),
        Removed::Yes,
        "a real one goes"
    );
    std::fs::remove_dir_all(&places.entries).unwrap();
    std::os::unix::fs::symlink(&places.closed, &places.entries).unwrap();
    assert!(remove(&places.entries, OsStr::new("jun"), |_| true).is_err());
    assert!(data.join("settings.json").exists() && home.join("gitdir").exists());
}
