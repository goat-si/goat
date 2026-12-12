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

/// Process death after the swap (at the plist replacement, bootstrap or verification): the
/// replaced, known-good copy must survive the next run instead of being swept as a leftover.
#[test]
fn an_interrupted_swap_keeps_the_known_good_copy_as_previous() {
    let tmp = tempfile::tempdir().unwrap();
    let prefix = tmp.path();
    let a = publish(prefix, "1.0.0", "a");
    let b = publish(prefix, "2.0.0", "b");
    let layout = layout(prefix);
    layout
        .prepare(&a, "1.0.0")
        .unwrap()
        .activate()
        .unwrap()
        .commit()
        .unwrap();

    let activation = layout.prepare(&b, "2.0.0").unwrap().activate().unwrap();
    let aside = activation.aside().to_path_buf();
    std::mem::forget(activation); // the updater is killed here
    assert_eq!(read(layout.exe()), "host b");
    assert_eq!(read(aside.join(HOST)), "host a");

    // The retry stages B again; A is kept, not deleted.
    let staged = layout.prepare(&b, "2.0.0").unwrap();
    assert!(
        staged.note().is_some_and(|n| n.contains("1.0.0")),
        "{:?}",
        staged.note()
    );
    assert_eq!(read(layout.previous().join(HOST)), "host a");
    assert_eq!(read(layout.previous().join("node/bin/node")), "node a");
    assert!(!aside.exists());
    // A failed retry reverts to what is current (B) and leaves A in previous.
    staged.activate().unwrap().revert().unwrap();
    assert_eq!(read(layout.exe()), "host b");
    assert_eq!(read(layout.previous().join(HOST)), "host a");
    // The journal is settled: a later prepare finds nothing to recover.
    let later = layout.prepare(&b, "2.0.0").unwrap();
    assert_eq!(later.note(), None);
}

/// Process death after the journal is written but before the swap: the staged copy is the new
/// version and is disposable; nothing is kept and the current copy is untouched.
#[test]
fn an_interrupted_stage_before_the_swap_is_discarded() {
    let tmp = tempfile::tempdir().unwrap();
    let prefix = tmp.path();
    let a = publish(prefix, "1.0.0", "a");
    let b = publish(prefix, "2.0.0", "b");
    let layout = layout(prefix);
    layout
        .prepare(&a, "1.0.0")
        .unwrap()
        .activate()
        .unwrap()
        .commit()
        .unwrap();
    let staged = layout.prepare(&b, "2.0.0").unwrap();
    let path = staged.path().to_path_buf();
    staged.journal_and_die();
    assert!(path.exists());

    let next = layout.prepare(&b, "2.0.0").unwrap();
    assert_eq!(next.note(), None);
    assert!(!path.exists());
    assert!(!layout.previous().exists());
    assert_eq!(read(layout.exe()), "host a");
}

/// A killed revert that already swapped back leaves the new copy aside: it is discarded.
#[test]
fn an_interrupted_first_activation_keeps_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let prefix = tmp.path();
    let a = publish(prefix, "1.0.0", "a");
    let layout = layout(prefix);
    std::mem::forget(layout.prepare(&a, "1.0.0").unwrap().activate().unwrap());
    let next = layout.prepare(&a, "1.0.0").unwrap();
    assert_eq!(next.note(), None);
    assert!(!layout.previous().exists());
    assert_eq!(read(layout.exe()), "host a");
}

#[test]
fn holds_checks_the_stable_binary_not_only_the_marker() {
    let tmp = tempfile::tempdir().unwrap();
    let prefix = tmp.path();
    let a = publish(prefix, "1.0.0", "a");
    let layout = layout(prefix);
    assert!(!layout.holds(&a, "1.0.0"));
    layout
        .prepare(&a, "1.0.0")
        .unwrap()
        .activate()
        .unwrap()
        .commit()
        .unwrap();
    assert!(layout.holds(&a, "1.0.0"));
    assert!(!layout.holds(&a, "2.0.0"));
    fs::write(layout.exe(), "damaged").unwrap();
    assert!(!layout.holds(&a, "1.0.0"));
    fs::remove_file(layout.exe()).unwrap();
    assert!(!layout.holds(&a, "1.0.0"));
}

/// Review r2 P2: when the stable folder's install id cannot be read (an I/O error, not absence),
/// recovery cannot tell whether the swap happened, so it keeps the journal and the copy aside.
#[test]
fn recovery_refuses_when_the_install_id_cannot_be_read() {
    let tmp = tempfile::tempdir().unwrap();
    let prefix = tmp.path();
    let a = publish(prefix, "1.0.0", "a");
    let b = publish(prefix, "2.0.0", "b");
    let layout = layout(prefix);
    layout
        .prepare(&a, "1.0.0")
        .unwrap()
        .activate()
        .unwrap()
        .commit()
        .unwrap();
    let activation = layout.prepare(&b, "2.0.0").unwrap().activate().unwrap();
    let aside = activation.aside().to_path_buf();
    std::mem::forget(activation);
    // Make the id unreadable: a folder where the file belongs (EISDIR, not NotFound).
    let id = layout.dir().join(INSTALL_ID);
    fs::remove_file(&id).unwrap();
    fs::create_dir(&id).unwrap();

    assert!(layout.prepare(&b, "2.0.0").is_err());
    assert_eq!(read(aside.join(HOST)), "host a");
    assert!(
        prefix
            .join(CURRENT_DIR)
            .join(format!(".{LABEL}.swap"))
            .exists()
    );
}

