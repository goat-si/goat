//! Windows update staging trust (issue #4762): where there is no 0700 mode, the folder an update downloads into gets an owner-only DACL before anything is written to it.

use super::*;

#[test]
fn a_windows_download_folder_is_owner_only() {
    let dir = tempfile::tempdir().unwrap();
    let stage = download_stage(&dir.path().join("versions")).unwrap();
    assert!(goat2_host_kit::owner_acl::is_owner_only(&stage.root).unwrap());
}
