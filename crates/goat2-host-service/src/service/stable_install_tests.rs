use super::*;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};

const LABEL: &str = "si.goat.goat2.host";

/// A published version folder like the server archive's: goat2-host, a helper tree, a node binary, a link.
fn publish(prefix: &Path, version: &str, body: &str) -> PathBuf {
    let dir = prefix.join("versions").join(version);
    fs::create_dir_all(dir.join("node/bin")).unwrap();
    fs::write(dir.join(HOST), format!("host {body}")).unwrap();
    fs::set_permissions(dir.join(HOST), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(dir.join("node/bin/node"), format!("node {body}")).unwrap();
    fs::set_permissions(dir.join("node/bin/node"), fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(dir.join("release-public-key.pem"), "key").unwrap();
    symlink(HOST, dir.join("goat2")).unwrap();
    dir
}

fn layout(prefix: &Path) -> Layout {
    Layout::new(prefix, LABEL).unwrap()
}

fn read(path: PathBuf) -> String {
    fs::read_to_string(path).unwrap()
}

fn leftovers(prefix: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(prefix.join(CURRENT_DIR))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n != LABEL)
        .collect();
    names.sort();
    names
}

#[test]
fn first_activation_creates_a_real_folder_at_the_stable_path() {
    let tmp = tempfile::tempdir().unwrap();
    let prefix = tmp.path();
    let v1 = publish(prefix, "1.0.0", "one");
    let layout = layout(prefix);
    assert_eq!(layout.version().unwrap(), None);

    layout
        .prepare(&v1, "1.0.0")
        .unwrap()
        .activate()
        .unwrap()
        .commit()
        .unwrap();

    let canonical = fs::canonicalize(prefix).unwrap();
    assert_eq!(
        layout.exe(),
        canonical.join("current").join(LABEL).join("goat2-host")
    );
    // A real file, not a link into versions/: TCC keys the grant on the resolved path.
    assert!(
        !fs::symlink_metadata(layout.dir())
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(
        fs::symlink_metadata(layout.exe())
            .unwrap()
            .file_type()
            .is_file()
    );
    assert_eq!(fs::canonicalize(layout.exe()).unwrap(), layout.exe());
    assert_eq!(read(layout.exe()), "host one");
    assert_eq!(read(layout.dir().join("node/bin/node")), "node one");
    assert_eq!(read(layout.dir().join("release-public-key.pem")), "key");
    assert_eq!(
        fs::read_link(layout.dir().join("goat2")).unwrap(),
        Path::new(HOST)
    );
    let mode = fs::metadata(layout.exe()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);
    assert_eq!(layout.version().unwrap().as_deref(), Some("1.0.0"));
    assert!(!layout.previous().exists());
    assert!(leftovers(prefix).is_empty());
    // The published version is never touched.
    assert!(!v1.join(VERSION_MARKER).exists());
}

#[test]
fn update_keeps_the_path_swaps_the_contents_and_keeps_the_old_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let prefix = tmp.path();
    let v1 = publish(prefix, "1.0.0", "one");
    let v2 = publish(prefix, "2.0.0", "two");
    let v3 = publish(prefix, "3.0.0", "three");
    let layout = layout(prefix);
    layout
        .prepare(&v1, "1.0.0")
        .unwrap()
        .activate()
        .unwrap()
        .commit()
        .unwrap();
    let exe = layout.exe();

    let activation = layout.prepare(&v2, "2.0.0").unwrap().activate().unwrap();
    // Swapped in one step: the new copy is live and the old one sits aside, both whole.
    assert_eq!(read(exe.clone()), "host two");
    assert_eq!(read(activation.aside().join(HOST)), "host one");
    activation.commit().unwrap();
    assert_eq!(layout.exe(), exe);
    assert_eq!(layout.version().unwrap().as_deref(), Some("2.0.0"));
    assert_eq!(read(layout.previous().join(HOST)), "host one");
    assert_eq!(read(layout.previous().join("node/bin/node")), "node one");

    layout
        .prepare(&v3, "3.0.0")
        .unwrap()
        .activate()
        .unwrap()
        .commit()
        .unwrap();
    assert_eq!(read(exe), "host three");
    // Only the last replaced copy is kept.
    assert_eq!(read(layout.previous().join(HOST)), "host two");
    assert!(leftovers(prefix).is_empty());
    assert!(fs::read_dir(prefix.join(PREVIOUS_DIR)).unwrap().count() == 1);
}

#[test]
fn revert_restores_the_old_copy_exactly() {
    let tmp = tempfile::tempdir().unwrap();
    let prefix = tmp.path();
    let v1 = publish(prefix, "1.0.0", "one");
    let v2 = publish(prefix, "2.0.0", "two");
    let layout = layout(prefix);
    layout
        .prepare(&v1, "1.0.0")
        .unwrap()
        .activate()
        .unwrap()
        .commit()
        .unwrap();
    let ino = fs::metadata(layout.exe()).unwrap();

    let activation = layout.prepare(&v2, "2.0.0").unwrap().activate().unwrap();
    assert_eq!(read(layout.exe()), "host two");
    activation.revert().unwrap();

    assert_eq!(read(layout.exe()), "host one");
    assert_eq!(layout.version().unwrap().as_deref(), Some("1.0.0"));
    // The very same file is back (same inode), not a fresh copy.
    use std::os::unix::fs::MetadataExt;
    assert_eq!(fs::metadata(layout.exe()).unwrap().ino(), ino.ino());
    assert!(!layout.previous().exists());
    assert!(leftovers(prefix).is_empty());
}

#[test]
fn revert_of_a_first_activation_leaves_no_stable_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let prefix = tmp.path();
    let v1 = publish(prefix, "1.0.0", "one");
    let layout = layout(prefix);
    layout
        .prepare(&v1, "1.0.0")
        .unwrap()
        .activate()
        .unwrap()
        .revert()
        .unwrap();
    assert!(!layout.dir().exists());
    assert_eq!(layout.version().unwrap(), None);
    assert!(leftovers(prefix).is_empty());
}

