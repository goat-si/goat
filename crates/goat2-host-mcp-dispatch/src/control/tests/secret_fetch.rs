//! `secret.fetch` on a whole host: the vault access checks, the approval of one exact request, and the
//! way into the request rules. No test here reaches the network: every saved secret lacks a site, or
//! the call is refused earlier. The vault is the file vault in the host's temporary data folder.

use super::*;
use crate::auth::{ACTIVE_OUTSIDE_CLIENT, ClientTokenGrant, ClientTokenMode};
use crate::mcp::control_extended::{
    fit_secret_fetch_reply, handle_host, handle_secret_fetch_when, run_ended,
};
use crate::secrets::vault::items::{ApiKeyPayload, VaultItem, VaultPayload};
use crate::secrets::{CreateManagedSecretInput, ManagedSecretsVault, system_clock};
use goat2_contracts::VaultAgentAccessPolicy;

const PATH: &str = "secret.fetch";

fn call_args() -> Value {
    json!({
        "secret": "SHOP_KEY",
        "url": "https://api.example.invalid/v1/items?q=private-query",
        "method": "POST",
        "headers": {"Authorization": "Bearer {{secret}}", "X-Team": "private-header"},
        "username": "login-ada",
        "body": "private-body",
        "timeoutMs": 5000,
        "maxBytes": 1000,
        "clientRequestId": "fetch-1",
    })
}

fn vault_of(host: &Host) -> ManagedSecretsVault {
    ManagedSecretsVault::open(host.options().data_dir.join("secrets"), system_clock()).unwrap()
}

/// An API key without a site.
fn save_key(host: &Host, name: &str, access: VaultAgentAccessPolicy) {
    let key = ApiKeyPayload {
        value: "shop-canary-value-123456".into(),
        allowed_hosts: Vec::new(),
    };
    let item = VaultItem {
        name: name.into(),
        domain: None,
        access,
        payload: VaultPayload::ApiKey(key),
    };
    let scope = goat2_contracts::SecretScope::Global;
    vault_of(host).create_item(scope, None, item).unwrap();
}

/// A value from before there were rules.
fn save_raw(host: &Host, name: &str) {
    let raw = CreateManagedSecretInput {
        name: name.into(),
        scope: goat2_contracts::SecretScope::Global,
        domain: None,
        description: None,
        value: goat2_contracts::SecretPlaintext::new("shop-canary-value-123456"),
    };
    vault_of(host).create(raw).unwrap();
}

async fn person_run(mode: RuntimeMode) -> (Host, tempfile::TempDir, ThreadId, Caller) {
    let (host, codex, dir) = make_host(sample_probe(None, vec![])).await;
    let cwd = dir.path().display().to_string();
    let (id, caller) = start_person_run(&host, &codex, "secret-fetch", mode, &cwd).await;
    // Even with this rule nothing but an enforced session skips the card.
    save_key(&host, "SHOP_KEY", VaultAgentAccessPolicy::AutoUse);
    (host, dir, id, caller)
}

async fn fetch(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    handle_host(host, caller, PATH, args)
        .await
        .expect("handled")
}

/// Calls as an agent does: a person approves the card, and the same call is made again.
async fn fetch_approved(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let id = needs_human_id(fetch(host, caller, args.clone()).await, PATH);
    resolve_request(host, &caller.thread_id, &id, RequestOutcome::Accept).await;
    fetch(host, caller, args).await
}

/// Without the Vault fence no mode lets an agent use a saved secret on its own.
#[tokio::test]
async fn full_access_asks_a_person_for_every_request() {
    let (host, _dir, id, caller) = person_run(RuntimeMode::FullAccess).await;
    let first = needs_human_id(fetch(&host, &caller, call_args()).await, PATH);
    resolve_request(&host, &id, &first, RequestOutcome::Accept).await;
    let mut next = call_args();
    next["clientRequestId"] = json!("fetch-2");
    let second = needs_human_id(fetch(&host, &caller, next.clone()).await, PATH);
    assert_ne!(first, second);
    assert_eq!(opened_grant_requests(&host, &id).len(), 2);
    resolve_request(&host, &id, &second, RequestOutcome::Decline).await;
    let (code, _, _) = err_parts(fetch(&host, &caller, next).await);
    assert_eq!(code, ErrorCode::PermissionDenied);
}

