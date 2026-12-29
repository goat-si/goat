use std::cell::Cell;
use std::fs;
use std::path::Path;
use std::time::Duration;

use super::backup::verified_backup;
use super::*;

const MAX: usize = 1024;

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::symlink_metadata(path).unwrap().permissions().mode() & 0o777
}

/// Adds a line to what is there.
fn add_line(seen: &Snapshot) -> Result<Edit, EditError> {
    let mut bytes = seen.bytes.clone().unwrap_or_default();
    bytes.extend_from_slice(b"ours\n");
    Ok(Edit::Write(bytes))
}

#[test]
fn a_lock_that_stays_held_is_given_up() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lock");
    let first = open_lock_file(&path).unwrap();
    let second = open_lock_file(&path).unwrap();
    assert!(lock_within(&first, Duration::ZERO).unwrap());
    assert!(!lock_within(&second, Duration::from_millis(30)).unwrap());
    drop(first);
    assert!(lock_within(&second, Duration::ZERO).unwrap());
    #[cfg(unix)]
    assert_eq!(mode(&path), 0o600);
}

#[cfg(unix)]
#[test]
fn a_link_is_no_lock() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lock");
    std::os::unix::fs::symlink(dir.path().join("elsewhere"), &path).unwrap();
    assert!(open_lock_file(&path).is_err());
    assert_eq!(names(dir.path()), ["lock"]);
}

#[test]
fn an_edit_made_meanwhile_is_kept_and_edited_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config");
    fs::write(&path, "first\n").unwrap();
    let calls = Cell::new(0);
    let written = edit_file(&path, MAX, |seen| {
        calls.set(calls.get() + 1);
        if calls.get() == 1 {
            fs::write(&path, "theirs\n").unwrap();
        }
        add_line(seen)
    });
    assert!(written.unwrap());
    assert_eq!(calls.get(), 2);
    assert_eq!(fs::read_to_string(&path).unwrap(), "theirs\nours\n");
    assert_eq!(names(dir.path()), ["config"]);
}

#[test]
fn a_file_that_keeps_changing_is_left_alone_after_eight_tries() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config");
    fs::write(&path, "0").unwrap();
    let calls = Cell::new(0);
    let result = edit_file(&path, MAX, |seen| {
        calls.set(calls.get() + 1);
        fs::write(&path, calls.get().to_string()).unwrap();
        add_line(seen)
    });
    assert!(matches!(result, Err(EditError::Conflict)), "{result:?}");
    assert_eq!(calls.get(), EDIT_ATTEMPTS);
    assert_eq!(fs::read_to_string(&path).unwrap(), "8");
    assert_eq!(names(dir.path()), ["config"]);
}

#[test]
fn a_file_that_appears_or_goes_meanwhile_is_a_change() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config");
    let calls = Cell::new(0);
    edit_file(&path, MAX, |seen| {
        calls.set(calls.get() + 1);
        match calls.get() {
            1 => fs::write(&path, "theirs\n").unwrap(),
            2 => fs::remove_file(&path).unwrap(),
            _ => {}
        }
        add_line(seen)
    })
    .unwrap();
    assert_eq!(calls.get(), 3);
    assert_eq!(fs::read_to_string(&path).unwrap(), "ours\n");
    #[cfg(unix)]
    assert_eq!(mode(&path), 0o600);
}

#[test]
fn keeping_or_refusing_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config");
    fs::write(&path, vec![b'x'; MAX + 1]).unwrap();
    let too_large = edit_file(&path, MAX, add_line);
    assert!(matches!(too_large, Err(EditError::TooLarge)));
    assert!(!edit_file::<EditError>(&path, MAX + 1, |_| Ok(Edit::Keep)).unwrap());
    let folder = edit_file(dir.path(), MAX, add_line);
    assert!(matches!(folder, Err(EditError::NotRegular)));
    assert_eq!(fs::read(&path).unwrap().len(), MAX + 1);
    assert_eq!(names(dir.path()), ["config"]);
}

