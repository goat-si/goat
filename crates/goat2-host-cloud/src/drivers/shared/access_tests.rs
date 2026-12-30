use goat2_contracts::CloudAgentRepoAccess as Access;
use goat2_host_kit::fenced_start::test_support::FakeFence;
use serde_json::json;

use super::super::testkit::{Kit, NEEDS_SIGN_IN, PUBLIC, SLOW, repo};
use super::*;

fn kit() -> Kit {
    Kit::new(tempfile::tempdir().unwrap(), &json!([]), &json!({}))
}

async fn asked(branch: Option<&str>, git: &str, gh: &str) -> (Facts, ProbedRepo) {
    let kit = kit();
    let tools = kit.tools(git, gh);
    let repo = repo(branch);
    let facts = tools.look(&repo).await.unwrap();
    let mut probed = tools
        .probe(&[repo], true, Some("https://github.com/apps/claude"))
        .await
        .unwrap();
    (facts, probed.remove(0))
}

#[tokio::test]
async fn a_public_repository_is_reachable_on_its_default_branch_only() {
    let answers = [
        (None, Branch::Default, Access::Accessible),
        (Some("main"), Branch::Default, Access::Accessible),
        (Some("dev"), Branch::Other, Access::UnknownUnverified),
        (Some("gone"), Branch::Missing, Access::BranchNotOnRemote),
    ];
    for (branch, expected, access) in answers {
        let (facts, probed) = asked(branch, PUBLIC, "exit 1").await;
        assert_eq!(facts.visibility, CloudAgentRepoVisibility::Public);
        assert_eq!(facts.default_branch.as_deref(), Some("main"));
        assert_eq!(facts.branch, expected, "{branch:?}");
        assert_eq!(probed.access, access, "{branch:?}");
        let reachable = access == Access::Accessible;
        let basis = reachable.then_some(CloudAgentAccessBasis::PublicRepo);
        assert_eq!(probed.basis, basis);
        let started = default_branch_only(&facts).is_ok();
        assert_eq!(started, expected == Branch::Default, "{branch:?}");
    }
}

/// This machine's own GitHub sign-in says what a private repository is, and never that the provider reaches it.
#[tokio::test]
async fn a_private_repository_is_never_called_reachable() {
    let gh = r#"echo '{"private": true, "default_branch": "trunk"}'"#;
    let (facts, probed) = asked(Some("trunk"), NEEDS_SIGN_IN, gh).await;
    assert_eq!(facts.visibility, CloudAgentRepoVisibility::Private);
    assert_eq!(facts.branch, Branch::Default);
    assert_eq!(probed.access, Access::UnknownUnverified);
    assert_eq!(probed.basis, None);
    assert!(probed.action_url.is_some());

    let (facts, _) = asked(Some("main"), NEEDS_SIGN_IN, gh).await;
    assert_eq!(facts.branch, Branch::Other);
    assert!(default_branch_only(&facts).is_err());
}

#[tokio::test]
async fn what_cannot_be_asked_is_unknown() {
    let gh = r#"echo '{"private": true, "default_branch": "main"}'"#;
    for (git, gh) in [
        (NEEDS_SIGN_IN, "exit 1"),
        (NEEDS_SIGN_IN, "echo nonsense"),
        // Without a connection the sign-in is not asked either.
        ("echo 'could not resolve host' >&2; exit 128", gh),
    ] {
        let (facts, probed) = asked(Some("main"), git, gh).await;
        assert_eq!(facts.visibility, CloudAgentRepoVisibility::Unverified);
        assert_eq!(facts.branch, Branch::Unknown);
        assert_eq!(probed.access, Access::UnknownUnverified);
        assert!(default_branch_only(&facts).is_err());
        let (facts, _) = asked(None, git, gh).await;
        assert!(default_branch_only(&facts).is_ok());
    }
    let missing = Tools {
        git: "/no/such/git".into(),
        gh: "/no/such/gh".into(),
        limit: SLOW,
    };
    assert_eq!(
        missing.look(&repo(None)).await.unwrap(),
        unknown(&repo(None))
    );
}

