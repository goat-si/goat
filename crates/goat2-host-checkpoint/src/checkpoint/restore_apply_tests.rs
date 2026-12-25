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
