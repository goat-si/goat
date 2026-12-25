use super::*;
use std::sync::Arc;

fn mkfifo(path: &std::path::Path) {
    let path = std::ffi::CString::new(path.display().to_string()).unwrap();
    // SAFETY: a valid NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
}

/// Cancelling the settings sign-in ends the whole `agy acp --login` process group: a child
/// the runtime started (here a `sleep` that holds a FIFO open) does not outlive the flow.
#[tokio::test]
async fn cancelling_a_code_login_ends_the_runtime_and_its_children() {
    let dir = tempfile::tempdir().unwrap();
    let (ready, held) = (dir.path().join("ready"), dir.path().join("held"));
    mkfifo(&ready);
    mkfifo(&held);
    // The runtime starts a child that opens `held` for writing and reports its pid on
    // `ready`, prints the Google link, then waits for the code on stdin.
    let agy = dir.path().join("agy");
    crate::test_script::write_script(
        &agy,
        &format!(
            "#!/bin/sh\nsh -c 'exec 3>\"$1\"; echo $$ > \"$2\"; exec sleep 1000' sh '{}' '{}' &\necho '{}'\nread code\n",
            held.display(),
            ready.display(),
            "https://accounts.google.com/o/oauth2/auth?client_id=mock&response_type=code&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&state=mock-state"
        ),
    );
    let command = crate::flavor::LaunchCommand {
        program: agy.clone(),
        args: vec!["acp".into()],
        env: Vec::new(),
        env_remove: Vec::new(),
    };
    let profile = dir.path().join("profile");
    let flows = Arc::new(crate::sign_in::SignInFlows::default());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let instance = goat2_contracts::ProviderInstanceId::new("antigravity");
    let started = flows.start(&instance, methods(), tx, move |flow| async move {
        code_login(
            &flow,
            &agy,
            &command,
            &profile,
            AntigravityCredentialStorage::IsolatedProfile,
        )
        .await
    });
    let reader = {
        let held = held.clone();
        tokio::task::spawn_blocking(move || std::fs::File::open(held).unwrap())
    };
    let said = tokio::task::spawn_blocking(move || std::fs::read_to_string(ready).unwrap())
        .await
        .unwrap();
    let pid: i32 = said.trim().parse().unwrap();
    let mut reader = reader.await.unwrap();
    // The flow shows the link and waits for the code.
    loop {
        let state = rx.recv().await.expect("the flow is open");
        if state.phase == goat2_contracts::ProviderAuthPhase::Waiting {
            break;
        }
    }
    flows
        .cancel("antigravity", started.flow_id.as_deref().unwrap())
        .unwrap();
    // EOF on `held` once every writer (the runtime's child) is gone.
    let gone = tokio::task::spawn_blocking(move || {
        let mut rest = Vec::new();
        std::io::Read::read_to_end(&mut reader, &mut rest).unwrap();
    });
    if tokio::time::timeout(std::time::Duration::from_secs(10), gone)
        .await
        .is_err()
    {
        // SAFETY: plain syscall; ends the leaked child so the blocked reader returns.
        unsafe { libc::kill(pid, libc::SIGKILL) };
        panic!("the login's child {pid} kept running after the sign-in was cancelled");
    }
}

