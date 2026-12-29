use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use goat2_contracts::{
    ProviderAuthInteraction, ProviderAuthMethodType, ProviderAuthPhase, ProviderAuthResponse,
    ProviderInstanceId,
};
use goat2_engine_api::EngineError;
use tokio::sync::mpsc;

use crate::probe::registry::ProbeAuthMethod;

use super::redaction::{Secrets, inherited_secrets, redact, sign_in_prompt};
use super::*;

#[test]
fn failure_details_match_v1() {
    assert_eq!(
        failure_detail("Could not sign in.", None),
        "Could not sign in."
    );
    assert_eq!(
        failure_detail("Could not sign in.", Some("  bad key  ")),
        "Could not sign in. bad key"
    );
    assert_eq!(
        failure_detail("Could not sign in", Some("x")),
        "Could not sign in. x"
    );
    let long = "y".repeat(600);
    let detail = failure_detail("D.", Some(&long));
    assert!(detail.ends_with('…') && detail.chars().count() == 3 + 500 + 1);
}

#[test]
fn methods_map_as_v1_lists_them() {
    let method = |id: &str, kind: &str| ProbeAuthMethod {
        id: id.into(),
        name: id.into(),
        description: None,
        kind: kind.into(),
        command: None,
        env_var_names: Vec::new(),
        link: None,
        terminal_args: Vec::new(),
        terminal_env: BTreeMap::new(),
    };
    let listed = provider_auth_methods(&[
        method("a", "agent"),
        method("k", "env_var"),
        method("t", "terminal"),
        method(&"x".repeat(129), "agent"),
    ]);
    let ids: Vec<_> = listed
        .iter()
        .map(|m| (m.id.as_str(), m.r#type.clone()))
        .collect();
    #[cfg(any(unix, windows))]
    assert_eq!(
        ids,
        [
            ("a", ProviderAuthMethodType::Agent),
            ("k", ProviderAuthMethodType::Credentials),
            ("t", ProviderAuthMethodType::Terminal),
        ]
    );
    #[cfg(not(any(unix, windows)))]
    assert_eq!(
        ids,
        [
            ("a", ProviderAuthMethodType::Agent),
            ("k", ProviderAuthMethodType::Credentials),
        ]
    );
}

#[test]
fn secrets_are_replaced_in_messages() {
    assert_eq!(
        redact(
            "bad key sk-12345678 here".into(),
            &plausible(&["sk-12345678"])
        ),
        "bad key <redacted> here"
    );
}

fn plausible(list: &[&str]) -> Secrets {
    let mut secrets = Secrets::default();
    secrets.add_plausible(list.iter().map(|s| (*s).to_owned()));
    secrets
}

/// Fix round 2, finding 3: short values are not plausibly secret and stay; a value inside a
/// longer one leaves no fragment of the longer one.
#[test]
fn only_plausible_secrets_are_replaced_longest_first() {
    assert_eq!(
        redact(
            "Missing API key for openai auth, mode 1.".into(),
            &plausible(&["openai", "1", ""])
        ),
        "Missing API key for openai auth, mode 1."
    );
    assert_eq!(
        redact(
            "a sk-live-123456 b sk-live-123456-extra c".into(),
            &plausible(&["sk-live-123456", "sk-live-123456-extra", "sk-live-123456"])
        ),
        "a <redacted> b <redacted> c"
    );
}

/// Fix round 3, finding 2: a value the person typed into a secret field is replaced
/// whatever its length; the 8-character floor is for instance and inherited values only.
#[test]
fn values_the_person_gave_are_replaced_at_any_length() {
    let mut secrets = plausible(&["abc123"]);
    secrets.add_given(["pin42".to_owned(), String::new()]);
    assert_eq!(
        redact("bad key pin42 for abc123".into(), &secrets),
        "bad key <redacted> for abc123"
    );
    let run = SignInRun::new(SignInAction::Discover);
    run.keep_given(["pin42".to_owned()]);
    let EngineError::StartFailed(detail) = run.agent_failure("D.", "bad key pin42", None) else {
        panic!("a start failure");
    };
    assert_eq!(detail, "D. bad key <redacted>");
}

/// Fix round 3, finding 4: percent-encoded and JSON-escaped echoes are replaced too.
#[test]
fn encoded_echoes_are_replaced() {
    let secret = "https://u:sk-live/x?a=1&b=\"q\"";
    let secrets = plausible(&[secret]);
    for echo in [
        "https%3A%2F%2Fu%3Ask-live%2Fx%3Fa%3D1%26b%3D%22q%22",
        "https%3a%2f%2fu%3ask-live%2fx%3fa%3d1%26b%3d%22q%22",
        "https://u:sk-live/x?a=1&b=\\\"q\\\"",
    ] {
        assert_eq!(
            redact(format!("baseUrl={echo}."), &secrets),
            "baseUrl=<redacted>.",
            "{echo}"
        );
    }
    // The password of a URL-valued secret on its own.
    let url = plausible(&["https://u:sk-live-review-123456@proxy.invalid/v1"]);
    assert_eq!(
        redact("key=sk-live-review-123456 user u".into(), &url),
        "key=<redacted> user u"
    );
    assert!(url.found_in("https://proxy.invalid/login?key=sk-live-review-123456"));
}

/// Fix round 3, finding 3: inherited values whose names look secret, and URLs with user
/// info, are kept; other values are not.
#[test]
fn inherited_values_that_look_secret_are_kept() {
    let vars = [
        ("OPENAI_API_KEY", "sk-inherited-1"),
        ("github_token", "ghp-inherited-2"),
        ("MY_SECRET", "s3"),
        ("DB_PASSWORD", "pw-inherited-4"),
        ("AWS_CREDENTIALS_FILE", "/creds"),
        ("PROXY", "https://u:p@proxy.invalid/"),
        ("HOME", "/Users/me"),
        ("BASE_URL", "https://proxy.invalid/v1"),
    ]
    .map(|(k, v)| (k.to_owned(), v.to_owned()));
    assert_eq!(
        inherited_secrets(vars),
        [
            "sk-inherited-1",
            "ghp-inherited-2",
            "s3",
            "pw-inherited-4",
            "/creds",
            "https://u:p@proxy.invalid/"
        ]
    );
    let run = SignInRun::new(SignInAction::Discover);
    run.keep_launch_secrets([("XAI_API_KEY".to_owned(), "xai-inherited-123".to_owned())]);
    let EngineError::StartFailed(detail) =
        run.agent_failure("D.", "key xai-inherited-123 refused", None)
    else {
        panic!("a start failure");
    };
    assert_eq!(detail, "D. key <redacted> refused");
}

/// Fix round 3, finding 1: a link with user info, one holding a run secret (also
/// percent-encoded), or one on a line that is no sign-in prompt is never published.
#[test]
fn sign_in_links_never_carry_secrets_or_come_from_other_lines() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let into = Arc::clone(&seen);
    let run = SignInRun::new(SignInAction::Authenticate {
        method_id: "cline".into(),
    })
    .on_link(move |url, _| into.lock().unwrap().push(url.to_owned()));
    run.keep_secrets(["sk-live-review-123456".to_owned()]);
    run.authenticating(true);
    for line in [
        "[agent] using base url https://proxy.invalid/v1",
        "[acp/auth] Sign in at https://u:pass@proxy.invalid/login",
        "[acp/auth] Sign in at https://u@proxy.invalid/login",
        "Log in: https://proxy.invalid/login?token=sk-live-review-123456",
        "Log in: https://proxy.invalid/login?token=sk%2Dlive%2Dreview%2D123456",
        "[acp/auth] https://example.com/device?user_code=AB12-CD34",
    ] {
        run.stderr_line(line);
    }
    assert_eq!(
        *seen.lock().unwrap(),
        ["https://example.com/device?user_code=AB12-CD34"]
    );
    assert!(sign_in_prompt("Then sign in at https://x.invalid/a"));
    assert!(!sign_in_prompt("proxy https://x.invalid/login"));
}

/// Fix round 2, finding 2: the agent's text is redacted before v1's 500-character cut, so a
/// value crossing the cut leaves nothing of itself.
#[test]
fn a_value_crossing_the_cut_is_replaced_whole() {
    let secret = format!("https://u:sk-live-{}@proxy.invalid/x", "A".repeat(600));
    let run = SignInRun::new(SignInAction::Discover);
    run.keep_secrets([secret.clone(), "short".to_owned()]);
    let details = serde_json::json!({"details": format!("bad baseUrl '{secret}' (short)")});
    let EngineError::StartFailed(detail) =
        run.agent_failure("Could not sign in.", "Internal error", Some(&details))
    else {
        panic!("a start failure");
    };
    assert_eq!(
        detail,
        "Could not sign in. Internal error: bad baseUrl '<redacted>' (short)"
    );
    assert_eq!(run.take(), Some(Err(detail)));
}

/// P2-B sign-in fix round: Qwen Code 0.29.0 answers a failed `authenticate` with
/// "Internal error" and the reason in `data.details`; the detail shows that reason.
#[test]
fn an_agents_error_data_follows_its_message() {
    let details = serde_json::json!({"details": "Missing API key for openai auth."});
    assert_eq!(
        failure_detail(
            "The ACP agent could not complete sign-in.",
            Some(&error_text("Internal error", Some(&details)))
        ),
        "The ACP agent could not complete sign-in. Internal error: Missing API key for openai auth."
    );
    let message = serde_json::json!({"message": "token expired"});
    assert_eq!(
        error_text("Failed.", Some(&message)),
        "Failed. token expired"
    );
    let text = serde_json::json!("quota reached");
    assert_eq!(
        error_text("Internal error", Some(&text)),
        "Internal error: quota reached"
    );
    // Nothing to add: no data, data without text, or the same text.
    assert_eq!(error_text(" bad key ", None), "bad key");
    assert_eq!(
        error_text("bad key", Some(&serde_json::json!({"code": 1}))),
        "bad key"
    );
    assert_eq!(
        error_text("bad key", Some(&serde_json::json!("bad key"))),
        "bad key"
    );
    assert_eq!(error_text("", Some(&text)), "quota reached");
    // The 500-character cut applies to the whole text.
    let long = serde_json::json!({"details": "z".repeat(600)});
    let detail = failure_detail("D.", Some(&error_text("Internal error", Some(&long))));
    assert!(detail.ends_with('…') && detail.chars().count() == 3 + 500 + 1);
}

/// Cline 3.0.76's device-code login prints these lines on stderr and sends no elicitation.
#[test]
fn sign_in_links_and_device_codes_are_read_from_stderr_lines() {
    assert_eq!(
        stderr_sign_in_url("[acp/auth] https://authkit.cline.bot/device?user_code=HFDJ-KZGB"),
        Some("https://authkit.cline.bot/device?user_code=HFDJ-KZGB".into())
    );
    assert_eq!(
        stderr_sign_in_url("Open (https://example.com/login). then"),
        Some("https://example.com/login".into())
    );
    for ignored in [
        "[acp/auth] Starting OAuth login for cline…",
        "Open http://example.com/device",
        "Open https:// now",
        "Open https://[::1/login",
        "ftp://example.com https:/broken",
    ] {
        assert_eq!(stderr_sign_in_url(ignored), None, "{ignored}");
    }
    assert_eq!(
        stderr_sign_in_url(&format!("https://example.com/{}", "a".repeat(2_100))),
        None
    );
    assert_eq!(
        device_code("[acp/auth] Enter this code in your browser: HFDJ-KZGB"),
        Some("HFDJ-KZGB".into())
    );
    for ignored in [
        "[acp/auth] https://authkit.cline.bot/device?user_code=HFDJ-KZGB",
        "exit code: 1",
        "error code: E-500x",
        "error code: E-500",
        "Error code: ABCD-1234",
        "Enter this code: ABCDEFGH",
        "something else: AB12-CD34",
    ] {
        assert_eq!(device_code(ignored), None, "{ignored}");
    }
}

/// Only while `authenticate` runs, the first link only, the code added once it is seen.
#[test]
fn a_sign_in_run_reports_the_first_link_while_authenticate_runs() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let into = Arc::clone(&seen);
    let run = SignInRun::new(SignInAction::Authenticate {
        method_id: "cline".into(),
    })
    .on_link(move |url, code| {
        into.lock()
            .unwrap()
            .push((url.to_owned(), code.map(str::to_owned)));
    });
    run.stderr_line("Sign in at https://example.com/before");
    run.authenticating(true);
    run.stderr_line("Sign in at https://example.com/first");
    run.stderr_line("Sign in at https://example.com/second");
    run.stderr_line("Enter this code in your browser: AB12-CD34");
    run.authenticating(false);
    run.stderr_line("Sign in at https://example.com/after");
    assert_eq!(
        *seen.lock().unwrap(),
        [
            ("https://example.com/first".to_owned(), None),
            (
                "https://example.com/first".to_owned(),
                Some("AB12-CD34".to_owned())
            ),
        ]
    );
}

