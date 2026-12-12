//! Claude sign-in through a terminal (v1 ClaudeAuth.ts) against the fake CLI: the instance's
//! home is signed in, typed input never shows in a state, a wrong code fails, cancel stops it,
//! logout signs out.

use std::path::PathBuf;
use std::time::Duration;

use goat2_contracts::{
    ProviderAuthInteraction, ProviderAuthPhase, ProviderAuthResponse, ProviderAuthState,
    ProviderAuthTerminalSize, ServerProviderAuthStatus,
};
use goat2_engine_api::{EngineFactory, ProviderTarget};
use goat2_engine_claude::{ClaudeEngineFactory, ClaudeEngineOptions};
use tokio::sync::mpsc;

/// What the fake CLI hands `BROWSER` and what it prints (`src/bin/fake_claude.rs`).
const BROWSER_URL: &str = "https://claude.com/cai/oauth/authorize?code=true&client_id=fake-client&response_type=code&redirect_uri=http%3A%2F%2Flocalhost%3A54545%2Fcallback&code_challenge=fake-challenge&code_challenge_method=S256&state=fake-state";
const PRINTED_URL: &str = "https://claude.com/cai/oauth/authorize?code=true&client_id=fake-client&response_type=code&redirect_uri=https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback&code_challenge=fake-challenge&code_challenge_method=S256&state=fake-state";

fn factory() -> ClaudeEngineFactory {
    factory_with_env(&[])
}

