use super::*;
// v1 DesktopTargetHost.launch.test.ts:555.
#[test]
fn launch_arguments_follow_each_platforms_driver_contract() {
    let q = LaunchQuery {
        bundle_id: Some("org.example.Editor".into()),
        name: Some("Editor".into()),
        ..Default::default()
    };
    assert_eq!(
        launch_plan("darwin", &q).unwrap().args,
        json!({"bundle_id":"org.example.Editor"})
    );
    let q = LaunchQuery {
        path: Some("/Applications/Editor.app".into()),
        ..Default::default()
    };
    assert_eq!(
        launch_plan("darwin", &q).unwrap().args,
        json!({"name":"/Applications/Editor.app"})
    );
    assert_eq!(launch_plan("linux", &q).unwrap_err().code, "unsupported");
    let q = LaunchQuery {
        bundle_id: Some("org.gnome.TextEditor.desktop".into()),
        name: Some("Text Editor".into()),
        launch_path: Some("gnome-text-editor".into()),
        ..Default::default()
    };
    assert_eq!(
        launch_plan("linux", &q).unwrap().args,
        json!({"launch_path":"gnome-text-editor"})
    );
    let q = LaunchQuery {
        bundle_id: Some("org.gnome.TextEditor.desktop".into()),
        ..Default::default()
    };
    assert_eq!(
        launch_plan("linux", &q).unwrap().args,
        json!({"name":"org.gnome.TextEditor.desktop"})
    );
    let q = LaunchQuery {
        bundle_id: Some("Microsoft.WindowsNotepad_8wekyb3d8bbwe!App".into()),
        launch_path: Some("shell:appsFolder\\Microsoft.WindowsNotepad_8wekyb3d8bbwe!App".into()),
        ..Default::default()
    };
    assert_eq!(
        launch_plan("win32", &q).unwrap().args,
        json!({"bundle_id":"Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"})
    );
    let q = LaunchQuery {
        bundle_id: Some("Paint.NET".into()),
        launch_path: Some("C:\\Program Files\\paint.net\\paintdotnet.exe".into()),
        ..Default::default()
    };
    assert_eq!(
        launch_plan("win32", &q).unwrap().args,
        json!({"launch_path":"C:\\Program Files\\paint.net\\paintdotnet.exe"})
    );
}

/// An absolute-path id (what the @ picker lists on Windows and Linux) goes out as
/// `launch_path`: the pinned driver authorizes it against the `executable` grant the engine
/// admits for a path id and starts it directly, with no name lookup. The engine passes
/// `std::env::consts::OS`, so `"windows"` takes the Windows rules.
#[test]
fn absolute_path_ids_launch_by_launch_path_on_windows_and_linux() {
    let id = |bundle: &str| LaunchQuery {
        bundle_id: Some(bundle.into()),
        ..Default::default()
    };
    assert_eq!(
        launch_plan("linux", &id("/usr/bin/gnome-text-editor"))
            .unwrap()
            .args,
        json!({"launch_path":"/usr/bin/gnome-text-editor"})
    );
    for platform in ["windows", "win32"] {
        assert_eq!(
            launch_plan(platform, &id(r"C:\Program Files\paint.net\paintdotnet.exe"))
                .unwrap()
                .args,
            json!({"launch_path":r"C:\Program Files\paint.net\paintdotnet.exe"})
        );
        assert_eq!(
            launch_plan(platform, &id("Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"))
                .unwrap()
                .args,
            json!({"bundle_id":"Microsoft.WindowsNotepad_8wekyb3d8bbwe!App"})
        );
    }
    // Not a path: unchanged (Linux by name).
    assert_eq!(
        launch_plan("linux", &id("org.gnome.TextEditor"))
            .unwrap()
            .args,
        json!({"name":"org.gnome.TextEditor"})
    );
}

#[test]
fn a_disk_image_path_is_refused_before_launch() {
    let q = LaunchQuery {
        path: Some("/tmp/disk.dmg".into()),
        ..Default::default()
    };
    let error = launch_plan("darwin", &q).unwrap_err();
    assert_eq!(error.code, "permission_denied");
    assert_eq!(error.detail.as_deref(), Some("open_file_blocked_handler"));
}

