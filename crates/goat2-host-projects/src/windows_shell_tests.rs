use super::*;

#[test]
fn windows_apps_bash_stub_detection_matches_store_alias_paths_only() {
    for stub in [
        r"C:\Users\alice\AppData\Local\Microsoft\WindowsApps\bash.exe",
        r"C:\Users\alice\AppData\Local\Microsoft\WINDOWSAPPS\BASH.EXE",
        "C:/Users/alice/AppData/Local/Microsoft/WindowsApps/bash.exe",
        r"\\?\C:\Users\alice\AppData\Local\Microsoft\WindowsApps\bash.exe",
    ] {
        assert!(is_windows_apps_bash_stub(Path::new(stub)), "{stub}");
    }
    for real in [
        r"C:\Program Files\Git\bin\bash.exe",
        r"C:\Program Files\Git\usr\bin\bash.exe",
        r"C:\Users\alice\AppData\Local\Microsoft\WindowsApps\winget.exe",
        "/usr/bin/bash",
    ] {
        assert!(!is_windows_apps_bash_stub(Path::new(real)), "{real}");
    }
}

#[test]
fn discover_git_bash_skips_windows_apps_stub_and_prefers_git_bash() {
    let stub = r"C:\Users\alice\AppData\Local\Microsoft\WindowsApps\bash.exe";
    let git_bash = r"C:\Program Files\Git\bin\bash.exe";
    let git_exe = r"C:\Program Files\Git\cmd\git.exe";

    let path_only_stub =
        OsStr::new(r"C:\Users\alice\AppData\Local\Microsoft\WindowsApps;C:\Windows\System32");
    assert_eq!(
        discover_git_bash_with(Some(path_only_stub), &[], |p| p == Path::new(stub)),
        None
    );

    let path_stub_then_git_cmd =
        OsStr::new(r"C:\Users\alice\AppData\Local\Microsoft\WindowsApps;C:\Program Files\Git\cmd");
    let found = discover_git_bash_with(Some(path_stub_then_git_cmd), &[], |p| {
        p == Path::new(stub) || p == Path::new(git_exe) || p == Path::new(git_bash)
    });
    assert_eq!(found, Some(PathBuf::from(git_bash)));

    let roots = vec![PathBuf::from(r"C:\Program Files\Git")];
    let found_via_root = discover_git_bash_with(Some(path_only_stub), &roots, |p| {
        p == Path::new(stub) || p == Path::new(git_bash)
    });
    assert_eq!(found_via_root, Some(PathBuf::from(git_bash)));
}