/// The part of the gate that an enforced session reaches, on every system.
#[tokio::test]
async fn only_the_sealed_rule_lets_an_agent_go_without_a_card() {
    use VaultAgentAccessPolicy::{AlwaysAskOnce, AskEveryTime, NeverShare};
    let (host, _dir, _id, _caller) = person_run(RuntimeMode::FullAccess).await;
    save_key(&host, "ASK_KEY", AskEveryTime);
    save_key(&host, "ONCE_KEY", AlwaysAskOnce);
    save_key(&host, "NEVER_KEY", NeverShare);
    save_raw(&host, "RAW_KEY");
    let secrets = host.options().data_dir.join("secrets");
    let digest = "a".repeat(64);
    for (name, alone) in [
        ("SHOP_KEY", true),
        ("ASK_KEY", false),
        ("ONCE_KEY", false),
        ("NEVER_KEY", false),
        ("RAW_KEY", false),
        ("NO_SUCH_KEY", false),
    ] {
        let target = format!(
            "{digest}
GET
api.example
{name}"
        );
        let allowed = crate::control::gate::owner_allows_alone(&secrets, Some(&target));
        assert_eq!(allowed, alone, "{name}");
    }
    let allowed = |target| crate::control::gate::owner_allows_alone(&secrets, target);
    assert!(!allowed(None) && !allowed(Some("SHOP_KEY")));
}

#[tokio::test]
async fn a_secret_that_is_never_shared_is_refused_without_asking_a_person() {
    let (host, _dir, id, caller) = person_run(RuntimeMode::FullAccess).await;
    save_key(&host, "NEVER_KEY", VaultAgentAccessPolicy::NeverShare);
    let mut args = call_args();
    args["secret"] = json!("NEVER_KEY");
    let (code, reason, _) = err_parts(fetch(&host, &caller, args).await);
    assert_eq!(
        (code, &*reason),
        (ErrorCode::PermissionDenied, "secret_never_shared")
    );
    assert!(opened_grant_requests(&host, &id).is_empty());
}

#[tokio::test]
async fn the_handler_reaches_the_request_rules_and_stops_at_a_secret_without_a_site() {
    let (host, _dir, _id, caller) = person_run(RuntimeMode::FullAccess).await;
    let (code, reason, message) = err_parts(fetch_approved(&host, &caller, call_args()).await);
    assert_eq!(code, ErrorCode::PermissionDenied);
    assert_eq!(reason, "host_not_allowed");
    assert!(!message.contains("shop-canary"), "{message}");

    // The other stable codes come from the same rules. A call that cannot be shown on a card is
    // refused without one.
    for (field, value, expected, asks) in [
        ("url", json!("not a url"), "invalid_url", false),
        (
            "url",
            json!("http://api.example.invalid/"),
            "invalid_url",
            true,
        ),
        ("method", json!("TRACE"), "method_not_allowed", false),
        ("body", json!("{{secret}}"), "placeholder_refused", true),
        ("secret", json!("NO_SUCH_KEY"), "host_not_allowed", true),
        ("followRedirects", json!(true), "invalid_params", false),
        ("timeoutMs", json!(1), "invalid_params", false),
    ] {
        let mut args = call_args();
        args[field] = value;
        let result = if asks {
            fetch_approved(&host, &caller, args).await
        } else {
            fetch(&host, &caller, args).await
        };
        let (_, reason, _) = err_parts(result);
        assert_eq!(reason, expected, "{field}");
    }
}

#[tokio::test]
async fn an_outside_client_is_refused_before_anything_else() {
    let (host, _dir, id, caller) = person_run(RuntimeMode::Auto).await;
    let client = ClientTokenGrant {
        token_id: "tok_outside".into(),
        label: "outside".into(),
        mode: ClientTokenMode::FullAccess,
        scopes: vec![],
    };
    let refused = ACTIVE_OUTSIDE_CLIENT
        .scope(Some(client), async {
            let precheck =
                crate::mcp::control_extended::precheck_write(&host, &caller, PATH, &call_args())
                    .unwrap_err();
            [precheck, fetch(&host, &caller, call_args()).await]
        })
        .await;
    for result in refused {
        let (code, reason, _) = err_parts(result);
        assert_eq!(code, ErrorCode::Unauthenticated);
        assert_eq!(reason, "thread_credential_required");
    }
    assert!(opened_grant_requests(&host, &id).is_empty());
}

#[tokio::test]
async fn vault_use_turned_off_refuses_without_asking_a_person() {
    let (host, _dir, id, caller) = person_run(RuntimeMode::Auto).await;
    let refused = handle_secret_fetch_when(&host, &caller, call_args(), |_, _| false).await;
    let (code, reason, _) = err_parts(refused);
    assert_eq!(code, ErrorCode::PermissionDenied);
    assert_eq!(reason, "vault_use_disabled");
    assert!(opened_grant_requests(&host, &id).is_empty());
}