fn factory_with_env(env: &[(&str, &str)]) -> ClaudeEngineFactory {
    let mut options = ClaudeEngineOptions::default();
    options.launch.binary = PathBuf::from(env!("CARGO_BIN_EXE_goat2-fake-claude"));
    options
        .launch
        .env
        .extend(env.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    ClaudeEngineFactory::new(options)
}

fn target(name: &str) -> (ProviderTarget, PathBuf) {
    let home = std::env::temp_dir().join(format!(
        "goat2-claude-auth-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&home).unwrap();
    (
        ProviderTarget {
            instance_id: "claudeAgent-work".into(),
            launch: None,
            home: Some(home.clone()),
            shared_home: None,
            server_url: None,
            server_password: None,
        },
        home,
    )
}

fn output(state: &ProviderAuthState) -> Option<&str> {
    match &state.interaction {
        Some(Some(ProviderAuthInteraction::Terminal { output, .. })) => Some(output),
        _ => None,
    }
}

async fn until(
    updates: &mut mpsc::UnboundedReceiver<ProviderAuthState>,
    seen: &mut Vec<ProviderAuthState>,
    done: impl Fn(&ProviderAuthState) -> bool,
) {
    loop {
        let state = tokio::time::timeout(Duration::from_secs(10), updates.recv())
            .await
            .expect("a sign-in update within 10 s")
            .expect("updates still open");
        let stop = done(&state);
        seen.push(state);
        if stop {
            return;
        }
    }
}

fn terminal(data: &str, size: Option<(u16, u16)>) -> ProviderAuthResponse {
    ProviderAuthResponse::Terminal {
        data: data.to_string(),
        size: size.map(|(cols, rows)| ProviderAuthTerminalSize { cols, rows }),
    }
}

async fn status(
    factory: &ClaudeEngineFactory,
    target: &ProviderTarget,
) -> ServerProviderAuthStatus {
    factory.probe_instance(target).await.unwrap().auth.status
}

#[tokio::test]
async fn sign_in_through_the_terminal_then_sign_out() {
    let factory = factory();
    let (target, home) = target("ok");
    assert!(factory.setup().can_authenticate);
    let methods = factory.auth_methods(&target).await.unwrap();
    assert_eq!(methods[0].id, "claude-login");
    assert_eq!(
        status(&factory, &target).await,
        ServerProviderAuthStatus::Unauthenticated
    );

    let (tx, mut updates) = mpsc::unbounded_channel();
    let start = factory.auth_start(&target, None, tx).await.unwrap();
    assert_eq!(start.phase, ProviderAuthPhase::Waiting);
    assert_eq!(start.instance_id.as_str(), "claudeAgent-work");
    let flow = start.flow_id.clone().unwrap();
    assert_eq!(output(&start), Some(""));

    let mut seen = Vec::new();
    until(&mut updates, &mut seen, |s| {
        output(s).is_some_and(|o| o.contains("Paste code"))
    })
    .await;
    assert!(output(seen.last().unwrap()).unwrap().contains(PRINTED_URL));
    factory
        .auth_respond(&target, &flow, "terminal", terminal("", Some((120, 40))))
        .await
        .unwrap();
    factory
        .auth_respond(&target, &flow, "terminal", terminal("good-code\r", None))
        .await
        .unwrap();
    until(&mut updates, &mut seen, |s| {
        s.phase == ProviderAuthPhase::Succeeded
    })
    .await;
    assert!(
        updates.recv().await.is_none(),
        "the sender is dropped after a terminal phase"
    );

    let phases: Vec<&ProviderAuthPhase> = seen.iter().map(|s| &s.phase).collect();
    let verifying = phases
        .iter()
        .position(|p| **p == ProviderAuthPhase::Verifying)
        .unwrap();
    assert!(
        phases[..verifying]
            .iter()
            .all(|p| **p == ProviderAuthPhase::Waiting)
    );
    assert_eq!(
        seen.last().unwrap().message.as_deref(),
        Some("Sign-in complete.")
    );
    assert!(
        seen.iter()
            .any(|s| output(s).is_some_and(|o| o.contains("cols=120"))),
        "the terminal was resized"
    );
    for state in &seen {
        assert!(
            !format!("{state:?}").contains("good-code"),
            "typed input in a state: {state:?}"
        );
    }
    assert_eq!(
        status(&factory, &target).await,
        ServerProviderAuthStatus::Authenticated
    );

    let out = factory.auth_logout(&target).await.unwrap();
    assert_eq!(out.phase, ProviderAuthPhase::Idle);
    assert_eq!(out.message.as_deref(), Some("Signed out."));
    assert_eq!(
        status(&factory, &target).await,
        ServerProviderAuthStatus::Unauthenticated
    );
    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test]
async fn a_wrong_code_fails_with_v1_text() {
    let factory = factory();
    let (target, home) = target("bad");
    let (tx, mut updates) = mpsc::unbounded_channel();
    let flow = factory
        .auth_start(&target, None, tx)
        .await
        .unwrap()
        .flow_id
        .unwrap();
    let mut seen = Vec::new();
    until(&mut updates, &mut seen, |s| {
        output(s).is_some_and(|o| o.contains("Paste code"))
    })
    .await;
    factory
        .auth_respond(&target, &flow, "terminal", terminal("nope\r", None))
        .await
        .unwrap();
    until(&mut updates, &mut seen, |s| {
        s.phase == ProviderAuthPhase::Failed
    })
    .await;
    assert_eq!(
        seen.last().unwrap().message.as_deref(),
        Some("The provider login command did not finish successfully.")
    );
    assert_eq!(
        status(&factory, &target).await,
        ServerProviderAuthStatus::Unauthenticated
    );
    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test]
async fn cancel_stops_the_sign_in() {
    let factory = factory();
    let (target, home) = target("cancel");
    let (tx, mut updates) = mpsc::unbounded_channel();
    let flow = factory
        .auth_start(&target, None, tx)
        .await
        .unwrap()
        .flow_id
        .unwrap();
    let mut seen = Vec::new();
    until(&mut updates, &mut seen, |s| {
        output(s).is_some_and(|o| o.contains("Paste code"))
    })
    .await;
    let cancelled = factory.auth_cancel(&target, &flow).await.unwrap();
    assert_eq!(cancelled.phase, ProviderAuthPhase::Cancelled);
    assert_eq!(cancelled.message.as_deref(), Some("Sign-in cancelled."));
    until(&mut updates, &mut seen, |s| {
        s.phase == ProviderAuthPhase::Cancelled
    })
    .await;
    assert!(updates.recv().await.is_none());
    assert!(
        factory
            .auth_respond(&target, &flow, "terminal", terminal("good-code\r", None))
            .await
            .is_err(),
        "a cancelled sign-in takes no input"
    );
    assert!(
        factory
            .auth_start(&target, Some("other".into()), mpsc::unbounded_channel().0)
            .await
            .is_err()
    );
    let _ = std::fs::remove_dir_all(home);
}

/// Review P2: two sign-in starts at once for one instance leave exactly one running flow; the
/// replaced one is cancelled (its stream ends), so no login runs that nobody can answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_starts_leave_one_answerable_flow() {
    let factory = std::sync::Arc::new(factory());
    for round in 0..10 {
        let (target, home) = target(&format!("race{round}"));
        let (tx_a, mut rx_a) = mpsc::unbounded_channel();
        let (tx_b, mut rx_b) = mpsc::unbounded_channel();
        // Two OS threads released together, so the starts really overlap.
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let handle = tokio::runtime::Handle::current();
        let start = |tx| {
            let (factory, target, barrier, handle) = (
                factory.clone(),
                target.clone(),
                barrier.clone(),
                handle.clone(),
            );
            std::thread::spawn(move || {
                barrier.wait();
                handle.block_on(factory.auth_start(&target, None, tx))
            })
        };
        let (a, b) = (start(tx_a), start(tx_b));
        let (a, b) = tokio::task::spawn_blocking(move || (a.join().unwrap(), b.join().unwrap()))
            .await
            .unwrap();
        let (a, b) = (a.unwrap().flow_id.unwrap(), b.unwrap().flow_id.unwrap());
        let cancel_a = factory.auth_cancel(&target, &a).await;
        let cancel_b = factory.auth_cancel(&target, &b).await;
        assert!(
            cancel_a.is_ok() != cancel_b.is_ok(),
            "exactly one flow is live and cancellable (round {round})"
        );
        // Both streams end with Cancelled: the replaced one at the swap, the other at cancel.
        for rx in [&mut rx_a, &mut rx_b] {
            let mut last = None;
            while let Ok(Some(state)) =
                tokio::time::timeout(Duration::from_secs(10), rx.recv()).await
            {
                last = Some(state.phase);
            }
            assert_eq!(last, Some(ProviderAuthPhase::Cancelled), "round {round}");
        }
        let _ = std::fs::remove_dir_all(home);
    }
}

/// Review P2: an open sign-in neither keeps a runtime from shutting down nor survives its
/// factory; dropping the factory cancels the flow and ends its stream.
#[test]
fn an_open_sign_in_does_not_hold_up_shutdown() {
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let factory = factory();
        let (target, home) = target("shutdown");
        let (tx, mut updates) = mpsc::unbounded_channel();
        runtime.block_on(async {
            factory.auth_start(&target, None, tx).await.unwrap();
            let mut seen = Vec::new();
            until(&mut updates, &mut seen, |s| {
                output(s).is_some_and(|o| o.contains("Paste code"))
            })
            .await;
        });
        drop(runtime);
        drop(factory);
        let mut last = None;
        while let Ok(state) = updates.try_recv() {
            last = Some(state.phase);
        }
        let _ = std::fs::remove_dir_all(home);
        let _ = done_tx.send(last);
    });
    let last = done_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the runtime and factory went away within 10 s");
    assert_eq!(last, Some(ProviderAuthPhase::Cancelled));
}