#[test]
fn a_dropped_stage_and_stale_leftovers_are_removed() {
    let tmp = tempfile::tempdir().unwrap();
    let prefix = tmp.path();
    let v1 = publish(prefix, "1.0.0", "one");
    let layout = layout(prefix);
    let staged = layout.prepare(&v1, "1.0.0").unwrap();
    let path = staged.path().to_path_buf();
    assert!(path.join(HOST).is_file());
    drop(staged);
    assert!(!path.exists());

    // A crashed update's staging folder for this label is cleared by the next prepare (the
    // caller holds the label's unit lock); another label's folder is left alone.
    let stale = prefix.join(CURRENT_DIR).join(format!(".{LABEL}.next.dead"));
    let other = prefix
        .join(CURRENT_DIR)
        .join(".si.goat.goat2.host.abcd1234.next.live");
    fs::create_dir_all(stale.join("x")).unwrap();
    fs::create_dir_all(&other).unwrap();
    layout
        .prepare(&v1, "1.0.0")
        .unwrap()
        .activate()
        .unwrap()
        .commit()
        .unwrap();
    assert!(!stale.exists());
    assert!(other.exists());
}

#[test]
fn a_stable_copy_can_seed_another_service() {
    let tmp = tempfile::tempdir().unwrap();
    let prefix = tmp.path();
    let v1 = publish(prefix, "1.0.0", "one");
    let first = layout(prefix);
    first
        .prepare(&v1, "1.0.0")
        .unwrap()
        .activate()
        .unwrap()
        .commit()
        .unwrap();

    let source = managed_source(&first.exe()).unwrap();
    assert_eq!(source.version, "1.0.0");
    assert_eq!(source.dir, first.dir());
    let second = Layout::new(prefix, "si.goat.goat2.host.abcd1234").unwrap();
    second
        .prepare(&source.dir, &source.version)
        .unwrap()
        .activate()
        .unwrap()
        .commit()
        .unwrap();
    assert_eq!(read(second.exe()), "host one");
    assert_eq!(second.version().unwrap().as_deref(), Some("1.0.0"));
    assert_ne!(first.exe(), second.exe());
}

