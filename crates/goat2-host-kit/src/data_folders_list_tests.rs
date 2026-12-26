//! Listing folders, and walks through a tree.

use std::path::Path;

use goat2_engine_api::vault_fence::FolderList;

use super::*;
use crate::anchored::EntryKind;

fn list(
    guard: &DataFolderGuard,
    root: &Path,
    relative: &str,
) -> Result<Vec<String>, FolderRefusal> {
    let entries = guard.list_checked(root, Path::new(relative))?;
    let mut names: Vec<String> = (entries.into_iter())
        .map(|entry| {
            let mark = match entry.kind {
                EntryKind::File => "",
                EntryKind::Folder => "/",
                EntryKind::Link => "@",
                EntryKind::Other => "=",
            };
            format!("{}{mark}", entry.name.into_string().unwrap())
        })
        .collect();
    names.sort();
    Ok(names)
}

/// Everything a walk reaches that asks the list before it enters a folder. Links are followed only when `follow` says so.
fn walk(guard: &DataFolderGuard, root: &Path, follow: bool) -> Vec<String> {
    let root = guard.check_root(root).unwrap();
    let skip = guard.skip_list(&root).unwrap();
    let mut queue = vec![root.path().to_path_buf()];
    let mut found = Vec::new();
    while let Some(folder) = queue.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if skip.skips(&path) {
                continue;
            }
            found.push(
                path.strip_prefix(root.path())
                    .unwrap()
                    .display()
                    .to_string()
                    .replace('\\', "/"),
            );
            let is_link = entry.file_type().unwrap().is_symlink();
            if path.is_dir() && (follow || !is_link) {
                queue.push(path);
            }
        }
    }
    found.sort();
    found
}

#[test]
fn a_listing_leaves_out_data_folders_and_shows_the_rest() {
    let home = Home::new();
    let guard = home.guard();
    assert_eq!(list(&guard, &home.path, "").unwrap(), ["install/", "ws/"]);
    assert_eq!(list(&guard, &home.path, "ws/sub").unwrap(), ["note.txt"]);
    assert_eq!(list(&guard, &home.at("ws"), ".").unwrap(), ["sub/"]);
    // What is only read is no secret.
    assert_eq!(
        list(&guard, &home.at("install"), "bin").unwrap(),
        ["goat2-host"]
    );
    let work = home.at(".goat2/worktrees/p/w");
    assert_eq!(list(&guard, &work, "").unwrap(), ["src/"]);
    // It appears while the guard is in use.
    std::fs::create_dir(home.at(".goat2-release")).unwrap();
    assert_eq!(list(&guard, &home.path, "").unwrap(), ["install/", "ws/"]);
}

#[test]
fn a_hidden_folder_is_not_listed_and_does_not_say_what_is_in_it() {
    let home = Home::new();
    let guard = home.guard();
    for hidden in [
        ".goat2",
        ".goat2/threads",
        ".goat2/none",
        ".goat2/worktrees",
        ".goat2/worktrees/p/w",
        ".goat2-dev/worktrees/p",
    ] {
        refused!(
            list(&guard, &home.path, hidden),
            FolderRefusal::InDataFolder
        );
    }
    refused!(
        list(&guard, &home.at(".goat2/worktrees"), ""),
        FolderRefusal::InDataFolder
    );
    refused!(list(&guard, &home.path, "none"), FolderRefusal::Missing);
    refused!(
        list(&guard, &home.path, "ws/sub/note.txt"),
        FolderRefusal::NotAFolder
    );
    refused!(
        list(&guard, &home.at("ws"), "../.goat2"),
        FolderRefusal::BadPath
    );
}