#[tokio::test]
async fn one_approval_covers_one_exact_request_and_shows_no_private_text() {
    let (host, _dir, id, caller) = person_run(RuntimeMode::Auto).await;
    let first = needs_human_id(fetch(&host, &caller, call_args()).await, PATH);

    let opened = host
        .store()
        .read_after(&id, 0)
        .unwrap()
        .into_iter()
        .find_map(|line| match line.event {
            LogEvent::RequestOpened(opened) if opened.request_id.as_str() == first => Some(opened),
            _ => None,
        })
        .expect("approval opened");
    let shown = serde_json::to_string(&opened).unwrap();
    for hidden in [
        "private-query",
        "private-header",
        "private-body",
        "login-ada",
        "Bearer",
        "/v1/items",
        "shop-canary",
    ] {
        assert!(!shown.contains(hidden), "{hidden} in {shown}");
    }
    let context = opened.context.as_deref().unwrap_or_default();
    for named in ["SHOP_KEY", "POST", "api.example.invalid"] {
        assert!(context.contains(named), "{named} not in {context}");
    }
    assert!(!shown.contains("acceptForSession") && !shown.contains("accept_for_session"));

    // Changing any part of the request asks again, before and after the approval.
    resolve_request(&host, &id, &first, RequestOutcome::Accept).await;
    let mut asked = std::collections::BTreeSet::from([first]);
    let changes = [
        ("secret", json!("OTHER_KEY")),
        (
            "url",
            json!("https://api.example.invalid/v1/items?q=changed"),
        ),
        ("method", json!("PUT")),
        ("headers", json!({"Authorization": "Token {{secret}}"})),
        ("username", json!("login-grace")),
        ("body", json!("changed-body")),
        ("timeoutMs", json!(6000)),
        ("maxBytes", json!(2000)),
        // The same request once more is a new send, so a person is asked again.
        ("clientRequestId", json!("fetch-2")),
    ];
    let expected = changes.len() + 1;
    for (field, value) in changes {
        let mut args = call_args();
        args[field] = value;
        asked.insert(needs_human_id(fetch(&host, &caller, args).await, PATH));
    }
    assert_eq!(asked.len(), expected);

    // The approved request passes the gate and reaches the request rules.
    let (_, reason, _) = err_parts(fetch(&host, &caller, call_args()).await);
    assert_eq!(reason, "host_not_allowed");
}

#[tokio::test]
async fn a_stopped_run_ends_the_wait_that_cancels_its_request() {
    use futures_util::FutureExt as _;
    let (host, _dir, id, caller) = person_run(RuntimeMode::FullAccess).await;
    let mut events = host.subscribe_secret_events();
    let mut ended = Box::pin(run_ended(&host, &caller, &mut events));
    assert!(ended.as_mut().now_or_never().is_none(), "the run is live");
    host.runtime_update(&id, |rt| rt.stopping = true);
    ended.await;
}

#[test]
fn a_long_body_is_cut_so_the_reply_keeps_its_status() {
    use goat2_host_ports::mcp::outbound::{WRITE_RECEIPT_HARD_MAX_BYTES, tool_result_with_policy};
    let reply = |body: String| {
        json!({
            "status": 201,
            "headers": {"content-type": "text/plain"},
            "finalUrl": "https://api.example.invalid/",
            "body": body,
            "truncated": false,
        })
    };
    let mut short = reply("hello \"you\"\n".into());
    let before = short.clone();
    fit_secret_fetch_reply(&mut short);
    assert_eq!(short, before);

    // Plain text, text that doubles in JSON, text that grows six times, and wide characters.
    for unit in ["a", "\"", "\u{1}", "한"] {
        let mut long = reply(unit.repeat(1_048_576 / unit.len()));
        fit_secret_fetch_reply(&mut long);
        assert_eq!(long["truncated"], true, "{unit:?}");
        let sent = tool_result_with_policy(SurfaceResult::ok(long), 8 * 1024, true).unwrap();
        let sent = serde_json::to_value(sent).unwrap();
        let text = sent["content"][0]["text"].as_str().unwrap();
        let text_len = text.len();
        assert!(text_len <= WRITE_RECEIPT_HARD_MAX_BYTES, "{unit:?}");
        assert!(
            text_len > WRITE_RECEIPT_HARD_MAX_BYTES - 4096,
            "{unit:?} {text_len}"
        );
        let sent: Value = serde_json::from_str(text).unwrap();
        assert_eq!(sent["value"]["status"], 201, "{unit:?}");
    }
}

