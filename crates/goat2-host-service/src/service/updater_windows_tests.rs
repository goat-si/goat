//! Windows keyring trust (issue #4762): the keyring is refused when another account may write it or
//! when it is a reparse point. (Update staging folders: crate::update tests.)

use super::*;

const KEYRING: &str = r#"{"keys":[{"key_id":"k1","public_key":"MCowBQYDK2VwAyEAFLzv+wXrvx+EKAmcbKvFchCHrDM3iIkFmxHE0Nhud38="}]}"#;

fn icacls(args: &[&str]) {
    let status = std::process::Command::new("icacls")
        .args(args)
        .status()
        .expect("icacls runs");
    assert!(status.success(), "icacls {args:?}");
}

#[test]
fn a_keyring_other_accounts_may_write_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(TRUSTED_KEYRING_FILE_NAME);
    // Owner-only: accepted.
    goat2_host_kit::owner_acl::Pinned::create(&path, goat2_host_kit::owner_acl::Kind::File)
        .unwrap();
    fs::write(&path, KEYRING).unwrap();
    load_keyring_from_file(&path).expect("an owner-only keyring loads");
    // Everyone (S-1-1-0) may write it: refused.
    let shown = path.to_string_lossy().into_owned();
    icacls(&[&shown, "/grant", "*S-1-1-0:(W)"]);
    let err = load_keyring_from_file(&path).unwrap_err();
    assert!(err.to_string().contains("other accounts"), "{err}");
}

#[test]
fn a_keyring_symlink_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real.json");
    fs::write(&real, KEYRING).unwrap();
    let link = dir.path().join(TRUSTED_KEYRING_FILE_NAME);
    // Creating a symlink needs Developer Mode or the privilege; without it there is nothing to test.
    if std::os::windows::fs::symlink_file(&real, &link).is_err() {
        eprintln!("symlink privilege missing: the reparse-point case was not exercised");
        return;
    }
    assert!(load_keyring_from_file(&link).is_err());
    assert!(open_regular_readonly_nofollow(&link).is_err());
}