/// Wave 10 P2-2: a huge no-newline stdout flood fails immediately at `MAX_LINE` without
/// waiting for `\n` or allocating unboundedly, and kills the child process group.
#[tokio::test]
async fn code_login_rejects_huge_no_newline_stdout_boundedly() {
    let dir = tempfile::tempdir().unwrap();
    let agy = dir.path().join("agy-flood");
    crate::test_script::write_script(
        &agy,
        "#!/bin/sh\nhead -c 65536 /dev/zero | tr '\\0' x\nsleep 30\n",
    );
    let command = crate::flavor::LaunchCommand {
        program: agy.clone(),
        args: vec!["acp".into()],
        env: Vec::new(),
        env_remove: Vec::new(),
    };
    let profile = dir.path().join("profile");
    let flows = Arc::new(crate::sign_in::SignInFlows::default());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let instance = goat2_contracts::ProviderInstanceId::new("antigravity");
    let _ = flows.start(&instance, methods(), tx, move |flow| async move {
        code_login(
            &flow,
            &agy,
            &command,
            &profile,
            AntigravityCredentialStorage::IsolatedProfile,
        )
        .await
    });
    let final_state = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        while let Some(state) = rx.recv().await {
            if matches!(
                state.phase,
                ProviderAuthPhase::Succeeded | ProviderAuthPhase::Failed
            ) {
                return Some(state);
            }
        }
        None
    })
    .await
    .expect("huge no-newline stdout must fail promptly instead of waiting for newline")
    .expect("flow must finish");
    assert_eq!(final_state.phase, ProviderAuthPhase::Failed);
    assert!(
        final_state
            .message
            .as_deref()
            .unwrap_or_default()
            .contains("too large"),
        "unexpected message: {:?}",
        final_state.message
    );
}

/// Wave 10 P2-2: waiting for the Google sign-in URL times out cleanly and kills the runtime
/// process group (including grandchildren).
#[tokio::test]
async fn code_login_url_timeout_kills_grandchild_process_group() {
    let dir = tempfile::tempdir().unwrap();
    let (ready, held) = (dir.path().join("ready"), dir.path().join("held"));
    mkfifo(&ready);
    mkfifo(&held);
    let agy = dir.path().join("agy-hang-url");
    crate::test_script::write_script(
        &agy,
        &format!(
            "#!/bin/sh\nsh -c 'exec 3>\"$1\"; echo $$ > \"$2\"; exec sleep 1000' sh '{}' '{}' &\nexec sleep 1000\n",
            held.display(),
            ready.display(),
        ),
    );
    let command = crate::flavor::LaunchCommand {
        program: agy.clone(),
        args: vec!["acp".into()],
        env: Vec::new(),
        env_remove: Vec::new(),
    };
    let profile = dir.path().join("profile");
    let reader_task = {
        let held = held.clone();
        tokio::task::spawn_blocking(move || std::fs::File::open(held).unwrap())
    };
    let pid_task = {
        let ready = ready.clone();
        tokio::task::spawn_blocking(move || std::fs::read_to_string(ready).unwrap())
    };
    let flows = Arc::new(crate::sign_in::SignInFlows::default());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let instance = goat2_contracts::ProviderInstanceId::new("antigravity");
    let _ = flows.start(&instance, methods(), tx, move |flow| async move {
        code_login_with_timeouts(
            &flow,
            &agy,
            &command,
            &profile,
            AntigravityCredentialStorage::IsolatedProfile,
            Duration::from_millis(400),
            Duration::from_secs(5),
        )
        .await
    });
    let pid: i32 = tokio::time::timeout(Duration::from_secs(5), pid_task)
        .await
        .expect("grandchild should report pid")
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let mut reader = tokio::time::timeout(Duration::from_secs(5), reader_task)
        .await
        .expect("grandchild should open held fifo")
        .unwrap();
    let mut final_state = None;
    while let Some(state) = rx.recv().await {
        if matches!(
            state.phase,
            ProviderAuthPhase::Succeeded | ProviderAuthPhase::Failed
        ) {
            final_state = Some(state);
            break;
        }
    }
    let state = final_state.expect("timeout must fail sign-in flow");
    assert_eq!(state.phase, ProviderAuthPhase::Failed);
    assert!(
        state
            .message
            .as_deref()
            .unwrap_or_default()
            .contains("timed out"),
        "unexpected message: {:?}",
        state.message
    );
    let gone = tokio::task::spawn_blocking(move || {
        let mut rest = Vec::new();
        std::io::Read::read_to_end(&mut reader, &mut rest).unwrap();
    });
    if tokio::time::timeout(Duration::from_secs(5), gone)
        .await
        .is_err()
    {
        // SAFETY: clean up leaked grandchild so the blocked reader returns.
        unsafe { libc::kill(pid, libc::SIGKILL) };
        panic!("antigravity login grandchild {pid} survived URL wait timeout");
    }
}