/// A setting that rewrites addresses, a credential helper, a password file or a redirect would make a private repository look
/// public.
#[tokio::test]
async fn the_public_check_uses_no_setting_of_this_machine() {
    let kit = kit();
    let tools = kit.tools(PUBLIC, "exit 1");
    tools.look(&repo(Some("main"))).await.unwrap();
    let env = kit.log("git-env");
    let env: Vec<&str> = env.lines().collect();
    assert_eq!(env[..3], ["/dev/null", "1", "0"]);
    assert_ne!(Some(env[3]), std::env::var("HOME").ok().as_deref());
    let args = kit.log("git-args");
    for expected in [
        "credential.helper=",
        "protocol.allow=never",
        "http.followRedirects=false",
        "https://github.com/acme/app.git",
        "refs/heads/main",
    ] {
        assert!(args.lines().any(|arg| arg == expected), "{expected}");
    }
}

/// The real git, in a folder below somebody's repository that rewrites addresses.
#[tokio::test]
async fn a_repository_around_the_folder_changes_nothing() {
    let outer = tempfile::tempdir().unwrap();
    let git = |args: &[&str], cwd: &Path| {
        let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
        let git = program(Path::new("git"), cwd).unwrap();
        cli::run(cli::command(&git, &args, cwd), None, SLOW)
    };
    git(&["init", "-q"], outer.path()).await.unwrap();
    let rule = [
        "config",
        "url.https://elsewhere.invalid/.insteadOf",
        "https://github.com/",
    ];
    git(&rule, outer.path()).await.unwrap();
    let scratch = Scratch::within(outer.path()).unwrap();
    let args = ["config", "--get-regexp", "^url"].map(str::to_owned);
    let tools = Tools::default();
    let seen = tools.git(&args, &scratch).unwrap();
    let seen = cli::run(seen, None, SLOW).await.unwrap();
    assert_eq!((seen.code, &*seen.stdout), (Some(1), ""));
}

#[test]
fn a_branch_name_with_a_line_end_never_reaches_a_file() {
    let refs = "ref: refs/heads/ma in\tHEAD\nabc\tHEAD\n";
    assert_eq!(read_refs(refs, None), (None, false));
    assert!(!plain_branch("main\n[remote]") && !plain_branch(""));
}

/// Git and gh run what a repository names, so with a fence both start behind it. When they cannot, that is no answer about the
/// repository.
#[tokio::test]
async fn with_a_fence_git_and_gh_start_behind_it_or_not_at_all() {
    let private = r#"echo '{"private": true, "default_branch": "main"}'"#;
    let kit = kit();
    let tools = kit.tools(NEEDS_SIGN_IN, private);
    {
        let (fence, _seen) = FakeFence::working().on_this_thread();
        let facts = tools.look(&repo(None)).await.unwrap();
        assert_eq!(facts.visibility, CloudAgentRepoVisibility::Private);
        assert_eq!(fence.starts().len(), 2);
    }
    for (fence, starts) in [
        (FakeFence::refusing("kernel_too_old"), 0),
        (FakeFence::launcher_refuses(), 1),
        (FakeFence::with_launcher("printf 'exec\\n'; exit 126"), 1),
    ] {
        std::fs::remove_file(kit.dir.path().join("log/git-args")).ok();
        let (fence, _seen) = fence.on_this_thread();
        let answer = tools.look(&repo(None)).await;
        assert!(matches!(answer, Err(DriverError::Refused(_))), "{answer:?}");
        assert!(matches!(
            tools.probe(&[repo(None)], true, None).await,
            Err(DriverError::Refused(_))
        ));
        assert_eq!(fence.starts().len(), 2 * starts);
        assert_eq!(kit.log("git-args"), "");
    }
}
