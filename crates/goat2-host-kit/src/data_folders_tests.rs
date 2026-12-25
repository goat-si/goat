//! Every test works in a scratch folder with a made-up home. The canary stands for a secret.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use super::{Access, DataFolderGuard, FolderRefusal, GuardedFolders};

const CANARY: &str = "canary-secret";

struct Home {
    _temp: tempfile::TempDir,
    path: PathBuf,
}

impl Home {
    /// A home folder with a workspace, the host's own data folder and a second one.
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap().join("home");
        let home = Self { _temp: temp, path };
        for folder in [
            "ws/sub",
            ".goat2/threads/t1",
            ".goat2/worktrees/p/w/src",
            ".goat2/projects/site/src",
            ".goat2-dev/worktrees/p/w",
            "install/bin",
        ] {
            std::fs::create_dir_all(home.at(folder)).unwrap();
        }
        home.put("ws/sub/note.txt", "note");
        home.put("install/bin/goat2-host", "program");
        for secret in [
            ".goat2/settings.json",
            ".goat2/threads/t1/note.txt",
            ".goat2-dev/settings.json",
        ] {
            home.put(secret, CANARY);
        }
        home
    }

    fn at(&self, relative: &str) -> PathBuf {
        self.path.join(relative)
    }

    fn put(&self, relative: &str, text: &str) {
        std::fs::write(self.at(relative), text).unwrap();
    }

    fn text(&self, relative: &str) -> String {
        std::fs::read_to_string(self.at(relative)).unwrap()
    }

    fn folders(&self) -> GuardedFolders {
        GuardedFolders {
            required: vec![self.at(".goat2")],
            optional: vec![self.at(".goat2-dev"), self.at(".goat2-release")],
            read_only: vec![
                self.at("install"),
                self.at(".zshenv"),
                self.at("Library/LaunchAgents"),
            ],
        }
    }

    fn guard(&self) -> DataFolderGuard {
        DataFolderGuard::new(self.folders()).unwrap()
    }

    /// The names in a folder, sorted.
    fn names(&self, relative: &str) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.at(relative))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

fn read(guard: &DataFolderGuard, root: &Path, relative: &str) -> Result<String, FolderRefusal> {
    let mut text = String::new();
    guard
        .open_checked(root, Path::new(relative), Access::Read)?
        .file()
        .read_to_string(&mut text)?;
    Ok(text)
}

fn write(
    guard: &DataFolderGuard,
    root: &Path,
    relative: &str,
    access: Access,
) -> Result<(), FolderRefusal> {
    let mut file = guard.open_checked(root, Path::new(relative), access)?;
    file.file().write_all(b"new")?;
    file.commit()
}

macro_rules! refused {
    ($result:expr, $reason:pat) => {
        match $result {
            Err($reason) => {}
            other => panic!("expected {}, got {other:?}", stringify!($reason)),
        }
    };
}

#[test]
fn a_file_below_the_root_is_read_created_and_replaced() {
    let home = Home::new();
    let guard = home.guard();
    let ws = home.at("ws");
    assert_eq!(read(&guard, &ws, "./sub/note.txt").unwrap(), "note");
    write(&guard, &ws, "a/b/new.txt", Access::Create).unwrap();
    assert_eq!(home.text("ws/a/b/new.txt"), "new");
    write(&guard, &ws, "sub/note.txt", Access::Replace).unwrap();
    assert_eq!(home.text("ws/sub/note.txt"), "new");
    write(&guard, &ws, "sub/other.txt", Access::Replace).unwrap();
    assert_eq!(home.names("ws/sub"), ["note.txt", "other.txt"]);
}

