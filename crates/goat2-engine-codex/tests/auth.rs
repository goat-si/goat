//! Codex sign-in through Codex's own login (src/auth.rs), against goat2-fake-codex: v1's
//! provider-auth phases and messages, each flow in the instance's own home.

mod support;

#[cfg(unix)]
#[path = "../../goat2-engine-acp/tests/support/script.rs"]
mod test_script;

use std::time::Duration;

use goat2_contracts::{
    CredentialOwner, ProviderAuthInteraction, ProviderAuthPhase, ProviderAuthState,
    ProviderInstanceId,
};
use goat2_engine_api::{EngineFactory, ProviderTarget};
use goat2_engine_codex::transcript::{Entry, Transcript};
use goat2_engine_codex::{CodexEngineFactory, CodexEngineOptions};
use serde_json::{Value, json};
use support::fake::{load, write_temp};
use tokio::sync::mpsc;

fn emit(frame: Value) -> Entry {
    Entry::EmitInbound {
        label: None,
        frame,
        after_ms: None,
    }
}

fn expect(frame: Value) -> Entry {
    Entry::ExpectOutbound {
        label: None,
        frame,
        wildcards: Vec::new(),
    }
}

/// initialize + initialized as recorded from codex 0.167.0, then `rest`.
fn session(rest: Vec<Entry>) -> Vec<Entry> {
    let t = load("codex-0.167.0/basic.json");
    let mut entries: Vec<Entry> = t.entries[..3].to_vec();
    entries.extend(rest);
    entries
}

fn options(entries: Vec<Entry>) -> CodexEngineOptions {
    let mut t = Transcript::new("auth");
    t.entries = entries;
    let path = write_temp(&t);
    CodexEngineOptions {
        program: env!("CARGO_BIN_EXE_goat2-fake-codex").into(),
        env_set: vec![("GOAT2_FAKE_CODEX_TRANSCRIPT".into(), path.into_os_string())],
        kill_grace: Duration::from_millis(500),
        client_version: "0.0.0".into(),
        ..CodexEngineOptions::default()
    }
}

