//! Exercise the real ACP start path with an isolated child PATH.

use super::*;
use crate::test_script::write_script;
use goat2_engine_api::LaunchSpec;
use std::path::Path;

const AGENT: &str = r#"#!/bin/sh
echo started >> started
while IFS= read -r line; do
    id=$(printf '%s' "$line" | /usr/bin/sed -n 's/.*"id":\([^,}]*\).*/\1/p')
    case "$line" in
        *'"initialize"'*) answer='{"protocolVersion":1,"agentCapabilities":{}}' ;;
        *'"session/new"'*) answer='{"sessionId":"winner","modes":{"currentModeId":"ask","availableModes":[{"id":"ask","name":"Ask"}]}}' ;;
        *) answer='{}' ;;
    esac
    printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$answer"
done
"#;

fn fixture(root: &Path, name: &str, first: &str) -> SessionSpec {
    let bad = root.join("bad");
    let good = root.join("good");
    std::fs::create_dir_all(&bad).unwrap();
    std::fs::create_dir_all(&good).unwrap();
    write_script(&bad.join(name), first);
    write_script(&good.join(name), AGENT);
    crate::probe::probe_spec(
        root,
        Some(LaunchSpec {
            env: [(
                "PATH".into(),
                format!("{}:{}", bad.display(), good.display()),
            )]
            .into(),
            ..Default::default()
        }),
    )
}

#[tokio::test]
async fn startup_path_fx_skips_spawn_failure() {
    let dir = tempfile::tempdir().unwrap();
    let spec = fixture(dir.path(), "fx", "#!/missing/interpreter\n");
    let factory = AcpEngineFactory::new(Arc::new(crate::agents::fx::Fx::default()));
    let started = factory.start_acp(spec).await.unwrap();
    assert_eq!(started.engine_ref.id, "winner");
    assert_eq!(started.session.shared.program, dir.path().join("good/fx"));
    started.session.shutdown().await;
}

#[tokio::test]
async fn startup_path_grok_skips_early_exit_and_deduplicates_alias() {
    let dir = tempfile::tempdir().unwrap();
    let mut spec = fixture(
        dir.path(),
        "grok",
        "#!/bin/sh\necho attempt >> failed\nexit 1\n",
    );
    let alias = dir.path().join("alias");
    std::os::unix::fs::symlink(dir.path().join("bad"), &alias).unwrap();
    let launch = spec.instance.as_mut().unwrap().launch.as_mut().unwrap();
    let path = launch.env.get_mut("PATH").unwrap();
    *path = format!("{}:{path}", alias.display());
    let factory = AcpEngineFactory::new(Arc::new(crate::agents::grok::Grok::default()));
    let started = factory.start_acp(spec).await.unwrap();
    assert_eq!(started.engine_ref.id, "winner");
    assert_eq!(started.session.shared.program, dir.path().join("good/grok"));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("failed")).unwrap(),
        "attempt\n"
    );
    started.session.shutdown().await;
}

#[tokio::test]
async fn startup_path_no_retry_on_pin_protocol_auth_or_session_write() {
    for (pinned, script) in [
        (true, "exit 17"),
        (false, "echo 'authentication required' >&2"),
        (
            false,
            r#"id=$(printf '%s' "$line" | /usr/bin/sed -n 's/.*"id":\([^,}]*\).*/\1/p')
printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32000,"message":"auth required"}}\n' "$id""#,
        ),
        (false, "echo '{malformed'"),
        (
            false,
            r#"id=$(printf '%s' "$line" | /usr/bin/sed -n 's/.*"id":\([^,}]*\).*/\1/p')
printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"agentCapabilities":{}}}\n' "$id"
IFS= read -r line
case "$line" in *'"session/new"'*) echo consumed > session ;; esac"#,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut spec = fixture(
            dir.path(),
            "fx",
            &format!("#!/bin/sh\nIFS= read -r line\n{script}\nexit 1\n"),
        );
        if pinned {
            spec.instance
                .as_mut()
                .unwrap()
                .launch
                .as_mut()
                .unwrap()
                .binary = Some(dir.path().join("bad/fx"));
        }
        let factory = AcpEngineFactory::new(Arc::new(crate::agents::fx::Fx::default()));
        let error = factory
            .start_acp(spec)
            .await
            .err()
            .expect("expected rejection");
        assert!(!dir.path().join("started").exists());
        if script.contains("session/new") {
            assert!(dir.path().join("session").exists(), "{error}");
        }
    }
}

