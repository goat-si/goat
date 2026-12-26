use super::*;
use std::os::unix::fs::symlink;

#[test]
fn removing_follows_no_link() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap();
    let [closed, open] = ["closed", "open"].map(|name| path.join(name));
    std::fs::create_dir_all(open.join("tree/deep")).unwrap();
    std::fs::create_dir(&closed).unwrap();
    std::fs::write(closed.join("kept"), "kept").unwrap();
    std::fs::write(open.join("tree/deep/file"), "x").unwrap();
    symlink(&closed, open.join("tree/deep/link")).unwrap();
    let tree = HeldTree::at(&open).unwrap();
    tree.remove_all(OsStr::new("tree")).unwrap();
    tree.remove_all(OsStr::new("never there")).unwrap();
    assert!(!open.join("tree").exists());
    std::fs::rename(&open, path.join("moved")).unwrap();
    symlink(&closed, &open).unwrap();
    tree.remove_all(OsStr::new("kept")).unwrap();
    assert!(closed.join("kept").exists());
}

#[test]
fn a_closed_folder_is_neither_entered_nor_emptied() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap();
    std::fs::create_dir_all(path.join("all/open")).unwrap();
    std::fs::create_dir_all(path.join("all/closed/deep")).unwrap();
    std::fs::write(path.join("all/closed/kept"), "kept").unwrap();
    let closed = PlaceId::of(&path.join("all/closed")).unwrap();
    let closed = Arc::new(HashSet::from([closed]));
    let hold =
        |name: &str| HeldTree::new(HeldFolder::at(&path.join(name)).unwrap(), closed.clone());
    assert!(hold("all/closed").is_err());
    let tree = hold("").unwrap();
    assert!(
        tree.child(OsStr::new("all"))
            .unwrap()
            .child(OsStr::new("closed"))
            .is_err()
    );
    assert!(tree.remove_all(OsStr::new("all")).is_err());
    assert!(path.join("all/closed/kept").exists() && path.join("all/closed/deep").exists());
}