/// Final review of c36434a8a6, finding 4: a credentials step lists each name once and is
/// never built for a name the host could not keep or an agent could not get.
#[test]
fn credential_steps_ask_only_for_names_that_can_be_set() {
    let names = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        credential_names(&names(&["MOCK_API_KEY", "_B2", "MOCK_API_KEY"])),
        Ok(names(&["MOCK_API_KEY", "_B2"]))
    );
    for bad in [
        "PATH",
        "Path",
        "CODEX_HOME",
        "CLAUDE_CONFIG_DIR",
        "GOAT2_HOST_TOKEN",
        "GOAT2_PASSKEY_BRIDGE_TOKEN",
        "GOAT2_PASSKEY_BRIDGE_SOCKET",
        "GOAT2_PASSKEY_HELPER",
        "GOAT2_DATA_DIR",
        "GOAT_AGENT",
        "T3CODE_X",
        "CODEX_THREAD_ID",
        "",
        "1KEY",
        "MY-KEY",
        "KEY NAME",
        " KEY",
        "KÉY",
        &"K".repeat(129),
    ] {
        assert_eq!(
            credential_names(&names(&["OK_KEY", bad])),
            Err(UNSETTABLE_NAME.to_owned()),
            "{bad:?}"
        );
    }
    assert!(settable_credential_name(&"K".repeat(128)));
}