#[test]
fn a_root_in_a_data_folder_is_refused_except_worktrees_and_projects() {
    let home = Home::new();
    let guard = home.guard();
    for private in [
        ".goat2",
        ".goat2/threads",
        ".goat2/threads/t1",
        ".goat2/worktrees",
        ".goat2/worktrees/p",
        ".goat2/projects",
        ".goat2-dev",
        ".goat2-dev/worktrees/p",
    ] {
        refused!(
            guard.check_root(&home.at(private)),
            FolderRefusal::InDataFolder
        );
    }
    for allowed in [
        "",
        "ws",
        "install",
        ".goat2/worktrees/p/w",
        ".goat2/worktrees/p/w/src",
        ".goat2/projects/site",
        ".goat2/projects/site/src",
        ".goat2-dev/worktrees/p/w",
    ] {
        guard
            .check_root(&home.at(allowed))
            .unwrap_or_else(|err| panic!("{allowed}: {err:?}"));
    }
    write(
        &guard,
        &home.at(".goat2/worktrees/p/w"),
        "src/a.rs",
        Access::Create,
    )
    .unwrap();
}

#[test]
fn a_data_folder_inside_an_exempt_folder_is_private_and_keeps_its_own_exemptions() {
    let home = Home::new();
    let dev = home.at(".goat2/worktrees/p/w/.dev-data");
    std::fs::create_dir_all(dev.join("worktrees/p2/w2")).unwrap();
    std::fs::write(dev.join("settings.json"), CANARY).unwrap();
    let mut folders = home.folders();
    folders.optional.push(dev.clone());
    let guard = DataFolderGuard::new(folders).unwrap();
    refused!(guard.check_root(&dev), FolderRefusal::InDataFolder);
    refused!(
        read(
            &guard,
            &home.at(".goat2/worktrees/p/w"),
            ".dev-data/settings.json"
        ),
        FolderRefusal::InDataFolder
    );
    guard.check_root(&dev.join("worktrees/p2/w2")).unwrap();
}

#[test]
fn a_data_folder_below_the_root_is_refused_and_nothing_is_made_in_it() {
    let home = Home::new();
    let guard = home.guard();
    for below in [
        ".goat2/settings.json",
        ".goat2/threads/t1/note.txt",
        ".goat2-dev/settings.json",
        // What is missing must not tell a hidden name from a free one.
        ".goat2/threads/none/none.txt",
        ".goat2/worktrees/p/w/a.txt",
        ".goat2/projects/site/a.txt",
    ] {
        for access in [Access::Read, Access::Create, Access::Replace] {
            refused!(
                guard.open_checked(&home.path, Path::new(below), access),
                FolderRefusal::InDataFolder
            );
        }
    }
    assert_eq!(home.names(".goat2/threads"), ["t1"]);
    assert_eq!(home.text(".goat2/settings.json"), CANARY);
}

#[test]
fn a_missing_optional_folder_is_skipped_and_a_required_one_refuses() {
    let home = Home::new();
    let guard = home.guard();
    assert_eq!(
        read(&guard, &home.at("ws"), "sub/note.txt").unwrap(),
        "note"
    );
    let mut folders = home.folders();
    folders.required.push(home.at("not-there"));
    refused!(DataFolderGuard::new(folders), FolderRefusal::Missing);
    // It appears while the guard is in use.
    std::fs::create_dir(home.at(".goat2-release")).unwrap();
    home.put(".goat2-release/settings.json", CANARY);
    refused!(
        read(&guard, &home.path, ".goat2-release/settings.json"),
        FolderRefusal::InDataFolder
    );
}

#[test]
fn a_data_folder_that_was_moved_stays_private() {
    let home = Home::new();
    let guard = home.guard();
    std::fs::rename(home.at(".goat2-dev"), home.at("ws/moved")).unwrap();
    refused!(
        read(&guard, &home.at("ws"), "moved/settings.json"),
        FolderRefusal::InDataFolder
    );
}