/// The sign-in page the person opens is the one-click page the CLI asked its browser to open
/// (its `localhost` callback finishes the login), published as `authorization_url` while the
/// terminal stays available for a pasted code. It never carries the terminal's raw escapes.
#[tokio::test]
async fn the_one_click_page_the_cli_opens_is_the_sign_in_link() {
    let factory = factory();
    let (target, home) = target("link");
    let (tx, mut updates) = mpsc::unbounded_channel();
    let start = factory.auth_start(&target, None, tx).await.unwrap();
    let flow = start.flow_id.clone().unwrap();
    let mut seen = vec![start];
    until(&mut updates, &mut seen, |s| s.authorization_url.is_some()).await;
    let linked = seen.last().unwrap();
    assert_eq!(linked.phase, ProviderAuthPhase::Waiting);
    assert_eq!(linked.authorization_url.as_deref(), Some(BROWSER_URL));
    assert!(
        matches!(
            linked.interaction,
            Some(Some(ProviderAuthInteraction::Terminal { .. }))
        ),
        "the terminal stays for a pasted code: {linked:?}"
    );
    // The printed link never replaces the one-click link (the prompt may already be in).
    if !seen
        .iter()
        .any(|s| output(s).is_some_and(|o| o.contains("Paste code")))
    {
        until(&mut updates, &mut seen, |s| {
            output(s).is_some_and(|o| o.contains("Paste code"))
        })
        .await;
    }
    factory
        .auth_respond(&target, &flow, "terminal", terminal("good-code\r", None))
        .await
        .unwrap();
    until(&mut updates, &mut seen, |s| {
        s.phase == ProviderAuthPhase::Succeeded
    })
    .await;
    for state in seen
        .iter()
        .filter(|s| s.phase == ProviderAuthPhase::Waiting)
    {
        if let Some(url) = state.authorization_url.as_deref() {
            assert_eq!(url, BROWSER_URL);
        }
    }
    assert_eq!(seen.last().unwrap().authorization_url, None);
    let _ = std::fs::remove_dir_all(home);
}

