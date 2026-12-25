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