/// Wave 10 P2-2: waiting for `agy acp --login` to exit after code submission times out cleanly
/// and kills its grandchild process group.
#[tokio::test]
async fn code_login_exit_timeout_kills_grandchild_process_group() {
    let dir = tempfile::tempdir().unwrap();
    let (ready, held) = (dir.path().join("ready"), dir.path().join("held"));
    mkfifo(&ready);
    mkfifo(&held);
    let agy = dir.path().join("agy-hang-exit");
    crate::test_script::write_script(
        &agy,
        &format!(
            "#!/bin/sh\necho '{}'\nread code\nsh -c 'exec 3>\"$1\"; echo $$ > \"$2\"; exec sleep 1000' sh '{}' '{}' &\nexec sleep 1000\n",
            "https://accounts.google.com/o/oauth2/auth?client_id=mock&response_type=code&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&state=mock-state",
            held.display(),
            ready.display(),
        ),
    );
    let command = crate::flavor::LaunchCommand {
        program: agy.clone(),
        args: vec!["acp".into()],
        env: Vec::new(),
        env_remove: Vec::new(),
    };
    let profile = dir.path().join("profile");
    let reader_task = {
        let held = held.clone();
        tokio::task::spawn_blocking(move || std::fs::File::open(held).unwrap())
    };
    let pid_task = {
        let ready = ready.clone();
        tokio::task::spawn_blocking(move || std::fs::read_to_string(ready).unwrap())
    };
    let flows = Arc::new(crate::sign_in::SignInFlows::default());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let instance = goat2_contracts::ProviderInstanceId::new("antigravity");
    let started = flows.start(&instance, methods(), tx, move |flow| async move {
        code_login_with_timeouts(
            &flow,
            &agy,
            &command,
            &profile,
            AntigravityCredentialStorage::IsolatedProfile,
            Duration::from_secs(5),
            Duration::from_millis(400),
        )
        .await
    });
    let interaction_id = loop {
        let state = rx.recv().await.expect("flow is open");
        if state.phase == ProviderAuthPhase::Waiting
            && let Some(Some(goat2_contracts::ProviderAuthInteraction::Credentials { id, .. })) =
                state.interaction
        {
            break id;
        }
    };
    flows
        .respond(
            "antigravity",
            started.flow_id.as_deref().unwrap(),
            &interaction_id,
            ProviderAuthResponse::Credentials {
                values: BTreeMap::from([(
                    LOGIN_CODE_FIELD.to_owned(),
                    "mock-auth-code".to_owned(),
                )]),
            },
        )
        .unwrap();
    let pid: i32 = tokio::time::timeout(Duration::from_secs(5), pid_task)
        .await
        .expect("grandchild should report pid")
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let mut reader = tokio::time::timeout(Duration::from_secs(5), reader_task)
        .await
        .expect("grandchild should open held fifo")
        .unwrap();
    let mut final_state = None;
    while let Some(state) = rx.recv().await {
        if matches!(
            state.phase,
            ProviderAuthPhase::Succeeded | ProviderAuthPhase::Failed
        ) {
            final_state = Some(state);
            break;
        }
    }
    let state = final_state.expect("exit timeout must fail sign-in flow");
    assert_eq!(state.phase, ProviderAuthPhase::Failed);
    assert!(
        state
            .message
            .as_deref()
            .unwrap_or_default()
            .contains("timed out"),
        "unexpected message: {:?}",
        state.message
    );
    let gone = tokio::task::spawn_blocking(move || {
        let mut rest = Vec::new();
        std::io::Read::read_to_end(&mut reader, &mut rest).unwrap();
    });
    if tokio::time::timeout(Duration::from_secs(5), gone)
        .await
        .is_err()
    {
        // SAFETY: clean up leaked grandchild so the blocked reader returns.
        unsafe { libc::kill(pid, libc::SIGKILL) };
        panic!("antigravity login grandchild {pid} survived exit wait timeout");
    }
}

