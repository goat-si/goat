//! File systems on which a name stands for an open file or for another process, and files that are swapped
//! between the check and the opening.

use std::collections::HashSet;
use std::fs::File;
use std::io::Seek;
use std::os::fd::AsRawFd;
use std::os::unix::fs::symlink;

use super::*;
use crate::anchored::{HeldFolder, PlaceId};
use crate::data_folders::between::{self, Moment};
use crate::data_folders::system::SystemFolders;

/// Read as a caller that lets the guard find the real root first.
fn read_in_checked_root(
    guard: &DataFolderGuard,
    root: &Path,
    relative: &str,
) -> Result<String, FolderRefusal> {
    let root = guard.check_root(root)?;
    let mut text = String::new();
    guard
        .open_in(&root, Path::new(relative), Access::Read)?
        .file()
        .read_to_string(&mut text)?;
    Ok(text)
}

fn unguarded() -> DataFolderGuard {
    DataFolderGuard::new(GuardedFolders::default()).unwrap()
}

#[test]
fn a_guarded_file_that_is_open_is_not_read_through_its_descriptor() {
    let home = Home::new();
    let guard = home.guard();
    let mut secret = File::open(home.at(".goat2/settings.json")).unwrap();
    let number = secret.as_raw_fd().to_string();
    // The name does lead to the secret, or the test would show nothing.
    assert_eq!(
        std::fs::read_to_string(Path::new("/dev/fd").join(&number)).unwrap(),
        CANARY
    );
    symlink("/dev/fd", home.at("ws/open")).unwrap();
    symlink("/dev", home.at("ws/dev")).unwrap();
    let in_dev = format!("dev/fd/{number}");
    let in_fd = format!("fd/{number}");
    let mut found = Vec::new();
    for (root, relative) in [
        (PathBuf::from("/"), &in_dev),
        (PathBuf::from("/dev"), &in_fd),
        (PathBuf::from("/dev/fd"), &number),
        (home.at("ws/open"), &number),
        (home.at("ws/dev"), &in_fd),
        (home.at("ws/dev/fd"), &number),
    ] {
        for way in [read, read_in_checked_root] {
            // Both descriptors share one position in the file on macOS.
            secret.rewind().unwrap();
            if let Ok(text) = way(&guard, &root, relative) {
                found.push(format!("{relative}: {text}"));
            }
        }
    }
    assert_eq!(found, [""; 0]);
}

/// The refusal comes from the folder, so it does not tell which descriptors are open.
#[test]
fn system_folders_are_refused_whatever_is_asked_for_in_them() {
    let home = Home::new();
    let guard = home.guard();
    refused!(
        guard.check_root(Path::new("/dev")),
        FolderRefusal::SystemFolder
    );
    refused!(
        guard.check_root(Path::new("/dev/fd")),
        FolderRefusal::SystemFolder
    );
    for access in [Access::Read, Access::Create, Access::Replace] {
        for relative in ["dev/fd/0", "dev/fd/none", "dev/goat-none/x", "dev/null"] {
            refused!(
                guard.open_checked(Path::new("/"), Path::new(relative), access),
                FolderRefusal::SystemFolder
            );
        }
    }
    // A root that was checked before anything was guarded is checked again.
    let root = unguarded().check_root(Path::new("/dev/fd")).unwrap();
    refused!(
        guard.open_in(&root, Path::new("0"), Access::Read),
        FolderRefusal::SystemFolder
    );
}

/// The two ways to recognise a system folder, each without the other.
#[test]
fn a_system_folder_is_recognised_by_its_place_and_by_its_type() {
    let home = Home::new();
    let sub = PlaceId::of(&home.at("ws/sub")).unwrap();
    let ws = (home.guard().check_root(&home.at("ws")).unwrap()).folder;
    let by_place = SystemFolders(Some(HashSet::from([sub])));
    refused!(
        by_place.step(&ws, "sub".as_ref()),
        FolderRefusal::SystemFolder
    );
    let by_type = SystemFolders(Some(HashSet::new()));
    by_type.step(&ws, "sub".as_ref()).unwrap();
    let top = HeldFolder::top_of(Path::new("/")).unwrap();
    let shows_open_files = if cfg!(target_os = "macos") {
        "dev"
    } else {
        "proc"
    };
    refused!(
        by_type.step(&top, shows_open_files.as_ref()),
        FolderRefusal::SystemFolder
    );
}

#[test]
fn a_file_swapped_between_the_check_and_the_opening_is_refused() {
    let home = Home::new();
    let swap = || {
        home.put("ws/other", "other");
        let (other, note) = (home.at("ws/other"), home.at("ws/sub/note.txt"));
        between::set(Moment::BeforeFileOpen, "note.txt", move || {
            std::fs::rename(other, note).unwrap();
        });
    };
    swap();
    refused!(
        read(&home.guard(), &home.at("ws"), "sub/note.txt"),
        FolderRefusal::Changed
    );
    swap();
    refused!(
        write(
            &home.guard(),
            &home.at("ws"),
            "sub/note.txt",
            Access::Replace
        ),
        FolderRefusal::Changed
    );
    assert_eq!(home.names("ws/sub"), ["note.txt"]);
    // Without folders to guard the new file is read, as before.
    home.put("ws/sub/note.txt", "note");
    swap();
    assert_eq!(
        read(&unguarded(), &home.at("ws"), "sub/note.txt").unwrap(),
        "other"
    );
}

