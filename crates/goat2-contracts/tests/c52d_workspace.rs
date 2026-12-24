use goat2_contracts::ClientFrame;
use serde_json::{Value, json};

fn start(strategy: Value) -> Value {
    json!({"type":"start_thread", "reqId":"r", "clientRequestId":"c", "kind":"user", "workspaceStrategy":strategy})
}

#[test]
fn workspace_strategy_is_closed_and_normalized() {
    let input = start(
        json!({"type":"worktree", "baseRef":"  main  ", "branch":"  feature  ", "submodules":"top-level"}),
    );
    let frame: ClientFrame = serde_json::from_value(input).unwrap();
    let output = serde_json::to_value(frame).unwrap();
    assert_eq!(output["workspaceStrategy"]["baseRef"], "main");
    assert_eq!(output["workspaceStrategy"]["branch"], "feature");
    let schema = schemars::schema_for!(ClientFrame);
    let schema = jsonschema::validator_for(&serde_json::to_value(schema).unwrap()).unwrap();
    assert!(schema.is_valid(&output));
    let omitted_base = start(json!({"type":"worktree"}));
    let omitted_frame: ClientFrame = serde_json::from_value(omitted_base.clone()).unwrap();
    let omitted_output = serde_json::to_value(omitted_frame).unwrap();
    assert_eq!(
        omitted_output["workspaceStrategy"],
        json!({"type":"worktree"})
    );
    assert!(schema.is_valid(&omitted_output));
    for invalid in [
        json!({"type":"worktree", "baseRef":null}),
        json!({"type":"worktree", "baseRef":""}),
        json!({"type":"future"}),
        json!({"type":"root", "sentinel":"SECRET_SENTINEL"}),
        json!({"type":"existing_worktree", "worktreePath":"relative"}),
        json!({"type":"existing_worktree", "worktreePath":"/tmp/\u{0000}x"}),
        json!({"type":"worktree", "baseRef":"main", "submodules":"future"}),
    ] {
        assert!(!schema.is_valid(&start(invalid.clone())));
        let error = serde_json::from_value::<ClientFrame>(start(invalid))
            .unwrap_err()
            .to_string();
        assert!(error.contains("invalid client frame"), "{error}");
        assert!(!error.contains("SECRET_SENTINEL"));
    }
    let mut extra = start(json!({"type":"root"}));
    extra["SECRET_SENTINEL"] = json!("do not echo");
    assert!(serde_json::from_value::<ClientFrame>(extra.clone()).is_ok());
    assert!(schema.is_valid(&extra));
}

#[test]
fn existing_frames_accept_extra_fields_but_reject_bad_strategies_without_echo() {
    let frames = [
        json!({"type":"start_thread", "reqId":"r", "clientRequestId":"c", "kind":"user", "extra":"forward"}),
        json!({"type":"send_input", "reqId":"r", "clientRequestId":"c", "threadId":"t", "text":"hello", "mode":"followup", "extra":"forward"}),
    ];
    let schema = schemars::schema_for!(ClientFrame);
    let schema = jsonschema::validator_for(&serde_json::to_value(schema).unwrap()).unwrap();
    for mut input in frames {
        assert!(serde_json::from_value::<ClientFrame>(input.clone()).is_ok());
        assert!(schema.is_valid(&input));
        for strategy in [
            json!({"type":"SECRET_SENTINEL"}),
            json!({"type":"root", "SECRET_SENTINEL":true}),
            json!(null),
        ] {
            input["workspaceStrategy"] = strategy;
            let error = serde_json::from_value::<ClientFrame>(input.clone())
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("invalid client frame") && !error.contains("SECRET_SENTINEL"),
                "{error}"
            );
            assert!(!schema.is_valid(&input));
        }
    }
}

