use super::*;

#[test]
fn explicit_launch_is_attempted_once_without_searching() {
    let launch = Launch::new("./codex");
    let mut attempts = ProgramAttempts::new(&launch);
    assert_eq!(
        attempts.next().map(|l| l.program),
        Some(launch.program.clone())
    );
    assert!(!attempts.has_more());
    assert!(attempts.next().is_none());
}

#[cfg(unix)]
#[test]
fn candidates_follow_path_and_deduplicate_symlinks() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = std::env::temp_dir().join(format!("goat2-fallback-cursor-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("first")).unwrap();
    std::fs::create_dir_all(dir.join("second")).unwrap();
    for folder in ["first", "second"] {
        let file = dir.join(folder).join("codex");
        std::fs::write(&file, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    symlink(dir.join("first"), dir.join("alias")).unwrap();
    let path =
        std::env::join_paths([dir.join("first"), dir.join("alias"), dir.join("second")]).unwrap();
    let mut launch = Launch::new("codex");
    launch.env_set.push(("PATH".into(), path));
    let mut attempts = ProgramAttempts::new(&launch);
    assert_eq!(attempts.next().unwrap().program, dir.join("first/codex"));
    assert!(attempts.has_more());
    assert_eq!(attempts.next().unwrap().program, dir.join("second/codex"));
    assert!(!attempts.has_more());
    assert!(attempts.next().is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cli_path_module_error_excludes_arbitrary_input() {
    let stderr =
        "Error: Cannot find module '/private/session'\n    at require (internal)\nNode.js v26.0.0";
    assert_eq!(
        crate::state_volume::brief_stderr_cause(&crate::home_layout::Redactor::default(), stderr)
            .unwrap()
            .0,
        "Error: Cannot find module"
    );
}