#[tokio::test]
async fn ask_code_and_flow_failure_redacts_given_value() {
    let flows = Arc::new(SignInFlows::default());
    let instance_id = ProviderInstanceId::from("inst-code");
    let (tx, mut rx) = mpsc::unbounded_channel();
    let started = flows.start(&instance_id, Vec::new(), tx, |flow| async move {
        let code = flow
            .ask_code(
                "https://accounts.example.test/auth",
                "Paste code",
                "code",
                "Auth code",
            )
            .await?;
        flow.verifying_with("Checking code");
        Err(format!("rejected {code}"))
    });
    let flow_id = started.flow_id.clone().expect("flow id");
    let waiting = rx.recv().await.expect("waiting update");
    assert_eq!(waiting.phase, ProviderAuthPhase::Waiting);
    assert_eq!(
        waiting.authorization_url.as_deref(),
        Some("https://accounts.example.test/auth")
    );
    assert_eq!(waiting.message.as_deref(), Some("Paste code"));
    assert!(matches!(
        waiting.interaction,
        Some(Some(ProviderAuthInteraction::Credentials { ref id, ref fields }))
            if id == &flow_id && fields.len() == 1 && !fields[0].secret && fields[0].name == "code"
    ));

    let verifying = flows
        .respond(
            instance_id.as_str(),
            &flow_id,
            &flow_id,
            ProviderAuthResponse::Credentials {
                values: BTreeMap::from([("code".to_owned(), "sec42".to_owned())]),
            },
        )
        .expect("respond accepted");
    assert_eq!(verifying.phase, ProviderAuthPhase::Verifying);

    let mut final_state = None;
    while let Some(state) = rx.recv().await {
        final_state = Some(state);
    }
    let failed = final_state.expect("failed state");
    assert_eq!(failed.phase, ProviderAuthPhase::Failed);
    assert_eq!(failed.message.as_deref(), Some("rejected <redacted>"));
}