/// A snapshot takes no options: where it starts and what it is called are the host's.
#[test]
fn snapshot_strategy_round_trips_and_takes_no_fields() {
    let schema = schemars::schema_for!(ClientFrame);
    let schema = jsonschema::validator_for(&serde_json::to_value(schema).unwrap()).unwrap();
    let input = start(json!({"type":"snapshot"}));
    let frame: ClientFrame = serde_json::from_value(input).unwrap();
    let output = serde_json::to_value(frame).unwrap();
    assert_eq!(output["workspaceStrategy"], json!({"type":"snapshot"}));
    assert!(schema.is_valid(&output));
    for invalid in [
        json!({"type":"snapshot", "branch":"feature"}),
        json!({"type":"snapshot", "baseRef":"main"}),
        json!({"type":"snapshot", "startFromOrigin":true}),
        json!({"type":"snapshot", "worktreePath":"/tmp/x"}),
        json!({"type":"snapshot", "githubRepo":"owner/repo"}),
        json!({"type":"snapshot", "SECRET_SENTINEL":true}),
    ] {
        assert!(!schema.is_valid(&start(invalid.clone())), "{invalid}");
        let error = serde_json::from_value::<ClientFrame>(start(invalid))
            .unwrap_err()
            .to_string();
        assert!(error.contains("invalid client frame"), "{error}");
        assert!(!error.contains("SECRET_SENTINEL"), "{error}");
    }
}

#[test]
fn send_input_carries_workspace_strategy() {
    let input = json!({"type":"send_input", "reqId":"r", "clientRequestId":"c", "threadId":"t", "text":"hello", "mode":"followup", "workspaceStrategy":{"type":"root", "branch":" main "}});
    let frame: ClientFrame = serde_json::from_value(input).unwrap();
    assert_eq!(
        serde_json::to_value(frame).unwrap()["workspaceStrategy"]["branch"],
        "main"
    );
}

