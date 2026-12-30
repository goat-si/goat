use super::*;

tokio::task_local! {
    /// Set by a test: `acp_initialize_only` writes `initialize` only after the child exited.
    pub(super) static HOLD_WRITE_UNTIL_EXIT: bool;
}

/// Blocks until the child exited, leaving it unreaped (WNOWAIT) for `Child::wait`.
#[cfg(unix)]
pub(super) async fn wait_for_exit_without_reaping(pid: Option<u32>) {
    let pid = pid.expect("child pid") as libc::id_t;
    tokio::task::spawn_blocking(move || {
        // SAFETY: zeroed siginfo_t is a valid out-parameter for waitid.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        loop {
            // SAFETY: waits for our own child; WNOWAIT keeps it for tokio to reap.
            let rc =
                unsafe { libc::waitid(libc::P_PID, pid, &mut info, libc::WEXITED | libc::WNOWAIT) };
            if rc == 0 {
                return;
            }
            let err = std::io::Error::last_os_error();
            assert_eq!(err.kind(), std::io::ErrorKind::Interrupted, "waitid: {err}");
        }
    })
    .await
    .unwrap();
}

#[test]
fn models_output_reads_login_and_bullets() {
    let parsed = parse_grok_models_cli_output(
        "You are logged in as x\nAvailable models:\n  * grok-build (default)\n  - grok-4_fast\n  * grok-build\n",
    );
    assert_eq!(parsed.authenticated, Some(true));
    assert_eq!(parsed.models.len(), 2);
    assert_eq!(parsed.models[0].is_default, Some(true));
    assert_eq!(parsed.models[1].name, "Grok 4 fast");
    assert_eq!(
        parse_grok_models_cli_output("Error: not logged in").authenticated,
        Some(false)
    );
    assert_eq!(parse_grok_models_cli_output("hello").authenticated, None);
}

#[test]
fn reasoning_options_rank_and_default_like_v1() {
    let meta = json!({"reasoningEfforts": [
        {"value": "high", "label": "High"},
        {"value": "low", "default": true},
        {"id": "medium", "value": "bad token!"},
        {"value": "low"}
    ], "reasoningEffort": "high"});
    let (options, current) = grok_reasoning_options(Some(&meta));
    let ids: Vec<&str> = options.iter().map(|o| o.id.as_str()).collect();
    assert_eq!(ids, ["low", "medium", "high"]);
    assert_eq!(options[0].is_default, Some(true));
    assert_eq!(current.as_deref(), Some("high"));
    assert!(
        grok_reasoning_options(Some(
            &json!({"supportsReasoningEffort": false, "reasoningEfforts": [{"value": "low"}]})
        ))
        .0
        .is_empty()
    );
    let state = json!({"currentModelId": "grok-build", "availableModels": [
        {"modelId": "grok-build", "name": "Grok Build", "_meta": meta},
        {"modelId": " grok-build ", "name": "dup"}
    ]});
    let models = grok_models_from_model_state(Some(&state));
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].is_default, Some(true));
    assert!(
        session_model_state_from_initialize(&json!({"_meta": {"modelState": state}})).is_some()
    );
    assert!(
        session_model_state_from_initialize(
            &json!({"_meta": {"modelState": {"currentModelId": 1}}})
        )
        .is_none()
    );
    assert!(is_valid_reasoning_effort_token("x-high.1"));
    assert!(!is_valid_reasoning_effort_token("-x"));
}

/// The error of an initialize probe against a shell script standing in for the agent.
#[cfg(unix)]
async fn initialize_error(script: &str) -> String {
    let env = BTreeMap::from([("PATH".to_owned(), "/usr/bin:/bin".to_owned())]);
    let args = ["-c".to_owned(), script.to_owned()];
    let params = grok_initialize_params();
    let result = acp_initialize_only(Path::new("/bin/sh"), &args, &env, None, params).await;
    result.expect_err("the initialize probe must fail")
}

/// v1's effect-acp runtime refuses a line past 16 Mi characters (strictParser.ts:18-30): a
/// newline-free flood fails at the frame cap, even when a valid answer follows it.
#[cfg(unix)]
#[tokio::test]
async fn initialize_probe_refuses_a_frame_past_the_cap() {
    let flood = 16 * 1024 * 1024 + 1;
    let script = format!(
        "read request\nhead -c {flood} /dev/zero | tr '\\0' x\nprintf '\\n%s\\n' '{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"protocolVersion\":1}}}}'"
    );
    let error = initialize_error(&script).await;
    assert!(error.contains("maximum size"), "{error}");
}