#[test]
fn a_walk_does_not_enter_a_hidden_folder() {
    let home = Home::new();
    let dev = home.at("ws/.dev-data");
    std::fs::create_dir_all(dev.join("secrets")).unwrap();
    let mut folders = home.folders();
    folders.optional.push(dev);
    let guard = DataFolderGuard::new(folders).unwrap();
    let everything = [
        "install",
        "install/bin",
        "install/bin/goat2-host",
        "ws",
        "ws/sub",
        "ws/sub/note.txt",
    ];
    assert_eq!(walk(&guard, &home.path, true), everything);

    let root = guard.check_root(&home.path).unwrap();
    let skip = guard.skip_list(&root).unwrap();
    let paths: Vec<_> = skip
        .paths()
        .iter()
        .map(|path| path.to_str().unwrap().replace('\\', "/"))
        .collect();
    assert_eq!(
        paths,
        [".goat2", ".goat2-dev", ".goat2-release", "ws/.dev-data"]
    );
    // One that is made during the walk.
    std::fs::create_dir(home.at(".goat2-release")).unwrap();
    assert!(skip.skips(&home.at(".goat2-release")));
    // Nothing is left out below a folder without one.
    let sub = guard.check_root(&home.at("ws/sub")).unwrap();
    assert!(guard.skip_list(&sub).unwrap().paths().is_empty());
}

#[test]
fn without_folders_everything_is_listed() {
    let home = Home::new();
    let guard = DataFolderGuard::new(GuardedFolders::default()).unwrap();
    assert_eq!(
        list(&guard, &home.path, "").unwrap(),
        [".goat2-dev/", ".goat2/", "install/", "ws/"]
    );
    let root = guard.check_root(&home.path).unwrap();
    let skip = guard.skip_list(&root).unwrap();
    assert!(skip.paths().is_empty() && !skip.skips(&home.at(".goat2")));
}

/// GOAT's own copies of repositories: `repos/<host>/<owner>/<repository>`.
#[test]
fn a_managed_repository_is_a_work_folder_and_the_folders_above_it_are_not() {
    let home = Home::new();
    let repository = ".goat2/repos/github.com/owner/tool--0123456789ab.git";
    std::fs::create_dir_all(home.at(repository).join("worktrees/w")).unwrap();
    home.put(&format!("{repository}/HEAD"), "ref: refs/heads/main\n");
    let guard = home.guard();
    for closed in [
        ".goat2/repos",
        ".goat2/repos/github.com",
        ".goat2/repos/github.com/owner",
    ] {
        refused!(
            guard.check_root(&home.at(closed)),
            FolderRefusal::InDataFolder
        );
        refused!(
            list(&guard, &home.at(closed), ""),
            FolderRefusal::InDataFolder
        );
    }
    refused!(
        read(&guard, &home.path, &format!("{repository}/HEAD")),
        FolderRefusal::InDataFolder
    );
    let root = home.at(repository);
    assert_eq!(list(&guard, &root, "").unwrap(), ["HEAD", "worktrees/"]);
    guard.check_root(&root.join("worktrees/w")).unwrap();
    write(&guard, &root, "HEAD", Access::Replace).unwrap();
}

#[test]
fn the_list_of_the_fence_becomes_the_folders_of_the_guard() {
    let home = Home::new();
    let list = FolderList {
        private: vec![
            home.at(".goat2"),
            home.at(".goat2-dev"),
            home.at(".goat2-release"),
        ],
        read_only: vec![home.at("install")],
        // Work folders are found by their names in a data folder. One elsewhere opens nothing.
        worktrees: vec![home.at(".goat2/threads")],
        ..FolderList::default()
    };
    let folders = GuardedFolders::from(list);
    assert_eq!(folders.required, [home.at(".goat2")]);
    assert_eq!(
        folders.optional,
        [home.at(".goat2-dev"), home.at(".goat2-release")]
    );
    assert_eq!(folders.read_only, [home.at("install")]);
    let guard = DataFolderGuard::new(folders).unwrap();
    refused!(
        guard.check_root(&home.at(".goat2/threads/t1")),
        FolderRefusal::InDataFolder
    );
    // A machine that cannot fence gives an empty list.
    let nothing = GuardedFolders::from(FolderList::default());
    assert!(
        nothing.required.is_empty() && nothing.optional.is_empty() && nothing.read_only.is_empty()
    );
}

#[cfg(unix)]
mod links {
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::data_folders::between::{self, Moment};