#[tokio::test]
async fn startup_path_exhausted_shims_never_report_private_stderr() {
    let dir = tempfile::tempdir().unwrap();
    let error = "#!/bin/sh\necho 'Error: Cannot find module private-suffix' >&2\necho 'private-prompt' >&2\nexit 1\n";
    let spec = fixture(dir.path(), "fx", error);
    write_script(&dir.path().join("good/fx"), error);
    let factory = AcpEngineFactory::new(Arc::new(crate::agents::fx::Fx::default()));
    let message = factory.start_acp(spec).await.err().unwrap().to_string();
    assert!(message.contains("Cannot find module"));
    assert!(!message.contains("private-"));
}

#[tokio::test]
async fn startup_path_cancellation_and_timeout_stop_the_search() {
    for cancel in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let spec = fixture(
            dir.path(),
            "fx",
            "#!/bin/sh\nIFS= read -r line\necho ready > ready\nIFS= read -r line\n",
        );
        let factory = AcpEngineFactory::new(Arc::new(crate::agents::fx::Fx::default()));
        let task = tokio::spawn(async move { factory.start_acp(spec).await });
        tokio::time::timeout(Duration::from_secs(10), async {
            while !dir.path().join("ready").exists() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("initialize reached the child");
        if cancel {
            task.abort();
            assert!(task.await.err().unwrap().is_cancelled());
        } else {
            tokio::time::pause();
            tokio::time::advance(AcpTimeouts::default().request + Duration::from_secs(1)).await;
            tokio::time::resume();
            let error = task.await.unwrap().err().expect("initialization timed out");
            assert!(error.to_string().contains("timed out"));
        }
        assert!(!dir.path().join("started").exists());
    }
}

#[tokio::test]
async fn startup_path_new_sign_in_values_only_reach_preflight_winner() {
    use crate::sign_in::{SignInAction, SignInOutcome, SignInRun, run_on_agent};

    let dir = tempfile::tempdir().unwrap();
    let spec = fixture(
        dir.path(),
        "fx",
        "#!/bin/sh\n[ -z \"$TEST_SIGN_IN_VALUE\" ] || echo leaked > wrong\nexit 1\n",
    );
    write_script(
        &dir.path().join("good/fx"),
        &AGENT.replace(
            "echo started >> started",
            "[ -z \"$TEST_SIGN_IN_VALUE\" ] || echo consumed >> consumed",
        ),
    );
    let factory = AcpEngineFactory::new(Arc::new(crate::agents::fx::Fx::default()));
    let outcome = run_on_agent(
        &factory,
        spec.instance.as_ref().unwrap(),
        dir.path(),
        &[("TEST_SIGN_IN_VALUE".into(), "test-value".into())].into(),
        Arc::new(SignInRun::new(SignInAction::Discover)),
        None,
    )
    .await;
    assert!(!dir.path().join("wrong").exists());
    assert!(matches!(outcome, Ok(Some(SignInOutcome::Discovered(_)))));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("consumed")).unwrap(),
        "consumed\n"
    );
}

#[tokio::test]
async fn startup_path_scrubs_provider_credentials_before_trying_alternatives() {
    let dir = tempfile::tempdir().unwrap();
    let mut spec = fixture(
        dir.path(),
        "fx",
        "#!/bin/sh\n[ -z \"$XAI_API_KEY\" ] || echo wrong > exposed\nexit 1\n",
    );
    spec.instance
        .as_mut()
        .unwrap()
        .launch
        .as_mut()
        .unwrap()
        .env
        .insert("XAI_API_KEY".into(), "fixture-value".into());
    write_script(
        &dir.path().join("good/fx"),
        &AGENT.replace(
            "echo started >> started",
            "[ \"$XAI_API_KEY\" != fixture-value ] || echo accepted >> winner",
        ),
    );
    let factory = AcpEngineFactory::new(Arc::new(crate::agents::fx::Fx::default()));
    let started = factory.start_acp(spec).await.unwrap();
    started.session.shutdown().await;
    assert!(!dir.path().join("exposed").exists());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("winner")).unwrap(),
        "accepted\n"
    );
}

#[tokio::test]
async fn startup_path_miss_never_runs_from_the_checkout() {
    let dir = tempfile::tempdir().unwrap();
    write_script(&dir.path().join("fx"), AGENT);
    let spec = crate::probe::probe_spec(
        dir.path(),
        Some(LaunchSpec {
            env: [("PATH".into(), ".".into())].into(),
            ..Default::default()
        }),
    );
    let factory = AcpEngineFactory::new(Arc::new(crate::agents::fx::Fx::default()));
    assert!(matches!(
        factory.start_acp(spec).await,
        Err(EngineError::Unavailable(_))
    ));
    assert!(!dir.path().join("started").exists());
}