/// ACP spec (`InitializeResponse.protocolVersion`): the Grok probe also refuses an agent
/// answering a protocol version higher than GOAT's offer (2).
#[cfg(unix)]
#[tokio::test]
async fn initialize_probe_rejects_protocol_version_above_two() {
    let script = r#"read request
printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":3}}'"#;
    let error = initialize_error(script).await;
    assert!(
        error.contains("unsupported ACP protocol version 3"),
        "{error}"
    );
}

/// The exit status is reported when the agent exits before answering, including when its stdin
/// is already closed and the write hits a broken pipe.
#[cfg(unix)]
#[tokio::test]
async fn initialize_probe_reports_the_exit_status_of_a_child_that_exited() {
    for hold_write in [false, true] {
        let probe = initialize_error("exit 42");
        let error = HOLD_WRITE_UNTIL_EXIT.scope(hold_write, probe).await;
        assert!(
            error.contains("exited before answering initialize") && error.contains("42"),
            "hold_write={hold_write}: {error}"
        );
    }
}

/// Timing out / cancelling `acp_initialize_only` kills grandchildren in the
/// child's process group instead of orphaning them.
#[cfg(unix)]
#[tokio::test]
async fn initialize_probe_timeout_kills_grandchild_process_group() {
    let dir = tempfile::tempdir().unwrap();
    let ready = dir.path().join("ready");
    let held = dir.path().join("held");
    for p in [&ready, &held] {
        let cpath = std::ffi::CString::new(p.display().to_string()).unwrap();
        // SAFETY: valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(cpath.as_ptr(), 0o600) }, 0);
    }
    let reader_task = {
        let held = held.clone();
        tokio::task::spawn_blocking(move || std::fs::File::open(held).unwrap())
    };
    let pid_task = {
        let ready = ready.clone();
        tokio::task::spawn_blocking(move || std::fs::read_to_string(ready).unwrap())
    };
    let script = format!(
        "sh -c 'exec 3>\"$1\"; echo $$ > \"$2\"; exec sleep 1000' sh '{}' '{}' &\nexec sleep 1000\n",
        held.display(),
        ready.display(),
    );
    let env: BTreeMap<String, String> = [("PATH".to_owned(), "/usr/bin:/bin".to_owned())].into();
    // Wait until the grandchild is definitely spawned and holding `held`, then drop the probe
    // future (simulating timeout / cancellation).
    let (pid, mut reader) = {
        let args = ["-c".to_owned(), script];
        let probe = acp_initialize_only(
            Path::new("/bin/sh"),
            &args,
            &env,
            None,
            grok_initialize_params(),
        );
        tokio::pin!(probe);
        let mut pid: Option<i32> = None;
        let mut reader: Option<std::fs::File> = None;
        let result = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::select! {
                res = &mut probe => Some(res),
                (p, r) = async {
                    let p = pid_task.await.unwrap();
                    let r = reader_task.await.unwrap();
                    (p, r)
                } => {
                    pid = Some(p.trim().parse().unwrap());
                    reader = Some(r);
                    None
                }
            }
        })
        .await
        .expect("grandchild should spawn promptly");
        assert!(result.is_none(), "probe unexpectedly returned early");
        (
            pid.expect("grandchild pid"),
            reader.expect("held fifo reader"),
        )
    };
    let gone = tokio::task::spawn_blocking(move || {
        let mut rest = Vec::new();
        std::io::Read::read_to_end(&mut reader, &mut rest).unwrap();
    });
    if tokio::time::timeout(Duration::from_secs(2), gone)
        .await
        .is_err()
    {
        // SAFETY: clean up leaked grandchild so the blocked reader returns.
        unsafe { libc::kill(pid, libc::SIGKILL) };
        panic!("acp_initialize_only grandchild {pid} survived probe cancellation");
    }
}
/// The legacy subscription slot signed in by GOAT 2's own xAI sign-in reads as signed in with its
/// account email even when the CLI's account check says logged out; other slots keep the CLI's answer.
#[test]
fn an_xai_signed_in_legacy_slot_is_authenticated_with_its_email() {
    use crate::agents::grok_slots::{GrokAuthSlot, SlotAuthStatus};
    let status = |slot: GrokAuthSlot, xai_signed_in: bool| SlotAuthStatus {
        slot,
        namespace: "test",
        grok_home: std::path::PathBuf::from("/slot"),
        auth_path: std::path::PathBuf::from("/slot/auth.json"),
        signed_in: true,
        has_auth_file: true,
        account_label: None,
        account_email: Some("person@example.com".into()),
        xai_signed_in,
    };
    let legacy = status(GrokAuthSlot::LegacySub, true);
    let auth =
        super::xai_legacy_slot_auth(GrokAuthSlot::LegacySub, Some(&legacy)).expect("signed in");
    assert_eq!(auth.status, ServerProviderAuthStatus::Authenticated);
    assert_eq!(auth.email.as_deref(), Some("person@example.com"));
    assert_eq!(
        auth.profile_id.as_deref(),
        Some(GrokAuthSlot::LegacySub.id())
    );
    assert_eq!(auth.label.as_deref(), Some(GrokAuthSlot::LegacySub.label()));

    // A file the CLI wrote itself (no xAI sign-in by GOAT) keeps the CLI's answer.
    let cli_written = status(GrokAuthSlot::LegacySub, false);
    assert!(super::xai_legacy_slot_auth(GrokAuthSlot::LegacySub, Some(&cli_written)).is_none());
    // The unified slot always keeps the CLI's answer.
    let unified = status(GrokAuthSlot::Unified, true);
    assert!(super::xai_legacy_slot_auth(GrokAuthSlot::Unified, Some(&unified)).is_none());
    assert!(super::xai_legacy_slot_auth(GrokAuthSlot::LegacySub, None).is_none());
}