    #[test]
    fn a_link_is_named_and_never_followed() {
        let home = Home::new();
        let guard = home.guard();
        symlink(home.at(".goat2"), home.at("ws/data")).unwrap();
        symlink(home.at("ws/sub"), home.at("ws/inner")).unwrap();
        assert_eq!(
            list(&guard, &home.at("ws"), "").unwrap(),
            ["data@", "inner@", "sub/"]
        );
        for link in ["data", "inner", "data/threads"] {
            refused!(list(&guard, &home.at("ws"), link), FolderRefusal::Link);
        }
        // The caller's own root may be a link, and what it leads to counts.
        let root = guard.check_root(&home.at("ws/inner")).unwrap();
        assert_eq!(
            guard.list_in(&root, Path::new("")).unwrap()[0].name,
            std::ffi::OsString::from("note.txt")
        );
        refused!(
            guard.check_root(&home.at("ws/data")),
            FolderRefusal::InDataFolder
        );
    }

    #[test]
    fn a_folder_swapped_for_a_link_before_it_is_opened_is_not_listed() {
        let home = Home::new();
        std::fs::create_dir(home.at("ws/sub/deep")).unwrap();
        let guard = home.guard();
        let (deep, hidden) = (home.at("ws/sub/deep"), home.at(".goat2/threads"));
        between::set(Moment::AfterFolderOpen, "sub", move || {
            std::fs::remove_dir(&deep).unwrap();
            symlink(hidden, deep).unwrap();
        });
        refused!(
            list(&guard, &home.at("ws"), "sub/deep"),
            FolderRefusal::Link
        );
    }

    #[test]
    fn a_walk_that_follows_links_stays_out_too() {
        let home = Home::new();
        std::fs::remove_dir_all(home.at("install")).unwrap();
        for (name, target) in [
            ("ws/data", ".goat2"),
            ("ws/thread", ".goat2/threads/t1"),
            ("ws/secret", ".goat2/settings.json"),
            ("ws/other-work", ".goat2/worktrees/p/w"),
            ("ws/inner", "ws/sub"),
            ("ws/dangling", "none"),
        ] {
            symlink(home.at(target), home.at(name)).unwrap();
        }
        symlink("/dev", home.at("ws/dev")).unwrap();
        let guard = home.guard();
        assert_eq!(
            walk(&guard, &home.path, true),
            [
                "ws",
                "ws/dangling",
                "ws/inner",
                "ws/inner/note.txt",
                "ws/sub",
                "ws/sub/note.txt"
            ]
        );
        // Under another name of the root the same folders are left out.
        symlink(&home.path, home.at("ws/again")).unwrap();
        let root = guard.check_root(&home.at("ws/again")).unwrap();
        let skip = guard.skip_list(&root).unwrap();
        assert!(skip.paths().contains(&".goat2".into()));
        assert!(skip.skips(&home.at("ws/again/.goat2")));
    }

    #[test]
    fn system_folders_are_left_out_of_the_top_folder() {
        let home = Home::new();
        let guard = home.guard();
        let top = list(&guard, Path::new("/"), "").unwrap();
        assert!(
            !top.contains(&"dev/".into()) && !top.contains(&"proc/".into()),
            "{top:?}"
        );
        let root = guard.check_root(Path::new("/")).unwrap();
        let skip = guard.skip_list(&root).unwrap();
        assert!(skip.paths().contains(&"dev".into()) && skip.skips(Path::new("/dev")));
        assert!(!skip.skips(Path::new("/usr")));
    }

    /// Worktrees can be kept on another disk. The folders above them there are GOAT's too.
    #[test]
    fn the_other_place_of_a_work_folder_is_left_out() {
        let home = Home::new();
        std::fs::create_dir_all(home.at("disk/p/w")).unwrap();
        std::fs::remove_dir_all(home.at(".goat2-dev/worktrees")).unwrap();
        symlink(home.at("disk"), home.at(".goat2-dev/worktrees")).unwrap();
        let guard = home.guard();
        assert_eq!(list(&guard, &home.path, "").unwrap(), ["install/", "ws/"]);
        let root = guard.check_root(&home.path).unwrap();
        let skip = guard.skip_list(&root).unwrap();
        assert!(skip.paths().contains(&"disk".into()) && skip.skips(&home.at("disk")));
    }
}
