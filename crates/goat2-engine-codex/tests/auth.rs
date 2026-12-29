//! Codex sign-in through Codex's own login (src/auth.rs), against goat2-fake-codex: v1's
//! provider-auth phases and messages, each flow in the instance's own home.

mod support;

#[cfg(unix)]
#[path = "../../goat2-engine-acp/tests/support/script.rs"]
mod test_script;

use std::time::Duration;

#[cfg(unix)]
use goat2_contracts::ProviderInstanceId;
use goat2_contracts::{
    CredentialOwner, ProviderAuthInteraction, ProviderAuthPhase, ProviderAuthState,
};
use goat2_engine_api::{EngineFactory, ProviderTarget};
use goat2_engine_codex::transcript::Entry;
use goat2_engine_codex::{CodexEngineFactory, CodexEngineOptions};
use serde_json::{Value, json};
use support::fake::{
    basic_handshake, default_target as fake_target, emit, expect, fake_options, rpc, rpc_err,
    synthetic,
};
#[cfg(unix)]
use support::fake::{
    basic_settings, basic_spec, emit_after, expect_wild, is_finished, load, text_input, until_event,
};
use tokio::sync::mpsc;

fn session(rest: Vec<Entry>) -> Vec<Entry> {
    let mut entries = basic_handshake();
    entries.extend(rest);
    entries
}

fn options(entries: Vec<Entry>) -> CodexEngineOptions {
    fake_options(&synthetic("auth", entries))
}

fn default_target() -> ProviderTarget {
    fake_target("codex")
}

async fn drain_phases(
    updates: &mut mpsc::UnboundedReceiver<ProviderAuthState>,
) -> Vec<ProviderAuthPhase> {
    let mut phases = Vec::new();
    while let Some(state) = next(updates).await {
        phases.push(state.phase);
    }
    phases
}

#[cfg(unix)]
fn fallback_options(entries: Vec<Entry>) -> (tempfile::TempDir, CodexEngineOptions) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("first")).unwrap();
    std::fs::create_dir_all(root.join("second")).unwrap();
    test_script::write_script(&root.join("first/codex"), "#!/bin/sh\nexit 0\n");
    std::os::unix::fs::symlink(
        env!("CARGO_BIN_EXE_goat2-fake-codex"),
        root.join("second/codex"),
    )
    .unwrap();
    let mut opts = options(entries);
    opts.program = "codex".into();
    opts.env_set.push((
        "PATH".into(),
        std::env::join_paths([root.join("first"), root.join("second")]).unwrap(),
    ));
    (dir, opts)
}