#[test]
fn names_of_protected_paths_that_do_not_exist_yet_cannot_be_taken() {
    let home = Home::new();
    let guard = home.guard();
    for (taken, reason_is_data) in [
        (".goat2-release/settings.json", true),
        (".zshenv", false),
        ("Library/LaunchAgents/x.plist", false),
        // Case-insensitive file systems see the same names here.
        (".GOAT2-Release/settings.json", true),
        (".ZshEnv", false),
        (".z\u{17f}henv", false),
        ("Library/launchagents/x.plist", false),
    ] {
        for access in [Access::Create, Access::Replace] {
            let result = write(&guard, &home.path, taken, access);
            match result {
                Err(FolderRefusal::InDataFolder) if reason_is_data => {}
                Err(FolderRefusal::ReadOnly) if !reason_is_data => {}
                other => panic!("{taken}: {other:?}"),
            }
        }
    }
    assert!(!home.at(".goat2-release").exists());
    assert!(!home.at(".zshenv").exists());
    assert_eq!(home.names("Library"), [""; 0]);
    write(&guard, &home.path, "Library/Other/x.plist", Access::Create).unwrap();
}

#[test]
fn a_read_only_folder_is_read_but_never_written() {
    let home = Home::new();
    let guard = home.guard();
    let relative = "install/bin/goat2-host";
    assert_eq!(read(&guard, &home.path, relative).unwrap(), "program");
    refused!(
        write(&guard, &home.path, relative, Access::Replace),
        FolderRefusal::ReadOnly
    );
    for (root, relative) in [
        ("", "install/bin/other"),
        ("install/bin", "other"),
        ("install", "new/x"),
    ] {
        refused!(
            write(&guard, &home.at(root), relative, Access::Create),
            FolderRefusal::ReadOnly
        );
    }
    assert_eq!(home.names("install"), ["bin"]);
    // A single file can be protected too.
    home.put(".zshenv", "startup");
    refused!(
        write(&guard, &home.path, ".zshenv", Access::Replace),
        FolderRefusal::ReadOnly
    );
    assert_eq!(home.text(".zshenv"), "startup");
}

#[test]
fn create_never_replaces_and_an_unfinished_write_leaves_nothing() {
    let home = Home::new();
    let guard = home.guard();
    let ws = home.at("ws");
    refused!(
        write(&guard, &ws, "sub/note.txt", Access::Create),
        FolderRefusal::Exists
    );
    // Another writer takes the name after the file was opened.
    let mut late = guard
        .open_checked(&ws, Path::new("sub/late.txt"), Access::Create)
        .unwrap();
    late.file().write_all(b"new").unwrap();
    home.put("ws/sub/late.txt", "first");
    refused!(late.commit(), FolderRefusal::Exists);
    drop(
        guard
            .open_checked(&ws, Path::new("sub/dropped.txt"), Access::Replace)
            .unwrap(),
    );
    assert_eq!(home.text("ws/sub/note.txt"), "note");
    assert_eq!(home.text("ws/sub/late.txt"), "first");
    assert_eq!(home.names("ws/sub"), ["late.txt", "note.txt"]);
}

#[test]
fn replace_refuses_when_the_file_changed_since_it_was_opened() {
    let home = Home::new();
    let guard = home.guard();
    let ws = home.at("ws");
    let open = || {
        let mut file = guard
            .open_checked(&ws, Path::new("sub/note.txt"), Access::Replace)
            .unwrap();
        file.file().write_all(b"new").unwrap();
        file
    };
    let mut seen = String::new();
    let mut in_place = open();
    in_place
        .existing()
        .unwrap()
        .read_to_string(&mut seen)
        .unwrap();
    assert_eq!(seen, "note");
    home.put("ws/sub/note.txt", "written by a person");
    refused!(in_place.commit(), FolderRefusal::Changed);
    assert_eq!(home.text("ws/sub/note.txt"), "written by a person");

    let removed = open();
    std::fs::remove_file(home.at("ws/sub/note.txt")).unwrap();
    refused!(removed.commit(), FolderRefusal::Changed);

    let mut appeared = guard
        .open_checked(&ws, Path::new("sub/note.txt"), Access::Replace)
        .unwrap();
    assert!(appeared.existing().is_none());
    home.put("ws/sub/note.txt", "appeared");
    refused!(appeared.commit(), FolderRefusal::Changed);
    assert_eq!(home.text("ws/sub/note.txt"), "appeared");
    assert_eq!(home.names("ws/sub"), ["note.txt"]);
}