fn default_target() -> ProviderTarget {
    ProviderTarget {
        instance_id: ProviderInstanceId::new("codex"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}

#[cfg(unix)]
#[tokio::test]
async fn auth_methods_falls_back_when_first_program_closes_before_initialize() {
    let (root, opts) = fallback_options(
        "methods",
        session(vec![
            expect(json!({"id": 2, "method": "account/read", "params": {}})),
            emit(
                json!({"id": 2, "result": {"account": {"type": "chatgpt", "email": "fallback@example.com"}}}),
            ),
        ]),
    );
    let methods = CodexEngineFactory::new(opts)
        .auth_methods(&default_target())
        .await
        .unwrap();
    assert_eq!(
        methods[0].account_email.as_deref(),
        Some("fallback@example.com")
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
fn fallback_options(name: &str, entries: Vec<Entry>) -> (std::path::PathBuf, CodexEngineOptions) {
    let root =
        std::env::temp_dir().join(format!("goat2-auth-fallback-{name}-{}", std::process::id()));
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
    (root, opts)
}

#[cfg(unix)]
#[tokio::test]
async fn auth_logout_falls_back_before_initialize() {
    let (root, opts) = fallback_options(
        "logout",
        session(vec![
            expect(json!({"id": 2, "method": "account/logout", "params": {}})),
            emit(json!({"id": 2, "result": {}})),
        ]),
    );
    let result = CodexEngineFactory::new(opts)
        .auth_logout(&default_target())
        .await
        .unwrap();
    assert_eq!(result.phase, ProviderAuthPhase::Idle);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn auth_refresh_falls_back_before_initialize() {
    use goat2_engine_codex::auth::{AuthFlows, RefreshOutcome};
    let (root, opts) = fallback_options(
        "refresh",
        session(vec![
            expect(json!({"id": 2, "method": "account/read", "params": {"refreshToken": true}})),
            emit(
                json!({"id": 2, "result": {"account": {"type": "chatgpt", "email": "fallback@example.com"}}}),
            ),
        ]),
    );
    let result = AuthFlows::default()
        .refresh_account(&opts, &default_target())
        .await
        .unwrap();
    assert!(matches!(result, RefreshOutcome::Refreshed { .. }));
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn interactive_auth_falls_back_before_initialize() {
    let mut entries = session(login_started(
        2,
        "chatgpt",
        json!({"type": "chatgpt", "loginId": "login-1", "authUrl": "https://auth.openai.com/x"}),
    ));
    entries.push(emit(json!({"method": "account/login/completed", "params": {"loginId": "login-1", "success": true, "error": null}})));
    entries.push(expect(
        json!({"id": 3, "method": "account/read", "params": {}}),
    ));
    entries.push(emit(json!({"id": 3, "result": {"account": {"type": "chatgpt", "email": "fallback@example.com"}}})));
    let (root, opts) = fallback_options("interactive", entries);
    let f = CodexEngineFactory::new(opts);
    let (tx, mut updates) = mpsc::unbounded_channel();
    f.auth_start(&default_target(), None, tx).await.unwrap();
    assert_eq!(
        next(&mut updates).await.unwrap().phase,
        ProviderAuthPhase::Waiting
    );
    assert_eq!(
        next(&mut updates).await.unwrap().phase,
        ProviderAuthPhase::Verifying
    );
    assert_eq!(
        next(&mut updates).await.unwrap().phase,
        ProviderAuthPhase::Succeeded
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn auth_does_not_retry_after_initialize_rejection_or_success() {
    for (name, response) in [
        (
            "rejected",
            r#"{"id":1,"error":{"code":-32000,"message":"refused"}}"#,
        ),
        ("initialized", r#"{"id":1,"result":{}}"#),
    ] {
        let (root, opts) = fallback_options(name, Vec::new());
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
        std::fs::remove_dir_all(root).unwrap();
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
    vec![
        expect(json!({"id": id, "method": "account/login/start", "params": {"type": kind}})),
        emit(json!({"id": id, "result": answer})),
    ]
}

#[tokio::test]
async fn a_chatgpt_sign_in_runs_through_codex_login_with_v1_phases() {
    let url = "https://auth.openai.com/oauth/authorize?client_id=codex&state=s1";
    let mut entries = session(login_started(
        2,
        "chatgpt",
        json!({"type": "chatgpt", "loginId": "login-1", "authUrl": url}),
    ));
    entries.push(emit(json!({"method": "account/login/completed",
        "params": {"loginId": "login-1", "success": true, "error": null}})));
    entries.push(expect(
        json!({"id": 3, "method": "account/read", "params": {}}),
    ));
    entries.push(emit(
        json!({"id": 3, "result": {"account": {"type": "chatgpt",
        "email": "person@example.com", "planType": "pro"}, "requiresOpenaiAuth": true}}),
    ));
    let f = CodexEngineFactory::new(options(entries));
    assert!(f.setup().can_authenticate);
    let (tx, mut updates) = mpsc::unbounded_channel();
    let started = f
        .auth_start(&default_target(), Some("chatgpt".into()), tx)
        .await
        .unwrap();
    assert_eq!(started.phase, ProviderAuthPhase::Starting);
    assert_eq!(started.message.as_deref(), Some("Starting sign-in."));
    assert_eq!(started.credential_owner, Some(CredentialOwner::Provider));
    let flow = started.flow_id.clone().unwrap();
    assert!(started.expires_at.is_some());

    let waiting = next(&mut updates).await.unwrap();
    assert_eq!(waiting.phase, ProviderAuthPhase::Waiting);
    assert_eq!(waiting.flow_id.as_deref(), Some(flow.as_str()));
    assert_eq!(waiting.authorization_url.as_deref(), Some(url));
    assert_eq!(
        waiting.message.as_deref(),
        Some("Complete sign-in to continue.")
    );
    assert!(matches!(
        waiting.interaction,
        Some(Some(ProviderAuthInteraction::Browser { ref id, url: ref u, requires_consent: false, accepts_callback: None }))
            if *id == flow && u == url
    ));
    let verifying = next(&mut updates).await.unwrap();
    assert_eq!(verifying.phase, ProviderAuthPhase::Verifying);
    assert_eq!(verifying.authorization_url, None);
    let done = next(&mut updates).await.unwrap();
    assert_eq!(done.phase, ProviderAuthPhase::Succeeded);
    assert_eq!(done.message.as_deref(), Some("Sign-in complete."));
    assert_eq!(done.authorization_url, None);
    // The sender is dropped after the end.
    assert!(next(&mut updates).await.is_none());
}

#[tokio::test]
async fn a_device_code_sign_in_shows_the_code_and_reports_a_failed_login() {
    let mut entries = session(login_started(
        2,
        "chatgptDeviceCode",
        json!({"type": "chatgptDeviceCode", "loginId": "login-2",
            "verificationUrl": "https://auth.openai.com/codex/device", "userCode": "ABCD-1234"}),
    ));
    entries.push(emit(json!({"method": "account/login/completed",
        "params": {"loginId": "login-2", "success": false, "error": "denied"}})));
    let f = CodexEngineFactory::new(options(entries));
    let (tx, mut updates) = mpsc::unbounded_channel();
    f.auth_start(&default_target(), Some("chatgpt-device-code".into()), tx)
        .await
        .unwrap();
    let waiting = next(&mut updates).await.unwrap();
    assert!(matches!(
        waiting.interaction,
        Some(Some(ProviderAuthInteraction::DeviceCode { ref url, ref user_code, .. }))
            if url == "https://auth.openai.com/codex/device" && user_code == "ABCD-1234"
    ));
    let done = next(&mut updates).await.unwrap();
    assert_eq!(done.phase, ProviderAuthPhase::Failed);
    assert_eq!(
        done.message.as_deref(),
        Some("ChatGPT sign-in could not be completed. Start again.")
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
    let started = f.auth_start(&target, None, tx).await.unwrap();
    let flow = started.flow_id.unwrap();
    assert_eq!(
        next(&mut updates).await.unwrap().phase,
        ProviderAuthPhase::Waiting
    );
    // A stale flow id is refused and changes nothing.
    assert!(f.auth_cancel(&target, "not-this-flow").await.is_err());
    // One flow per instance.
    let (tx2, _u2) = mpsc::unbounded_channel();
    assert!(f.auth_start(&target, None, tx2).await.is_err());
    let cancelled = f.auth_cancel(&target, &flow).await.unwrap();
    assert_eq!(cancelled.phase, ProviderAuthPhase::Cancelled);
    assert_eq!(cancelled.message.as_deref(), Some("Sign-in cancelled."));
    // The stream ends with the same terminal phase, then closes (engine API stream rule).
    assert_eq!(
        next(&mut updates).await.unwrap().phase,
        ProviderAuthPhase::Cancelled
    );
    assert!(next(&mut updates).await.is_none());
}

#[tokio::test]
async fn an_unknown_method_or_an_unusable_login_answer_fails() {
    let f = CodexEngineFactory::new(options(session(Vec::new())));
    let (tx, _updates) = mpsc::unbounded_channel();
    let state = f
        .auth_start(&default_target(), Some("apiKey".into()), tx)
        .await
        .unwrap();
    assert_eq!(state.phase, ProviderAuthPhase::Failed);
    assert_eq!(
        state.message.as_deref(),
        Some("The provider did not advertise this sign-in method.")
    );
    // A login URL that is not http(s) is never shown.
    let entries = session(login_started(
        2,
        "chatgpt",
        json!({"type": "chatgpt", "loginId": "login-4", "authUrl": "javascript:alert(1)"}),
    ));
    let f = CodexEngineFactory::new(options(entries));
    let (tx, mut updates) = mpsc::unbounded_channel();
    f.auth_start(&default_target(), None, tx).await.unwrap();
    let done = next(&mut updates).await.unwrap();
    assert_eq!(done.phase, ProviderAuthPhase::Failed);
    assert_eq!(done.authorization_url, None);
    assert_eq!(
        done.message.as_deref(),
        Some("Sign-in failed. Start again.")
    );
    // Nor an https URL that is not a URL (the host would drop it and keep "waiting").
    for bad in ["https://", "https:// auth.openai.com/x", "https://[::::]/"] {
        let entries = session(login_started(
            2,
            "chatgpt",
            json!({"type": "chatgpt", "loginId": "login-5", "authUrl": bad}),
        ));
        let f = CodexEngineFactory::new(options(entries));
        let (tx, mut updates) = mpsc::unbounded_channel();
        f.auth_start(&default_target(), None, tx).await.unwrap();
        let done = next(&mut updates).await.unwrap();
        assert_eq!(done.phase, ProviderAuthPhase::Failed, "{bad}");
        assert_eq!(done.authorization_url, None, "{bad}");
    }
}

#[tokio::test]
async fn logout_signs_the_instance_out_and_methods_name_the_account() {
    let mut entries = session(vec![
        expect(json!({"id": 2, "method": "account/logout", "params": {}})),
        emit(json!({"id": 2, "result": {}})),
    ]);
    let f = CodexEngineFactory::new(options(std::mem::take(&mut entries)));
    let state = f.auth_logout(&default_target()).await.unwrap();
    assert_eq!(state.phase, ProviderAuthPhase::Idle);
    assert_eq!(state.message.as_deref(), Some("Signed out."));

    let entries = session(vec![
        expect(json!({"id": 2, "method": "account/read", "params": {}})),
        emit(json!({"id": 2, "result": {"account": {"type": "chatgpt",
            "email": "person@example.com", "planType": "pro"}, "requiresOpenaiAuth": true}})),
    ]);
    let f = CodexEngineFactory::new(options(entries));
    let methods = f.auth_methods(&default_target()).await.unwrap();
    assert_eq!(methods.len(), 3);
    assert_eq!(methods[0].id, "chatgpt");
    assert_eq!(methods[0].name, "Sign in with ChatGPT");
    assert_eq!(
        methods[0].account_email.as_deref(),
        Some("person@example.com")
    );
    assert_eq!(
        methods[0].description.as_deref(),
        Some("Reconnect person@example.com.")
    );
    assert_eq!(methods[1].id, "chatgpt-device-code");
    assert_eq!(methods[2].id, "api-key");
    assert_eq!(methods[2].name, "OpenAI API key");
}

/// A second instance signs in inside its own home: Codex runs with CODEX_HOME set to it.
#[cfg(unix)]
#[tokio::test]
async fn an_instance_signs_in_inside_its_own_home() {
    let root = std::env::temp_dir().join(format!("goat2-auth-home-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("shared")).unwrap();
    std::fs::create_dir_all(root.join("instance")).unwrap();
    let root = root.canonicalize().unwrap();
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
    let mut o = options(session(vec![
        expect(json!({"id": 2, "method": "account/logout", "params": {}})),
        emit(json!({"id": 2, "result": {}})),
    ]));
    o.program = wrapper;
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("codex_2"),
        launch: None,
        home: Some(root.join("instance")),
        shared_home: Some(root.join("shared")),
        server_url: None,
        server_password: None,
    };
    let state = CodexEngineFactory::new(o)
        .auth_logout(&target)
        .await
        .unwrap();
    assert_eq!(state.phase, ProviderAuthPhase::Idle);
    assert_eq!(state.instance_id, ProviderInstanceId::new("codex_2"));
    assert_eq!(
        std::fs::read_to_string(&record).unwrap().trim_end(),
        root.join("instance").display().to_string()
    );
    std::fs::remove_dir_all(&root).unwrap();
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
            let mut t = Transcript::new("auth");
            t.entries = entries;
            std::fs::write(
                dir.join(format!("t{n}.json")),
                serde_json::to_string(&t).unwrap(),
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

/// API key (second cut): a Credentials interaction with one secret field; a wrong interaction,
/// a missing key or another response kind is refused and the flow keeps waiting; the key goes
/// only to Codex (account/login/start {type: apiKey}) and never into a state.
#[tokio::test]
async fn an_api_key_is_handed_to_codex_and_never_shown() {
    use goat2_contracts::{ProviderAuthBrowserAction, ProviderAuthResponse};
    let key = "sk-test-0123456789abcdef";
    let mut entries = session(vec![
        expect(
            json!({"id": 2, "method": "account/login/start", "params": {"type": "apiKey", "apiKey": key}}),
        ),
        emit(json!({"id": 2, "result": {"type": "apiKey"}})),
    ]);
    entries.push(expect(
        json!({"id": 3, "method": "account/read", "params": {}}),
    ));
    entries.push(emit(
        json!({"id": 3, "result": {"account": {"type": "apiKey"}, "requiresOpenaiAuth": true}}),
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
    assert!(matches!(
        &waiting.interaction,
        Some(Some(ProviderAuthInteraction::Credentials { id, fields }))
            if *id == flow && fields.len() == 1 && fields[0].name == "apiKey" && fields[0].secret
    ));
    let auth = &f;
    let values = |k: &str| ProviderAuthResponse::Credentials {
        values: [("apiKey".to_string(), k.to_string())].into(),
    };
    // Codex has no browser or terminal interaction.
    let browser = ProviderAuthResponse::Browser {
        action: ProviderAuthBrowserAction::Accept,
    };
    assert!(matches!(
        auth.auth_respond(&target, &flow, &flow, browser).await,
        Err(goat2_engine_api::EngineError::Unsupported(_))
    ));
    assert!(
        auth.auth_respond(&target, &flow, "other", values(key))
            .await
            .is_err()
    );
    assert!(
        auth.auth_respond(&target, &flow, &flow, values("  "))
            .await
            .is_err()
    );
    assert!(
        auth.auth_respond(&target, "old-flow", &flow, values(key))
            .await
            .is_err()
    );
    let verifying = auth
        .auth_respond(&target, &flow, &flow, values(&format!("  {key}  ")))
        .await
        .unwrap();
    assert_eq!(verifying.phase, ProviderAuthPhase::Verifying);
    // Only once.
    assert!(
        auth.auth_respond(&target, &flow, &flow, values(key))
            .await
            .is_err()
    );
    let mut seen = vec![waiting];
    while let Some(state) = next(&mut updates).await {
        seen.push(state);
    }
    assert_eq!(seen.last().unwrap().phase, ProviderAuthPhase::Succeeded);
    // Owner decision: Codex does not check a key it saves, and the copy says so.
    assert_eq!(
        seen.last().unwrap().message.as_deref(),
        Some("Codex saved this API key. It is checked the first time Codex uses it.")
    );
    let shown = serde_json::to_string(&seen).unwrap() + &serde_json::to_string(&verifying).unwrap();
    assert!(!shown.contains(key), "the key never appears in a state");
}

// ---- owner decision: a wrong API key does not stay silent ----

/// The probe handshake (codex 0.167.0 identity) plus the cwd route read, as in tests/probe.rs.
#[cfg(unix)]
fn probe_api_key_ready() -> Vec<Entry> {
    let mut e = session(Vec::new());
    if let Entry::EmitInbound { frame, .. } = &mut e[1] {
        frame["result"]["userAgent"] = json!("goat2/0.167.0 (Mac OS 26.1.0; arm64) vscode/0.0.0");
    }
    e.push(Entry::ExpectOutbound {
        label: None,
        frame: json!({"id": 90, "method": "config/read", "params": {"cwd": "<cwd>", "includeLayers": false}}),
        wildcards: vec!["/params/cwd".into()],
    });
    e.push(emit(
        json!({"id": 90, "result": {"config": {}, "origins": {}}}),
    ));
    e.push(expect(
        json!({"id": 2, "method": "account/read", "params": {}}),
    ));
    e.push(emit(
        json!({"id": 2, "result": {"account": {"type": "apiKey"}, "requiresOpenaiAuth": true}}),
    ));
    e.push(expect(
        json!({"id": 3, "method": "config/read", "params": {"includeLayers": false}}),
    ));
    e.push(emit(
        json!({"id": 3, "result": {"config": {}, "origins": {}}}),
    ));
    e.push(expect(
        json!({"id": 4, "method": "model/list", "params": {}}),
    ));
    e.push(emit(
        json!({"id": 4, "result": {"nextCursor": null, "data": [
        {"id": "gpt-6-luna", "model": "gpt-6-luna", "displayName": "gpt-6-luna", "description": "",
         "hidden": false, "isDefault": true, "defaultReasoningEffort": "low",
         "supportedReasoningEfforts": [{"reasoningEffort": "low", "description": ""}]}]}}),
    ));
    e
}

/// What Codex says when the upstream refuses a key: OpenAI's 401 quotes the key it got.
#[cfg(unix)]
const ECHOED_KEY: &str = "sk-test-echoed-secret-9999";

/// The recorded basic session up to turn/started, then Codex fails the turn because the API
/// key was refused (CodexErrorInfo "unauthorized"), `delay_ms` after it started.
#[cfg(unix)]
fn session_with_refused_key(delay_ms: Option<u64>) -> Vec<Entry> {
    session_with_failed_turn(
        json!({
        "message": format!("unexpected status 401 Unauthorized: Incorrect API key provided: {ECHOED_KEY}"),
        "codexErrorInfo": "unauthorized", "additionalDetails": null}),
        delay_ms,
    )
}

/// A session whose first turn fails with `error`.
#[cfg(unix)]
fn session_with_failed_turn(error: Value, delay_ms: Option<u64>) -> Vec<Entry> {
    let t = load("codex-0.167.0/basic.json");
    let mut entries: Vec<Entry> = t.entries[..12].to_vec();
    let Entry::EmitInbound {
        frame: mut done, ..
    } = t.entries[22].clone()
    else {
        panic!("entry 22 is turn/completed")
    };
    done["params"]["turn"]["status"] = json!("failed");
    done["params"]["turn"]["error"] = error;
    entries.push(Entry::EmitInbound {
        label: None,
        frame: done,
        after_ms: delay_ms,
    });
    entries
}

/// An API-key sign-in Codex saves (account/login/start {type: apiKey}, then account/read).
#[cfg(unix)]
fn api_key_saved(key: &str) -> Vec<Entry> {
    session(vec![
        expect(
            json!({"id": 2, "method": "account/login/start", "params": {"type": "apiKey", "apiKey": key}}),
        ),
        emit(json!({"id": 2, "result": {"type": "apiKey"}})),
        expect(json!({"id": 3, "method": "account/read", "params": {}})),
        emit(
            json!({"id": 3, "result": {"account": {"type": "apiKey"}, "requiresOpenaiAuth": true}}),
        ),
    ])
}

/// Start a session on the default instance and its first turn; returns the handle.
#[cfg(unix)]
async fn start_turn_on(f: &CodexEngineFactory) -> goat2_engine_api::EngineHandle {
    use goat2_contracts::{EngineConfig, InputId, ModelSelection, RuntimeMode, ThreadId};
    use goat2_engine_api::{EngineInput, McpEndpoint, SessionSpec, TurnSettings, TurnStartResult};
    let selection: ModelSelection = serde_json::from_value(json!({"instanceId": "codex",
        "model": "gpt-6-luna", "options": [{"id": "reasoningEffort", "value": "low"}]}))
    .unwrap();
    let spec = SessionSpec::new(
        ThreadId::new("goat-thread-1"),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::new("codex"),
            model_selection: selection.clone(),
            runtime_mode: RuntimeMode::ApprovalRequired,
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
        },
        McpEndpoint {
            url: "http://127.0.0.1:3873/mcp".into(),
            bearer_token: "test-token-0123456789abcdef".into(),
        },
    );
    let h = f.start(spec).await.expect("session");
    let started = h
        .session
        .start_turn(
            vec![EngineInput {
                authored_text: None,
                authored_range: None,
                source_range: None,
                native_skills: None,
                kind: goat2_engine_api::EngineInputKind::Prompt,
                input_id: InputId::new("goat-input-1"),
                text: "Reply with exactly: GOAT2-OK".into(),
                attachments: Vec::new(),
            }],
            &TurnSettings::new(selection, RuntimeMode::ApprovalRequired),
        )
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    h
}

/// Events until the turn finishes (inclusive).
#[cfg(unix)]
async fn until_finished(
    h: &mut goat2_engine_api::EngineHandle,
) -> Vec<goat2_engine_api::EngineEvent> {
    let mut seen = Vec::new();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), h.events.recv())
            .await
            .expect("an event in time")
            .expect("events open");
        let finished = matches!(event, goat2_engine_api::EngineEvent::TurnFinished { .. });
        seen.push(event);
        if finished {
            return seen;
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_refused_key_on_a_turn_shows_on_the_provider_until_sign_out() {
    use goat2_contracts::{ServerProviderAuthStatus, ServerProviderState};
    use goat2_engine_api::{EngineEvent, TurnOutcome};
    let logout = session(vec![
        expect(json!({"id": 2, "method": "account/logout", "params": {}})),
        emit(json!({"id": 2, "result": {}})),
    ]);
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
    // The person is asked to fix the credentials (the host's sign-in path), then the turn fails
    // with a fixed reason: Codex's message quoted the key and is never passed on (review r1 P1).
    assert!(
        seen.iter().any(
            |e| matches!(e, EngineEvent::AuthRequired { key: None, url: None,
        turn_id: Some(_), message } if message.contains("Enter a new key"))
        ),
        "{seen:#?}"
    );
    assert!(
        matches!(seen.last(), Some(EngineEvent::TurnFinished { outcome: TurnOutcome::Failed { reason }, .. })
        if reason == "Codex rejected this provider's credentials (unauthorized).")
    );
    assert!(
        !format!("{seen:?}").contains(ECHOED_KEY),
        "the key Codex quoted is in no event"
    );
    h.session.shutdown().await;

    let target = default_target();
    let p = f.probe_instance(&target).await.unwrap();
    assert_eq!(p.status, ServerProviderState::Error, "{:?}", p.message);
    assert_eq!(p.auth.status, ServerProviderAuthStatus::Unauthenticated);
    assert_eq!(p.auth.label.as_deref(), Some("Key rejected"));
    assert_eq!(
        p.message.as_deref(),
        Some("Codex rejected this API key. Enter a new key.")
    );

    // Signing out (or a new sign-in) clears it.
    assert_eq!(
        f.auth_logout(&target).await.unwrap().phase,
        ProviderAuthPhase::Idle
    );
    let p = f.probe_instance(&target).await.unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
    assert_eq!(p.auth.status, ServerProviderAuthStatus::Authenticated);
}

/// A sign-in that ended for good asks for a new one at once, also when Codex files it under
/// "other". A turn that failed for another reason and only names such a code keeps its own reason.
#[cfg(unix)]
#[tokio::test]
async fn an_ended_sign_in_asks_for_a_new_one_and_a_quoted_code_does_not() {
    use goat2_engine_api::{EngineEvent, TurnOutcome};
    let failed = |message: &str, info: Value, details: Value| json!({"message": message, "codexErrorInfo": info, "additionalDetails": details});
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
        let asked = seen.iter().any(|e| {
            matches!(
                e,
                EngineEvent::AuthRequired {
                    turn_id: Some(_),
                    ..
                }
            )
        });
        assert_eq!(asked, asks, "{error}: {seen:#?}");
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

/// Review r1 P1: a turn that started on the old key and is refused after a new key was saved
/// neither marks the instance nor asks for sign-in again.
#[cfg(unix)]
#[tokio::test]
async fn a_refusal_from_before_a_new_key_is_saved_is_ignored() {
    use goat2_contracts::{ProviderAuthResponse, ServerProviderState};
    use goat2_engine_api::{EngineEvent, TurnOutcome};
    let key = "sk-test-0123456789abcdef";
    let (_multi, options) = Multi::new(
        "stale-refusal",
        vec![
            // The refusal arrives 2.5 s after the turn started, once the new key is saved.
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
    let mut last = None;
    while let Some(state) = next(&mut updates).await {
        last = Some(state.phase);
    }
    assert_eq!(last, Some(ProviderAuthPhase::Succeeded));

    let seen = until_finished(&mut h).await;
    assert!(
        matches!(
            seen.last(),
            Some(EngineEvent::TurnFinished {
                outcome: TurnOutcome::Failed { .. },
                ..
            })
        ),
        "{seen:#?}"
    );
    assert!(
        !seen
            .iter()
            .any(|e| matches!(e, EngineEvent::AuthRequired { .. })),
        "a stale refusal asks for nothing: {seen:#?}"
    );
    h.session.shutdown().await;
    let p = f.probe_instance(&target).await.unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
}

/// Review r2 and r3 P1: GOAT cannot tell which key a turn that runs while a new key is being
/// saved used, so its refusal counts for nothing (Codex confirms the account 2.5 s after the
/// save here). A turn after the sign-in finished is refused on the new key and marks it.
#[cfg(unix)]
#[tokio::test]
async fn a_turn_during_a_key_change_counts_for_nothing_and_one_after_it_does() {
    use goat2_contracts::{ProviderAuthResponse, ServerProviderState};
    use goat2_engine_api::EngineEvent;
    let key = "sk-test-0123456789abcdef";
    let slow_confirm = session(vec![
        expect(
            json!({"id": 2, "method": "account/login/start", "params": {"type": "apiKey", "apiKey": key}}),
        ),
        emit(json!({"id": 2, "result": {"type": "apiKey"}})),
        expect(json!({"id": 3, "method": "account/read", "params": {}})),
        Entry::EmitInbound {
            label: None,
            frame: json!({"id": 3, "result": {"account": {"type": "apiKey"}, "requiresOpenaiAuth": true}}),
            after_ms: Some(2500),
        },
    ]);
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
    // The sign-in Codex runs; the turn below ends long before its 2.5 s confirmation, so it
    // overlaps the change whether its ticket came before or after the change opened.
    multi.started(0).await;
    let mut h = start_turn_on(&f).await;
    let seen = until_finished(&mut h).await;
    assert!(
        !seen
            .iter()
            .any(|e| matches!(e, EngineEvent::AuthRequired { .. })),
        "a refusal during the change asks for nothing: {seen:#?}"
    );
    h.session.shutdown().await;
    let mut last = None;
    while let Some(state) = next(&mut updates).await {
        last = Some(state.phase);
    }
    assert_eq!(last, Some(ProviderAuthPhase::Succeeded));
    let p = f.probe_instance(&target).await.unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);

    // After the sign-in: a refusal is about the new key.
    let mut h = start_turn_on(&f).await;
    let seen = until_finished(&mut h).await;
    assert!(
        seen.iter()
            .any(|e| matches!(e, EngineEvent::AuthRequired { .. })),
        "{seen:#?}"
    );
    h.session.shutdown().await;
    let p = f.probe_instance(&target).await.unwrap();
    assert_eq!(p.status, ServerProviderState::Error, "{:?}", p.message);
    assert_eq!(p.auth.label.as_deref(), Some("Key rejected"));
}

/// `#49277` parity: proactive pre-expiry ChatGPT OAuth refresh policy and execution.
#[test]
fn pre_expiry_refresh_schedule_matches_renewal_margin_and_earliest_refresh_rules() {
    use goat2_engine_codex::auth::{
        RefreshDecision, RefreshErrorKind, TOKEN_REFRESH_INTERVAL, TOKEN_RENEWAL_MARGIN,
        TokenRefreshSchedule, classify_refresh_error,
    };

    assert_eq!(TOKEN_REFRESH_INTERVAL, Duration::from_secs(30));
    assert_eq!(TOKEN_RENEWAL_MARGIN, Duration::from_secs(180));

    let expires_at = 1_000_000;
    let schedule = TokenRefreshSchedule::new(expires_at);

    // Strictly outside the 3-minute renewal margin -> fresh.
    assert_eq!(
        schedule.decision(expires_at - 180_001),
        RefreshDecision::Fresh
    );
    // At or inside the 3-minute renewal margin before expiry -> proactive refresh.
    assert_eq!(
        schedule.decision(expires_at - 180_000),
        RefreshDecision::ProactiveRefresh
    );
    assert_eq!(
        schedule.decision(expires_at - 1),
        RefreshDecision::ProactiveRefresh
    );
    // At or past expiry -> mandatory refresh (no transient fallback).
    assert_eq!(
        schedule.decision(expires_at),
        RefreshDecision::ExpiredRefreshRequired
    );
    assert_eq!(
        schedule.decision(expires_at + 5_000),
        RefreshDecision::ExpiredRefreshRequired
    );

    // Server `earliest_refresh_at` defers renewal while still unexpired, but fails closed once expired.
    let gated = schedule.with_earliest_refresh_at(Some(expires_at - 60_000));
    assert_eq!(gated.decision(expires_at - 120_000), RefreshDecision::Fresh);
    assert_eq!(
        gated.decision(expires_at - 60_000),
        RefreshDecision::ProactiveRefresh
    );
    let gated_past_expiry = schedule.with_earliest_refresh_at(Some(expires_at + 10_000));
    assert_eq!(
        gated_past_expiry.decision(expires_at),
        RefreshDecision::CooldownExpired
    );

    // Transient vs permanent error classification.
    assert_eq!(
        classify_refresh_error(None, "temporarily_unavailable"),
        RefreshErrorKind::Transient
    );
    assert_eq!(
        classify_refresh_error(None, "HTTP 503 server_error"),
        RefreshErrorKind::Transient
    );
    assert_eq!(
        classify_refresh_error(Some(429), "rate limited"),
        RefreshErrorKind::Transient
    );
    assert_eq!(
        classify_refresh_error(Some(408), "request timeout"),
        RefreshErrorKind::Transient
    );
    assert_eq!(
        classify_refresh_error(Some(400), "invalid_grant"),
        RefreshErrorKind::Permanent
    );
    assert_eq!(
        classify_refresh_error(Some(401), "unauthorized"),
        RefreshErrorKind::Permanent
    );
    // P1: HTTP 400/401/403 must stay Permanent even when message text contains a transient word.
    assert_eq!(
        classify_refresh_error(Some(401), "unauthorized: session timeout"),
        RefreshErrorKind::Permanent
    );
    assert_eq!(
        classify_refresh_error(Some(400), "bad request: rate limit"),
        RefreshErrorKind::Permanent
    );
    assert_eq!(
        classify_refresh_error(Some(403), "forbidden: server_error"),
        RefreshErrorKind::Permanent
    );
}

/// `#49277` parity: fresh tokens skip Codex completely; inside pre-expiry skew Codex runs
/// `account/read { refreshToken: true }` and confirms the refreshed ChatGPT account; transient
/// failures while still unexpired keep the active session alive, whereas expired or permanent
/// failures surface an error.
#[tokio::test]
async fn ensure_fresh_account_refreshes_proactively_before_expiry_and_falls_back_on_transient_errors()
 {
    use goat2_engine_codex::auth::{AuthFlows, RefreshOutcome, TokenRefreshSchedule};

    let flows = AuthFlows::default();
    let target = default_target();

    // 1. Fresh token: Codex is never spawned (an empty transcript would fail if spawned).
    let fresh_opts = options(Vec::new());
    let now = 500_000_i64;
    let fresh_schedule = TokenRefreshSchedule::new(now + 10 * 60_000);
    let outcome = flows
        .ensure_fresh_account(&fresh_opts, &target, fresh_schedule, || now)
        .await
        .expect("fresh token needs no refresh");
    assert_eq!(outcome, RefreshOutcome::Fresh);

    // 2. Inside 3-minute pre-expiry skew: sends `account/read { refreshToken: true }` and clears
    //    any stale rejection on confirmed refresh.
    let ticket = flows.rejections().ticket();
    assert!(
        flows
            .rejections()
            .report(target.instance_id.as_str(), ticket, true)
    );
    assert!(flows.rejections().contains(target.instance_id.as_str()));

    let refresh_entries = session(vec![
        expect(json!({"id": 2, "method": "account/read", "params": {"refreshToken": true}})),
        emit(json!({"id": 2, "result": {
            "account": {"type": "chatgpt", "email": "person@example.com", "planType": "pro"},
            "requiresOpenaiAuth": true
        }})),
    ]);
    let refresh_opts = options(refresh_entries);
    let skew_schedule = TokenRefreshSchedule::new(now + 60_000);
    let outcome = flows
        .ensure_fresh_account(&refresh_opts, &target, skew_schedule, || now)
        .await
        .expect("proactive refresh succeeds");
    assert_eq!(
        outcome,
        RefreshOutcome::Refreshed {
            email: Some("person@example.com".into()),
        }
    );
    assert!(
        !flows.rejections().contains(target.instance_id.as_str()),
        "confirmed refresh clears earlier credential rejection"
    );

    // 3. Transient failure while still unexpired: keeps running until next tick.
    let transient_entries = session(vec![
        expect(json!({"id": 2, "method": "account/read", "params": {"refreshToken": true}})),
        emit(
            json!({"id": 2, "error": {"code": -32000, "message": "HTTP 503 temporarily_unavailable"}}),
        ),
    ]);
    let transient_opts = options(transient_entries);
    let outcome = flows
        .ensure_fresh_account(&transient_opts, &target, skew_schedule, || now)
        .await
        .expect("transient error before expiry falls back to unexpired token");
    assert!(
        matches!(
            outcome,
            RefreshOutcome::StillValidAfterTransientError { .. }
        ),
        "{outcome:?}"
    );

    // 4. Permanent auth error before expiry: fails immediately (no fallback).
    let permanent_entries = session(vec![
        expect(json!({"id": 2, "method": "account/read", "params": {"refreshToken": true}})),
        emit(json!({"id": 2, "error": {"code": 401, "message": "invalid_grant"}})),
    ]);
    let permanent_opts = options(permanent_entries);
    let err = flows
        .ensure_fresh_account(&permanent_opts, &target, skew_schedule, || now)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("renew"), "{err}");

    // 5. Transient error when already expired: fails (cannot keep using an expired token).
    let expired_entries = session(vec![
        expect(json!({"id": 2, "method": "account/read", "params": {"refreshToken": true}})),
        emit(json!({"id": 2, "error": {"code": -32000, "message": "HTTP 503 server_error"}})),
    ]);
    let expired_opts = options(expired_entries);
    let expired_schedule = TokenRefreshSchedule::new(now - 1_000);
    let err = flows
        .ensure_fresh_account(&expired_opts, &target, expired_schedule, || now)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("renew"), "{err}");
}

/// The probe handshake plus a ChatGPT sign-in Codex reads back (the PC1 shape, 2026-12-07).
#[cfg(unix)]
fn probe_chatgpt_ready() -> Vec<Entry> {
    let mut e = probe_api_key_ready();
    for entry in &mut e {
        if let Entry::EmitInbound { frame, .. } = entry
            && frame["id"] == json!(2)
        {
            frame["result"] = json!({"account": {"type": "chatgpt", "email": "person@example.com",
                "planType": "pro"}, "requiresOpenaiAuth": true});
        }
        // No config: the probe reads no rate limits (they need a native OpenAI config).
        if let Entry::EmitInbound { frame, .. } = entry
            && frame["id"] == json!(3)
        {
            *frame = json!({"id": 3, "error": {"code": -32603, "message": "no config"}});
        }
    }
    e
}

/// Codex refreshing a ChatGPT sign-in on `account/read {refreshToken: true}`, with `reply`.
#[cfg(unix)]
fn refresh_answers(reply: Value) -> Vec<Entry> {
    let mut reply = reply;
    reply["id"] = json!(2);
    session(vec![
        expect(json!({"id": 2, "method": "account/read", "params": {"refreshToken": true}})),
        emit(reply),
    ])
}

/// PC1 2026-12-07: one refused turn marked a signed-in ChatGPT Codex as not signed in, and every
/// probe kept saying so until a later turn completed. A probe that reads a ChatGPT sign-in now
/// confirms it by asking Codex to refresh it; a confirmed refresh clears the mark.
#[cfg(unix)]
#[tokio::test]
async fn a_refused_turn_on_a_chatgpt_sign_in_clears_once_the_probe_confirms_the_sign_in() {
    use goat2_contracts::{ServerProviderAuthStatus, ServerProviderState};
    let (_multi, options) = Multi::new(
        "refused-chatgpt",
        vec![
            session_with_refused_key(None),
            probe_chatgpt_ready(),
            refresh_answers(json!({"result": {"account": {"type": "chatgpt",
                "email": "person@example.com", "planType": "pro"}, "requiresOpenaiAuth": true}})),
            probe_chatgpt_ready(),
        ],
    );
    let f = CodexEngineFactory::new(options);
    let mut h = start_turn_on(&f).await;
    until_finished(&mut h).await;
    h.session.shutdown().await;

    let target = default_target();
    let p = f.probe_instance(&target).await.unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
    assert_eq!(p.auth.status, ServerProviderAuthStatus::Authenticated);
    assert_eq!(p.auth.auth_type.as_deref(), Some("chatgpt"));
    // The mark is gone: the next probe asks Codex for no refresh (its transcript has none).
    let p = f.probe_instance(&target).await.unwrap();
    assert_eq!(p.status, ServerProviderState::Ready, "{:?}", p.message);
}

/// A refresh Codex refuses keeps the sign-in rejected.
#[cfg(unix)]
#[tokio::test]
async fn a_refused_turn_on_a_chatgpt_sign_in_stays_rejected_when_the_refresh_fails() {
    use goat2_contracts::{ServerProviderAuthStatus, ServerProviderState};
    let (_multi, options) = Multi::new(
        "refused-chatgpt-refresh-fails",
        vec![
            session_with_refused_key(None),
            probe_chatgpt_ready(),
            refresh_answers(json!({"error": {"code": 401, "message": "invalid_grant"}})),
        ],
    );
    let f = CodexEngineFactory::new(options);
    let mut h = start_turn_on(&f).await;
    until_finished(&mut h).await;
    h.session.shutdown().await;

    let p = f.probe_instance(&default_target()).await.unwrap();
    assert_eq!(p.status, ServerProviderState::Error, "{:?}", p.message);
    assert_eq!(p.auth.status, ServerProviderAuthStatus::Unauthenticated);
    assert_eq!(p.auth.label.as_deref(), Some("Sign-in rejected"));
}

/// v1 provider.auth.complete: a ChatGPT browser sign-in whose URL names Codex's loopback login
/// server accepts the address the browser came back to; GOAT sends only an address of the running
/// sign-in, once, to that server on 127.0.0.1 (following its redirect to the success page), and
/// answers verifying. A local listener stands in for Codex's login server.
#[tokio::test]
async fn a_pasted_callback_address_finishes_a_chatgpt_browser_sign_in() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = server.local_addr().unwrap().port();
    let url = format!(
        "https://auth.openai.com/oauth/authorize?client_id=codex&redirect_uri=http%3A%2F%2Flocalhost%3A{port}%2Fauth%2Fcallback&state=s1"
    );
    // After login/start Codex waits (here: for an account read that never comes).
    let mut entries = session(login_started(
        2,
        "chatgpt",
        json!({"type": "chatgpt", "loginId": "login-1", "authUrl": url}),
    ));
    entries.push(expect(json!({"id": 99, "method": "never", "params": {}})));
    let requests = tokio::spawn(async move {
        let mut seen = Vec::new();
        for answer in [
            "HTTP/1.1 302 Found\r\nLocation: /success\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n",
        ] {
            let (mut stream, _) = server.accept().await.unwrap();
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).await.unwrap();
                head.push(byte[0]);
            }
            let line = String::from_utf8(head).unwrap();
            seen.push(line.lines().next().unwrap().to_owned());
            stream.write_all(answer.as_bytes()).await.unwrap();
        }
        seen
    });
    let mut opts = options(entries);
    // This test binds its mock HTTP server inside the test runner rather than fake_codex.
    opts.verify_callback_owner = false;
    let f = CodexEngineFactory::new(opts);
    let (tx, mut updates) = mpsc::unbounded_channel();
    let started = f
        .auth_start(&default_target(), Some("chatgpt".into()), tx)
        .await
        .unwrap();
    let flow = started.flow_id.clone().unwrap();
    let waiting = next(&mut updates).await.unwrap();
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
        let refused = f.auth_complete(&target, &flow, &wrong).await.unwrap_err();
        assert!(refused.to_string().contains("does not belong"), "{refused}");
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
    let verifying = f.auth_complete(&target, &flow, &pasted).await.unwrap();
    assert_eq!(verifying.phase, ProviderAuthPhase::Verifying);
    assert_eq!(
        next(&mut updates).await.unwrap().phase,
        ProviderAuthPhase::Verifying
    );
    let seen = tokio::time::timeout(Duration::from_secs(10), requests)
        .await
        .expect("the login server was asked in time")
        .unwrap();
    assert_eq!(
        seen,
        vec![
            "GET /auth/callback?code=c1&state=s1 HTTP/1.1".to_owned(),
            "GET /success HTTP/1.1".to_owned(),
        ]
    );
    f.auth_cancel(&target, &flow).await.unwrap();
}

/// Production default (`verify_callback_owner: true`) refuses to write any OAuth code to a
/// loopback listener owned by another process, even while the Codex child is still alive (P1-1).
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tokio::test]
async fn auth_complete_refuses_foreign_listener_with_zero_bytes_written() {
    use tokio::io::AsyncReadExt;

    // Bound by the test runner process (different PID/pgid from fake_codex child).
    let foreign_server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = foreign_server.local_addr().unwrap().port();
    let auth_url = format!(
        "https://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A{port}%2Fauth%2Fcallback&state=s1"
    );
    let mut entries = session(vec![
        expect(json!({"id": 2, "method": "account/login/start", "params": {"type": "chatgpt"}})),
        emit(json!({"id": 2, "result": {"type": "chatgpt", "loginId": "l1", "authUrl": auth_url}})),
    ]);
    entries.push(expect(json!({"id": 99, "method": "never", "params": {}})));

    let received_bytes = tokio::spawn(async move {
        let Ok(Ok((mut stream, _))) =
            tokio::time::timeout(Duration::from_secs(5), foreign_server.accept()).await
        else {
            return 0usize;
        };
        let mut buf = [0u8; 64];
        match tokio::time::timeout(Duration::from_millis(500), stream.read(&mut buf)).await {
            Ok(Ok(n)) => n,
            _ => 0,
        }
    });

    // Production default: verify_callback_owner == true.
    let f = CodexEngineFactory::new(options(entries));
    let (tx, mut updates) = mpsc::unbounded_channel();
    let started = f
        .auth_start(&default_target(), Some("chatgpt".into()), tx)
        .await
        .unwrap();
    let flow = started.flow_id.clone().unwrap();
    let _waiting = next(&mut updates).await.unwrap();

    let pasted = format!("http://localhost:{port}/auth/callback?code=secret-code&state=s1");
    let err = f
        .auth_complete(&default_target(), &flow, &pasted)
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("could not finish"),
        "expected refusal for foreign listener, got: {err}"
    );
    assert_eq!(
        received_bytes.await.unwrap(),
        0,
        "zero bytes of the OAuth code may be written to a foreign listener"
    );
    f.auth_cancel(&default_target(), &flow).await.unwrap();
}

/// A refresh during a running sign-in on the same instance would start a second Codex on the
/// instance home while the sign-in's Codex may still write its credentials. The refresh is refused
/// as a passing condition instead (its transcript would answer a refreshed account).
#[tokio::test]
async fn a_refresh_during_a_running_sign_in_is_refused_without_starting_codex() {
    use goat2_engine_codex::auth::{AuthFlows, RefreshErrorKind};
    let flows = AuthFlows::default();
    let target = default_target();
    let opts = options(session(vec![
        expect(json!({"id": 2, "method": "account/read", "params": {"refreshToken": true}})),
        emit(json!({"id": 2, "result": {
            "account": {"type": "chatgpt", "email": "person@example.com", "planType": "pro"},
            "requiresOpenaiAuth": true
        }})),
    ]));
    let (tx, mut updates) = mpsc::unbounded_channel();
    let started = flows
        .start(&opts, &target, Some("api-key".into()), tx)
        .await
        .unwrap();
    let flow = started.flow_id.clone().unwrap();
    assert_eq!(
        next(&mut updates).await.unwrap().phase,
        ProviderAuthPhase::Waiting
    );

    let refused = flows.refresh_account(&opts, &target).await.unwrap_err();
    assert_eq!(refused.0, RefreshErrorKind::Transient);
    assert_eq!(refused.1, "Provider setup is already in progress.");
    assert!(!flows.confirm_sign_in(&opts, &target).await);

    flows.cancel(&opts, &target, &flow).await.unwrap();
    assert_eq!(
        next(&mut updates).await.unwrap().phase,
        ProviderAuthPhase::Cancelled
    );
    assert!(next(&mut updates).await.is_none());
}

/// A pasted address whose sign-in ends while the address is still being delivered (here: the
/// sign-in is cancelled by the login server before it answers) must not put a verifying state on
/// the stream after the terminal one; the stream ends with the terminal state.
#[tokio::test]
async fn a_pasted_address_never_sends_verifying_after_the_sign_in_ended() {
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = server.local_addr().unwrap().port();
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
    // This test binds its mock HTTP server inside the test runner rather than fake_codex.
    opts.verify_callback_owner = false;
    let f = Arc::new(CodexEngineFactory::new(opts));
    let target = default_target();
    let (tx, mut updates) = mpsc::unbounded_channel();
    let started = f
        .auth_start(&target, Some("chatgpt".into()), tx)
        .await
        .unwrap();
    let flow = started.flow_id.clone().unwrap();
    assert_eq!(
        next(&mut updates).await.unwrap().phase,
        ProviderAuthPhase::Waiting
    );
    let server_task = {
        let f = Arc::clone(&f);
        let target = target.clone();
        let flow = flow.clone();
        tokio::spawn(async move {
            let (mut stream, _) = server.accept().await.unwrap();
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).await.unwrap();
                head.push(byte[0]);
            }
            // The sign-in ends before the login server answers the delivered address.
            f.auth_cancel(&target, &flow).await.unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                .await
                .unwrap();
        })
    };
    let pasted = format!("http://localhost:{port}/auth/callback?code=c1&state=s1");
    let _ = f.auth_complete(&target, &flow, &pasted).await;
    server_task.await.unwrap();
    let mut rest = Vec::new();
    while let Some(s) = next(&mut updates).await {
        rest.push(s.phase);
    }
    assert_eq!(rest, vec![ProviderAuthPhase::Cancelled]);
}