#[cfg(unix)]
#[tokio::test]
async fn auth_operations_fall_back_when_first_program_closes_before_initialize() {
    use goat2_engine_codex::auth::{AuthFlows, RefreshOutcome};
    let chatgpt = json!({"account": {"type": "chatgpt", "email": "fallback@example.com"}});

    let (_dir, opts) = fallback_options(session(
        rpc(2, "account/read", json!({}), chatgpt.clone()).to_vec(),
    ));
    let methods = CodexEngineFactory::new(opts)
        .auth_methods(&default_target())
        .await
        .unwrap();
    assert_eq!(
        methods[0].account_email.as_deref(),
        Some("fallback@example.com")
    );

    let (_dir, opts) = fallback_options(session(
        rpc(2, "account/logout", json!({}), json!({})).to_vec(),
    ));
    assert_eq!(
        CodexEngineFactory::new(opts)
            .auth_logout(&default_target())
            .await
            .unwrap()
            .phase,
        ProviderAuthPhase::Idle
    );

    let (_dir, opts) = fallback_options(session(
        rpc(
            2,
            "account/read",
            json!({"refreshToken": true}),
            chatgpt.clone(),
        )
        .to_vec(),
    ));
    assert!(matches!(
        AuthFlows::default()
            .refresh_account(&opts, &default_target())
            .await
            .unwrap(),
        RefreshOutcome::Refreshed { .. }
    ));

    let mut entries = session(login_started(
        2,
        "chatgpt",
        json!({"type": "chatgpt", "loginId": "login-1", "authUrl": "https://auth.openai.com/x"}),
    ));
    entries.push(emit(json!({"method": "account/login/completed", "params": {"loginId": "login-1", "success": true, "error": null}})));
    entries.extend(rpc(3, "account/read", json!({}), chatgpt));
    let (_dir, opts) = fallback_options(entries);
    let (tx, mut updates) = mpsc::unbounded_channel();
    let factory = CodexEngineFactory::new(opts);
    factory
        .auth_start(&default_target(), None, tx)
        .await
        .unwrap();
    assert_eq!(
        drain_phases(&mut updates).await,
        [
            ProviderAuthPhase::Waiting,
            ProviderAuthPhase::Verifying,
            ProviderAuthPhase::Succeeded
        ]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn auth_does_not_retry_after_initialize_rejection_or_success() {
    for response in [
        r#"{"id":1,"error":{"code":-32000,"message":"refused"}}"#,
        r#"{"id":1,"result":{}}"#,
    ] {
        let (dir, opts) = fallback_options(Vec::new());
        let root = dir.path();
        test_script::write_script(
            &root.join("first/codex"),
            &format!("#!/bin/sh\nread line\nprintf '%s\\n' '{response}'\n"),
        );
        std::fs::remove_file(root.join("second/codex")).unwrap();
        test_script::write_script(
            &root.join("second/codex"),
            &format!(
                "#!/bin/sh\nprintf started > '{}'\n",
                root.join("retry").display()
            ),
        );
        let methods = CodexEngineFactory::new(opts)
            .auth_methods(&default_target())
            .await
            .unwrap();
        assert!(methods[0].account_email.is_none());
        assert!(!root.join("retry").exists());
    }
}

async fn next(
    updates: &mut mpsc::UnboundedReceiver<ProviderAuthState>,
) -> Option<ProviderAuthState> {
    tokio::time::timeout(Duration::from_secs(10), updates.recv())
        .await
        .expect("an auth update in time")
}

fn login_started(id: u64, kind: &str, answer: Value) -> Vec<Entry> {
    rpc(id, "account/login/start", json!({"type": kind}), answer).to_vec()
}

#[tokio::test]
async fn a_chatgpt_sign_in_runs_through_codex_login_with_v1_phases() {
    let url = "https://auth.openai.com/oauth/authorize?client_id=codex&state=s1";
    let mut entries = session(login_started(
        2,
        "chatgpt",
        json!({"type": "chatgpt", "loginId": "login-1", "authUrl": url}),
    ));
    entries.push(emit(json!({"method": "account/login/completed", "params": {"loginId": "login-1", "success": true, "error": null}})));
    entries.extend(rpc(3, "account/read", json!({}), json!({"account": {"type": "chatgpt", "email": "person@example.com", "planType": "pro"}, "requiresOpenaiAuth": true})));
    let f = CodexEngineFactory::new(options(entries));
    assert!(f.setup().can_authenticate);
    let (tx, mut updates) = mpsc::unbounded_channel();
    let started = f
        .auth_start(&default_target(), Some("chatgpt".into()), tx)
        .await
        .unwrap();
    assert_eq!(
        (
            started.phase,
            started.message.as_deref(),
            started.credential_owner
        ),
        (
            ProviderAuthPhase::Starting,
            Some("Starting sign-in."),
            Some(CredentialOwner::Provider)
        )
    );
    let flow = started.flow_id.clone().unwrap();
    assert!(started.expires_at.is_some());

    let waiting = next(&mut updates).await.unwrap();
    assert_eq!(
        (
            waiting.phase,
            waiting.flow_id.as_deref(),
            waiting.authorization_url.as_deref(),
            waiting.message.as_deref()
        ),
        (
            ProviderAuthPhase::Waiting,
            Some(flow.as_str()),
            Some(url),
            Some("Complete sign-in to continue.")
        )
    );
    assert!(
        matches!(waiting.interaction, Some(Some(ProviderAuthInteraction::Browser { ref id, url: ref u, requires_consent: false, accepts_callback: None })) if *id == flow && u == url)
    );
    let verifying = next(&mut updates).await.unwrap();
    assert_eq!(
        (verifying.phase, verifying.authorization_url),
        (ProviderAuthPhase::Verifying, None)
    );
    let done = next(&mut updates).await.unwrap();
    assert_eq!(
        (done.phase, done.message.as_deref(), done.authorization_url),
        (
            ProviderAuthPhase::Succeeded,
            Some("Sign-in complete."),
            None
        )
    );
    assert!(next(&mut updates).await.is_none());
}

#[tokio::test]
async fn a_device_code_sign_in_shows_the_code_and_reports_a_failed_login() {
    let mut entries = session(login_started(
        2,
        "chatgptDeviceCode",
        json!({"type": "chatgptDeviceCode", "loginId": "login-2", "verificationUrl": "https://auth.openai.com/codex/device", "userCode": "ABCD-1234"}),
    ));
    entries.push(emit(json!({"method": "account/login/completed", "params": {"loginId": "login-2", "success": false, "error": "denied"}})));
    let f = CodexEngineFactory::new(options(entries));
    let (tx, mut updates) = mpsc::unbounded_channel();
    f.auth_start(&default_target(), Some("chatgpt-device-code".into()), tx)
        .await
        .unwrap();
    let waiting = next(&mut updates).await.unwrap();
    assert!(
        matches!(waiting.interaction, Some(Some(ProviderAuthInteraction::DeviceCode { ref url, ref user_code, .. })) if url == "https://auth.openai.com/codex/device" && user_code == "ABCD-1234")
    );
    let done = next(&mut updates).await.unwrap();
    assert_eq!(
        (done.phase, done.message.as_deref()),
        (
            ProviderAuthPhase::Failed,
            Some("ChatGPT sign-in could not be completed. Start again.")
        )
    );
    assert!(next(&mut updates).await.is_none());
}

#[tokio::test]
async fn cancel_ends_the_flow_and_its_codex_login() {
    let entries = session(login_started(
        2,
        "chatgpt",
        json!({"type": "chatgpt", "loginId": "login-3", "authUrl": "https://auth.openai.com/x"}),
    ));
    let f = CodexEngineFactory::new(options(entries));
    let target = default_target();
    let (tx, mut updates) = mpsc::unbounded_channel();
    let flow = f
        .auth_start(&target, None, tx)
        .await
        .unwrap()
        .flow_id
        .unwrap();
    assert_eq!(
        next(&mut updates).await.unwrap().phase,
        ProviderAuthPhase::Waiting
    );
    assert!(f.auth_cancel(&target, "not-this-flow").await.is_err());
    let (tx2, _u2) = mpsc::unbounded_channel();
    assert!(f.auth_start(&target, None, tx2).await.is_err());
    let cancelled = f.auth_cancel(&target, &flow).await.unwrap();
    assert_eq!(
        (cancelled.phase, cancelled.message.as_deref()),
        (ProviderAuthPhase::Cancelled, Some("Sign-in cancelled."))
    );
    assert_eq!(
        drain_phases(&mut updates).await,
        [ProviderAuthPhase::Cancelled]
    );
}

#[tokio::test]
async fn an_unknown_method_or_an_unusable_login_answer_fails() {
    let f = CodexEngineFactory::new(options(session(Vec::new())));
    let (tx, _updates) = mpsc::unbounded_channel();
    let state = f
        .auth_start(&default_target(), Some("apiKey".into()), tx)
        .await
        .unwrap();
    assert_eq!(
        (state.phase, state.message.as_deref()),
        (
            ProviderAuthPhase::Failed,
            Some("The provider did not advertise this sign-in method.")
        )
    );
    for bad in [
        "javascript:alert(1)",
        "https://",
        "https:// auth.openai.com/x",
        "https://[::::]/",
    ] {
        let entries = session(login_started(
            2,
            "chatgpt",
            json!({"type": "chatgpt", "loginId": "login-4", "authUrl": bad}),
        ));
        let (tx, mut updates) = mpsc::unbounded_channel();
        let factory = CodexEngineFactory::new(options(entries));
        factory
            .auth_start(&default_target(), None, tx)
            .await
            .unwrap();
        let done = next(&mut updates).await.unwrap();
        assert_eq!(
            (done.phase, done.authorization_url),
            (ProviderAuthPhase::Failed, None),
            "{bad}"
        );
    }
}

#[tokio::test]
async fn logout_signs_the_instance_out_and_methods_name_the_account() {
    let state = CodexEngineFactory::new(options(session(
        rpc(2, "account/logout", json!({}), json!({})).to_vec(),
    )))
    .auth_logout(&default_target())
    .await
    .unwrap();
    assert_eq!(
        (state.phase, state.message.as_deref()),
        (ProviderAuthPhase::Idle, Some("Signed out."))
    );

    let entries = session(rpc(2, "account/read", json!({}), json!({"account": {"type": "chatgpt", "email": "person@example.com", "planType": "pro"}, "requiresOpenaiAuth": true})).to_vec());
    let methods = CodexEngineFactory::new(options(entries))
        .auth_methods(&default_target())
        .await
        .unwrap();
    assert_eq!(methods.len(), 3);
    assert_eq!(
        (
            methods[0].id.as_str(),
            methods[0].name.as_str(),
            methods[0].account_email.as_deref(),
            methods[0].description.as_deref()
        ),
        (
            "chatgpt",
            "Sign in with ChatGPT",
            Some("person@example.com"),
            Some("Reconnect person@example.com.")
        )
    );
    assert_eq!(
        (
            methods[1].id.as_str(),
            methods[2].id.as_str(),
            methods[2].name.as_str()
        ),
        ("chatgpt-device-code", "api-key", "OpenAI API key")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn an_instance_signs_in_inside_its_own_home() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::create_dir_all(root.join("shared")).unwrap();
    std::fs::create_dir_all(root.join("instance")).unwrap();
    let record = root.join("record");
    let wrapper = root.join("codex");
    test_script::write_script(
        &wrapper,
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$CODEX_HOME\" > '{}'\nexec '{}' \"$@\"\n",
            record.display(),
            env!("CARGO_BIN_EXE_goat2-fake-codex")
        ),
    );
    let mut o = options(session(
        rpc(2, "account/logout", json!({}), json!({})).to_vec(),
    ));
    o.program = wrapper;
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("codex_2"),
        home: Some(root.join("instance")),
        shared_home: Some(root.join("shared")),
        ..default_target()
    };
    let state = CodexEngineFactory::new(o)
        .auth_logout(&target)
        .await
        .unwrap();
    assert_eq!(
        (state.phase, state.instance_id),
        (ProviderAuthPhase::Idle, ProviderInstanceId::new("codex_2"))
    );
    assert_eq!(
        std::fs::read_to_string(&record).unwrap().trim_end(),
        root.join("instance").display().to_string()
    );
}

// ---- review r1: races (cancel, logout, factory drop, expiry) ----

/// A wrapper that gives each Codex process its own transcript (t0.json, t1.json, ...) and
/// records its pid, so a test can see which process ran and whether it has ended.
#[cfg(unix)]
struct Multi {
    dir: std::path::PathBuf,
}

#[cfg(unix)]
impl Multi {
    fn new(name: &str, transcripts: Vec<Vec<Entry>>) -> (Self, CodexEngineOptions) {
        let dir = std::env::temp_dir().join(format!("goat2-auth-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (n, entries) in transcripts.into_iter().enumerate() {
            std::fs::write(
                dir.join(format!("t{n}.json")),
                serde_json::to_string(&synthetic("auth", entries)).unwrap(),
            )
            .unwrap();
        }
        let wrapper = dir.join("codex");
        test_script::write_script(
            &wrapper,
            &format!(
                "#!/bin/sh\nd='{}'\nn=$(cat \"$d/count\" 2>/dev/null || echo 0)\necho $((n+1)) > \"$d/count\"\necho $$ > \"$d/pid$n\"\nGOAT2_FAKE_CODEX_TRANSCRIPT=\"$d/t$n.json\" GOAT2_FAKE_CODEX_REALTIME=1 exec '{}' \"$@\"\n",
                dir.display(),
                env!("CARGO_BIN_EXE_goat2-fake-codex")
            ),
        );
        let options = CodexEngineOptions {
            program: wrapper,
            kill_grace: Duration::from_millis(500),
            client_version: "0.0.0".into(),
            ..CodexEngineOptions::default()
        };
        (Self { dir }, options)
    }

    /// Waits until the n-th Codex process has started (bounded generously: starting a process
    /// can take seconds on a loaded machine).
    async fn started(&self, n: usize) {
        let until = tokio::time::Instant::now() + Duration::from_secs(60);
        while tokio::time::Instant::now() < until {
            if let Ok(pid) = std::fs::read_to_string(self.dir.join(format!("pid{n}")))
                && !pid.trim().is_empty()
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("Codex process {n} never started within 60 s");
    }

    /// Whether the n-th Codex process still exists (a process that never wrote its pid, because
    /// its group was ended first, does not).
    fn alive(&self, n: usize) -> bool {
        let Ok(pid) = std::fs::read_to_string(self.dir.join(format!("pid{n}"))) else {
            return false;
        };
        let Ok(pid) = pid.trim().parse::<i32>() else {
            return false;
        };
        // SAFETY: signal 0 only checks the process exists.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    /// Waits until the n-th Codex process is gone; false if it is still there after 60 s.
    async fn ended(&self, n: usize) -> bool {
        let until = tokio::time::Instant::now() + Duration::from_secs(60);
        while tokio::time::Instant::now() < until {
            if !self.alive(n) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        false
    }
}

#[cfg(unix)]
impl Drop for Multi {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A login that would complete 400 ms after it starts (then be confirmed), if nothing stopped it.
#[cfg(unix)]
fn completing_login(login: &str) -> Vec<Entry> {
    let mut entries = session(login_started(
        2,
        "chatgpt",
        json!({"type": "chatgpt", "loginId": login, "authUrl": "https://auth.openai.com/x"}),
    ));
    entries.push(Entry::EmitInbound {
        label: None,
        frame: json!({"method": "account/login/completed",
            "params": {"loginId": login, "success": true, "error": null}}),
        after_ms: Some(400),
    });
    entries.push(expect(
        json!({"id": 3, "method": "account/read", "params": {}}),
    ));
    entries.push(emit(
        json!({"id": 3, "result": {"account": {"type": "apiKey"}, "requiresOpenaiAuth": true}}),
    ));
    entries
}

/// Review r1 P1: after cancel answers, the flow sends nothing (not even a late Waiting or
/// Verifying), its stream is closed and its Codex has ended.
#[cfg(unix)]
#[tokio::test]
async fn after_cancel_nothing_more_is_sent_and_codex_has_ended() {
    let (multi, options) = Multi::new("cancel-race", vec![completing_login("l1")]);
    let f = CodexEngineFactory::new(options);
    let target = default_target();
    let (tx, mut updates) = mpsc::unbounded_channel();
    let flow = f
        .auth_start(&target, None, tx)
        .await
        .unwrap()
        .flow_id
        .unwrap();
    assert_eq!(
        next(&mut updates).await.unwrap().phase,
        ProviderAuthPhase::Waiting
    );
    let cancelled = f.auth_cancel(&target, &flow).await.unwrap();
    assert_eq!(cancelled.phase, ProviderAuthPhase::Cancelled);
    assert!(
        !multi.alive(0),
        "the flow's Codex ended before cancel answered"
    );
    // The login would have completed at 400 ms: only the terminal phase arrives.
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(
        updates.try_recv().unwrap().phase,
        ProviderAuthPhase::Cancelled
    );
    assert!(next(&mut updates).await.is_none());
}

/// Review r1 P1: logout during a flow ends it first (its stream gets exactly one terminal
/// state, Cancelled, and closes; its Codex has ended), then signs out in a new Codex.
#[cfg(unix)]
#[tokio::test]
async fn logout_during_a_flow_ends_it_with_one_terminal_state_first() {
    let logout = session(vec![
        expect(json!({"id": 2, "method": "account/logout", "params": {}})),
        emit(json!({"id": 2, "result": {}})),
    ]);
    let (multi, options) = Multi::new("logout-race", vec![completing_login("l2"), logout]);
    let f = CodexEngineFactory::new(options);
    let target = default_target();
    let (tx, mut updates) = mpsc::unbounded_channel();
    f.auth_start(&target, None, tx).await.unwrap();
    assert_eq!(
        next(&mut updates).await.unwrap().phase,
        ProviderAuthPhase::Waiting
    );
    let out = f.auth_logout(&target).await.unwrap();
    assert_eq!(out.phase, ProviderAuthPhase::Idle);
    assert_eq!(out.message.as_deref(), Some("Signed out."));
    assert!(
        !multi.alive(0),
        "the old login's Codex ended before logout ran"
    );
    let last = next(&mut updates).await.unwrap();
    assert_eq!(last.phase, ProviderAuthPhase::Cancelled);
    assert!(next(&mut updates).await.is_none());
    // A new flow starts cleanly after it.
    let (tx, _u) = mpsc::unbounded_channel();
    assert!(f.auth_start(&target, Some("nope".into()), tx).await.is_ok());
}

/// Review r1 P1: dropping the factory ends a waiting flow's Codex.
#[cfg(unix)]
#[tokio::test]
async fn dropping_the_factory_ends_a_waiting_flow() {
    let (multi, options) = Multi::new("drop", vec![completing_login("l3")]);
    let f = CodexEngineFactory::new(options);
    let (tx, mut updates) = mpsc::unbounded_channel();
    f.auth_start(&default_target(), None, tx).await.unwrap();
    assert_eq!(
        next(&mut updates).await.unwrap().phase,
        ProviderAuthPhase::Waiting
    );
    assert!(multi.alive(0));
    drop(f);
    assert!(
        multi.ended(0).await,
        "the flow's Codex ended with the factory"
    );
    assert!(next(&mut updates).await.is_none());
}

/// Review r1 P1: one deadline, set at start, bounds the whole flow: a login confirmed after it
/// is not a success, and the expiry is reported at the deadline.
#[cfg(unix)]
#[tokio::test]
async fn the_deadline_bounds_the_whole_flow_including_verification() {
    let mut entries = session(login_started(
        2,
        "chatgpt",
        json!({"type": "chatgpt", "loginId": "l4", "authUrl": "https://auth.openai.com/x"}),
    ));
    entries.push(emit(json!({"method": "account/login/completed",
        "params": {"loginId": "l4", "success": true, "error": null}})));
    entries.push(expect(
        json!({"id": 3, "method": "account/read", "params": {}}),
    ));
    // Confirmed only after the deadline.
    entries.push(Entry::EmitInbound {
        label: None,
        frame: json!({"id": 3, "result": {"account": {"type": "apiKey"}, "requiresOpenaiAuth": true}}),
        after_ms: Some(2_000),
    });
    let (multi, mut options) = Multi::new("deadline", vec![entries]);
    options.auth_timeout = Duration::from_millis(1_000);
    let f = CodexEngineFactory::new(options);
    let (tx, mut updates) = mpsc::unbounded_channel();
    let started_at = std::time::Instant::now();
    f.auth_start(&default_target(), None, tx).await.unwrap();
    let mut last = None;
    while let Some(state) = next(&mut updates).await {
        last = Some(state);
    }
    let last = last.unwrap();
    assert_eq!(last.phase, ProviderAuthPhase::Failed);
    assert_eq!(
        last.message.as_deref(),
        Some("Sign-in expired. Start again.")
    );
    assert!(
        started_at.elapsed() < Duration::from_millis(1_800),
        "{:?}",
        started_at.elapsed()
    );
    assert!(multi.ended(0).await);
}

/// Review r2 P1: a reader that falls behind still ends on the terminal phase: an update queued
/// before cancel is followed by Cancelled on the stream.
#[cfg(unix)]
#[tokio::test]
async fn a_late_reader_sees_cancelled_after_anything_queued() {
    let (_multi, options) = Multi::new("late-reader", vec![completing_login("l5")]);
    let f = CodexEngineFactory::new(options);
    let target = default_target();
    let (tx, mut updates) = mpsc::unbounded_channel();
    let flow = f
        .auth_start(&target, None, tx)
        .await
        .unwrap()
        .flow_id
        .unwrap();
    // Waiting is queued but not read yet. The flow publishes it once its Codex has started and
    // answered login/start, which can take seconds on a loaded machine: wait for that milestone
    // itself, bounded generously (lane G saw a 4 s bound run out under load).
    let queued = tokio::time::timeout(Duration::from_secs(60), async {
        while updates.is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(queued.is_ok(), "Waiting was never queued within 60 s");
    assert_eq!(updates.len(), 1, "only Waiting is queued");
    f.auth_cancel(&target, &flow).await.unwrap();
    let mut seen = Vec::new();
    while let Some(state) = next(&mut updates).await {
        seen.push(state.phase);
    }
    assert_eq!(
        seen,
        [ProviderAuthPhase::Waiting, ProviderAuthPhase::Cancelled]
    );
}

/// A transcript whose initialize answer comes after `ms` (Codex stalled while starting).
#[cfg(unix)]
fn stalled_initialize(ms: u64) -> Vec<Entry> {
    let mut entries = load("codex-0.167.0/basic.json").entries[..3].to_vec();
    if let Entry::EmitInbound { after_ms, .. } = &mut entries[1] {
        *after_ms = Some(ms);
    }
    entries
}

/// Review r2 P1: cancel while Codex is still initializing: the process the flow started has
/// exited (not just been signalled) when cancel answers.
#[cfg(unix)]
#[tokio::test]
async fn cancel_while_codex_initializes_waits_for_its_exit() {
    let (multi, options) = Multi::new("init-cancel", vec![stalled_initialize(5_000)]);
    let f = CodexEngineFactory::new(options);
    let target = default_target();
    let (tx, mut updates) = mpsc::unbounded_channel();
    let flow = f
        .auth_start(&target, None, tx)
        .await
        .unwrap()
        .flow_id
        .unwrap();
    multi.started(0).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(multi.alive(0), "Codex is up and initializing");
    f.auth_cancel(&target, &flow).await.unwrap();
    assert!(
        !multi.alive(0),
        "the flow's Codex exited before cancel answered"
    );
    assert_eq!(
        next(&mut updates).await.unwrap().phase,
        ProviderAuthPhase::Cancelled
    );
    assert!(next(&mut updates).await.is_none());
}

/// Review r2 P1: the deadline passing while Codex initializes ends the process before the
/// expiry is reported.
#[cfg(unix)]
#[tokio::test]
async fn expiry_while_codex_initializes_ends_it_before_reporting() {
    // Keep the flow's clock still until the stand-in has started; the runtime remains runnable
    // while we poll so Tokio cannot automatically advance the paused clock.
    tokio::time::pause();
    let (multi, mut options) = Multi::new("init-expiry", vec![stalled_initialize(10_000)]);
    options.auth_timeout = Duration::from_millis(1_500);
    let f = CodexEngineFactory::new(options);
    let (tx, mut updates) = mpsc::unbounded_channel();
    f.auth_start(&default_target(), None, tx).await.unwrap();
    let ready_by = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(pid) = std::fs::read_to_string(multi.dir.join("pid0"))
            && pid.ends_with('\n')
            && pid.trim().parse::<i32>().is_ok_and(|pid| pid > 0)
        {
            break;
        }
        assert!(std::time::Instant::now() < ready_by, "Codex never started");
        tokio::task::yield_now().await;
    }
    assert!(multi.alive(0), "Codex is running before expiry");
    tokio::time::resume();
    let end = next(&mut updates).await.unwrap();
    assert!(
        !multi.alive(0),
        "Codex exited before the expiry was reported"
    );
    assert_eq!(end.phase, ProviderAuthPhase::Failed);
    assert_eq!(
        end.message.as_deref(),
        Some("Sign-in expired. Start again.")
    );
    assert!(next(&mut updates).await.is_none());
}

#[tokio::test]
async fn an_api_key_is_handed_to_codex_and_never_shown() {
    use goat2_contracts::{ProviderAuthBrowserAction, ProviderAuthResponse};
    let key = "sk-test-0123456789abcdef";
    let mut entries = session(
        rpc(
            2,
            "account/login/start",
            json!({"type": "apiKey", "apiKey": key}),
            json!({"type": "apiKey"}),
        )
        .to_vec(),
    );
    entries.extend(rpc(
        3,
        "account/read",
        json!({}),
        json!({"account": {"type": "apiKey"}, "requiresOpenaiAuth": true}),
    ));
    let f = CodexEngineFactory::new(options(entries));
    let target = default_target();
    let (tx, mut updates) = mpsc::unbounded_channel();
    let flow = f
        .auth_start(&target, Some("api-key".into()), tx)
        .await
        .unwrap()
        .flow_id
        .unwrap();
    let waiting = next(&mut updates).await.unwrap();
    assert!(
        matches!(&waiting.interaction, Some(Some(ProviderAuthInteraction::Credentials { id, fields })) if *id == flow && fields.len() == 1 && fields[0].name == "apiKey" && fields[0].secret)
    );
    let values = |k: &str| ProviderAuthResponse::Credentials {
        values: [("apiKey".to_string(), k.to_string())].into(),
    };
    assert!(matches!(
        f.auth_respond(
            &target,
            &flow,
            &flow,
            ProviderAuthResponse::Browser {
                action: ProviderAuthBrowserAction::Accept
            }
        )
        .await,
        Err(goat2_engine_api::EngineError::Unsupported(_))
    ));
    assert!(
        f.auth_respond(&target, &flow, "other", values(key))
            .await
            .is_err()
    );
    assert!(
        f.auth_respond(&target, &flow, &flow, values("  "))
            .await
            .is_err()
    );
    assert!(
        f.auth_respond(&target, "old-flow", &flow, values(key))
            .await
            .is_err()
    );
    let verifying = f
        .auth_respond(&target, &flow, &flow, values(&format!("  {key}  ")))
        .await
        .unwrap();
    assert_eq!(verifying.phase, ProviderAuthPhase::Verifying);
    assert!(
        f.auth_respond(&target, &flow, &flow, values(key))
            .await
            .is_err()
    );
    let mut seen = vec![waiting];
    while let Some(state) = next(&mut updates).await {
        seen.push(state);
    }
    assert_eq!(
        (
            seen.last().unwrap().phase.clone(),
            seen.last().unwrap().message.as_deref()
        ),
        (
            ProviderAuthPhase::Succeeded,
            Some("Codex saved this API key. It is checked the first time Codex uses it.")
        )
    );
    let shown = serde_json::to_string(&seen).unwrap() + &serde_json::to_string(&verifying).unwrap();
    assert!(!shown.contains(key), "the key never appears in a state");
}

#[cfg(unix)]
fn probe_api_key_ready() -> Vec<Entry> {
    let mut e = session(Vec::new());
    if let Entry::EmitInbound { frame, .. } = &mut e[1] {
        frame["result"]["userAgent"] = json!("goat2/0.167.0 (Mac OS 26.1.0; arm64) vscode/0.0.0");
    }
    e.push(expect_wild(json!({"id": 90, "method": "config/read", "params": {"cwd": "<cwd>", "includeLayers": false}}), &["/params/cwd"]));
    e.push(emit(
        json!({"id": 90, "result": {"config": {}, "origins": {}}}),
    ));
    e.extend(rpc(
        2,
        "account/read",
        json!({}),
        json!({"account": {"type": "apiKey"}, "requiresOpenaiAuth": true}),
    ));
    e.extend(rpc(
        3,
        "config/read",
        json!({"includeLayers": false}),
        json!({"config": {}, "origins": {}}),
    ));
    e.extend(rpc(4, "model/list", json!({}), json!({"nextCursor": null, "data": [{
        "id": "gpt-6-luna", "model": "gpt-6-luna", "displayName": "gpt-6-luna", "description": "",
        "hidden": false, "isDefault": true, "defaultReasoningEffort": "low",
        "supportedReasoningEfforts": [{"reasoningEffort": "low", "description": ""}]
    }]})));
    e
}

#[cfg(unix)]
const ECHOED_KEY: &str = "sk-test-echoed-secret-9999";

#[cfg(unix)]
fn session_with_refused_key(delay_ms: Option<u64>) -> Vec<Entry> {
    session_with_failed_turn(
        json!({"message": format!("unexpected status 401 Unauthorized: Incorrect API key provided: {ECHOED_KEY}"), "codexErrorInfo": "unauthorized", "additionalDetails": null}),
        delay_ms,
    )
}

#[cfg(unix)]
fn session_with_failed_turn(error: Value, delay_ms: Option<u64>) -> Vec<Entry> {
    let t = load("codex-0.167.0/basic.json");
    let mut entries: Vec<Entry> = t.entries[..12].to_vec();
    let Entry::EmitInbound {
        frame: mut done, ..
    } = t.entries[22].clone()
    else {
        panic!("entry 22")
    };
    done["params"]["turn"]["status"] = json!("failed");
    done["params"]["turn"]["error"] = error;
    entries.push(match delay_ms {
        Some(ms) => emit_after(done, ms),
        None => emit(done),
    });
    entries
}

#[cfg(unix)]
fn api_key_saved(key: &str) -> Vec<Entry> {
    let mut e = session(
        rpc(
            2,
            "account/login/start",
            json!({"type": "apiKey", "apiKey": key}),
            json!({"type": "apiKey"}),
        )
        .to_vec(),
    );
    e.extend(rpc(
        3,
        "account/read",
        json!({}),
        json!({"account": {"type": "apiKey"}, "requiresOpenaiAuth": true}),
    ));
    e
}

#[cfg(unix)]
async fn start_turn_on(f: &CodexEngineFactory) -> goat2_engine_api::EngineHandle {
    use goat2_contracts::RuntimeMode;
    use goat2_engine_api::TurnStartResult;
    let h = f
        .start(basic_spec(RuntimeMode::ApprovalRequired, None))
        .await
        .expect("session");
    let started = h
        .session
        .start_turn(
            text_input("goat-input-1", "Reply with exactly: GOAT2-OK"),
            &basic_settings(RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    h
}

#[cfg(unix)]
async fn until_finished(
    h: &mut goat2_engine_api::EngineHandle,
) -> Vec<goat2_engine_api::EngineEvent> {
    until_event(h, is_finished).await
}

#[cfg(unix)]
#[tokio::test]
async fn a_refused_key_on_a_turn_shows_on_the_provider_until_sign_out() {
    use goat2_contracts::{ServerProviderAuthStatus, ServerProviderState};
    use goat2_engine_api::{EngineEvent, TurnOutcome};
    let logout = session(rpc(2, "account/logout", json!({}), json!({})).to_vec());
    let (_multi, options) = Multi::new(
        "refused-key",
        vec![
            session_with_refused_key(None),
            probe_api_key_ready(),
            logout,
            probe_api_key_ready(),
        ],
    );
    let f = CodexEngineFactory::new(options);
    let mut h = start_turn_on(&f).await;
    let seen = until_finished(&mut h).await;
    assert!(seen.iter().any(|e| matches!(e, EngineEvent::AuthRequired { key: None, url: None, turn_id: Some(_), message } if message.contains("Enter a new key"))));
    assert!(
        matches!(seen.last(), Some(EngineEvent::TurnFinished { outcome: TurnOutcome::Failed { reason }, .. }) if reason == "Codex rejected this provider's credentials (unauthorized).")
    );
    assert!(!format!("{seen:?}").contains(ECHOED_KEY));
    h.session.shutdown().await;

    let target = default_target();
    let p = f.probe_instance(&target).await.unwrap();
    assert_eq!(
        (
            p.status,
            p.auth.status,
            p.auth.label.as_deref(),
            p.message.as_deref()
        ),
        (
            ServerProviderState::Error,
            ServerProviderAuthStatus::Unauthenticated,
            Some("Key rejected"),
            Some("Codex rejected this API key. Enter a new key.")
        )
    );
    assert_eq!(
        f.auth_logout(&target).await.unwrap().phase,
        ProviderAuthPhase::Idle
    );
    let p = f.probe_instance(&target).await.unwrap();
    assert_eq!(
        (p.status, p.auth.status),
        (
            ServerProviderState::Ready,
            ServerProviderAuthStatus::Authenticated
        )
    );
}

#[cfg(unix)]
#[tokio::test]
async fn an_ended_sign_in_asks_for_a_new_one_and_a_quoted_code_does_not() {
    use goat2_engine_api::{EngineEvent, TurnOutcome};
    let failed = |m: &str, info: Value, details: Value| json!({"message": m, "codexErrorInfo": info, "additionalDetails": details});
    let cases = [
        (
            true,
            failed("refresh_token_reused", json!("other"), Value::Null),
        ),
        (
            true,
            failed(
                "Failed to refresh token",
                json!("other"),
                json!("{\"error\":{\"code\":\"refresh_token_reused\"}}"),
            ),
        ),
        (
            true,
            failed("token refresh: invalid_grant", Value::Null, Value::Null),
        ),
        (
            true,
            failed(
                "sign-in ended",
                json!({"other": {"code": "invalid_grant"}}),
                Value::Null,
            ),
        ),
        (
            false,
            failed(
                "the log says invalid_grant",
                json!("sandboxError"),
                Value::Null,
            ),
        ),
        (
            false,
            failed(
                "MCP server linear failed to start: invalid_grant",
                json!("other"),
                Value::Null,
            ),
        ),
        (false, failed("stream closed", json!("other"), Value::Null)),
    ];
    for (index, (asks, error)) in cases.into_iter().enumerate() {
        let (_multi, options) = Multi::new(
            &format!("ended-sign-in-{index}"),
            vec![session_with_failed_turn(error.clone(), None)],
        );
        let f = CodexEngineFactory::new(options);
        let mut h = start_turn_on(&f).await;
        let seen = until_finished(&mut h).await;
        assert_eq!(
            seen.iter().any(|e| matches!(
                e,
                EngineEvent::AuthRequired {
                    turn_id: Some(_),
                    ..
                }
            )),
            asks,
            "{error}"
        );
        let Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Failed { reason },
            ..
        }) = seen.last()
        else {
            panic!("{seen:#?}")
        };
        assert_eq!(
            reason != error["message"].as_str().unwrap(),
            asks,
            "{reason}"
        );
        h.session.shutdown().await;
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_refusal_from_before_a_new_key_is_saved_is_ignored() {
    use goat2_contracts::{ProviderAuthResponse, ServerProviderState};
    use goat2_engine_api::{EngineEvent, TurnOutcome};
    let key = "sk-test-0123456789abcdef";
    let (_multi, options) = Multi::new(
        "stale-refusal",
        vec![
            session_with_refused_key(Some(2500)),
            api_key_saved(key),
            probe_api_key_ready(),
        ],
    );
    let f = CodexEngineFactory::new(options);
    let mut h = start_turn_on(&f).await;
    let target = default_target();
    let (tx, mut updates) = mpsc::unbounded_channel();
    let flow = f
        .auth_start(&target, Some("api-key".into()), tx)
        .await
        .unwrap()
        .flow_id
        .unwrap();
    assert_eq!(
        next(&mut updates).await.unwrap().phase,
        ProviderAuthPhase::Waiting
    );
    f.auth_respond(
        &target,
        &flow,
        &flow,
        ProviderAuthResponse::Credentials {
            values: [("apiKey".to_string(), key.to_string())].into(),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        drain_phases(&mut updates).await.last(),
        Some(&ProviderAuthPhase::Succeeded)
    );
    let seen = until_finished(&mut h).await;
    assert!(matches!(
        seen.last(),
        Some(EngineEvent::TurnFinished {
            outcome: TurnOutcome::Failed { .. },
            ..
        })
    ));
    assert!(
        !seen
            .iter()
            .any(|e| matches!(e, EngineEvent::AuthRequired { .. }))
    );
    h.session.shutdown().await;
    assert_eq!(
        f.probe_instance(&target).await.unwrap().status,
        ServerProviderState::Ready
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_turn_during_a_key_change_counts_for_nothing_and_one_after_it_does() {
    use goat2_contracts::{ProviderAuthResponse, ServerProviderState};
    use goat2_engine_api::EngineEvent;
    let key = "sk-test-0123456789abcdef";
    let mut slow_confirm = session(
        rpc(
            2,
            "account/login/start",
            json!({"type": "apiKey", "apiKey": key}),
            json!({"type": "apiKey"}),
        )
        .to_vec(),
    );
    slow_confirm.push(expect(
        json!({"id": 3, "method": "account/read", "params": {}}),
    ));
    slow_confirm.push(emit_after(
        json!({"id": 3, "result": {"account": {"type": "apiKey"}, "requiresOpenaiAuth": true}}),
        2500,
    ));
    let (multi, options) = Multi::new(
        "key-change-window",
        vec![
            slow_confirm,
            session_with_refused_key(None),
            probe_api_key_ready(),
            session_with_refused_key(None),
            probe_api_key_ready(),
        ],
    );
    let f = CodexEngineFactory::new(options);
    let target = default_target();
    let (tx, mut updates) = mpsc::unbounded_channel();
    let flow = f
        .auth_start(&target, Some("api-key".into()), tx)
        .await
        .unwrap()
        .flow_id
        .unwrap();
    assert_eq!(
        next(&mut updates).await.unwrap().phase,
        ProviderAuthPhase::Waiting
    );
    f.auth_respond(
        &target,
        &flow,
        &flow,
        ProviderAuthResponse::Credentials {
            values: [("apiKey".to_string(), key.to_string())].into(),
        },
    )
    .await
    .unwrap();
    multi.started(0).await;
    let mut h = start_turn_on(&f).await;
    let seen = until_finished(&mut h).await;
    assert!(
        !seen
            .iter()
            .any(|e| matches!(e, EngineEvent::AuthRequired { .. }))
    );
    h.session.shutdown().await;
    assert_eq!(
        drain_phases(&mut updates).await.last(),
        Some(&ProviderAuthPhase::Succeeded)
    );
    assert_eq!(
        f.probe_instance(&target).await.unwrap().status,
        ServerProviderState::Ready
    );

    let mut h = start_turn_on(&f).await;
    let seen = until_finished(&mut h).await;
    assert!(
        seen.iter()
            .any(|e| matches!(e, EngineEvent::AuthRequired { .. }))
    );
    h.session.shutdown().await;
    let p = f.probe_instance(&target).await.unwrap();
    assert_eq!(
        (p.status, p.auth.label.as_deref()),
        (ServerProviderState::Error, Some("Key rejected"))
    );
}

#[test]
fn pre_expiry_refresh_schedule_matches_renewal_margin_and_earliest_refresh_rules() {
    use goat2_engine_codex::auth::{
        RefreshDecision, RefreshErrorKind, TOKEN_REFRESH_INTERVAL, TOKEN_RENEWAL_MARGIN,
        TokenRefreshSchedule, classify_refresh_error,
    };
    assert_eq!(
        (TOKEN_REFRESH_INTERVAL, TOKEN_RENEWAL_MARGIN),
        (Duration::from_secs(30), Duration::from_secs(180))
    );
    let exp = 1_000_000;
    let s = TokenRefreshSchedule::new(exp);
    for (now, want) in [
        (exp - 180_001, RefreshDecision::Fresh),
        (exp - 180_000, RefreshDecision::ProactiveRefresh),
        (exp - 1, RefreshDecision::ProactiveRefresh),
        (exp, RefreshDecision::ExpiredRefreshRequired),
        (exp + 5_000, RefreshDecision::ExpiredRefreshRequired),
    ] {
        assert_eq!(s.decision(now), want);
    }
    let gated = s.with_earliest_refresh_at(Some(exp - 60_000));
    assert_eq!(
        (gated.decision(exp - 120_000), gated.decision(exp - 60_000)),
        (RefreshDecision::Fresh, RefreshDecision::ProactiveRefresh)
    );
    assert_eq!(
        s.with_earliest_refresh_at(Some(exp + 10_000)).decision(exp),
        RefreshDecision::CooldownExpired
    );

    for (code, msg, kind) in [
        (None, "temporarily_unavailable", RefreshErrorKind::Transient),
        (None, "HTTP 503 server_error", RefreshErrorKind::Transient),
        (Some(429), "rate limited", RefreshErrorKind::Transient),
        (Some(408), "request timeout", RefreshErrorKind::Transient),
        (Some(400), "invalid_grant", RefreshErrorKind::Permanent),
        (Some(401), "unauthorized", RefreshErrorKind::Permanent),
        (
            Some(401),
            "unauthorized: session timeout",
            RefreshErrorKind::Permanent,
        ),
        (
            Some(400),
            "bad request: rate limit",
            RefreshErrorKind::Permanent,
        ),
        (
            Some(403),
            "forbidden: server_error",
            RefreshErrorKind::Permanent,
        ),
    ] {
        assert_eq!(classify_refresh_error(code, msg), kind, "{code:?} {msg}");
    }
}

#[tokio::test]
async fn ensure_fresh_account_refreshes_proactively_before_expiry_and_falls_back_on_transient_errors()
 {
    use goat2_engine_codex::auth::{AuthFlows, RefreshOutcome, TokenRefreshSchedule};
    let flows = AuthFlows::default();
    let target = default_target();
    let now = 500_000_i64;
    let skew = TokenRefreshSchedule::new(now + 60_000);

    // 1. Fresh token skips Codex completely.
    assert_eq!(
        flows
            .ensure_fresh_account(
                &options(Vec::new()),
                &target,
                TokenRefreshSchedule::new(now + 600_000),
                || now
            )
            .await
            .unwrap(),
        RefreshOutcome::Fresh
    );

    // 2. Inside skew: proactive refresh succeeds & clears stale rejection.
    let ticket = flows.rejections().ticket();
    assert!(
        flows
            .rejections()
            .report(target.instance_id.as_str(), ticket, true)
    );
    let ok_opts = options(session(rpc(2, "account/read", json!({"refreshToken": true}), json!({"account": {"type": "chatgpt", "email": "person@example.com", "planType": "pro"}, "requiresOpenaiAuth": true})).to_vec()));
    assert_eq!(
        flows
            .ensure_fresh_account(&ok_opts, &target, skew, || now)
            .await
            .unwrap(),
        RefreshOutcome::Refreshed {
            email: Some("person@example.com".into())
        }
    );
    assert!(!flows.rejections().contains(target.instance_id.as_str()));

    // 3. Transient failure before expiry keeps session alive.
    let transient = options(session(
        rpc_err(
            2,
            "account/read",
            json!({"refreshToken": true}),
            -32000,
            "HTTP 503 temporarily_unavailable",
        )
        .to_vec(),
    ));
    assert!(matches!(
        flows
            .ensure_fresh_account(&transient, &target, skew, || now)
            .await
            .unwrap(),
        RefreshOutcome::StillValidAfterTransientError { .. }
    ));

    // 4. Permanent error before expiry, or transient error after expiry, both fail.
    for (sched, code, msg) in [
        (skew, 401, "invalid_grant"),
        (
            TokenRefreshSchedule::new(now - 1_000),
            -32000,
            "HTTP 503 server_error",
        ),
    ] {
        let err_opts = options(session(
            rpc_err(2, "account/read", json!({"refreshToken": true}), code, msg).to_vec(),
        ));
        let err = flows
            .ensure_fresh_account(&err_opts, &target, sched, || now)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("renew"), "{err}");
    }
}

#[cfg(unix)]
fn probe_chatgpt_ready() -> Vec<Entry> {
    let mut e = probe_api_key_ready();
    for entry in &mut e {
        if let Entry::EmitInbound { frame, .. } = entry {
            if frame["id"] == json!(2) {
                frame["result"] = json!({"account": {"type": "chatgpt", "email": "person@example.com", "planType": "pro"}, "requiresOpenaiAuth": true});
            } else if frame["id"] == json!(3) {
                *frame = json!({"id": 3, "error": {"code": -32603, "message": "no config"}});
            }
        }
    }
    e
}

#[cfg(unix)]
fn refresh_answers(mut reply: Value) -> Vec<Entry> {
    reply["id"] = json!(2);
    session(vec![
        expect(json!({"id": 2, "method": "account/read", "params": {"refreshToken": true}})),
        emit(reply),
    ])
}

#[cfg(unix)]
#[tokio::test]
async fn a_refused_turn_on_a_chatgpt_sign_in_clears_on_refresh_and_stays_rejected_on_failure() {
    use goat2_contracts::{ServerProviderAuthStatus, ServerProviderState};
    let (_m1, o1) = Multi::new(
        "refused-chatgpt",
        vec![
            session_with_refused_key(None),
            probe_chatgpt_ready(),
            refresh_answers(
                json!({"result": {"account": {"type": "chatgpt", "email": "person@example.com", "planType": "pro"}, "requiresOpenaiAuth": true}}),
            ),
            probe_chatgpt_ready(),
        ],
    );
    let f = CodexEngineFactory::new(o1);
    let mut h = start_turn_on(&f).await;
    until_finished(&mut h).await;
    h.session.shutdown().await;
    let target = default_target();
    let p = f.probe_instance(&target).await.unwrap();
    assert_eq!(
        (p.status, p.auth.status, p.auth.auth_type.as_deref()),
        (
            ServerProviderState::Ready,
            ServerProviderAuthStatus::Authenticated,
            Some("chatgpt")
        )
    );
    assert_eq!(
        f.probe_instance(&target).await.unwrap().status,
        ServerProviderState::Ready
    );

    let (_m2, o2) = Multi::new(
        "refused-chatgpt-refresh-fails",
        vec![
            session_with_refused_key(None),
            probe_chatgpt_ready(),
            refresh_answers(json!({"error": {"code": 401, "message": "invalid_grant"}})),
        ],
    );
    let f2 = CodexEngineFactory::new(o2);
    let mut h2 = start_turn_on(&f2).await;
    until_finished(&mut h2).await;
    h2.session.shutdown().await;
    let p2 = f2.probe_instance(&target).await.unwrap();
    assert_eq!(
        (p2.status, p2.auth.status, p2.auth.label.as_deref()),
        (
            ServerProviderState::Error,
            ServerProviderAuthStatus::Unauthenticated,
            Some("Sign-in rejected")
        )
    );
}

async fn start_callback_flow(
    port: u16,
    verify_owner: bool,
) -> (
    std::sync::Arc<CodexEngineFactory>,
    String,
    ProviderAuthState,
    mpsc::UnboundedReceiver<ProviderAuthState>,
) {
    let url = format!(
        "https://auth.openai.com/oauth/authorize?client_id=codex&redirect_uri=http%3A%2F%2Flocalhost%3A{port}%2Fauth%2Fcallback&state=s1"
    );
    let mut entries = session(login_started(
        2,
        "chatgpt",
        json!({"type": "chatgpt", "loginId": "login-1", "authUrl": url}),
    ));
    entries.push(expect(json!({"id": 99, "method": "never", "params": {}})));
    let mut opts = options(entries);
    opts.verify_callback_owner = verify_owner;
    let f = std::sync::Arc::new(CodexEngineFactory::new(opts));
    let (tx, mut updates) = mpsc::unbounded_channel();
    let flow = f
        .auth_start(&default_target(), Some("chatgpt".into()), tx)
        .await
        .unwrap()
        .flow_id
        .unwrap();
    let waiting = next(&mut updates).await.unwrap();
    (f, flow, waiting, updates)
}

async fn read_http_head(stream: &mut tokio::net::TcpStream) -> String {
    use tokio::io::AsyncReadExt;
    let (mut head, mut byte) = (Vec::new(), [0u8; 1]);
    while !head.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).await.unwrap();
        head.push(byte[0]);
    }
    String::from_utf8(head).unwrap()
}

#[tokio::test]
async fn a_pasted_callback_address_finishes_a_chatgpt_browser_sign_in() {
    use tokio::io::AsyncWriteExt;
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = server.local_addr().unwrap().port();
    let requests = tokio::spawn(async move {
        let mut seen = Vec::new();
        for answer in [
            "HTTP/1.1 302 Found\r\nLocation: /success\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n",
        ] {
            let (mut stream, _) = server.accept().await.unwrap();
            let head = read_http_head(&mut stream).await;
            seen.push(head.lines().next().unwrap().to_owned());
            stream.write_all(answer.as_bytes()).await.unwrap();
        }
        seen
    });
    let (f, flow, waiting, mut updates) = start_callback_flow(port, false).await;
    assert!(matches!(
        waiting.interaction,
        Some(Some(ProviderAuthInteraction::Browser {
            accepts_callback: Some(true),
            ..
        }))
    ));
    let target = default_target();
    for wrong in [
        format!("http://localhost:{port}/auth/callback?code=c1&state=other"),
        format!("http://localhost:{port}/auth/callback?code=c1&state=s1&error=access_denied"),
        format!("http://example.org:{port}/auth/callback?code=c1&state=s1"),
    ] {
        assert!(
            f.auth_complete(&target, &flow, &wrong)
                .await
                .unwrap_err()
                .to_string()
                .contains("does not belong")
        );
    }
    assert!(
        f.auth_complete(
            &target,
            "other-flow",
            "http://localhost:1/auth/callback?code=c&state=s1"
        )
        .await
        .is_err()
    );
    let pasted = format!("http://localhost:{port}/auth/callback?code=c1&state=s1");
    assert_eq!(
        f.auth_complete(&target, &flow, &pasted)
            .await
            .unwrap()
            .phase,
        ProviderAuthPhase::Verifying
    );
    assert_eq!(
        next(&mut updates).await.unwrap().phase,
        ProviderAuthPhase::Verifying
    );
    let seen = tokio::time::timeout(Duration::from_secs(10), requests)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        seen,
        [
            "GET /auth/callback?code=c1&state=s1 HTTP/1.1",
            "GET /success HTTP/1.1"
        ]
    );
    f.auth_cancel(&target, &flow).await.unwrap();
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tokio::test]
async fn auth_complete_refuses_foreign_listener_with_zero_bytes_written() {
    use tokio::io::AsyncReadExt;
    let foreign = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = foreign.local_addr().unwrap().port();
    let received_bytes = tokio::spawn(async move {
        let Ok(Ok((mut stream, _))) =
            tokio::time::timeout(Duration::from_secs(5), foreign.accept()).await
        else {
            return 0usize;
        };
        let mut buf = [0u8; 64];
        match tokio::time::timeout(Duration::from_millis(500), stream.read(&mut buf)).await {
            Ok(Ok(n)) => n,
            _ => 0,
        }
    });
    let (f, flow, _, _) = start_callback_flow(port, true).await;
    let err = f
        .auth_complete(
            &default_target(),
            &flow,
            &format!("http://localhost:{port}/auth/callback?code=secret-code&state=s1"),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("could not finish"), "{err}");
    assert_eq!(received_bytes.await.unwrap(), 0);
    f.auth_cancel(&default_target(), &flow).await.unwrap();
}

#[tokio::test]
async fn a_refresh_during_a_running_sign_in_is_refused_without_starting_codex() {
    use goat2_engine_codex::auth::{AuthFlows, RefreshErrorKind};
    let flows = AuthFlows::default();
    let target = default_target();
    let opts = options(session(rpc(2, "account/read", json!({"refreshToken": true}), json!({"account": {"type": "chatgpt", "email": "person@example.com", "planType": "pro"}, "requiresOpenaiAuth": true})).to_vec()));
    let (tx, mut updates) = mpsc::unbounded_channel();
    let flow = flows
        .start(&opts, &target, Some("api-key".into()), tx)
        .await
        .unwrap()
        .flow_id
        .unwrap();
    assert_eq!(
        next(&mut updates).await.unwrap().phase,
        ProviderAuthPhase::Waiting
    );
    let refused = flows.refresh_account(&opts, &target).await.unwrap_err();
    assert_eq!(
        (refused.0, refused.1.as_str()),
        (
            RefreshErrorKind::Transient,
            "Provider setup is already in progress."
        )
    );
    assert!(!flows.confirm_sign_in(&opts, &target).await);
    flows.cancel(&opts, &target, &flow).await.unwrap();
    assert_eq!(
        drain_phases(&mut updates).await,
        [ProviderAuthPhase::Cancelled]
    );
}

#[tokio::test]
async fn a_pasted_address_never_sends_verifying_after_the_sign_in_ended() {
    use tokio::io::AsyncWriteExt;
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = server.local_addr().unwrap().port();
    let (f, flow, waiting, mut updates) = start_callback_flow(port, false).await;
    assert_eq!(waiting.phase, ProviderAuthPhase::Waiting);
    let target = default_target();
    let server_task = {
        let (f, target, flow) = (std::sync::Arc::clone(&f), target.clone(), flow.clone());
        tokio::spawn(async move {
            let (mut stream, _) = server.accept().await.unwrap();
            let _ = read_http_head(&mut stream).await;
            f.auth_cancel(&target, &flow).await.unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                .await
                .unwrap();
        })
    };
    let _ = f
        .auth_complete(
            &target,
            &flow,
            &format!("http://localhost:{port}/auth/callback?code=c1&state=s1"),
        )
        .await;
    server_task.await.unwrap();
    assert_eq!(
        drain_phases(&mut updates).await,
        [ProviderAuthPhase::Cancelled]
    );
}