#[tokio::test]
async fn cancel_and_end_abort_running_flow_and_reject_stale_ids() {
    let flows = Arc::new(SignInFlows::default());
    let instance_id = ProviderInstanceId::from("inst-cancel");
    let (tx, mut rx) = mpsc::unbounded_channel();
    let started = flows.start(&instance_id, Vec::new(), tx, |flow| async move {
        let _ = flow.ask_credentials(&["API_KEY".to_owned()]).await;
        Ok(())
    });
    let flow_id = started.flow_id.clone().expect("flow id");
    let _ = rx.recv().await.expect("waiting update");

    assert!(flows.cancel(instance_id.as_str(), "wrong-id").is_err());
    let cancelled = flows
        .cancel(instance_id.as_str(), &flow_id)
        .expect("cancel active flow");
    assert_eq!(cancelled.phase, ProviderAuthPhase::Cancelled);
    assert!(flows.current(instance_id.as_str()).is_none());
    let streamed = rx.recv().await.expect("cancelled update");
    assert_eq!(streamed.phase, ProviderAuthPhase::Cancelled);
    assert!(rx.recv().await.is_none());

    // Starting a new flow and ending it via `end` also cancels cleanly.
    let (tx2, mut rx2) = mpsc::unbounded_channel();
    let _started2 = flows.start(&instance_id, Vec::new(), tx2, |flow| async move {
        let _ = flow.ask_credentials(&["API_KEY".to_owned()]).await;
        Ok(())
    });
    let _ = rx2.recv().await.expect("waiting update 2");
    flows.end(instance_id.as_str());
    let streamed2 = rx2.recv().await.expect("ended update");
    assert_eq!(streamed2.phase, ProviderAuthPhase::Cancelled);
    assert!(rx2.recv().await.is_none());
}
