use super::*;
use std::ffi::OsString;
use std::path::PathBuf;

fn home_dir_from_env_for(
    home: Option<OsString>,
    profile: Option<OsString>,
    windows: bool,
) -> Option<PathBuf> {
    goat2_engine_api::home::select_home(windows, home.as_deref(), profile.as_deref(), None, None)
}

#[test]
fn home_dir_falls_back_to_userprofile_on_windows_only() {
    assert_eq!(
        home_dir_from_env_for(None, Some(OsString::from(r"C:\Users\alice")), true),
        Some(PathBuf::from(r"C:\Users\alice"))
    );
    assert_eq!(
        home_dir_from_env_for(
            Some(OsString::from("")),
            Some(OsString::from(r"C:\Users\alice")),
            true,
        ),
        Some(PathBuf::from(r"C:\Users\alice"))
    );
    assert_eq!(
        home_dir_from_env_for(
            Some(OsString::from("/custom/home")),
            Some(OsString::from(r"C:\Users\alice")),
            true,
        ),
        Some(PathBuf::from(r"C:\Users\alice"))
    );
    assert_eq!(
        home_dir_from_env_for(None, Some(OsString::from(r"C:\Users\alice")), false),
        None
    );
}

#[test]
fn permission_denied_maps_to_not_allowed() {
    let err = TerminalError::Core(super::super::HcError::PermissionDenied("elevated".into()));
    assert_eq!(reason(&err), Reason::NotAllowed);
}