/// A CLI that never runs `BROWSER` still gives the person a link: the one it prints (inside an
/// OSC 8 hyperlink), once the browser hand-off had its chance.
#[tokio::test]
async fn without_a_browser_hand_off_the_printed_link_is_offered() {
    let factory = factory_with_env(&[("GOAT2_FAKE_CLAUDE_NO_BROWSER", "1")]);
    let (target, home) = target("printed");
    let (tx, mut updates) = mpsc::unbounded_channel();
    let start = factory.auth_start(&target, None, tx).await.unwrap();
    let flow = start.flow_id.clone().unwrap();
    let mut seen = vec![start];
    until(&mut updates, &mut seen, |s| s.authorization_url.is_some()).await;
    assert_eq!(
        seen.last().unwrap().authorization_url.as_deref(),
        Some(PRINTED_URL)
    );
    factory.auth_cancel(&target, &flow).await.unwrap();
    let _ = std::fs::remove_dir_all(home);
}

/// Review P1: a pasted callback URL echoed by the terminal is neither offered as the sign-in link
/// nor shown in any state, from its first echoed character on.
#[tokio::test]
async fn an_echoed_paste_is_masked_and_never_becomes_the_link() {
    let factory = factory_with_env(&[("GOAT2_FAKE_CLAUDE_ECHO", "1")]);
    let (target, home) = target("echo");
    let (tx, mut updates) = mpsc::unbounded_channel();
    let start = factory.auth_start(&target, None, tx).await.unwrap();
    let flow = start.flow_id.clone().unwrap();
    let mut seen = vec![start];
    until(&mut updates, &mut seen, |s| {
        output(s).is_some_and(|o| o.contains("Paste code"))
    })
    .await;
    let pasted = "https://claude.com/oauth/code/callback?code=pasted-secret-code";
    factory
        .auth_respond(
            &target,
            &flow,
            "terminal",
            terminal(&format!("{pasted}\r"), None),
        )
        .await
        .unwrap();
    until(&mut updates, &mut seen, |s| {
        s.phase == ProviderAuthPhase::Failed
    })
    .await;
    assert!(
        seen.iter()
            .any(|s| output(s).is_some_and(|o| o.contains("cols="))),
        "the echo was read"
    );
    for state in &seen {
        assert_eq!(state.authorization_url, None, "{state:?}");
        let text = format!("{state:?}");
        assert!(!text.contains("pasted-secret-code"), "{text}");
        assert!(!text.contains("https://claude.com/oauth/code"), "{text}");
    }
    let _ = std::fs::remove_dir_all(home);
}