#[tokio::test]
async fn read_capped_line_bounds_size_and_handles_crlf_splits() {
    let mut reader = tokio::io::BufReader::with_capacity(4, &b"1234567890\r\nok\n"[..]);
    assert_eq!(
        read_capped_line(&mut reader, 10).await.unwrap(),
        CappedLine::Line("1234567890".to_owned())
    );
    assert_eq!(
        read_capped_line(&mut reader, 10).await.unwrap(),
        CappedLine::Line("ok".to_owned())
    );
    assert_eq!(
        read_capped_line(&mut reader, 10).await.unwrap(),
        CappedLine::Eof
    );

    let huge = vec![b'a'; 128 * 1024];
    let mut reader = tokio::io::BufReader::with_capacity(1024, huge.as_slice());
    assert_eq!(
        read_capped_line(&mut reader, MAX_LINE).await.unwrap(),
        CappedLine::TooLong
    );
}

/// SystemCli code_login runs `agy acp --login` without `--gemini-dir`, `GEMINI_HOME`, or
/// `AGY_CLI_FORCE_FILE_TOKEN_STORAGE`; official `agy logout` clears system credentials and
/// profile files; `probe_antigravity_login_status` detects external account switches and marks
/// existing sessions `ProgramStatus::Stale`.
#[tokio::test]
async fn system_cli_login_logout_status_and_session_staleness_stay_consistent() {
    use crate::agents::antigravity::{Antigravity, AntigravityInstallation, AntigravityLaunch};
    use crate::agents::antigravity_auth::{AntigravityProfile, antigravity_environment};
    use crate::flavor::AcpFlavor;
    use goat2_engine_api::ProgramStatus;

    let dir = tempfile::tempdir().unwrap();
    let profile_dir = dir.path().join("profile");
    let user_home = dir.path().join("home");
    std::fs::create_dir_all(user_home.join(".gemini/antigravity-cli")).unwrap();
    let log_file = dir.path().join("agy-calls.log");
    let status_file = dir.path().join("status.txt");
    std::fs::write(
        &status_file,
        "Signed in as first@example.com (Google AI Pro).\n",
    )
    .unwrap();

    let agy = dir.path().join("agy");
    let auth_url = "https://accounts.google.com/o/oauth2/auth?response_type=code&state=sys1&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback";
    crate::test_script::write_script(
        &agy,
        &format!(
            r#"#!/bin/sh
echo "ARGS=$* | FORCE=${{AGY_CLI_FORCE_FILE_TOKEN_STORAGE:-}} | GEMINI_HOME=${{GEMINI_HOME:-}}" >> "{}"
case "$*" in
  *"--login"*)
    echo "{}"
    read code
    exit 0
    ;;
  *"login --status"*)
    if [ -f "{}" ]; then
      cat "{}"
      exit 0
    else
      echo "Error: not signed in; run 'agy login' to sign in" >&2
      exit 1
    fi
    ;;
  *"logout"*)
    rm -f "{}"
    echo "Signed out."
    exit 0
    ;;