#[test]
fn live_models_carry_context_window_and_reasoning() {
    let efforts =
        json!([{"id": "low", "value": "low"}, {"id": "high", "value": "high", "default": true}]);
    for (meta, context, reasoning, choices) in [
        (
            json!({"totalContextTokens": 1_048_576, "supportsReasoningEffort": true, "reasoningEfforts": efforts}),
            1_048_576,
            Some(true),
            Some(2),
        ),
        (
            json!({"contextWindowTokens": 256_000, "reasoningEfforts": [{"value": "medium"}]}),
            256_000,
            Some(true),
            Some(1),
        ),
        (
            json!({"totalContextTokens": 0, "contextWindowTokens": 320_000, "supportsReasoningEffort": true}),
            320_000,
            Some(true),
            None,
        ),
        (
            json!({"totalContextTokens": 500_000, "supportsReasoningEffort": false, "reasoningEfforts": efforts}),
            500_000,
            None,
            None,
        ),
    ] {
        let state = json!({"currentModelId": "m", "availableModels": [{"modelId": "m", "name": "M", "_meta": meta}]});
        let models = grok_models_from_model_state(Some(&state));
        let caps = models[0].capabilities.as_ref().unwrap();
        assert_eq!(caps.context_window_tokens, Some(context), "{meta}");
        assert_eq!(caps.supports_reasoning, reasoning, "{meta}");
        match caps.option_descriptors.as_deref().unwrap() {
            [] => assert_eq!(choices, None, "{meta}"),
            [
                ProviderOptionDescriptor::Select {
                    id, role, options, ..
                },
            ] => {
                assert_eq!(id, "reasoningEffort");
                assert_eq!(*role, Some(ProviderOptionRole::Reasoning));
                assert_eq!(Some(options.len()), choices, "{meta}");
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn context_window_accepts_only_positive_safe_integers() {
    let max = goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER;
    for key in ["totalContextTokens", "contextWindowTokens"] {
        let context = |tokens: &Value| {
            grok_model_capabilities(Some(&json!({key: tokens}))).context_window_tokens
        };
        for valid in [1, max] {
            assert_eq!(context(&json!(valid)), Some(valid), "{key}");
        }
        let invalid = json!([
            0, -1, -500_000, 500_000.5, 500_000.0, max + 1, u64::MAX, "500000", true, null, [], {"tokens": 1}
        ]);
        for tokens in invalid.as_array().unwrap() {
            assert_eq!(context(tokens), None, "{key}={tokens}");
        }
    }
}