#[test]
fn a_folder_that_is_not_the_one_its_name_stands_for_is_refused() {
    let home = Home::new();
    let swap = || {
        let (sub, away) = (home.at("ws/sub"), home.at("ws/away"));
        between::set(Moment::AfterFolderOpen, "sub", move || {
            std::fs::rename(&sub, away).unwrap();
            std::fs::create_dir(sub).unwrap();
        });
    };
    swap();
    refused!(
        read(&home.guard(), &home.at("ws"), "sub/note.txt"),
        FolderRefusal::Changed
    );
    std::fs::remove_dir(home.at("ws/sub")).unwrap();
    std::fs::rename(home.at("ws/away"), home.at("ws/sub")).unwrap();
    // Without folders to guard the folder that was opened is used, as before.
    swap();
    assert_eq!(
        read(&unguarded(), &home.at("ws"), "sub/note.txt").unwrap(),
        "note"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn without_folders_to_guard_descriptors_are_read_as_before() {
    let home = Home::new();
    let mut open = File::open(home.at(".goat2/settings.json")).unwrap();
    let number = open.as_raw_fd().to_string();
    for way in [read, read_in_checked_root] {
        for (root, relative) in [
            ("/", format!("dev/fd/{number}")),
            ("/dev/fd", number.clone()),
        ] {
            open.rewind().unwrap();
            assert_eq!(
                way(&unguarded(), Path::new(root), &relative).unwrap(),
                CANARY
            );
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::process::{Child, Command, Stdio};

    use super::*;

    /// A program that runs until it is dropped. Its environment holds the canary and nothing else.
    struct Running(Child);

    impl Running {
        fn start(folder: &Path) -> Self {
            let mut command = Command::new("/bin/cat");
            command
                .env_clear()
                .env("GOAT_TEST_CANARY", CANARY)
                .current_dir(folder)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped());
            let child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn()).unwrap();
            let mut running = Self(child);
            // An answer proves that the program itself runs, so that the environment is its own.
            let mut answer = [0];
            running.0.stdin.as_mut().unwrap().write_all(b"x").unwrap();
            (running.0.stdout.as_mut().unwrap())
                .read_exact(&mut answer)
                .unwrap();
            running
        }
    }

    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn the_environment_of_another_process_is_not_read() {
        let home = Home::new();
        let guard = home.guard();
        let child = Running::start(&home.at(".goat2/threads/t1"));
        let pid = child.0.id();
        symlink("/proc", home.at("ws/proc")).unwrap();
        let in_top = format!("proc/{pid}/environ");
        let in_proc = format!("{pid}/environ");
        let of_task = format!("{pid}/task/{pid}/environ");
        for (root, relative) in [
            (PathBuf::from("/"), in_top.as_str()),
            (PathBuf::from("/proc"), in_proc.as_str()),
            (PathBuf::from("/proc"), of_task.as_str()),
            (PathBuf::from(format!("/proc/{pid}")), "environ"),
            (home.at("ws/proc"), in_proc.as_str()),
        ] {
            // Without folders to guard it is read as before, which also shows that the canary is there.
            assert!(
                read_in_checked_root(&unguarded(), &root, relative)
                    .unwrap()
                    .contains(CANARY)
            );
            refused!(
                read_in_checked_root(&guard, &root, relative),
                FolderRefusal::SystemFolder
            );
            assert!(read(&guard, &root, relative).is_err());
        }
        // The working folder of the process is a link that leads into the data folder.
        let cwd = PathBuf::from(format!("/proc/{pid}/cwd"));
        refused!(guard.check_root(&cwd), FolderRefusal::InDataFolder);
        refused!(read(&guard, &cwd, "note.txt"), FolderRefusal::SystemFolder);
    }

    /// Such a folder has a file system of an ordinary type, so only its place tells.
    #[test]
    fn what_is_mounted_in_a_system_folder_is_refused_too() {
        let home = Home::new();
        let shared = match tempfile::tempdir_in("/dev/shm") {
            Ok(shared) => shared,
            Err(err) => {
                eprintln!("NOT RUN: /dev/shm cannot be used here: {err}");
                return;
            }
        };
        std::fs::write(shared.path().join("a"), "shared").unwrap();
        assert_eq!(read(&unguarded(), shared.path(), "a").unwrap(), "shared");
        refused!(
            read_in_checked_root(&home.guard(), shared.path(), "a"),
            FolderRefusal::SystemFolder
        );
    }
}