#[test]
fn prepare_refuses_bad_input() {
    let tmp = tempfile::tempdir().unwrap();
    let prefix = tmp.path();
    let v1 = publish(prefix, "1.0.0", "one");
    let layout = layout(prefix);
    assert!(
        layout
            .prepare(&prefix.join("versions/none"), "none")
            .is_err()
    );
    let empty = prefix.join("versions/empty");
    fs::create_dir_all(&empty).unwrap();
    assert!(
        layout.prepare(&empty, "empty").is_err(),
        "no goat2-host in the source"
    );
    for version in ["", ".", "..", "a/b", "a\nb"] {
        assert!(layout.prepare(&v1, version).is_err(), "version {version:?}");
    }
    let linked = prefix.join("versions/linked");
    symlink(&v1, &linked).unwrap();
    assert!(
        layout.prepare(&linked, "1.0.0").is_err(),
        "a linked source folder"
    );
    for label in ["", ".hidden", "a/b", "..", "with space"] {
        assert!(Layout::new(prefix, label).is_err(), "label {label:?}");
    }
    assert!(Layout::new(&prefix.join("missing"), LABEL).is_err());
}

#[test]
fn managed_source_recognizes_versions_and_stable_copies_only() {
    let tmp = tempfile::tempdir().unwrap();
    let prefix = fs::canonicalize(tmp.path()).unwrap();
    let v1 = publish(&prefix, "1.0.0", "one");
    assert_eq!(
        managed_source(&v1.join(HOST)),
        Some(Source {
            prefix: prefix.clone(),
            dir: v1.clone(),
            version: "1.0.0".into()
        })
    );
    // Through a launcher link it resolves to the same version.
    let bin = prefix.join("bin");
    fs::create_dir_all(&bin).unwrap();
    symlink(v1.join(HOST), bin.join(HOST)).unwrap();
    assert_eq!(managed_source(&bin.join(HOST)).unwrap().dir, v1);
    // A dev build or any other goat2-host is not managed.
    let dev = prefix.join("target/release");
    fs::create_dir_all(&dev).unwrap();
    fs::write(dev.join(HOST), "dev").unwrap();
    assert_eq!(managed_source(&dev.join(HOST)), None);
    fs::write(v1.join("goat2-pen"), "pen").unwrap();
    assert_eq!(
        managed_source(&v1.join("goat2-pen")),
        None,
        "only goat2-host"
    );
    // A current/<label> folder without its marker is not a stable copy.
    let fake = prefix.join("current/si.goat.goat2.host");
    fs::create_dir_all(&fake).unwrap();
    fs::write(fake.join(HOST), "x").unwrap();
    assert_eq!(managed_source(&fake.join(HOST)), None);
}

#[test]
fn version_at_reads_only_this_prefixs_stable_copies() {
    let tmp = tempfile::tempdir().unwrap();
    let prefix = tmp.path();
    let v1 = publish(prefix, "1.0.0", "one");
    let layout = layout(prefix);
    layout
        .prepare(&v1, "1.0.0")
        .unwrap()
        .activate()
        .unwrap()
        .commit()
        .unwrap();
    assert_eq!(version_at(prefix, &layout.exe()).as_deref(), Some("1.0.0"));
    assert_eq!(version_at(prefix, &v1.join(HOST)), None);
    let other = tempfile::tempdir().unwrap();
    assert_eq!(version_at(other.path(), &layout.exe()), None);
}