#[test]
fn resolve_windows_powershell_uses_system_root_and_falls_back_to_windir() {
    let expected = PathBuf::from(r"D:\Win\System32\WindowsPowerShell\v1.0\powershell.exe");
    let resolved = resolve_windows_powershell_with(
        Some(OsStr::new(r"D:\Win\")),
        Some(OsStr::new(r"C:\Windows")),
        |p| p == expected,
    )
    .unwrap();
    assert_eq!(resolved, expected);

    let windir_expected =
        PathBuf::from(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe");
    let resolved = resolve_windows_powershell_with(
        Some(OsStr::new("   ")),
        Some(OsStr::new(r"C:\Windows")),
        |p| p == windir_expected,
    )
    .unwrap();
    assert_eq!(resolved, windir_expected);

    let err = resolve_windows_powershell_with(Some(OsStr::new(r"C:\Windows")), None, |_| false)
        .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
}

#[test]
fn prepare_git_bash_command_uses_env_transport_for_long_or_backslash_commands() {
    let short = prepare_git_bash_command("echo ok", false).unwrap();
    assert_eq!(short.args, vec!["-c", "echo ok"]);
    assert_eq!(short.env_var, None);

    let long_cmd = format!("printf '%s' '{}'", "a".repeat(11_000));
    let long = prepare_git_bash_command(&long_cmd, true).unwrap();
    assert_eq!(long.args, vec!["-l", "-c", GIT_BASH_ENV_EVAL_TRAMPOLINE]);
    assert_eq!(long.env_var, Some((GIT_BASH_CMD_ENV_VAR, long_cmd)));

    let backslash_cmd = r"printf '%s' 'C:\Users\alice\file.txt'";
    let bs = prepare_git_bash_command(backslash_cmd, false).unwrap();
    assert_eq!(bs.args, vec!["-c", GIT_BASH_ENV_EVAL_TRAMPOLINE]);
    assert_eq!(
        bs.env_var,
        Some((GIT_BASH_CMD_ENV_VAR, backslash_cmd.to_owned()))
    );

    assert!(prepare_git_bash_command("echo hi\0bad", false).is_err());
}

#[cfg(windows)]
#[tokio::test]
async fn real_windows_git_bash_env_transport_runs_over_10kb_and_unsets_env_var() {
    let bash = discover_git_bash().expect("Git Bash must be discoverable on Windows test host");
    assert!(!is_windows_apps_bash_stub(&bash), "{}", bash.display());

    let dir = tempfile::tempdir().unwrap();
    let payload = format!(r"{}\dir\sub\file.txt", "x".repeat(11_000));
    let command = format!(
        "set -a; printf '%s|%s|%s' '{}' \"${{{}-UNSET}}\" \"$(printenv {} || echo UNEXPORTED)\"",
        payload, GIT_BASH_CMD_ENV_VAR, GIT_BASH_TMP_VAR
    );
    assert!(command.len() > 10_240);

    let out = run_windows_shell_command(
        &bash,
        &command,
        dir.path(),
        false,
        &[(GIT_BASH_TMP_VAR.to_owned(), "inherited-leak".to_owned())],
        Some(std::time::Duration::from_secs(15)),
        std::time::Duration::from_secs(2),
    )
    .await
    .unwrap();
    assert!(!out.timed_out);
    assert_eq!(out.exit_code, Some(0), "stderr: {}", out.stderr);
    assert_eq!(out.stdout, format!("{payload}|UNSET|UNEXPORTED"));
}

#[cfg(windows)]
#[tokio::test]
async fn real_windows_resolve_shell_handles_posix_default_and_windows_apps_stub() {
    let from_sh = resolve_windows_shell(Path::new("/bin/sh")).unwrap();
    assert!(
        !is_windows_apps_bash_stub(&from_sh),
        "{}",
        from_sh.display()
    );
    assert!(from_sh.is_file(), "{}", from_sh.display());

    let stub = Path::new(r"C:\Users\alice\AppData\Local\Microsoft\WindowsApps\bash.exe");
    let from_stub = resolve_windows_shell(stub).unwrap();
    assert!(
        !is_windows_apps_bash_stub(&from_stub),
        "{}",
        from_stub.display()
    );

    let from_ps = resolve_windows_shell(Path::new("powershell.exe")).unwrap();
    assert!(
        from_ps
            .to_string_lossy()
            .to_ascii_lowercase()
            .ends_with(r"\system32\windowspowershell\v1.0\powershell.exe"),
        "{}",
        from_ps.display()
    );
}

#[cfg(windows)]
#[tokio::test]
async fn real_windows_powershell_resolves_system32_and_decodes_utf16le_stream() {
    let ps = resolve_windows_powershell().expect("System32 powershell.exe must exist on Windows");
    let lower = ps.to_string_lossy().to_ascii_lowercase();
    assert!(
        lower.ends_with(r"\system32\windowspowershell\v1.0\powershell.exe"),
        "{}",
        ps.display()
    );

    let dir = tempfile::tempdir().unwrap();
    // Emit raw BOM-less UTF-16LE bytes (including Korean and CRLF) directly to stdout.
    let ps_cmd = "$b = [Text.Encoding]::Unicode.GetBytes(\"line1`r`n\" + [char]0xD55C + [char]0xAD6D + \"`r`n\"); \
                  [Console]::OpenStandardOutput().Write($b, 0, $b.Length); \
                  [Console]::Error.WriteLine('err-tail')";
    let out = run_windows_shell_command(
        &ps,
        ps_cmd,
        dir.path(),
        false,
        &[],
        Some(std::time::Duration::from_secs(15)),
        std::time::Duration::from_secs(2),
    )
    .await
    .unwrap();
    assert!(!out.timed_out);
    assert_eq!(out.exit_code, Some(0), "stderr: {}", out.stderr);
    assert_eq!(
        out.stdout_encoding,
        crate::encoding_guard::StreamEncoding::Utf16Le
    );
    assert_eq!(out.stdout, "line1\r\n한국\r\n");
    assert!(out.stderr.contains("err-tail"), "stderr: {}", out.stderr);
}

#[cfg(windows)]
#[tokio::test]
async fn real_windows_project_script_runner_settles_exit_and_stdout_stderr_eof() {
    let ps = resolve_windows_powershell().expect("System32 powershell.exe must exist on Windows");
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    let data = dir.path().join("data");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&data).unwrap();

    let lines = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let sink_lines = lines.clone();
    let sink: crate::projects::scripts::LineSink = std::sync::Arc::new(move |line: &str| {
        sink_lines.lock().unwrap().push(line.to_owned());
    });

    let outcome = crate::projects::scripts::run_shell_script(
        &ps,
        "Write-Output 'stdout-ready'; [Console]::Error.WriteLine('stderr-ready'); exit 0",
        &repo,
        Some(&repo),
        &repo,
        &data,
        Some(sink),
        Some(std::time::Duration::from_secs(15)),
        false,
    )
    .await
    .unwrap();
    assert!(matches!(
        outcome,
        crate::projects::scripts::ScriptOutcome::Completed {
            exit_code: Some(0),
            ..
        }
    ));
    let collected = lines.lock().unwrap();
    assert!(
        collected.iter().any(|l| l == "stdout-ready"),
        "{collected:?}"
    );
    assert!(
        collected.iter().any(|l| l == "stderr-ready"),
        "{collected:?}"
    );
}
