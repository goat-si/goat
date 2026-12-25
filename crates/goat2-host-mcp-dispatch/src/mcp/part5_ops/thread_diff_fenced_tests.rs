//! The untracked files of a diff for an agent behind the Vault fence.

use std::os::unix::fs::symlink;

use goat2_host_kit::fenced_files::FolderList;

use super::*;

const CANARY: &str = "canary-secret";

/// Git listed plain files. Before they are read, a link takes the place of a folder and of a file.
#[test]
fn a_link_exchanged_since_git_listed_the_files_does_not_win() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let (work, hidden) = (home.join("work"), home.join(".goat2-release"));
    for folder in [&work, &hidden] {
        std::fs::create_dir(folder).unwrap();
        std::fs::write(folder.join("notes.txt"), "own words\n").unwrap();
    }
    std::fs::write(hidden.join("vault.txt"), CANARY).unwrap();
    let caller = FencedCaller::hiding(FolderList {
        private: vec![hidden.clone()],
        ..FolderList::default()
    });
    let diff = FencedDiff::new(&caller, &work).unwrap();
    symlink(&hidden, work.join("sub")).unwrap();
    let inspect = |fenced: Option<&FencedDiff>| {
        let listed = vec!["notes.txt".to_owned(), "sub/vault.txt".to_owned()];
        let seen = inspect_untracked_files_blocking(&work, listed, true, 4096, false, 10, fenced);
        let names: Vec<String> = seen.entries.into_iter().map(|entry| entry.path).collect();
        (names, String::from_utf8(seen.patch_bytes).unwrap())
    };

    let (names, patch) = inspect(None);
    assert_eq!(names, ["notes.txt", "sub/vault.txt"]);
    assert!(patch.contains(CANARY));

    let (names, patch) = inspect(Some(&diff));
    assert_eq!(names, ["notes.txt"]);
    assert!(patch.contains("own words") && !patch.contains(CANARY));
    // Also when the link comes after the last look at the folder.
    assert!(diff.read("sub/vault.txt").is_err());
    assert_eq!(diff.read("notes.txt").unwrap(), b"own words\n");
}