#[tokio::test]
async fn startup_path_credentialed_exit_never_replays_on_later_program() {
    let dir = tempfile::tempdir().unwrap();
    let first = AGENT.replace(
        "echo started >> started",
        r#"if [ -n "$XAI_API_KEY" ]; then
    IFS= read -r line
    echo consumed >> consumed
    exit 1
fi"#,
    );
    let mut spec = fixture(dir.path(), "fx", &first);
    spec.instance
        .as_mut()
        .unwrap()
        .launch
        .as_mut()
        .unwrap()
        .env
        .insert("XAI_API_KEY".into(), "fixture-value".into());
    let factory = AcpEngineFactory::new(Arc::new(crate::agents::fx::Fx::default()));
    assert!(factory.start_acp(spec).await.is_err());
    assert!(!dir.path().join("started").exists());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("consumed")).unwrap(),
        "consumed\n"
    );
}

#[tokio::test]
async fn startup_path_caches_preflight_winner_and_invalidates_on_binary_change() {
    let dir = tempfile::tempdir().unwrap();
    let bad_log = dir.path().join("bad-runs");
    let good_log = dir.path().join("good-runs");
    let bad_script = format!("#!/bin/sh\necho bad >> '{}'\nexit 1\n", bad_log.display());
    let good_script = AGENT.replace(
        "echo started >> started",
        &format!(
            "echo good >> '{}'\nif [ \"$XAI_API_KEY\" = fixture-value ]; then echo cred >> '{}'; fi",
            good_log.display(),
            dir.path().join("cred-runs").display(),
        ),
    );
    let mut spec = fixture(dir.path(), "fx", &bad_script);
    write_script(&dir.path().join("good/fx"), &good_script);
    spec.instance
        .as_mut()
        .unwrap()
        .launch
        .as_mut()
        .unwrap()
        .env
        .insert("XAI_API_KEY".into(), "fixture-value".into());

    let factory = AcpEngineFactory::new(Arc::new(crate::agents::fx::Fx::default()));

    // First start: cold cache -> preflight probes bad (1), then good (1), then live good (1).
    let first = factory.start_acp(spec.clone()).await.unwrap();
    first.session.shutdown().await;
    let bad_after_1 = std::fs::read_to_string(&bad_log).unwrap().lines().count();
    let good_after_1 = std::fs::read_to_string(&good_log).unwrap().lines().count();
    assert_eq!(bad_after_1, 1);
    assert_eq!(good_after_1, 2);

    // Second start with identical candidates & env: must reuse cached preflight winner (0 bad spawns,
    // only 1 good spawn for the live session — no double spawn!).
    let second = factory.start_acp(spec.clone()).await.unwrap();
    second.session.shutdown().await;
    let bad_after_2 = std::fs::read_to_string(&bad_log).unwrap().lines().count();
    let good_after_2 = std::fs::read_to_string(&good_log).unwrap().lines().count();
    assert_eq!(
        bad_after_2, bad_after_1,
        "cached preflight winner must not re-spawn failed alternative"
    );
    assert_eq!(
        good_after_2,
        good_after_1 + 1,
        "cached preflight winner must not double-spawn good binary"
    );

    // Modifying the winning binary on disk must invalidate the cache and re-probe safely.
    write_script(
        &dir.path().join("good/fx"),
        &format!("{good_script}\n# mutated-v2\n"),
    );
    let third = factory.start_acp(spec.clone()).await.unwrap();
    third.session.shutdown().await;
    let bad_after_3 = std::fs::read_to_string(&bad_log).unwrap().lines().count();
    let good_after_3 = std::fs::read_to_string(&good_log).unwrap().lines().count();
    assert_eq!(
        bad_after_3,
        bad_after_2 + 1,
        "binary mutation must invalidate cache and re-run preflight"
    );
    assert_eq!(
        good_after_3,
        good_after_2 + 2,
        "invalidated cache must preflight then launch live session"
    );

    // Changing cwd must not reuse the cached preflight winner from another cwd.
    let other_cwd = dir.path().join("other-cwd");
    std::fs::create_dir_all(&other_cwd).unwrap();
    let mut other_spec = spec;
    other_spec.engine.cwd = other_cwd.to_string_lossy().into_owned();
    let fourth = factory.start_acp(other_spec).await.unwrap();
    fourth.session.shutdown().await;
    let bad_after_4 = std::fs::read_to_string(&bad_log).unwrap().lines().count();
    let good_after_4 = std::fs::read_to_string(&good_log).unwrap().lines().count();
    assert_eq!(
        bad_after_4,
        bad_after_3 + 1,
        "different cwd must miss preflight cache and re-probe"
    );
    assert_eq!(
        good_after_4,
        good_after_3 + 2,
        "different cwd must run preflight then live launch"
    );
}