#[test]
fn only_plain_names_below_the_root_are_accepted() {
    let home = Home::new();
    let guard = home.guard();
    let absolute = home.at("ws/sub/note.txt");
    for bad in [
        "",
        ".",
        "..",
        "../ws/sub/note.txt",
        "sub/../../.goat2/settings.json",
        "a\0b",
    ]
    .map(Path::new)
    .into_iter()
    .chain([absolute.as_path()])
    {
        refused!(
            guard.open_checked(&home.at("ws"), bad, Access::Read),
            FolderRefusal::BadPath
        );
    }
    refused!(guard.check_root(Path::new("ws")), FolderRefusal::BadPath);
    refused!(guard.check_root(&home.at("none")), FolderRefusal::Missing);
    refused!(
        guard.check_root(&home.at("ws/sub/note.txt")),
        FolderRefusal::NotAFolder
    );
    refused!(read(&guard, &home.at("ws"), "sub"), FolderRefusal::NotAFile);
    refused!(
        read(&guard, &home.at("ws"), "sub/none"),
        FolderRefusal::Missing
    );
    refused!(
        read(&guard, &home.at("ws"), "sub/note.txt/x"),
        FolderRefusal::NotAFolder
    );
}

#[cfg(unix)]
mod links {
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::data_folders::between::{self, Moment};

