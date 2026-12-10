use super::*;
use crate::forge::native::providers::github::testkit;
use crate::secrets::SecretValue;
use std::path::Path;
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("utf8")
        .trim()
        .to_owned()
}

fn commit(dir: &Path, file: &str, contents: &str, msg: &str) -> String {
    std::fs::write(dir.join(file), contents).expect("write");
    git(dir, &["add", file]);
    git(
        dir,
        &[
            "-c",
            "user.name=GOAT",
            "-c",
            "user.email=noreply@goat.invalid",
            "commit",
            "-qm",
            msg,
        ],
    );
    git(dir, &["rev-parse", "HEAD"])
}

/// The credential rotates after the first layer's push: the cascade starts no further git child
/// (no fetch, checkout or push under the old token), answers `Invalidated` and leaves the later
/// branches untouched. A blocking post-receive hook in the remote holds the first push until the
/// fence is invalidated, so the order is deterministic.
#[cfg(unix)]
#[tokio::test]
async fn an_invalidated_credential_stops_the_cascade_after_the_push_in_flight() {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::Ordering;
    let temp = tempfile::tempdir().expect("temp");
    let root = temp.path();
    let remote = root.join("remote.git");
    let work = root.join("work");
    std::fs::create_dir(&work).expect("mkdir");
    git(
        root,
        &["init", "--bare", "--quiet", remote.to_str().expect("path")],
    );
    git(&work, &["init", "--quiet", "-b", "main"]);
    git(
        &work,
        &["remote", "add", "origin", remote.to_str().expect("path")],
    );
    commit(&work, "base", "base", "base");
    git(&work, &["checkout", "-qb", "one"]);
    let one = commit(&work, "one", "one", "one");
    git(&work, &["checkout", "-qb", "two"]);
    let two = commit(&work, "two", "two", "two");
    git(&work, &["checkout", "-q", "main"]);
    commit(&work, "new", "new", "new base");
    git(&work, &["push", "-q", "origin", "main", "one", "two"]);
    let pushed = root.join("pushed");
    let release = root.join("release");
    let hook = remote.join("hooks/post-receive");
    std::fs::write(
        &hook,
        format!(
            "#!/bin/sh\ntouch '{}'\ni=0\nwhile [ ! -e '{}' ] && [ $i -lt 400 ]; do sleep 0.05; i=$((i+1)); done\n",
            pushed.display(),
            release.display()
        ),
    )
    .expect("hook");
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let (fence, invalidated) = testkit::fence();
    let cx = testkit::backend("http://127.0.0.1:1", Some(testkit::GH_VERSION))
        .test_context(
            &testkit::identity("github.com", "octocat"),
            &SecretValue::new(testkit::TOKEN),
            "github.com",
        )
        .expect("context")
        .with_fence(fence);
    let layers = [
        Layer {
            number: 1,
            branch: "one",
            sha: Some(&one),
            state: "open",
        },
        Layer {
            number: 2,
            branch: "two",
            sha: Some(&two),
            state: "open",
        },
    ];
    let refs: Vec<_> = layers.iter().collect();
    let rotate = async {
        for _ in 0..1000 {
            if pushed.exists() {
                invalidated.store(true, Ordering::SeqCst);
                std::fs::write(&release, "").expect("release");
                return;
            }
            // discipline-allow: test-fixed-sleep bounded poll (10 s max) for the hook's readiness file; the order is fixed by the blocking hook, not by timing.
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("the first layer was never pushed");
    };
    let (answer, ()) = tokio::join!(
        cascade(&cx, remote.to_str().expect("path"), "main", &refs, None),
        rotate
    );
    assert!(matches!(answer, Err(ForgeError::Invalidated)), "{answer:?}");
    assert_ne!(
        git(&remote, &["rev-parse", "refs/heads/one"]),
        one,
        "first push landed"
    );
    assert_eq!(
        git(&remote, &["rev-parse", "refs/heads/two"]),
        two,
        "nothing after the rotation"
    );
}

#[tokio::test]
async fn cascade_excludes_squash_merged_parent() {
    let temp = tempfile::tempdir().expect("temp");
    let root = temp.path();
    let remote = root.join("remote.git");
    let work = root.join("work");
    std::fs::create_dir(&work).expect("mkdir");
    git(
        root,
        &["init", "--bare", "--quiet", remote.to_str().expect("path")],
    );
    git(&work, &["init", "--quiet", "-b", "main"]);
    git(
        &work,
        &["remote", "add", "origin", remote.to_str().expect("path")],
    );
    commit(&work, "base", "base", "base");
    git(&work, &["checkout", "-qb", "lower"]);
    let lower = commit(&work, "lower", "lower", "lower");
    git(&work, &["checkout", "-qb", "upper"]);
    let upper = commit(&work, "upper", "upper", "upper");
    git(&work, &["checkout", "-q", "main"]);
    git(&work, &["merge", "--squash", "lower"]);
    git(
        &work,
        &[
            "-c",
            "user.name=GOAT",
            "-c",
            "user.email=noreply@goat.invalid",
            "commit",
            "-qm",
            "squashed",
        ],
    );
    let main = git(&work, &["rev-parse", "HEAD"]);
    git(&work, &["push", "-q", "origin", "main", "upper"]);
    let backend = testkit::backend("http://127.0.0.1:1", Some(testkit::GH_VERSION));
    let cx = backend
        .test_context(
            &testkit::identity("github.com", "octocat"),
            &SecretValue::new(testkit::TOKEN),
            "github.com",
        )
        .expect("context");
    let layer = Layer {
        number: 2,
        branch: "upper",
        sha: Some(&upper),
        state: "open",
    };
    cascade(
        &cx,
        remote.to_str().expect("path"),
        "main",
        &[&layer],
        Some(&lower),
    )
    .await
    .expect("cascade");
    let result = git(&remote, &["rev-parse", "refs/heads/upper"]);
    assert_eq!(git(&remote, &["rev-parse", &format!("{result}^")]), main);
    assert_eq!(
        git(
            &remote,
            &["log", "--format=%s", &format!("{main}..{result}")]
        ),
        "upper"
    );
}

#[tokio::test]
async fn cascade_real_repository_and_conflict() {
    let temp = tempfile::tempdir().expect("temp");
    let root = temp.path();
    let remote = root.join("remote.git");
    let work = root.join("work");
    std::fs::create_dir(&work).expect("mkdir");
    git(
        root,
        &["init", "--bare", "--quiet", remote.to_str().expect("path")],
    );
    git(&work, &["init", "--quiet", "-b", "main"]);
    git(
        &work,
        &["remote", "add", "origin", remote.to_str().expect("path")],
    );
    commit(&work, "base", "base", "base");
    git(&work, &["checkout", "-qb", "one"]);
    let one = commit(&work, "one", "one", "one");
    git(&work, &["checkout", "-qb", "two"]);
    let two = commit(&work, "two", "two", "two");
    git(&work, &["checkout", "-qb", "three"]);
    let three = commit(&work, "three", "three", "three");
    git(&work, &["checkout", "-q", "main"]);
    let main = commit(&work, "new", "new", "new base");
    git(
        &work,
        &["push", "-q", "origin", "main", "one", "two", "three"],
    );
    let rpc_remote = root.join("rpc.git");
    git(
        root,
        &[
            "clone",
            "--bare",
            "--quiet",
            remote.to_str().expect("path"),
            rpc_remote.to_str().expect("path"),
        ],
    );
    let fixture_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/forge-contract/github/actions-stack/permission.json");
    let mut fixture: Value = serde_json::from_slice(&std::fs::read(fixture_path).expect("fixture"))
        .expect("fixture json");
    fixture["rpc"].as_object_mut().expect("rpc").remove("error");
    fixture["rpc"]["result"] = json!({});
    fixture["rpc"]["params"]["expectedStackHeads"][0]["headSha"] = json!(one);
    fixture["exchanges"][0]["response"]["json"][0]["pull_requests"][0]["head"] =
        json!({"ref":"one", "sha":one});
    fixture["exchanges"][1]["response"]["json"]["data"]["_0_repository"]["pullRequest"]["headRepository"]
        ["viewerPermission"] = json!("WRITE");
    let fixture = crate::forge::native::replay::ContractFixture::parse(&fixture.to_string())
        .expect("fixture parse");
    crate::forge::native::replay::run_contract(&fixture, testkit::TOKEN, |target| async move {
        let backend = testkit::backend(&target.origin, Some(testkit::GH_VERSION));
        let cx = backend.test_context(
            &testkit::identity("github.com", "octocat"),
            &target.token,
            "github.com",
        )?;
        *cx.shared
            .extension::<GitRemoteOverride>()
            .0
            .lock()
            .expect("override") = Some(rpc_remote.to_string_lossy().into_owned());
        crate::forge::native::providers::github::backend::GitHubBackend::call(
            cx,
            "pr.run_action",
            target.params,
        )
        .await
    })
    .await
    .expect("RPC rebase");
    let backend = testkit::backend("http://127.0.0.1:1", Some(testkit::GH_VERSION));
    let cx = backend
        .test_context(
            &testkit::identity("github.com", "octocat"),
            &SecretValue::new(testkit::TOKEN),
            "github.com",
        )
        .expect("context");
    let layers = [
        Layer {
            number: 1,
            branch: "one",
            sha: Some(&one),
            state: "open",
        },
        Layer {
            number: 2,
            branch: "two",
            sha: Some(&two),
            state: "open",
        },
        Layer {
            number: 3,
            branch: "three",
            sha: Some(&three),
            state: "open",
        },
    ];
    let refs: Vec<_> = layers.iter().collect();
    cascade(&cx, remote.to_str().expect("path"), "main", &refs, None)
        .await
        .expect("cascade");
    let heads: Vec<_> = ["one", "two", "three"]
        .iter()
        .map(|name| git(&remote, &["rev-parse", &format!("refs/heads/{name}")]))
        .collect();
    let mut parent = main;
    for head in &heads {
        assert_eq!(git(&remote, &["rev-parse", &format!("{head}^")]), parent);
        parent = head.clone();
    }
    let again = [
        Layer {
            number: 1,
            branch: "one",
            sha: Some(&heads[0]),
            state: "open",
        },
        Layer {
            number: 2,
            branch: "two",
            sha: Some(&heads[1]),
            state: "open",
        },
        Layer {
            number: 3,
            branch: "three",
            sha: Some(&heads[2]),
            state: "open",
        },
    ];
    let refs: Vec<_> = again.iter().collect();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let hook = remote.join("hooks/pre-receive");
        std::fs::write(&hook, "#!/bin/sh\nexit 1\n").expect("write hook");
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))
            .expect("chmod hook");
    }
    cascade(&cx, remote.to_str().expect("path"), "main", &refs, None)
        .await
        .expect("unchanged cascade");
    assert_eq!(git(&remote, &["rev-parse", "refs/heads/three"]), heads[2]);
    #[cfg(unix)]
    std::fs::remove_file(remote.join("hooks/pre-receive")).expect("remove test hook");
    // A branch and main both change the same file, making the rebase fail.
    git(&work, &["checkout", "-qb", "conflict"]);
    let conflict = commit(&work, "base", "branch", "branch conflict");
    git(&work, &["checkout", "-q", "main"]);
    commit(&work, "base", "main", "main conflict");
    git(&work, &["push", "-q", "origin", "main", "conflict"]);
    let conflicting = Layer {
        number: 4,
        branch: "conflict",
        sha: Some(&conflict),
        state: "open",
    };
    assert!(matches!(
        cascade(
            &cx,
            remote.to_str().expect("path"),
            "main",
            &[&conflicting],
            None
        )
        .await,
        Err(ForgeError::Transport)
    ));
    assert_eq!(
        git(&remote, &["rev-parse", "refs/heads/conflict"]),
        conflict
    );
}