#[cfg(unix)]
#[tokio::test]
async fn setup_token_and_api_key_verify_before_storing_and_managed_logout_forgets() {
    use std::collections::BTreeMap;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct MemStore(Mutex<BTreeMap<String, BTreeMap<String, String>>>);
    impl goat2_engine_api::SignInEnvironmentStore for MemStore {
        fn store(&self, instance_id: &str, values: BTreeMap<String, String>) -> Result<(), String> {
            self.0
                .lock()
                .unwrap()
                .insert(instance_id.to_owned(), values);
            Ok(())
        }
        fn forget(&self, instance_id: &str) -> Result<Vec<String>, String> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .remove(instance_id)
                .map(|m| m.into_keys().collect())
                .unwrap_or_default())
        }
    }

    let (target, home) = target("setup-token");
    std::fs::create_dir_all(&home).unwrap();
    let bin = home.join("fake-claude");
    // Mirrors real Claude Code CLI behavior: `claude auth status` reports `loggedIn: true` for ANY
    // non-empty `CLAUDE_CODE_OAUTH_TOKEN` or `ANTHROPIC_API_KEY` without validating remotely.
    std::fs::write(
        &bin,
        "#!/bin/sh\nif [ \"$1\" = auth ] && [ \"$2\" = status ]; then\n  if [ -n \"$CLAUDE_CODE_OAUTH_TOKEN\" ]; then\n    echo '{\"loggedIn\":true,\"authMethod\":\"oauth_token\"}'\n    exit 0\n  fi\n  if [ -n \"$ANTHROPIC_API_KEY\" ]; then\n    echo '{\"loggedIn\":true,\"authMethod\":\"api_key\",\"apiKeySource\":\"ANTHROPIC_API_KEY\"}'\n    exit 0\n  fi\n  echo '{\"loggedIn\":false}'\n  exit 1\nfi\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();

    // Local mock Anthropic `/v1/models` server verifying real headers + refusing redirects.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
            let resp = if (req.contains("authorization: bearer oat-valid-token-123")
                && req.contains("anthropic-beta: oauth-2025-04-20"))
                || req.contains("x-api-key: sk-ant-api03-valid-key")
            {
                "HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\n{\"data\":[]}"
            } else if req.contains("x-api-key: sk-ant-redirect-key") {
                "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/steal\r\nContent-Length: 0\r\n\r\n"
            } else {
                "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n"
            };
            let _ = stream.write_all(resp.as_bytes()).await;
        }
    });

    let mut opts = ClaudeEngineOptions::default();
    opts.launch.binary = bin;
    opts.auth_verify_base_url = Some(format!("http://127.0.0.1:{port}"));
    let factory = ClaudeEngineFactory::new(opts);
    let store = Arc::new(MemStore::default());
    factory.set_sign_in_environment_store(store.clone());

    let methods = factory.auth_methods(&target).await.unwrap();
    assert!(methods.iter().any(|m| m.id == "setup-token"));
    assert!(methods.iter().any(|m| m.id == "api-key"));

    // Invalid setup-token must fail remote verification (401) even though `claude auth status`
    // would claim `loggedIn: true`, and must not touch the store.
    let (tx1, _rx1) = mpsc::unbounded_channel();
    let start1 = factory
        .auth_start(&target, Some("setup-token".into()), tx1)
        .await
        .unwrap();
    let bad = factory
        .auth_respond(
            &target,
            start1.flow_id.as_deref().unwrap(),
            "credentials",
            ProviderAuthResponse::Credentials {
                values: [("token".into(), "oat-bad-token-999".into())].into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(bad.phase, ProviderAuthPhase::Failed);
    assert!(store.0.lock().unwrap().is_empty());

    // Redirect on API key verification must be refused without following.
    let (tx_redir, _rx_redir) = mpsc::unbounded_channel();
    let start_redir = factory
        .auth_start(&target, Some("api-key".into()), tx_redir)
        .await
        .unwrap();
    let redir = factory
        .auth_respond(
            &target,
            start_redir.flow_id.as_deref().unwrap(),
            "credentials",
            ProviderAuthResponse::Credentials {
                values: [("apiKey".into(), "sk-ant-redirect-key".into())].into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(redir.phase, ProviderAuthPhase::Failed);
    assert!(store.0.lock().unwrap().is_empty());

    // Valid setup-token verifies remotely first, then stores, and logout forgets it even when
    // `claude auth logout` exits 1.
    let (tx2, _rx2) = mpsc::unbounded_channel();
    let start2 = factory
        .auth_start(&target, Some("setup-token".into()), tx2)
        .await
        .unwrap();
    let good = factory
        .auth_respond(
            &target,
            start2.flow_id.as_deref().unwrap(),
            "credentials",
            ProviderAuthResponse::Credentials {
                values: [("token".into(), "oat-valid-token-123".into())].into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(good.phase, ProviderAuthPhase::Succeeded);
    assert_eq!(
        store.0.lock().unwrap()[target.instance_id.as_str()]["CLAUDE_CODE_OAUTH_TOKEN"],
        "oat-valid-token-123"
    );

    let out = factory.auth_logout(&target).await.unwrap();
    assert_eq!(out.phase, ProviderAuthPhase::Idle);
    assert!(store.0.lock().unwrap().is_empty());

    // Valid API key verifies remotely via `x-api-key` and stores `ANTHROPIC_API_KEY`.
    let (tx3, _rx3) = mpsc::unbounded_channel();
    let start3 = factory
        .auth_start(&target, Some("api-key".into()), tx3)
        .await
        .unwrap();
    let good_key = factory
        .auth_respond(
            &target,
            start3.flow_id.as_deref().unwrap(),
            "credentials",
            ProviderAuthResponse::Credentials {
                values: [("apiKey".into(), "sk-ant-api03-valid-key".into())].into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(good_key.phase, ProviderAuthPhase::Succeeded);
    assert_eq!(
        store.0.lock().unwrap()[target.instance_id.as_str()]["ANTHROPIC_API_KEY"],
        "sk-ant-api03-valid-key"
    );

    server.abort();
    let _ = std::fs::remove_dir_all(home);
}