/// Review r2 P3: trash a killed run left under previous/ is swept for this label only.
#[test]
fn trash_under_previous_is_swept_for_this_label() {
    let tmp = tempfile::tempdir().unwrap();
    let prefix = tmp.path();
    let a = publish(prefix, "1.0.0", "a");
    let layout = layout(prefix);
    let mine = prefix
        .join(PREVIOUS_DIR)
        .join(format!(".{LABEL}.trash.dead"));
    let other = prefix
        .join(PREVIOUS_DIR)
        .join(".si.goat.goat2.host.abcd1234.trash.live");
    fs::create_dir_all(mine.join("x")).unwrap();
    fs::create_dir_all(&other).unwrap();
    layout
        .prepare(&a, "1.0.0")
        .unwrap()
        .activate()
        .unwrap()
        .commit()
        .unwrap();
    assert!(!mine.exists());
    assert!(other.exists());
}

/// #5517: `current` made by hand as a link to the version folder, and `--host-bin current/goat2-host`. Staging
/// through the link copied the version folder into itself until "File name too long"; the link is replaced by
/// GOAT's own folder and the version folder keeps exactly what it was published with.
#[test]
fn a_current_link_into_the_version_folder_is_replaced_never_copied_into() {
    let tmp = tempfile::tempdir().unwrap();
    let prefix = tmp.path();
    let v1 = publish(prefix, "1.0.0", "one");
    symlink(&v1, prefix.join(CURRENT_DIR)).unwrap();
    let source = managed_source(&prefix.join(CURRENT_DIR).join(HOST)).unwrap();
    assert_eq!(source.dir, fs::canonicalize(&v1).unwrap());
    let layout = layout(&source.prefix);

    let staged = layout.prepare(&source.dir, &source.version).unwrap();
    assert!(
        staged.note().is_some_and(|n| n.contains("was a link")),
        "{:?}",
        staged.note()
    );
    staged.activate().unwrap().commit().unwrap();

    let current = fs::canonicalize(prefix).unwrap().join(CURRENT_DIR);
    assert!(
        !fs::symlink_metadata(&current)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(read(layout.exe()), "host one");
    assert_eq!(layout.version().unwrap().as_deref(), Some("1.0.0"));
    let mut published: Vec<String> = fs::read_dir(&v1)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    published.sort();
    assert_eq!(
        published,
        ["goat2", "goat2-host", "node", "release-public-key.pem"]
    );
}

/// A `current` moved elsewhere (a link outside versions/) keeps working through its link.
#[test]
fn a_current_link_outside_the_versions_is_followed() {
    let tmp = tempfile::tempdir().unwrap();
    let prefix = tmp.path().join("prefix");
    let v1 = publish(&prefix, "1.0.0", "one");
    let elsewhere = tmp.path().join("other-disk/current");
    fs::create_dir_all(&elsewhere).unwrap();
    symlink(&elsewhere, prefix.join(CURRENT_DIR)).unwrap();
    let layout = layout(&prefix);

    let staged = layout.prepare(&v1, "1.0.0").unwrap();
    assert_eq!(staged.note(), None);
    staged.activate().unwrap().commit().unwrap();

    assert!(
        fs::symlink_metadata(prefix.join(CURRENT_DIR))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(read(elsewhere.join(LABEL).join(HOST)), "host one");
}

/// A stable copy an older install made through a `current -> versions/<v>` link (the plist then names
/// `<prefix>/current/<label>/goat2-host`) moves into the real folder with its journal, so that path keeps
/// resolving; the version folder keeps only its published files.
#[test]
fn a_stable_copy_behind_a_current_link_moves_into_the_real_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let prefix = tmp.path();
    let v1 = publish(prefix, "1.0.0", "one");
    let v2 = publish(prefix, "2.0.0", "two");
    // Made through the link: versions/1.0.0/<LABEL> holds a stable copy of 1.0.0, and a swap journal.
    let through = v1.join(LABEL);
    fs::create_dir_all(&through).unwrap();
    fs::write(through.join(HOST), "host one").unwrap();
    fs::write(through.join(VERSION_MARKER), "1.0.0\n").unwrap();
    fs::write(v1.join(format!(".{LABEL}.swap")), "deadbeef\n").unwrap();
    symlink(&v1, prefix.join(CURRENT_DIR)).unwrap();
    let layout = layout(prefix);
    assert_eq!(layout.version().unwrap().as_deref(), Some("1.0.0"));

    let staged = layout.prepare(&v2, "2.0.0").unwrap();
    let activation = staged.activate().unwrap();
    assert_eq!(
        read(activation.aside().join(HOST)),
        "host one",
        "the old copy was swapped out whole"
    );
    activation.commit().unwrap();

    let current = fs::canonicalize(prefix).unwrap().join(CURRENT_DIR);
    assert!(
        !fs::symlink_metadata(&current)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(read(layout.exe()), "host two");
    assert_eq!(read(layout.previous().join(HOST)), "host one");
    assert!(!v1.join(LABEL).exists());
    assert!(!v1.join(format!(".{LABEL}.swap")).exists());
    assert_eq!(
        read(v1.join(HOST)),
        "host one",
        "the published version is untouched"
    );
}

/// A `current` link that does not resolve (a disk not mounted) is left alone and the install is refused with why.
#[test]
fn a_current_link_that_does_not_resolve_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let prefix = tmp.path();
    let v1 = publish(prefix, "1.0.0", "one");
    symlink(
        tmp.path().join("Volumes/gone/current"),
        prefix.join(CURRENT_DIR),
    )
    .unwrap();

    let err = layout(prefix).prepare(&v1, "1.0.0").unwrap_err();

    assert!(err.contains("is a link GOAT cannot follow"), "{err}");
    assert!(
        fs::symlink_metadata(prefix.join(CURRENT_DIR))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}
