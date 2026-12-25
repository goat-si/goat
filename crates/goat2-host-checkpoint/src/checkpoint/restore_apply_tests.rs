use super::*;

/// An agent swaps folders of its working tree for links while files are restored.
#[test]
fn a_restore_writes_and_removes_nothing_through_a_link() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap();
    let [tree, closed] = ["tree", "closed"].map(|name| path.join(name));
    std::fs::create_dir_all(tree.join("sub")).unwrap();
    std::fs::create_dir_all(closed.join("sub")).unwrap();
    std::fs::write(closed.join("sub/old"), "the person's").unwrap();
    let root = HeldFolder::at(&tree).unwrap();
    // The working tree itself.
    std::fs::rename(&tree, path.join("moved")).unwrap();
    std::os::unix::fs::symlink(&closed, &tree).unwrap();
    write_atomic(&root, "sub/old", 0o100_644, b"restored").unwrap();
    write_atomic(&root, "new/deep/run", MODE_EXEC, b"#!").unwrap();
    write_atomic(
        &root,
        "way",
        MODE_LINK,
        closed.as_os_str().as_encoded_bytes(),
    )
    .unwrap();
    // A folder in it.
    assert!(write_atomic(&root, "way/sub/old", 0o100_644, b"planted").is_err());
    assert!(remove_path(&root, "way/sub/old").is_err());
    for unsafe_path in ["../closed/sub/old", "/etc/x", "a//b", ""] {
        assert!(write_atomic(&root, unsafe_path, 0o100_644, b"x").is_err());
        assert!(remove_path(&root, unsafe_path).is_err());
    }
    let read = |file: &str| std::fs::read_to_string(path.join(file)).unwrap();
    assert_eq!(read("closed/sub/old"), "the person's");
    assert_eq!(read("moved/sub/old"), "restored");
    let mode = std::os::unix::fs::PermissionsExt::mode(
        &path
            .join("moved/new/deep/run")
            .metadata()
            .unwrap()
            .permissions(),
    );
    assert_eq!(mode & 0o100, 0o100);
    remove_path(&root, "new/deep/run").unwrap();
    remove_path(&root, "never/there").unwrap();
    assert!(!path.join("moved/new").exists(), "empty folders go too");
    assert_eq!(std::fs::read_dir(&closed).unwrap().count(), 1);
}

/// The same with the fence on, when the swap comes before GOAT opens the working tree.
#[test]
fn a_restore_does_not_start_in_a_folder_with_something_guarded_in_it() {
    use goat2_engine_api::vault_fence::{
        FenceDecision, FixedFence, FolderList, fence_for_this_thread,
    };

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap();
    let [tree, library, data] = ["tree", "Library", ".goat2"].map(|name| path.join(name));
    for folder in [&tree, &data, &library.join("LaunchAgents")] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let _fence = fence_for_this_thread(
        FixedFence {
            folders: Some(FolderList {
                private: vec![data.clone()],
                read_only: vec![library.join("LaunchAgents")],
                ..FolderList::default()
            }),
            ..FixedFence::new(FenceDecision::Plain)
        }
        .shared(),
    );
    let apply = |file: &str| {
        let write = Some((0o100_644, b"planted".to_vec()));
        let change = Change {
            path: file.to_owned(),
            expect: None,
            write,
        };
        apply_changes(&tree, &mut [change], ObjectFormat::Sha1, true, false)
    };
    apply("LaunchAgents/a.plist").unwrap();
    std::fs::rename(&tree, path.join("moved")).unwrap();
    for closed in [&library, &path] {
        std::os::unix::fs::symlink(closed, &tree).unwrap();
        assert!(apply("LaunchAgents/x.plist").is_err());
        assert!(apply(".goat2/settings.json").is_err());
        std::fs::remove_file(&tree).unwrap();
    }
    assert_eq!(
        std::fs::read_dir(library.join("LaunchAgents"))
            .unwrap()
            .count(),
        0
    );
    assert_eq!(std::fs::read_dir(&data).unwrap().count(), 0);
}