    #[test]
    fn a_folder_swapped_for_a_link_after_the_check_is_not_followed() {
        let home = Home::new();
        let guard = home.guard();
        let root = guard.check_root(&home.at("ws/sub")).unwrap();
        std::fs::rename(home.at("ws"), home.at("old")).unwrap();
        // The new way leads to a folder with a file of the same name.
        std::fs::create_dir(home.at("ws")).unwrap();
        symlink(home.at(".goat2/threads/t1"), home.at("ws/sub")).unwrap();
        for access in [Access::Read, Access::Replace] {
            refused!(
                guard.open_checked(root.path(), Path::new("note.txt"), access),
                FolderRefusal::Link
            );
        }
        // A link to a harmless folder is refused too, because it is not the folder that was checked.
        std::fs::remove_file(home.at("ws/sub")).unwrap();
        symlink(home.at("old/sub"), home.at("ws/sub")).unwrap();
        refused!(read(&guard, root.path(), "note.txt"), FolderRefusal::Link);
        // The root that was checked is still held.
        let mut text = String::new();
        guard
            .open_in(&root, Path::new("note.txt"), Access::Read)
            .unwrap()
            .file()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "note");
    }

    #[test]
    fn a_folder_swapped_before_the_commit_gets_nothing() {
        let home = Home::new();
        let guard = home.guard();
        for (access, leaf) in [(Access::Create, "made.txt"), (Access::Replace, "note.txt")] {
            let mut file = guard
                .open_checked(&home.at("ws"), &Path::new("sub").join(leaf), access)
                .unwrap();
            file.file().write_all(b"new").unwrap();
            std::fs::rename(home.at("ws/sub"), home.at("away")).unwrap();
            symlink(home.at(".goat2/threads/t1"), home.at("ws/sub")).unwrap();
            refused!(file.commit(), FolderRefusal::Changed);
            assert_eq!(home.names(".goat2/threads/t1"), ["note.txt"]);
            assert_eq!(home.text(".goat2/threads/t1/note.txt"), CANARY);
            assert_eq!(home.names("away"), ["note.txt"]);
            assert_eq!(home.text("away/note.txt"), "note");
            std::fs::remove_file(home.at("ws/sub")).unwrap();
            std::fs::rename(home.at("away"), home.at("ws/sub")).unwrap();
        }
    }

    /// The folder is still below the root, but no longer where the caller said.
    #[test]
    fn a_folder_moved_within_the_root_before_the_commit_gets_nothing() {
        let home = Home::new();
        let guard = home.guard();
        for another_takes_its_name in [false, true] {
            let mut file = guard
                .open_checked(&home.at("ws"), Path::new("sub/made.txt"), Access::Create)
                .unwrap();
            file.file().write_all(b"new").unwrap();
            std::fs::rename(home.at("ws/sub"), home.at("ws/away")).unwrap();
            if another_takes_its_name {
                std::fs::create_dir(home.at("ws/sub")).unwrap();
            }
            refused!(file.commit(), FolderRefusal::Changed);
            assert_eq!(home.names("ws/away"), ["note.txt"]);
            if another_takes_its_name {
                assert_eq!(home.names("ws/sub"), [""; 0]);
                std::fs::remove_dir(home.at("ws/sub")).unwrap();
            }
            std::fs::rename(home.at("ws/away"), home.at("ws/sub")).unwrap();
        }
    }

    #[test]
    fn a_writer_that_is_faster_than_the_exchange_keeps_its_file() {
        let home = Home::new();
        let guard = home.guard();
        let (note, other) = (home.at("ws/sub/note.txt"), home.at("ws/other"));
        std::fs::write(&other, "written by a person").unwrap();
        between::set(Moment::BeforeExchange, "note.txt", move || {
            std::fs::rename(other, note).unwrap();
        });
        refused!(
            write(&guard, &home.at("ws"), "sub/note.txt", Access::Replace),
            FolderRefusal::Changed
        );
        assert_eq!(home.text("ws/sub/note.txt"), "written by a person");
        assert_eq!(home.names("ws/sub"), ["note.txt"]);
    }

    /// One thread keeps swapping a folder for a link while the other opens a file in it.
    #[test]
    fn swapping_all_the_time_never_shows_or_changes_a_hidden_file() {
        let home = Home::new();
        let guard = home.guard();
        let stop = AtomicBool::new(false);
        // The two names trade places in one step, so there is always a folder or a link to open.
        symlink(home.at(".goat2/threads/t1"), home.at("ws/link")).unwrap();
        let ws = guard.check_root(&home.at("ws")).unwrap();
        let mut opened = 0;
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    ws.folder.exchange("sub".as_ref(), "link".as_ref()).unwrap();
                }
            });
            for turn in 0..3000 {
                let result = read(&guard, &home.at("ws"), "sub/note.txt");
                if let Ok(text) = &result
                    && text == CANARY
                {
                    stop.store(true, Ordering::Relaxed);
                    panic!("turn {turn} read the hidden file");
                }
                opened += u32::from(result.is_ok());
                if turn % 10 == 0 {
                    let _ = write(&guard, &home.at("ws"), "sub/note.txt", Access::Replace);
                }
            }
            stop.store(true, Ordering::Relaxed);
        });
        assert!(opened > 0, "the test never opened the file");
        assert_eq!(home.text(".goat2/threads/t1/note.txt"), CANARY);
        assert_eq!(home.names(".goat2/threads/t1"), ["note.txt"]);
    }

    #[test]
    fn links_below_the_root_are_refused() {
        let home = Home::new();
        let guard = home.guard();
        symlink(home.at(".goat2"), home.at("ws/data")).unwrap();
        symlink(home.at("ws/sub"), home.at("ws/inner")).unwrap();
        symlink(home.at(".goat2/settings.json"), home.at("ws/leaf")).unwrap();
        symlink(home.at(".goat2/none"), home.at("ws/dangling")).unwrap();
        for relative in ["data/settings.json", "inner/note.txt", "leaf"] {
            refused!(read(&guard, &home.at("ws"), relative), FolderRefusal::Link);
        }
        for relative in ["data/x", "inner/note.txt", "leaf", "dangling", "dangling/x"] {
            refused!(
                write(&guard, &home.at("ws"), relative, Access::Replace),
                FolderRefusal::Link
            );
        }
        assert!(!home.at(".goat2/none").exists());
        assert_eq!(home.text(".goat2/settings.json"), CANARY);
    }

    #[test]
    fn another_name_for_a_data_folder_is_still_that_folder() {
        let home = Home::new();
        symlink(home.at(".goat2"), home.at("alias")).unwrap();
        let guard = home.guard();
        refused!(
            guard.check_root(&home.at("alias")),
            FolderRefusal::InDataFolder
        );
        refused!(
            guard.check_root(&home.at("alias/threads/t1")),
            FolderRefusal::InDataFolder
        );
        guard.check_root(&home.at("alias/worktrees/p/w")).unwrap();
        // The folders given to the guard can be links as well.
        let guard = DataFolderGuard::new(GuardedFolders {
            required: vec![home.at("alias")],
            ..GuardedFolders::default()
        })
        .unwrap();
        refused!(
            read(&guard, &home.path, ".goat2/settings.json"),
            FolderRefusal::InDataFolder
        );
        if home.at(".GOAT2").exists() {
            refused!(
                guard.check_root(&home.at(".GOAT2/threads")),
                FolderRefusal::InDataFolder
            );
            refused!(
                read(&guard, &home.path, ".GOAT2/settings.json"),
                FolderRefusal::InDataFolder
            );
        } else {
            eprintln!("NOT RUN: this file system tells .GOAT2 from .goat2");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_names_for_the_same_folder_are_refused() {
        use std::os::unix::fs::MetadataExt;
        let home = Home::new();
        let guard = home.guard();
        let on_volume = |relative: &str| {
            Path::new("/System/Volumes/Data").join(home.at(relative).strip_prefix("/").unwrap())
        };
        assert!(
            on_volume("ws").exists(),
            "the scratch folder is not on the data volume"
        );
        assert_eq!(
            read(&guard, &on_volume("ws"), "sub/note.txt").unwrap(),
            "note"
        );
        refused!(
            guard.check_root(&on_volume(".goat2/threads")),
            FolderRefusal::InDataFolder
        );
        refused!(
            read(&guard, &on_volume(""), ".goat2/settings.json"),
            FolderRefusal::InDataFolder
        );
        // A folder can be opened by its number alone, and that name shows no folder above it.
        let meta = home.at(".goat2/threads/t1").metadata().unwrap();
        let by_number = PathBuf::from(format!("/.vol/{}/{}", meta.dev(), meta.ino()));
        assert_eq!(
            std::fs::read_to_string(by_number.join("note.txt")).unwrap(),
            CANARY
        );
        assert!(guard.check_root(&by_number).is_err());
        assert!(read(&guard, &by_number, "note.txt").is_err());
        let below_top = by_number.strip_prefix("/").unwrap().join("note.txt");
        assert!(read(&guard, Path::new("/"), below_top.to_str().unwrap()).is_err());
    }

    #[test]
    fn a_worktrees_link_into_another_data_folder_exempts_nothing() {
        let home = Home::new();
        let secret = home.at(".goat2/claude-home/a/b");
        std::fs::create_dir_all(&secret).unwrap();
        std::fs::create_dir(home.at(".goat2-release")).unwrap();
        symlink(
            home.at(".goat2/claude-home"),
            home.at(".goat2-release/worktrees"),
        )
        .unwrap();
        // The same within one data folder.
        std::fs::remove_dir_all(home.at(".goat2-dev/worktrees")).unwrap();
        std::fs::create_dir_all(home.at(".goat2-dev/threads/t/blobs")).unwrap();
        symlink(
            home.at(".goat2-dev/threads"),
            home.at(".goat2-dev/worktrees"),
        )
        .unwrap();
        let guard = home.guard();
        refused!(guard.check_root(&secret), FolderRefusal::InDataFolder);
        refused!(
            guard.check_root(&home.at(".goat2-dev/threads/t/blobs")),
            FolderRefusal::InDataFolder
        );
    }

    #[test]
    fn worktrees_kept_on_another_disk_through_a_link_stay_usable() {
        let home = Home::new();
        std::fs::create_dir_all(home.at("disk/p/w")).unwrap();
        std::fs::remove_dir_all(home.at(".goat2-dev/worktrees")).unwrap();
        symlink(home.at("disk"), home.at(".goat2-dev/worktrees")).unwrap();
        let guard = home.guard();
        guard.check_root(&home.at("disk/p/w")).unwrap();
        guard
            .check_root(&home.at(".goat2-dev/worktrees/p/w"))
            .unwrap();
        refused!(
            guard.check_root(&home.at("disk/p")),
            FolderRefusal::InDataFolder
        );
        refused!(
            write(&guard, &home.path, "disk/p/w/x", Access::Create),
            FolderRefusal::InDataFolder
        );
    }

    #[test]
    fn the_missing_end_of_a_protected_link_cannot_be_made() {
        let home = Home::new();
        std::fs::create_dir(home.at("dotfiles")).unwrap();
        symlink("dotfiles/zshenv", home.at(".zshenv")).unwrap();
        let guard = home.guard();
        refused!(
            write(&guard, &home.path, "dotfiles/zshenv", Access::Create),
            FolderRefusal::ReadOnly
        );
        write(&guard, &home.path, "dotfiles/vimrc", Access::Create).unwrap();
        assert_eq!(home.names("dotfiles"), ["vimrc"]);
    }

    #[test]
    fn a_folder_that_cannot_be_looked_at_refuses_everything() {
        // SAFETY: infallible query.
        if unsafe { libc::geteuid() } == 0 {
            eprintln!("NOT RUN: root can look at every folder");
            return;
        }
        let home = Home::new();
        let shut = home.at("shut");
        std::fs::create_dir_all(shut.join("data")).unwrap();
        let mut folders = home.folders();
        folders.optional.push(shut.join("data"));
        let guard = DataFolderGuard::new(folders.clone()).unwrap();
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o000)).unwrap();
        let (new, used) = (
            DataFolderGuard::new(folders),
            read(&guard, &home.at("ws"), "sub/note.txt"),
        );
        std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o700)).unwrap();
        refused!(new, FolderRefusal::Io(_));
        refused!(used, FolderRefusal::Io(_));
    }

    #[test]
    fn a_second_name_for_a_read_only_file_cannot_be_replaced() {
        let home = Home::new();
        let program = home.at("install/bin/goat2-host");
        std::fs::hard_link(&program, home.at("ws/host")).unwrap();
        let mut folders = home.folders();
        folders.read_only = vec![program];
        let guard = DataFolderGuard::new(folders).unwrap();
        refused!(
            write(&guard, &home.at("ws"), "host", Access::Replace),
            FolderRefusal::ReadOnly
        );
    }

    #[test]
    fn a_pipe_does_not_block_and_modes_are_kept() {
        let home = Home::new();
        let guard = home.guard();
        let pipe = std::ffi::CString::new(home.at("ws/pipe").to_str().unwrap()).unwrap();
        // SAFETY: a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        for access in [Access::Read, Access::Replace] {
            refused!(
                guard.open_checked(&home.at("ws"), Path::new("pipe"), access),
                FolderRefusal::NotAFile
            );
        }
        let mode =
            |relative: &str| home.at(relative).metadata().unwrap().permissions().mode() & 0o777;
        let set = |mode| {
            std::fs::set_permissions(
                home.at("ws/sub/note.txt"),
                std::fs::Permissions::from_mode(mode),
            )
            .unwrap()
        };
        set(0o750);
        write(&guard, &home.at("ws"), "sub/note.txt", Access::Replace).unwrap();
        assert_eq!(mode("ws/sub/note.txt"), 0o750);
        // A file its owner made read-only is not replaced behind the owner's back.
        set(0o440);
        refused!(
            write(&guard, &home.at("ws"), "sub/note.txt", Access::Replace),
            FolderRefusal::Io(_)
        );
    }

    #[test]
    fn without_folders_the_open_still_follows_no_link() {
        let home = Home::new();
        let guard = DataFolderGuard::new(GuardedFolders::default()).unwrap();
        assert_eq!(
            read(&guard, &home.path, ".goat2/settings.json").unwrap(),
            CANARY
        );
        symlink(home.at(".goat2"), home.at("ws/data")).unwrap();
        refused!(
            read(&guard, &home.at("ws"), "data/settings.json"),
            FolderRefusal::Link
        );
    }
}

#[cfg(unix)]
#[path = "data_folders_system_tests.rs"]
mod system;

#[path = "data_folders_list_tests.rs"]
mod list;

#[cfg(unix)]
#[path = "data_folders_git_tests.rs"]
mod git;
