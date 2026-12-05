use super::*;

#[tokio::test]
async fn vcs_commits_selects_a_real_commit_for_thread_and_turn_patch_reads() {
    let scratch = tempfile::tempdir().unwrap();
    let repo = scratch.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["commit", "--allow-empty", "-qm", "base"]);
    let base = git(&repo, &["rev-parse", "HEAD"]).trim().to_owned();
    git(&repo, &["checkout", "-qb", "feature"]);

    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..Default::default()
    });
    let running = goat2_host::server::start_with_engine(
        fake_config(&scratch.path().join("host")),
        Some(Arc::new(fake.clone())),
    )
    .await
    .unwrap();
    let (mut ws, _) =
        tokio_tungstenite::connect_async(format!("{}?token=ui-secret", running.ready.ws_url))
            .await
            .unwrap();
    let started = ask(
        &mut ws,
        json!({
            "type":"start_thread","reqId":"start","clientRequestId":"start","kind":"user",
            "modelSelection":{"instanceId":"codex","model":"m"},"runtimeMode":"full-access",
            "cwd":repo,"text":"create a commit"
        }),
    )
    .await;
    let thread = started["value"]["threadId"]
        .as_str()
        .expect("thread started");
    let tid = goat2_contracts::ThreadId::from(thread);
    tokio::time::timeout(Duration::from_secs(10), async {
        while fake.active_turn(&tid).is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn started");
    std::fs::write(repo.join("changed"), "committed line\n").unwrap();
    git(&repo, &["add", "changed"]);
    git(&repo, &["commit", "-qm", "feature work"]);
    let sha = git(&repo, &["rev-parse", "HEAD"]).trim().to_owned();
    assert!(fake.finish_turn(&tid, "done"));
    let run = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let answer = ask(
                &mut ws,
                json!({
                    "type":"vcs_diff","reqId":"seal","threadId":thread,"scope":"turn"
                }),
            )
            .await;
            if answer["diff"]["turns"][1]["status"] == "ready" {
                break answer["diff"]["runId"].as_str().unwrap().to_owned();
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("turn sealed");

    for run_filter in [None, Some(&run)] {
        let mut req = json!({"type":"vcs_commits","reqId":"commits","threadId":thread});
        if let Some(id) = run_filter {
            req["runId"] = json!(id);
        }
        let answer = ask(&mut ws, req).await;
        assert_eq!(answer["type"], "vcs_commits", "{answer}");
        let commits = answer["list"]["commits"].as_array().unwrap();
        assert_eq!(commits.len(), 1, "{answer}");
        assert_eq!(commits[0]["sha"], sha);
        assert_eq!(commits[0]["parents"], json!([base]));
        assert_eq!(commits[0]["subject"], "feature work");
        assert_eq!(answer["list"]["truncated"], false);
    }
    let diff = ask(&mut ws, json!({
        "type":"vcs_diff","reqId":"commit","threadId":thread,"runId":run,"scope":"commit","commitSha":sha
    })).await;
    assert_eq!(diff["diff"]["files"][0]["path"], "changed", "{diff}");
    assert_eq!(diff["diff"]["from"], base);
    assert_eq!(diff["diff"]["to"], sha);
    let patch = ask(&mut ws, json!({
        "type":"vcs_patch","reqId":"patch","threadId":thread,"from":base,"to":sha,"paths":["changed"]
    })).await;
    assert!(
        patch["patch"]["patch"]
            .as_str()
            .unwrap()
            .contains("+committed line")
    );
    let denied = ask(&mut ws, json!({
        "type":"vcs_diff","reqId":"unlisted","threadId":thread,"runId":run,"scope":"commit","commitSha":base
    })).await;
    assert_eq!(denied["type"], "error", "{denied}");
    running.shutdown().await;
}