/// The native cascade and the helper's real `cascadeRebaseStack` (run under node from
/// apps/forge-helper) on two copies of one repository leave the same trees in the same order.
/// Needs node and `pnpm install` in this checkout: run with `cargo test -p goat2-host-forge --lib
/// cascade_matches_the_helper_cascade -- --ignored`.
#[tokio::test]
#[ignore = "differential against the TypeScript helper: needs node and apps/forge-helper dependencies"]
async fn cascade_matches_the_helper_cascade() {
    let temp = tempfile::tempdir().expect("temp");
    let root = temp.path();
    let remote = root.join("remote.git");
    let work = root.join("work");
    std::fs::create_dir(&work).expect("mkdir");
    git(
        root,
        &["init", "--bare", "--quiet", remote.to_str().expect("path")],
    );
    git(&work, &["init", "--quiet", "-b", "main"]);
    git(
        &work,
        &["remote", "add", "origin", remote.to_str().expect("path")],
    );
    commit(&work, "base", "base", "base");
    git(&work, &["checkout", "-qb", "one"]);
    let one = commit(&work, "one", "one", "one");
    git(&work, &["checkout", "-qb", "two"]);
    let two = commit(&work, "two", "two", "two");
    git(&work, &["checkout", "-qb", "three"]);
    let three = commit(&work, "three", "three", "three");
    git(&work, &["checkout", "-q", "main"]);
    commit(&work, "new", "new", "new base");
    git(
        &work,
        &["push", "-q", "origin", "main", "one", "two", "three"],
    );
    let helper_remote = root.join("helper.git");
    git(
        root,
        &[
            "clone",
            "--bare",
            "--quiet",
            remote.to_str().expect("path"),
            helper_remote.to_str().expect("path"),
        ],
    );
    let backend = testkit::backend("http://127.0.0.1:1", Some(testkit::GH_VERSION));
    let cx = backend
        .test_context(
            &testkit::identity("github.com", "octocat"),
            &SecretValue::new(testkit::TOKEN),
            "github.com",
        )
        .expect("context");
    let layers = [
        Layer {
            number: 1,
            branch: "one",
            sha: Some(&one),
            state: "open",
        },
        Layer {
            number: 2,
            branch: "two",
            sha: Some(&two),
            state: "open",
        },
        Layer {
            number: 3,
            branch: "three",
            sha: Some(&three),
            state: "open",
        },
    ];
    let refs: Vec<_> = layers.iter().collect();
    cascade(&cx, remote.to_str().expect("path"), "main", &refs, None)
        .await
        .expect("cascade");
    let helper_layers = json!([{ "number": 1, "headBranch": "one", "headSha": one }, { "number": 2, "headBranch": "two", "headSha": two }, { "number": 3, "headBranch": "three", "headSha": three }]).to_string();
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/forge-helper");
    let helper = Command::new("node")
        .current_dir(workspace)
        .args([
            "--import",
            "../../packages/v1/shared/src/testing/gitEnv.setup.ts",
            "--import",
            "./test/support/v1Hooks.ts",
            "--import",
            "./test/github-contract/client-hook.ts",
            "test/github-contract/scenarios/actions-stack-cascade-w10e.ts",
            helper_remote.to_str().expect("path"),
            &helper_layers,
        ])
        .output()
        .expect("run helper cascade");
    assert!(
        helper.status.success(),
        "helper failed: {}",
        String::from_utf8_lossy(&helper.stderr)
    );
    for branch in ["main", "one", "two", "three"] {
        let reference = format!("refs/heads/{branch}");
        // Commit times need not match; trees and the ordered parent chain must.
        assert_eq!(
            git(&remote, &["log", "--format=%T %s", &reference]),
            git(&helper_remote, &["log", "--format=%T %s", &reference])
        );
    }
}

#[test]
fn stack_layer_rejects_invalid_refs_and_shas() {
    for branch in [
        "", "-bad", "a:b", "a..b", "a@{b", "a~b", "a^b", "a?b", "a*b", "a[b", "a\\b", "a b",
        "a\nb", "a.lock/b", "/a", "a/", ".a", "a.", "a//b", "a/.b", "@",
    ] {
        let layer =
            serde_json::json!({"number": 1, "head": {"ref": branch, "sha": "a".repeat(40)}});
        assert!(super::parse_layer(&layer).is_err(), "accepted {branch:?}");
    }
    for sha in [
        "abc".to_owned(),
        "g".repeat(40),
        "a".repeat(41),
        "é".repeat(20),
    ] {
        let layer = serde_json::json!({"number": 1, "head": {"ref": "feature/one", "sha": sha}});
        assert!(super::parse_layer(&layer).is_err());
    }
    for sha in ["a".repeat(40), "F".repeat(64)] {
        let layer = serde_json::json!({"number": 1, "head": {"ref": "feature/one", "sha": sha}});
        assert!(super::parse_layer(&layer).is_ok());
    }
}