#[test]
fn a_parent_segment_is_refused_before_launch() {
    let error = launch_plan(
        "linux",
        &LaunchQuery {
            launch_path: Some("/tmp/../etc/passwd".into()),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(error.code, "invalid_argument");
    assert_eq!(error.detail.as_deref(), Some("open_file_dotdot"));
}

#[test]
fn a_control_character_is_refused_before_launch() {
    let error = launch_plan(
        "linux",
        &LaunchQuery {
            launch_path: Some("/tmp/bad\npath".into()),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(error.code, "invalid_argument");
    assert_eq!(error.detail.as_deref(), Some("open_file_control_char"));
}

#[cfg(unix)]
#[test]
fn a_symlink_executable_outside_home_keeps_its_launch_path() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("app-bin");
    std::fs::write(&target, b"bin").unwrap();
    std::fs::set_permissions(&target, executable_mode()).unwrap();
    let link = dir.path().join("app");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let path = link.to_str().unwrap();
    let plan = linux_launch(path).unwrap();
    assert_eq!(plan.args["launch_path"], json!(path));
}

#[cfg(unix)]
#[test]
fn a_relative_symlink_executable_keeps_its_launch_path() {
    let dir = tempfile::tempdir().unwrap();
    let opt = dir.path().join("opt");
    std::fs::create_dir(&opt).unwrap();
    let target = opt.join("app");
    std::fs::write(&target, b"bin").unwrap();
    std::fs::set_permissions(&target, executable_mode()).unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let link = bin.join("app");
    std::os::unix::fs::symlink("../opt/app", &link).unwrap();
    let path = link.to_str().unwrap();
    let plan = linux_launch(path).unwrap();
    assert_eq!(plan.args["launch_path"], json!(path));
}

#[cfg(unix)]
#[test]
fn a_document_symlink_outside_home_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("notes.txt");
    std::fs::write(&target, b"hello").unwrap();
    let link = dir.path().join("notes");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let error = linux_launch(link.to_str().unwrap()).unwrap_err();
    assert_eq!(error.code, "permission_denied");
    assert_eq!(error.detail.as_deref(), Some("open_file_symlink_escape"));
}

#[cfg(unix)]
#[test]
fn an_executable_symlink_to_a_private_key_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("app-bin");
    std::fs::write(&target, b"-----BEGIN OPENSSH PRIVATE KEY-----\n").unwrap();
    std::fs::set_permissions(&target, executable_mode()).unwrap();
    let link = dir.path().join("app");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let error = linux_launch(link.to_str().unwrap()).unwrap_err();
    assert_eq!(error.code, "permission_denied");
    assert_eq!(error.detail.as_deref(), Some("open_file_private_key"));
}

#[cfg(unix)]
#[test]
fn a_directory_symlink_outside_home_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("folder");
    std::fs::create_dir(&target).unwrap();
    let link = dir.path().join("folder-link");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let error = linux_launch(link.to_str().unwrap()).unwrap_err();
    assert_eq!(error.code, "permission_denied");
    assert_eq!(error.detail.as_deref(), Some("open_file_symlink_escape"));
}

#[cfg(unix)]
#[test]
fn an_app_bundle_directory_keeps_its_launch_path() {
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("Editor.app");
    std::fs::create_dir(&bundle).unwrap();
    let path = bundle.to_str().unwrap();
    let plan = launch_plan(
        "darwin",
        &LaunchQuery {
            path: Some(path.into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(plan.args["name"], json!(path));
}

#[cfg(unix)]
#[test]
fn an_executable_symlink_to_a_secret_file_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("vault.kdbx");
    std::fs::write(&target, b"certificate").unwrap();
    std::fs::set_permissions(&target, executable_mode()).unwrap();
    let link = dir.path().join("launcher");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let error = linux_launch(link.to_str().unwrap()).unwrap_err();
    assert_eq!(error.code, "permission_denied");
    assert_eq!(error.detail.as_deref(), Some("open_file_secret_extension"));
}

#[test]
fn a_relative_parent_segment_is_refused_before_launch() {
    let error = launch_plan(
        "linux",
        &LaunchQuery {
            launch_path: Some("../etc/passwd".into()),
            ..Default::default()
        },
    )
    .unwrap_err();
    assert_eq!(error.code, "invalid_argument");
    assert_eq!(error.detail.as_deref(), Some("open_file_dotdot"));
}

#[cfg(unix)]
fn executable_mode() -> std::fs::Permissions {
    use std::os::unix::fs::PermissionsExt;
    std::fs::Permissions::from_mode(0o755)
}

#[cfg(unix)]
fn linux_launch(path: &str) -> Result<LaunchPlan, Box<ScreenRunError>> {
    launch_plan(
        "linux",
        &LaunchQuery {
            launch_path: Some(path.into()),
            ..Default::default()
        },
    )
}
