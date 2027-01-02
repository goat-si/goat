use super::*;

/// Looking a program up on a share already signs in to its server, so the path alone decides.
#[test]
fn a_program_on_a_share_or_a_git_bash_drive_is_refused_by_its_path() {
    for program in [
        r"\\127.0.0.1\goat2-no-share\tool.exe",
        "//127.0.0.1/goat2-no-share/tool.exe",
        r"\\?\UNC\127.0.0.1\goat2-no-share\tool.exe",
        "/proc/cygdrive/c/Windows/System32/cmd.exe",
    ] {
        let refused = checked_program(Path::new(program)).unwrap_err();
        assert!(
            matches!(
                refused,
                SandboxError::InvalidPath {
                    field: "program",
                    ..
                }
            ),
            "{program}: {refused}"
        );
    }
}

/// The check before each start is only worth something if it can fail.
#[test]
fn the_check_refuses_when_the_container_gets_through() {
    let container = Container::create().unwrap();
    let token = container.token(&[]).unwrap();
    let outside = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    prove_no_network(&token, &outside).unwrap();
    // A server the container can reach, as the proxy's is.
    let inside = token
        .act(|| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)))
        .unwrap()
        .unwrap();
    let refused = prove_no_network(&token, &inside).unwrap_err();
    assert!(
        refused.to_string().contains("can reach other programs"),
        "{refused}"
    );
}

#[test]
fn acting_as_the_container_ends_with_the_call() {
    let container = Container::create().unwrap();
    let token = container.token(&[]).unwrap();
    let folder = tempfile::tempdir().unwrap();
    assert!(can_read(folder.path()));
    assert!(!token.act(|| can_read(folder.path())).unwrap());
    let thrown = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        token.act(|| panic!("inside")).unwrap();
    }));
    assert!(thrown.is_err());
    assert!(
        can_read(folder.path()),
        "the thread kept the rights of the container"
    );
}

#[test]
fn stored_variables_with_the_name_of_a_credential_refuse_a_launch() {
    let names = |names: &[&str]| {
        names
            .iter()
            .map(|name| (*name).to_owned())
            .collect::<Vec<_>>()
    };
    refuse_stored_credentials(&names(&["Path", "TEMP", "EDITOR"])).unwrap();
    let stored = names(&[
        "Path",
        "openai_api_key",
        "MY_CLIENT_SECRET",
        "openai_api_key",
    ]);
    let refused = refuse_stored_credentials(&stored).unwrap_err().to_string();
    assert!(
        refused.contains("variables MY_CLIENT_SECRET, openai_api_key for"),
        "{refused}"
    );
    // Every Windows has this one, so the real places were read.
    let found = stored_variables().unwrap();
    assert!(
        found
            .iter()
            .any(|name| name.eq_ignore_ascii_case("ComSpec")),
        "{found:?}"
    );
}

#[test]
fn a_container_belongs_to_the_launcher_in_its_name() {
    let of = |name: &str| launcher_of(name.as_ref());
    assert_eq!(of("goat2.sandbox.4711.00ff"), Some(4711));
    for other in [
        "goat2.sandbox.",
        "goat2.sandbox.x.1",
        "goat2.sandbox.4711",
        "other.4711.1",
    ] {
        assert_eq!(of(other), None, "{other}");
    }
    assert!(is_running(std::process::id()));
    let mut gone = std::process::Command::new("cmd.exe")
        .args(["/c", "exit"])
        .spawn()
        .unwrap();
    gone.wait().unwrap();
    // The handle in "gone" keeps the number from being used again.
    assert!(!is_running(gone.id()));
}

#[test]
fn windows_apps_bash_stub_is_refused_and_git_bash_long_commands_use_env_transport() {
    let stub = Path::new(r"C:\Users\alice\AppData\Local\Microsoft\WindowsApps\bash.exe");
    let refused = checked_program(stub).unwrap_err();
    assert!(refused.to_string().contains("WindowsApps"), "{refused}");

    let bash = Path::new(r"C:\Program Files\Git\bin\bash.exe");
    let short_args = vec![OsString::from("-c"), OsString::from("echo ok")];
    let kept = prepare_git_bash_launch(bash, &short_args).unwrap();
    assert_eq!(kept.args, short_args);
    assert_eq!(kept.env_var, None);

    let long_cmd = format!("printf '%s' '{}'", "a".repeat(11_000));
    let long_args = vec![
        OsString::from("-l"),
        OsString::from("-c"),
        OsString::from(&long_cmd),
    ];
    let env_launch = prepare_git_bash_launch(bash, &long_args).unwrap();
    assert_eq!(
        env_launch.args,
        vec![
            OsString::from("-l"),
            OsString::from("-c"),
            OsString::from(GIT_BASH_ENV_EVAL_TRAMPOLINE),
        ]
    );
    assert_eq!(env_launch.env_var, Some((GIT_BASH_CMD_ENV_VAR, long_cmd)));

    let ps = Path::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe");
    let ps_args = vec![OsString::from("-c"), OsString::from(r"Write-Output 'a\b'")];
    let ps_launch = prepare_git_bash_launch(ps, &ps_args).unwrap();
    assert_eq!(ps_launch.args, ps_args);
    assert_eq!(ps_launch.env_var, None);

    // `-c -- <cmd>` rewrites the command operand after `--`, while `-c` after `--` is script data.
    let dash_dash_cmd = vec![
        OsString::from("-c"),
        OsString::from("--"),
        OsString::from(r"echo a\b"),
    ];
    let dd = prepare_git_bash_launch(bash, &dash_dash_cmd).unwrap();
    assert_eq!(dd.args[1], OsString::from("--"));
    assert_eq!(dd.args[2], OsString::from(GIT_BASH_ENV_EVAL_TRAMPOLINE));
    assert_eq!(dd.env_var, Some((GIT_BASH_CMD_ENV_VAR, r"echo a\b".into())));

    let script_args = vec![
        OsString::from("--"),
        OsString::from("script.sh"),
        OsString::from("-c"),
        OsString::from(r"a\b"),
    ];
    let kept_script = prepare_git_bash_launch(bash, &script_args).unwrap();
    assert_eq!(kept_script.args, script_args);
    assert_eq!(kept_script.env_var, None);
}
