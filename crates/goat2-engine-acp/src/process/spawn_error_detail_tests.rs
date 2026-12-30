//! What a failed spawn says about the program and the working folder.

use std::path::PathBuf;

use super::*;

// goat2_engine_spawn_path: a bare program found on no PATH entry says which PATH was
// searched; a program named by path keeps the OS error as is.
#[tokio::test]
async fn a_missing_bare_program_names_the_path_it_searched() {
    let empty = std::env::temp_dir().join(format!("goat2-spawn-detail-acp-{}", std::process::id()));
    struct RemoveOnDrop(PathBuf);
    impl Drop for RemoveOnDrop {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    std::fs::create_dir_all(&empty).unwrap();
    let _cleanup = RemoveOnDrop(empty.clone());
    let mut own_path = Launch::new("goat2-missing-agent");
    own_path
        .env_set
        .push(("PATH".into(), empty.clone().into_os_string()));
    let error = ChildProcess::spawn(&own_path)
        .err()
        .expect("nothing to spawn");
    let detail = own_path.spawn_error_detail(&error);
    assert!(
        detail.starts_with(
            "not found on the provider's PATH setting; set the provider's binary path"
        ),
        "{detail}"
    );
    let inherited = Launch::new("goat2-missing-agent");
    let detail = inherited.spawn_error_detail(&error);
    assert!(
        detail.starts_with("not found on this GOAT server's PATH;"),
        "{detail}"
    );
    let named = Launch::new(empty.join("goat2-missing-agent"));
    let error = ChildProcess::spawn(&named).err().expect("nothing to spawn");
    assert_eq!(named.spawn_error_detail(&error), error.to_string());

    // Found on PATH but its interpreter is missing: ENOENT from the exec, not from the
    // search, so the PATH is not blamed.
    use std::os::unix::fs::PermissionsExt;
    let script = empty.join("goat2-bad-interpreter");
    std::fs::write(
        &script,
        b"#!/goat2/missing/interpreter
",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut found = Launch::new("goat2-bad-interpreter");
    found
        .env_set
        .push(("PATH".into(), empty.clone().into_os_string()));
    let error = ChildProcess::spawn(&found)
        .err()
        .expect("the interpreter is missing");
    assert_eq!(error.kind(), io::ErrorKind::NotFound, "{error}");
    assert_eq!(found.spawn_error_detail(&error), error.to_string());

    // A working folder that is gone is named before anything spawns, never blamed on PATH.
    let mut gone = Launch::new("goat2-bad-interpreter");
    gone.env_set
        .push(("PATH".into(), empty.clone().into_os_string()));
    gone.cwd = Some(empty.join("gone"));
    let error = ChildProcess::spawn(&gone)
        .err()
        .expect("the folder is gone");
    let detail = gone.spawn_error_detail(&error);
    let expected = format!(
        "the working folder {} cannot be used on this machine:",
        empty.join("gone").display()
    );
    assert!(detail.starts_with(&expected), "{detail}");
    // The engine's message writes a home folder as ~, in the working folder too.
    let homes = vec![empty.display().to_string()];
    let message = gone.spawn_error_message(&error, &homes);
    let expected = "goat2-bad-interpreter: the working folder ~/gone cannot be used";
    assert!(message.starts_with(expected), "{message}");
    assert!(!message.contains(&homes[0]), "{message}");
}