esac
exit 1
"#,
            log_file.display(),
            auth_url,
            status_file.display(),
            status_file.display(),
            status_file.display(),
        ),
    );

    let mut profile = AntigravityProfile::new(&profile_dir, String::new());
    profile.user_home = Some(user_home);
    let auth = AntigravityAuthConfig {
        credential_storage: AntigravityCredentialStorage::SystemCli,
        ..Default::default()
    };
    profile.prepare(&auth).unwrap();

    let flavor = Arc::new(Antigravity {
        auth: auth.clone(),
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation::external(agy.clone()),
            profile: profile.clone(),
            runtime_temp_directory: None,
            base_env: Some(std::collections::HashMap::new()),
        }),
        ..Antigravity::default()
    });
    let factory = AcpEngineFactory::new(flavor.clone());
    let config = factory.probe_config().clone();

    // 1. Verify session staleness check tracks account_generation.
    let spec = crate::probe::probe_spec(dir.path(), None);
    let status_check = flavor
        .session_program_status_check(&spec)
        .expect("antigravity flavor reports staleness");
    assert_eq!(status_check(), ProgramStatus::Current);

    // 2. Verify code_login in SystemCli omits --gemini-dir, GEMINI_HOME, and FORCE_FILE.
    let env_cfg = antigravity_environment(
        &profile,
        &std::collections::HashMap::new(),
        &auth,
        None,
        None,
    );
    let launch_cmd = crate::flavor::LaunchCommand {
        program: agy.clone(),
        args: vec![
            "acp".into(),
            "--gemini-dir".into(),
            profile_dir.display().to_string(),
            "--app-data-dir".into(),
            "antigravity-acp".into(),
        ],
        env: env_cfg.set,
        env_remove: env_cfg.remove,
    };
    let flows = Arc::new(crate::sign_in::SignInFlows::default());
    let (tx, mut rx) = mpsc::unbounded_channel();
    let instance = goat2_contracts::ProviderInstanceId::new("antigravity");
    let started = flows.start(&instance, methods(), tx, {
        let agy = agy.clone();
        let profile_dir = profile_dir.clone();
        move |flow| async move {
            code_login(
                &flow,
                &agy,
                &launch_cmd,
                &profile_dir,
                AntigravityCredentialStorage::SystemCli,
            )
            .await
        }
    });
    let interaction_id = loop {
        let state = rx.recv().await.expect("flow open");
        if state.phase == ProviderAuthPhase::Waiting
            && let Some(Some(goat2_contracts::ProviderAuthInteraction::Credentials { id, .. })) =
                state.interaction
        {
            break id;
        }
    };
    flows
        .respond(
            "antigravity",
            started.flow_id.as_deref().unwrap(),
            &interaction_id,
            ProviderAuthResponse::Credentials {
                values: BTreeMap::from([(LOGIN_CODE_FIELD.to_owned(), "4/code-ok".to_owned())]),
            },
        )
        .unwrap();
    while let Some(state) = rx.recv().await {
        if state.phase == ProviderAuthPhase::Succeeded {
            break;
        }
    }

    // 3. Probe login status -> observes first@example.com, then external switch to second@example.com
    // bumps generation so the session status check immediately reports ProgramStatus::Stale.
    assert!(!probe_antigravity_login_status(&factory, &config, Duration::from_secs(5)).await);
    assert_eq!(status_check(), ProgramStatus::Current);

    std::fs::write(
        &status_file,
        "Signed in as second@example.com (Google AI Ultra).\n",
    )
    .unwrap();
    assert!(probe_antigravity_login_status(&factory, &config, Duration::from_secs(5)).await);
    assert_eq!(status_check(), ProgramStatus::Stale);

    // 4. Logout calls official `agy logout` (no --gemini_dir in SystemCli) and marks SignedOut.
    let target = ProviderTarget {
        instance_id: goat2_contracts::ProviderInstanceId::new("antigravity"),
        home: None,
        shared_home: None,
        launch: None,
        server_url: None,
        server_password: None,
    };
    let out = logout(&factory, &target)
        .await
        .expect("agy logout succeeds");
    assert_eq!(out.phase, ProviderAuthPhase::Idle);
    assert_eq!(flavor.observed_account(), Some(ObservedAccount::SignedOut));

    let logged = std::fs::read_to_string(&log_file).unwrap();
    let lines: Vec<&str> = logged.lines().collect();
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("ARGS=acp --login | FORCE= | GEMINI_HOME=")),
        "SystemCli code_login must omit --gemini-dir, FORCE_FILE, and GEMINI_HOME: {logged}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("ARGS=login --status | FORCE= | GEMINI_HOME=")),
        "SystemCli login --status must omit --gemini_dir, FORCE_FILE, and GEMINI_HOME: {logged}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("ARGS=logout | FORCE= | GEMINI_HOME=")),
        "SystemCli logout must omit --gemini_dir, FORCE_FILE, and GEMINI_HOME: {logged}"
    );
}