#[test]
fn worktree_repo_source_accepts_https_and_github_slug_and_rejects_unsafe_urls() {
    let schema = schemars::schema_for!(ClientFrame);
    let schema = jsonschema::validator_for(&serde_json::to_value(schema).unwrap()).unwrap();

    // Valid canonical HTTPS repoUrl (with normalization of host case and `.git` suffix)
    let https_in = start(json!({
        "type": "worktree",
        "repoUrl": "  https://GitHub.com/Goat-Si/goat  "
    }));
    let https_frame: ClientFrame = serde_json::from_value(https_in).unwrap();
    let https_out = serde_json::to_value(&https_frame).unwrap();
    assert_eq!(
        https_out["workspaceStrategy"]["repoUrl"],
        "https://github.com/Goat-Si/goat.git"
    );
    assert!(schema.is_valid(&https_out));

    // Valid githubRepo shorthand
    let gh_in = start(json!({
        "type": "worktree",
        "githubRepo": "  goat-si/goat.git  "
    }));
    let gh_frame: ClientFrame = serde_json::from_value(gh_in).unwrap();
    let gh_out = serde_json::to_value(&gh_frame).unwrap();
    assert_eq!(gh_out["workspaceStrategy"]["githubRepo"], "goat-si/goat");
    assert!(schema.is_valid(&gh_out));

    // Reject unsafe schemes, credentials, local paths, traversal, SSRF, and dual repoUrl+githubRepo
    for invalid in [
        json!({"type":"worktree", "repoUrl":"file:///etc/passwd"}),
        json!({"type":"worktree", "repoUrl":"ssh://git@github.com/org/repo.git"}),
        json!({"type":"worktree", "repoUrl":"http://github.com/org/repo.git"}),
        json!({"type":"worktree", "repoUrl":"git://github.com/org/repo.git"}),
        json!({"type":"worktree", "repoUrl":"ext::sh -c id"}),
        json!({"type":"worktree", "repoUrl":"/tmp/local-repo"}),
        json!({"type":"worktree", "repoUrl":"./local-repo"}),
        json!({"type":"worktree", "repoUrl":"git@github.com:org/repo.git"}),
        json!({"type":"worktree", "repoUrl":"https://user:SECRET_SENTINEL@github.com/org/repo.git"}),
        json!({"type":"worktree", "repoUrl":"https://SECRET_SENTINEL@github.com/org/repo.git"}),
        json!({"type":"worktree", "repoUrl":"https://@github.com/org/repo.git"}),
        json!({"type":"worktree", "repoUrl":"https://github.com/org/repo.git?token=SECRET_SENTINEL"}),
        json!({"type":"worktree", "repoUrl":"https://github.com/org/repo.git#SECRET_SENTINEL"}),
        json!({"type":"worktree", "repoUrl":"https://github.com/org/../secret"}),
        json!({"type":"worktree", "repoUrl":"https://github.com/org/%2e%2e/secret"}),
        json!({"type":"worktree", "repoUrl":"https://localhost/org/repo.git"}),
        json!({"type":"worktree", "repoUrl":"https://127.0.0.1/org/repo.git"}),
        json!({"type":"worktree", "repoUrl":"https://169.254.169.254/org/repo.git"}),
        json!({"type":"worktree", "repoUrl":"https://github.com/only-one-segment"}),
        json!({"type":"worktree", "repoUrl":"-https://github.com/org/repo.git"}),
        json!({"type":"worktree", "repoUrl":null}),
        json!({"type":"worktree", "githubRepo":"../evil"}),
        json!({"type":"worktree", "githubRepo":"org/repo/extra"}),
        json!({"type":"worktree", "githubRepo":"-org/repo"}),
        json!({"type":"worktree", "githubRepo":"org/-repo"}),
        json!({"type":"worktree", "githubRepo":"https://github.com/org/repo"}),
        json!({"type":"worktree", "githubRepo":null}),
        json!({"type":"worktree", "repoUrl":"https://github.com/org/repo.git", "githubRepo":"org/repo"}),
        // P1-1: multi-byte UTF-8 must reject cleanly without panicking on byte-boundary slicing.
        json!({"type":"worktree", "githubRepo":"org/éabc"}),
        json!({"type":"worktree", "repoUrl":"https://github.com/org/éabc.git"}),
        json!({"type":"worktree", "repoUrl":"https://github.com/org/éab/repo.git"}),
        // P1-3: Windows reserved device names and CGNAT/non-global IPs must be rejected.
        json!({"type":"worktree", "githubRepo":"CON/repo"}),
        json!({"type":"worktree", "githubRepo":"org/NUL"}),
        json!({"type":"worktree", "githubRepo":"org/com1.txt"}),
        json!({"type":"worktree", "repoUrl":"https://github.com/org/LPT9.git"}),
        json!({"type":"worktree", "repoUrl":"https://100.64.0.1/org/repo.git"}),
        json!({"type":"worktree", "repoUrl":"https://198.18.0.1/org/repo.git"}),
        // P1-8: repeated `.git` suffixes must be rejected so serialization round-trips are idempotent.
        json!({"type":"worktree", "githubRepo":"org/demo.git.git"}),
        json!({"type":"worktree", "repoUrl":"https://github.com/org/demo.git.git"}),
    ] {
        let error = serde_json::from_value::<ClientFrame>(start(invalid.clone()))
            .expect_err(&format!("must reject {invalid}"))
            .to_string();
        assert!(error.contains("invalid client frame"), "{error}");
        assert!(!error.contains("SECRET_SENTINEL"), "leaked secret: {error}");
    }

    // P1-8: serialization round-trip equality for both source types.
    for raw in ["owner/demo", "owner/demo.git", "Team/Service"] {
        let slug = goat2_contracts::GithubRepoSlug::parse(raw).expect("valid slug");
        let serialized = serde_json::to_string(&slug).unwrap();
        let roundtripped: goat2_contracts::GithubRepoSlug =
            serde_json::from_str(&serialized).unwrap();
        assert_eq!(roundtripped, slug, "slug round-trip must be idempotent");
        let url = slug.to_https_repo_url().expect("valid url");
        let url_json = serde_json::to_string(&url).unwrap();
        let url_rt: goat2_contracts::HttpsRepoUrl = serde_json::from_str(&url_json).unwrap();
        assert_eq!(url_rt, url, "url round-trip must be idempotent");
    }

    // P0-1: public routable IP classifier rejects CGNAT, RFC1918, loopback, ULA, and IPv4-mapped private IPs.
    for blocked in [
        "127.0.0.1",
        "10.0.0.1",
        "172.16.0.1",
        "192.168.1.1",
        "169.254.169.254",
        "100.64.0.1",
        "198.18.0.1",
        "0.0.0.0",
        "240.0.0.1",
        "::1",
        "::",
        "fc00::1",
        "fd12:3456::1",
        "fe80::1",
        "::ffff:127.0.0.1",
        "::ffff:10.0.0.1",
        "::ffff:169.254.169.254",
        "2001:db8::1",
    ] {
        let ip: std::net::IpAddr = blocked.parse().unwrap();
        assert!(
            !goat2_contracts::is_public_routable_ip(ip),
            "must block non-public IP {blocked}"
        );
    }
    for allowed in ["140.82.114.4", "1.1.1.1", "2606:4700:4700::1111"] {
        let ip: std::net::IpAddr = allowed.parse().unwrap();
        assert!(
            goat2_contracts::is_public_routable_ip(ip),
            "must allow public IP {allowed}"
        );
    }
}
