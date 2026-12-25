//! Who uses a folder, with the process: what the build-output cleanup asks ([super::holders]).

use std::fs;
use std::path::{Path, PathBuf};

use super::{Holder, each_listed, holder_within, holders};

#[test]
fn own_handles_on_named_files_do_not_count_and_others_do() {
    let me = Some(std::process::id());
    let lock = PathBuf::from("/w/target/debug/.cargo-lock");
    let holder = |pid, path: &str| Holder {
        pid,
        path: PathBuf::from(path),
    };
    let own = std::slice::from_ref(&lock);
    let root = Path::new("/w");
    let mine = [holder(me, "/w/target/debug/.cargo-lock")];
    assert_eq!(holder_within(&mine, root, own), None);
    assert!(holder_within(&mine, root, &[]).is_some());
    // Every holder is looked at: ours first, then another process on the same file.
    let both = [
        mine[0].clone(),
        holder(Some(1), "/w/target/debug/.cargo-lock"),
    ];
    assert_eq!(holder_within(&both, root, own), Some(&both[1]));
    let file = [holder(me, "/w/src/main.rs")];
    assert!(holder_within(&file, root, own).is_some());
    // A mount point inside, but not one the folder lies in, nor a folder with a longer name.
    let mount = [holder(None, "/w/target/debug/deps/m")];
    assert!(holder_within(&mount, root, own).is_some());
    let around = [holder(None, "/"), holder(None, "/w2")];
    assert_eq!(holder_within(&around, root, own), None);
}

#[test]
fn a_listing_keeps_each_path_with_its_process() {
    let mut found = Vec::new();
    let read = each_listed("p7\nn/a\np9\nn/b c\nnpipe\n", 9, &mut |pid, path| {
        found.push((pid, path));
    });
    assert_eq!(read, Some(()));
    assert_eq!(
        found,
        [
            (Some(7), PathBuf::from("/a")),
            (Some(9), PathBuf::from("/b c"))
        ]
    );
    assert_eq!(each_listed("p7\nn/a\n", 9, &mut |_, _| {}), None);
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn the_system_names_this_process_in_a_folder_whose_name_is_not_ascii() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("한글 폴더");
    fs::create_dir(&folder).unwrap();
    let path = folder.join("파일");
    let open = fs::File::create(&path).unwrap();
    let all = holders().expect("this system tells what is open");
    let holder = holder_within(&all, &folder, &[]).expect("the open file");
    assert_eq!(holder.pid, Some(std::process::id()));
    let real = fs::canonicalize(&path).unwrap();
    assert_eq!(holder_within(&all, &folder, &[real]), None);
    drop(open);
    assert_eq!(holder_within(&holders().unwrap(), &folder, &[]), None);
}