/// What makes a session count as enforced, one piece at a time.
#[cfg(unix)]
pub(super) mod behind_the_fence {
    use goat2_engine_api::vault_fence::{FencedCommand, VaultFenceSupport};
    use goat2_host_projects::vault_fence::{
        FenceConfig, HostEnv, Running, SessionFence, SessionFenceState, SessionInput, VaultFence,
    };

    use super::*;
    use crate::core::session_fence::StartedFence;

    /// Puts up nothing and becomes the program.
    const LAUNCHER: &str = "#!/bin/sh
read -r length
dd bs=1 count=\"$length\" of=/dev/null 2>/dev/null
while [ \"$1\" != -- ]; do shift; done
shift
printf 'exec\\n'
exec \"$@\"
";

    /// The fence of a host with its program and a folder to work in below `home`, on a machine that says it can put it up.
    pub(in crate::control::tests) fn fence_in(
        home: &std::path::Path,
        data_dir: &std::path::Path,
    ) -> std::sync::Arc<VaultFence> {
        let home = std::fs::canonicalize(home).unwrap();
        let install = home.join("apps/goat/versions/1");
        let work = home.join("work");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        for name in ["goat2-host", "goat2-sandbox-exec"] {
            use std::os::unix::fs::PermissionsExt;
            goat2_engine_api::spawn_guard::create_locked(|| {
                std::fs::write(install.join(name), LAUNCHER).unwrap();
            });
            let run = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(install.join(name), run).unwrap();
        }
        VaultFence::new(FenceConfig {
            data_dir: std::fs::canonicalize(data_dir).unwrap(),
            env: HostEnv {
                home: Some(home.clone()),
                ..HostEnv::default()
            },
            host_program: Some(install.join("goat2-host")),
            probe: std::sync::Arc::new(|_| Ok(())),
            compile: std::sync::Arc::new(|_, _| {
                Err(goat2_engine_api::vault_fence::FenceFailure::Closed.into())
            }),
            chosen: std::sync::Arc::new(Default::default),
            running: Running::new(),
        })
    }

    /// A session of `id` with a real decision and a machine that says it can put up the fence. Its driver confirmed the start
    /// when `is_confirmed` says so.
    async fn session(
        home: &std::path::Path,
        id: &ThreadId,
        generation: u64,
        is_confirmed: bool,
    ) -> (std::sync::Arc<VaultFence>, SessionFenceState) {
        let work = std::fs::canonicalize(home).unwrap().join("work");
        let data_dir = home.join(".goat2");
        std::fs::create_dir_all(data_dir.join("threads").join(id.as_str())).unwrap();
        let fence = fence_in(home, &data_dir);
        let answer = fence.for_session(&SessionInput {
            thread: id.as_str(),
            mode: &RuntimeMode::FullAccess,
            support: VaultFenceSupport::Supported,
            program: None,
            arguments: &[],
            provider_homes: &[],
            workspaces: &[work],
            delivered: &[],
        });
        let SessionFence::Request { request, .. } = &answer else {
            panic!("{answer:?}");
        };
        if is_confirmed {
            let started = FencedCommand::new(request.clone(), "/usr/bin/true").spawn();
            started.unwrap().confirm().await.unwrap();
            request.record_confirmed().unwrap();
        }
        let state = answer.state(generation).unwrap();
        (fence, state)
    }

    fn put(host: &Host, id: &ThreadId, state: SessionFenceState) {
        host.runtime_update(id, |now| {
            now.session_alive = true;
            now.vault_fence = Some(Box::new(StartedFence::new(state, true)));
        });
    }

    fn turn(host: &Host, is_on: bool) {
        host.settings_store()
            .update(|settings| settings.vault_fence_enabled = is_on)
            .unwrap();
    }

    async fn reason(host: &Host, caller: &Caller, key: &str) -> String {
        let mut args = call_args();
        args["clientRequestId"] = json!(key);
        match fetch(host, caller, args).await {
            SurfaceResult::NeedsHuman { .. } => "asks".into(),
            other => err_parts(other).1,
        }
    }

    #[tokio::test]
    async fn only_an_enforced_session_uses_a_secret_without_a_card() {
        let (host, _dir, id, caller) = person_run(RuntimeMode::FullAccess).await;
        let home = tempfile::tempdir().unwrap();
        let now = host.runtime_of(&id).unwrap().process_generation;
        turn(&host, true);
        assert_eq!(reason(&host, &caller, "none").await, "asks");

        // Its driver has not said yet that the program runs behind it.
        let (_fence, state) = session(home.path(), &id, now, false).await;
        put(&host, &id, state);
        assert_eq!(reason(&host, &caller, "unconfirmed").await, "asks");

        let other = tempfile::tempdir().unwrap();
        let (_old, state) = session(other.path(), &id, now.wrapping_sub(1), true).await;
        put(&host, &id, state);
        assert_eq!(reason(&host, &caller, "older").await, "asks");

        let last = tempfile::tempdir().unwrap();
        let (_fence, state) = session(last.path(), &id, now, true).await;
        put(&host, &id, state);
        // The request rules come after the gate. On Linux a service that starts later is a gap, so no session counts there.
        let passes = if cfg!(target_os = "macos") {
            "host_not_allowed"
        } else {
            "asks"
        };
        assert_eq!(reason(&host, &caller, "enforced").await, passes);
        // The owner's rule still holds in such a session. A raw value has none, so it asks.
        save_key(&host, "ASK_KEY", VaultAgentAccessPolicy::AskEveryTime);
        save_key(&host, "ONCE_KEY", VaultAgentAccessPolicy::AlwaysAskOnce);
        save_raw(&host, "RAW_KEY");
        for name in ["ASK_KEY", "ONCE_KEY", "RAW_KEY", "NO_SUCH_KEY"] {
            let mut args = call_args();
            (args["secret"], args["clientRequestId"]) = (json!(name), json!(name));
            let asked = fetch(&host, &caller, args).await;
            assert!(
                matches!(asked, SurfaceResult::NeedsHuman { .. }),
                "{name}: {asked:?}"
            );
        }
        turn(&host, false);
        assert_eq!(reason(&host, &caller, "off").await, "asks");
        turn(&host, true);
        assert_eq!(reason(&host, &caller, "on").await, passes);

        // GOAT was updated under it.
        let install = last.path().join("apps/goat/versions/1");
        std::fs::remove_file(install.join("goat2-sandbox-exec")).unwrap();
        std::fs::write(install.join("goat2-sandbox-exec"), "another").unwrap();
        assert_eq!(reason(&host, &caller, "updated").await, "asks");
    }

    /// The settings show the number and the reasons.
    #[tokio::test]
    async fn the_host_says_which_sessions_run_behind_it() {
        use goat2_host_projects::vault_fence::vault_fence_for_this_thread;
        let (host, _dir, id, _caller) = person_run(RuntimeMode::FullAccess).await;
        let status = async || host.vault_fence_status().await;
        assert_eq!(
            status().await,
            Some(Default::default()),
            "nobody turned it on"
        );
        let home = tempfile::tempdir().unwrap();
        let now = host.runtime_of(&id).unwrap().process_generation;
        let (fence, unconfirmed) = session(home.path(), &id, now, false).await;
        let _seen = vault_fence_for_this_thread(Some(fence));
        put(&host, &id, unconfirmed);
        turn(&host, false);
        assert_eq!(
            status().await,
            Some(Default::default()),
            "the setting is off"
        );
        turn(&host, true);
        let shown = status().await.unwrap();
        assert_eq!((shown.enforced, shown.not_enforced.len()), (0, 1));
        assert_eq!(shown.not_enforced[0].thread_id, id);

        let other = tempfile::tempdir().unwrap();
        let (_fence, confirmed) = session(other.path(), &id, now, true).await;
        put(&host, &id, confirmed);
        let shown = status().await.unwrap();
        // On Linux a service that starts later is a gap, so no session counts there.
        let expected = if cfg!(target_os = "macos") {
            (1, 0)
        } else {
            (0, 1)
        };
        assert_eq!((shown.enforced, shown.not_enforced.len()), expected);
    }

    #[tokio::test]
    async fn a_decline_and_a_run_without_a_person_still_count() {
        let (host, _dir, id, caller) = person_run(RuntimeMode::FullAccess).await;
        let home = tempfile::tempdir().unwrap();
        turn(&host, true);
        let asked = needs_human_id(fetch(&host, &caller, call_args()).await, PATH);
        resolve_request(&host, &id, &asked, RequestOutcome::Decline).await;
        let now = host.runtime_of(&id).unwrap().process_generation;
        let (_fence, state) = session(home.path(), &id, now, true).await;
        put(&host, &id, state);
        let refused = reason(&host, &caller, "after").await;
        if cfg!(target_os = "macos") {
            assert_eq!(refused, "capability_denied");
        }

        let (host, _dir, person, _) = person_run(RuntimeMode::FullAccess).await;
        let caller = unattended_run(&host, &person).await;
        let id = caller.thread_id.clone();
        turn(&host, true);
        let now = host.runtime_of(&id).unwrap().process_generation;
        let home = tempfile::tempdir().unwrap();
        let (_fence, state) = session(home.path(), &id, now, true).await;
        put(&host, &id, state);
        assert_eq!(reason(&host, &caller, "routine").await, "asks");
    }
}