#[cfg(unix)]
#[test]
fn a_linked_file_is_edited_in_its_place_and_keeps_its_mode() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("dotfiles")).unwrap();
    let real = dir.path().join("dotfiles/config");
    fs::write(&real, "first\n").unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o640)).unwrap();
    let path = dir.path().join("config");
    symlink("dotfiles/config", &path).unwrap();
    let seen_mode = Cell::new(0);
    edit_file(&path, MAX, |seen| {
        seen_mode.set(seen.links.len());
        add_line(seen)
    })
    .unwrap();
    assert_eq!(seen_mode.get(), 1);
    assert_eq!(fs::read_link(&path).unwrap(), Path::new("dotfiles/config"));
    assert_eq!(fs::read_to_string(&real).unwrap(), "first\nours\n");
    assert_eq!(mode(&real), 0o640);
}

#[cfg(unix)]
#[test]
fn a_link_that_leads_elsewhere_now_is_a_change_even_with_the_same_content() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let (one, two) = (dir.path().join("one"), dir.path().join("two"));
    fs::write(&one, "same\n").unwrap();
    fs::write(&two, "same\n").unwrap();
    let path = dir.path().join("config");
    symlink(&one, &path).unwrap();
    let calls = Cell::new(0);
    edit_file(&path, MAX, |seen| {
        calls.set(calls.get() + 1);
        if calls.get() == 1 {
            fs::remove_file(&path).unwrap();
            symlink(&two, &path).unwrap();
        }
        add_line(seen)
    })
    .unwrap();
    assert_eq!(calls.get(), 2);
    assert_eq!(fs::read_to_string(&one).unwrap(), "same\n");
    assert_eq!(fs::read_to_string(&two).unwrap(), "same\nours\n");
}

#[test]
fn a_backup_is_private_and_kept_once() {
    let dir = tempfile::tempdir().unwrap();
    let record = create_backup(dir.path(), ".guide-", b"mine").unwrap();
    let path = verified_backup(dir.path(), &record).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"mine");
    #[cfg(unix)]
    assert_eq!(mode(&path), 0o600);
    assert_eq!(
        create_backup(dir.path(), ".guide-", b"mine").unwrap(),
        record
    );
    assert_eq!(names(dir.path()), [record.file.as_str()]);

    // A changed backup is the person's file now: it stays, and the content gets a second one.
    fs::write(&path, "changed").unwrap();
    let second = create_backup(dir.path(), ".guide-", b"mine").unwrap();
    assert_ne!(second.file, record.file);
    assert_eq!(fs::read(&path).unwrap(), b"changed");
}

#[cfg(unix)]
#[test]
fn a_link_is_no_backup_and_is_not_written_through() {
    let dir = tempfile::tempdir().unwrap();
    let record = create_backup(dir.path(), ".guide-", b"mine").unwrap();
    let path = dir.path().join(&record.file);
    let elsewhere = dir.path().join("elsewhere");
    fs::rename(&path, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &path).unwrap();

    assert!(verified_backup(dir.path(), &record).is_err());
    assert!(create_backup(dir.path(), ".guide-", b"mine").is_err());
    assert_eq!(fs::read_link(&path).unwrap(), elsewhere);
}

#[test]
fn pruning_forgets_records_and_deletes_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("skills");
    fs::create_dir(&folder).unwrap();
    let good = create_backup(&folder, ".a-", b"a").unwrap();
    let changed = create_backup(&folder, ".b-", b"b").unwrap();
    fs::write(folder.join(&changed.file), "edited").unwrap();
    let gone = create_backup(&folder, ".c-", b"c").unwrap();
    fs::remove_file(folder.join(&gone.file)).unwrap();
    fs::write(dir.path().join("outside"), "d").unwrap();
    let outside = BackupRecord {
        file: "../outside".into(),
        sha256: file_sha256(&dir.path().join("outside")).unwrap(),
    };
    let mut records = vec![good.clone(), changed.clone(), gone, outside];

    assert_eq!(prune_backups(&folder, &mut records), 3);

    assert_eq!(records, std::slice::from_ref(&good));
    let mut left = [good.file, changed.file];
    left.sort();
    assert_eq!(names(&folder), left);
    assert!(dir.path().join("outside").exists());
}
