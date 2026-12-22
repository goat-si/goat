use super::text_generation::GitTextGenerator;
use super::*;
use serde_json::{Value, json};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

fn git(cwd: &Path, args: &[&str]) -> String {
    let out = goat2_host_testkit::git()
        .current_dir(cwd)
        .env("HOME", cwd)
        .env("XDG_CONFIG_HOME", cwd.join(".config"))
        .args(args)
        .env("GIT_AUTHOR_NAME", "GOAT Test")
        .env("GIT_AUTHOR_EMAIL", "test@goat.local")
        .env("GIT_COMMITTER_NAME", "GOAT Test")
        .env("GIT_COMMITTER_EMAIL", "test@goat.local")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}
fn repo() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let origin = dir.path().join("origin.git");
    git(
        dir.path(),
        &[
            "init",
            "--bare",
            "--initial-branch=main",
            origin.to_str().unwrap(),
        ],
    );
    git(dir.path(), &["clone", origin.to_str().unwrap(), "work"]);
    let cwd = dir.path().join("work");
    git(&cwd, &["config", "user.name", "GOAT Test"]);
    git(&cwd, &["config", "user.email", "test@goat.local"]);
    git(&cwd, &["config", "commit.gpgsign", "false"]);
    git(&cwd, &["config", "push.default", "simple"]);
    std::fs::write(cwd.join("file"), "before\n").unwrap();
    git(&cwd, &["add", "-A"]);
    git(&cwd, &["commit", "-m", "initial"]);
    git(&cwd, &["push", "-u", "origin", "main"]);
    git(&cwd, &["remote", "set-head", "origin", "main"]);
    std::fs::write(cwd.join("file"), "after\n").unwrap();
    (dir, cwd)
}
fn input(cwd: PathBuf) -> StackedActionInput {
    StackedActionInput {
        cwd,
        action: GitStackedAction::Commit,
        commit_message: None,
        feature_branch: false,
        branch_name: None,
        file_paths: None,
        pr_title: None,
        pr_body: None,
        pr_base_branch: None,
        pr_template_path: None,
        pr_target_parent: false,
        validated_fork_target: None,
        pr_draft: false,
    }
}
struct FakeText {
    answers: Mutex<Vec<Result<Value, GitActionError>>>,
    prompts: Mutex<Vec<String>>,
}

#[tokio::test]
async fn configured_commit_policy_is_applied_without_repository_examples() {
    for (style, instructions, expected) in [
        (
            goat2_contracts::SourceControlWritingStyle::ConventionalCommits,
            "",
            "Use Conventional Commits",
        ),
        (
            goat2_contracts::SourceControlWritingStyle::Custom,
            "Use issue identifiers",
            "Use issue identifiers",
        ),
    ] {
        let (_dir, cwd) = repo();
        let text = FakeText::new(vec![Ok(json!({"subject":"Improve files","body":""}))]);
        let options = GitTextOptions {
            style,
            custom_instructions: instructions.into(),
            ..Default::default()
        };
        run_stacked_action_with_text_options(
            &Git::default(),
            &FakePr::default(),
            Some(&text),
            input(cwd),
            &options,
        )
        .await
        .unwrap();
        let prompts = text.prompts.lock().unwrap();
        assert!(prompts[0].contains(expected));
        assert!(!prompts[0].contains("Recent commit subjects from this repository:"));
    }
}

#[tokio::test]
async fn forge_host_uses_configured_text_generator() {
    use crate::forge::host::{ForgeHost, ForgeHostConfig};
    use std::sync::Arc;
    let (dir, cwd) = repo();
    let text = Arc::new(FakeText::new(vec![Ok(
        json!({"subject":"Generated via host","body":""}),
    )]));
    let host = ForgeHost::open(
        dir.path().join("data"),
        Some(ForgeHostConfig {
            text_generator: Some(text.clone()),
            ..Default::default()
        }),
        None,
    );
    host.git_run_action(input(cwd.clone()), None).await.unwrap();
    assert_eq!(
        git(&cwd, &["log", "-1", "--format=%s"]),
        "Generated via host"
    );
    assert_eq!(text.prompts.lock().unwrap().len(), 1);
}
impl FakeText {
    fn new(answers: Vec<Result<Value, GitActionError>>) -> Self {
        Self {
            answers: Mutex::new(answers.into_iter().rev().collect()),
            prompts: Mutex::new(vec![]),
        }
    }
}
#[async_trait]
impl GitTextGenerator for FakeText {
    async fn generate(&self, _: &Path, prompt: &str, _: Value) -> Result<Value, GitActionError> {
        self.prompts.lock().unwrap().push(prompt.to_owned());
        self.answers
            .lock()
            .unwrap()
            .pop()
            .expect("unexpected generation")
    }
}
#[derive(Default)]
struct FakePr {
    created: Mutex<Vec<CreatePrInput>>,
}

fn prepare_template_base(cwd: &Path) {
    std::fs::create_dir_all(cwd.join(".github/PULL_REQUEST_TEMPLATE")).unwrap();
    std::fs::write(
        cwd.join(".github/PULL_REQUEST_TEMPLATE/bug.md"),
        "BUG TEMPLATE",
    )
    .unwrap();
    std::fs::write(
        cwd.join(".github/PULL_REQUEST_TEMPLATE/feature.md"),
        "FEATURE TEMPLATE",
    )
    .unwrap();
    git(cwd, &["add", ".github"]);
    git(cwd, &["commit", "-m", "templates"]);
    git(cwd, &["push"]);
    git(cwd, &["checkout", "-b", "feature"]);
    git(cwd, &["push", "-u", "origin", "feature"]);
}

#[tokio::test]
async fn selected_pr_template_seeds_manual_body() {
    let (_dir, cwd) = repo();
    prepare_template_base(&cwd);
    let driver = FakePr::default();
    let mut action = input(cwd);
    action.action = GitStackedAction::CreatePr;
    action.pr_title = Some("Title".into());
    action.pr_template_path = Some(".github/PULL_REQUEST_TEMPLATE/bug.md".into());
    run_stacked_action_with_text(&Git::default(), &driver, None, action)
        .await
        .unwrap();
    assert_eq!(driver.created.lock().unwrap()[0].body, "BUG TEMPLATE");
}

#[tokio::test]
async fn explicit_empty_body_overrides_selected_pr_template() {
    let (_dir, cwd) = repo();
    prepare_template_base(&cwd);
    let driver = FakePr::default();
    let mut action = input(cwd);
    action.action = GitStackedAction::CreatePr;
    action.pr_title = Some("Title".into());
    action.pr_body = Some(String::new());
    action.pr_template_path = Some(".github/PULL_REQUEST_TEMPLATE/bug.md".into());
    run_stacked_action_with_text(&Git::default(), &driver, None, action)
        .await
        .unwrap();
    assert_eq!(driver.created.lock().unwrap()[0].body, "");
}

#[tokio::test]
async fn selected_pr_template_seeds_generated_prompt() {
    let (_dir, cwd) = repo();
    prepare_template_base(&cwd);
    let driver = FakePr::default();
    let generator = FakeText::new(vec![Ok(json!({"title":"Title","body":"Generated"}))]);
    let mut action = input(cwd);
    action.action = GitStackedAction::CreatePr;
    action.pr_template_path = Some(".github/PULL_REQUEST_TEMPLATE/feature.md".into());
    run_stacked_action_with_text(&Git::default(), &driver, Some(&generator), action)
        .await
        .unwrap();
    assert!(generator.prompts.lock().unwrap()[0].contains("FEATURE TEMPLATE"));
    assert_eq!(driver.created.lock().unwrap()[0].body, "Generated");
}

#[tokio::test]
async fn selected_pr_template_rejects_paths_outside_base_tree() {
    let (_dir, cwd) = repo();
    prepare_template_base(&cwd);
    let driver = FakePr::default();
    let mut action = input(cwd);
    action.action = GitStackedAction::CreatePr;
    action.pr_title = Some("Title".into());
    action.pr_template_path = Some("../../secret".into());
    assert!(
        run_stacked_action_with_text(&Git::default(), &driver, None, action)
            .await
            .is_err()
    );
    assert!(driver.created.lock().unwrap().is_empty());
}

#[tokio::test]
async fn create_pr_rejects_missing_remote_base_before_mutation() {
    let (_dir, cwd) = repo();
    git(&cwd, &["checkout", "-b", "feature"]);
    git(&cwd, &["push", "-u", "origin", "feature"]);
    let driver = FakePr::default();
    let mut action = input(cwd);
    action.action = GitStackedAction::CreatePr;
    action.pr_base_branch = Some("missing".to_owned());
    action.pr_title = Some("Title".to_owned());
    let result = run_stacked_action_with_text_options(
        &Git::default(),
        &driver,
        None,
        action,
        &GitTextOptions::default(),
    )
    .await;
    assert!(result.is_err());
    assert!(driver.created.lock().unwrap().is_empty());
}

#[tokio::test]
async fn create_pr_accepts_existing_remote_base() {
    let (_dir, cwd) = repo();
    git(&cwd, &["checkout", "-b", "feature"]);
    git(&cwd, &["push", "-u", "origin", "feature"]);
    let driver = FakePr::default();
    let mut action = input(cwd);
    action.action = GitStackedAction::CreatePr;
    action.pr_base_branch = Some("main".to_owned());
    action.pr_title = Some("Title".to_owned());
    run_stacked_action_with_text_options(
        &Git::default(),
        &driver,
        None,
        action,
        &GitTextOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(driver.created.lock().unwrap()[0].base_branch, "main");
}

#[tokio::test]
async fn create_pr_validates_against_primary_remote_not_branch_upstream() {
    let (dir, cwd) = repo();
    git(&cwd, &["checkout", "-b", "feature"]);
    git(&cwd, &["push", "-u", "origin", "feature"]);
    git(dir.path(), &["init", "--bare", "other.git"]);
    git(&cwd, &["remote", "add", "other", "../other.git"]);
    git(&cwd, &["push", "-u", "other", "feature"]);
    let driver = FakePr::default();
    let mut action = input(cwd);
    action.action = GitStackedAction::CreatePr;
    action.pr_base_branch = Some("main".to_owned());
    action.pr_title = Some("Title".to_owned());
    run_stacked_action_with_text_options(
        &Git::default(),
        &driver,
        None,
        action,
        &GitTextOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(driver.created.lock().unwrap()[0].base_branch, "main");
}
#[async_trait]
impl ForgePrDriver for FakePr {
    async fn check_ready(&self, _: &Path) -> Result<(), GitActionError> {
        Ok(())
    }
    async fn find_open_pr(
        &self,
        _: &Path,
        _: &str,
    ) -> Result<Option<PullRequestSummary>, GitActionError> {
        Ok(None)
    }
    async fn create_pr(
        &self,
        _: &Path,
        input: CreatePrInput,
    ) -> Result<PullRequestSummary, GitActionError> {
        self.created.lock().unwrap().push(input.clone());
        Ok(PullRequestSummary {
            host: "example.test".into(),
            repository: "owner/repo".into(),
            number: NonZeroU32::new(1).unwrap(),
            url: "https://example.test/pr/1".into(),
            state: goat2_contracts::PullRequestState::Open,
            title: input.title,
            head_branch: input.head_branch,
            base_branch: input.base_branch,
            is_draft: input.draft,
            updated_at: None,
            synced_at: "2026-01-01T00:00:00Z".into(),
            author: None,
            additions: None,
            deletions: None,
            changed_files: None,
            review_decision: None,
            checks_state: None,
            mergeability: None,
            rebase_required: None,
            labels: None,
            viewer_review_requested: None,
            merged_at: None,
            closed_at: None,
            watching: None,
        })
    }
}

#[tokio::test]
async fn generated_commit_contains_subject_and_body() {
    let (_dir, cwd) = repo();
    let text = FakeText::new(vec![Ok(
        json!({"subject":"Improve files.","body":"Details"}),
    )]);
    run_stacked_action_with_text(
        &Git::default(),
        &FakePr::default(),
        Some(&text),
        input(cwd.clone()),
    )
    .await
    .unwrap();
    assert_eq!(
        git(&cwd, &["log", "-1", "--format=%s%n%b"]),
        "Improve files\nDetails"
    );
    assert!(text.prompts.lock().unwrap()[0].contains("+after"));
    assert!(
        text.prompts.lock().unwrap()[0]
            .contains("Recent commit subjects from this repository:\ninitial")
    );
}
#[tokio::test]
async fn generated_feature_branch_is_deduplicated() {
    let (_dir, cwd) = repo();
    git(&cwd, &["branch", "feature/new-work"]);
    let text = FakeText::new(vec![Ok(
        json!({"subject":"Add work","body":"", "branch":"New work"}),
    )]);
    let mut action = input(cwd.clone());
    action.feature_branch = true;
    run_stacked_action_with_text(&Git::default(), &FakePr::default(), Some(&text), action)
        .await
        .unwrap();
    assert_eq!(
        git(&cwd, &["branch", "--show-current"]),
        "feature/new-work-2"
    );
}
#[tokio::test]
async fn custom_message_creates_subject_branch_without_generator() {
    let (_dir, cwd) = repo();
    let mut action = input(cwd.clone());
    action.feature_branch = true;
    action.commit_message = Some("Add Search".into());
    run_stacked_action_with_text(&Git::default(), &FakePr::default(), None, action)
        .await
        .unwrap();
    assert_eq!(
        git(&cwd, &["branch", "--show-current"]),
        "feature/add-search"
    );
}

#[tokio::test]
async fn custom_feature_branch_with_no_selected_changes_does_not_mutate() {
    let (_dir, cwd) = repo();
    std::fs::write(cwd.join("unchanged"), "same\n").unwrap();
    git(&cwd, &["add", "unchanged"]);
    git(&cwd, &["commit", "-m", "Add unchanged"]);
    let mut action = input(cwd.clone());
    action.feature_branch = true;
    action.commit_message = Some("Add Search".into());
    action.file_paths = Some(vec!["unchanged".into()]);
    let failure = run_stacked_action_with_text(&Git::default(), &FakePr::default(), None, action)
        .await
        .unwrap_err();
    assert!(!failure.mutated);
    assert_eq!(git(&cwd, &["branch", "--show-current"]), "main");
}

#[tokio::test]
async fn generated_commit_skips_clean_selected_paths() {
    let (_dir, cwd) = repo();
    std::fs::write(cwd.join("unchanged"), "same\n").unwrap();
    git(&cwd, &["add", "unchanged"]);
    git(&cwd, &["commit", "-m", "Add unchanged"]);
    let mut action = input(cwd.clone());
    action.file_paths = Some(vec!["unchanged".into()]);
    let text = FakeText::new(vec![]);
    let result =
        run_stacked_action_with_text(&Git::default(), &FakePr::default(), Some(&text), action)
            .await
            .unwrap();
    assert_eq!(result.commit.status, GitCommitStepStatus::SkippedNoChanges);
    assert!(text.prompts.lock().unwrap().is_empty());
    assert_eq!(git(&cwd, &["log", "-1", "--format=%s"]), "Add unchanged");
}
#[tokio::test]
async fn generated_pr_receives_template() {
    let (_dir, cwd) = repo();
    std::fs::create_dir_all(cwd.join(".github")).unwrap();
    std::fs::write(
        cwd.join(".github/pull_request_template.md"),
        "## Checklist\n",
    )
    .unwrap();
    git(&cwd, &["add", ".github/pull_request_template.md"]);
    git(&cwd, &["commit", "-m", "Add template"]);
    git(&cwd, &["push"]);
    git(&cwd, &["checkout", "-b", "feature/test"]);
    let text = FakeText::new(vec![Ok(
        json!({"title":"New title","body":"## Checklist\n- done"}),
    )]);
    let mut action = input(cwd.clone());
    action.action = GitStackedAction::CommitPushPr;
    action.commit_message = Some("Commit".into());
    let pr = FakePr::default();
    run_stacked_action_with_text(&Git::default(), &pr, Some(&text), action)
        .await
        .unwrap();
    assert_eq!(pr.created.lock().unwrap()[0].title, "New title");
    assert_eq!(pr.created.lock().unwrap()[0].body, "## Checklist\n- done");
    assert!(text.prompts.lock().unwrap()[0].contains("## Checklist"));
}

#[tokio::test]
async fn pr_options_include_thread_and_can_disable_template() {
    let (_dir, cwd) = repo();
    std::fs::create_dir_all(cwd.join(".github")).unwrap();
    std::fs::write(
        cwd.join(".github/pull_request_template.md"),
        "template sentinel",
    )
    .unwrap();
    git(&cwd, &["add", ".github/pull_request_template.md"]);
    git(&cwd, &["commit", "-m", "Add template"]);
    git(&cwd, &["push"]);
    git(&cwd, &["checkout", "-b", "feature/test"]);
    let text = FakeText::new(vec![Ok(json!({"title":"Title","body":"Body"}))]);
    let mut action = input(cwd);
    action.action = GitStackedAction::CommitPushPr;
    action.commit_message = Some("Commit".into());
    let options = GitTextOptions {
        style: goat2_contracts::SourceControlWritingStyle::Custom,
        custom_instructions: "specific style".into(),
        follow_templates: false,
        thread_context: Some("thread sentinel".into()),
        ..Default::default()
    };
    run_stacked_action_with_text_options(
        &Git::default(),
        &FakePr::default(),
        Some(&text),
        action,
        &options,
    )
    .await
    .unwrap();
    let prompts = text.prompts.lock().unwrap();
    assert!(prompts[0].contains("thread sentinel"));
    assert!(prompts[0].contains("specific style"));
    assert!(!prompts[0].contains("template sentinel"));
}

#[tokio::test]
async fn pr_context_uses_non_origin_remote_base() {
    let (_dir, cwd) = repo();
    git(&cwd, &["remote", "rename", "origin", "upstream"]);
    std::fs::write(cwd.join("local-only"), "base divergence\n").unwrap();
    git(&cwd, &["add", "local-only"]);
    git(&cwd, &["commit", "-m", "local-only commit"]);
    git(&cwd, &["checkout", "-b", "feature/test"]);
    let text = FakeText::new(vec![Ok(json!({"title":"Title","body":"Body"}))]);
    let mut action = input(cwd.clone());
    action.action = GitStackedAction::CommitPushPr;
    action.commit_message = Some("Commit".into());
    run_stacked_action_with_text(&Git::default(), &FakePr::default(), Some(&text), action)
        .await
        .unwrap();
    let prompts = text.prompts.lock().unwrap();
    let commits = prompts[0]
        .split("Commits:\n")
        .nth(1)
        .unwrap()
        .split("\n\nDiff stat:")
        .next()
        .unwrap();
    assert!(commits.contains("local-only commit"));
}

#[tokio::test]
async fn pr_context_uses_selected_base_remote_not_fork_upstream() {
    let (dir, cwd) = repo();
    git(dir.path(), &["init", "--bare", "fork.git"]);
    git(&cwd, &["remote", "add", "fork", "../fork.git"]);
    git(&cwd, &["push", "fork", "main:main"]);
    std::fs::write(cwd.join("base-only"), "base\n").unwrap();
    git(&cwd, &["add", "base-only"]);
    git(&cwd, &["commit", "-m", "base-only sentinel"]);
    git(&cwd, &["push", "origin", "main"]);
    git(&cwd, &["checkout", "-b", "feature"]);
    std::fs::write(cwd.join("feature-only"), "feature\n").unwrap();
    git(&cwd, &["add", "feature-only"]);
    git(&cwd, &["commit", "-m", "feature-only sentinel"]);
    git(&cwd, &["push", "-u", "fork", "feature"]);
    let text = FakeText::new(vec![Ok(json!({"title":"Title","body":"Body"}))]);
    let mut action = input(cwd);
    action.action = GitStackedAction::CreatePr;
    action.pr_base_branch = Some("main".into());
    let driver = FakePr::default();
    run_stacked_action_with_text(&Git::default(), &driver, Some(&text), action)
        .await
        .unwrap();
    assert_eq!(driver.created.lock().unwrap()[0].head_remote, "fork");
    assert_eq!(driver.created.lock().unwrap()[0].base_remote, "origin");
    let prompts = text.prompts.lock().unwrap();
    let commits = prompts[0]
        .split("Commits:\n")
        .nth(1)
        .unwrap()
        .split("\n\nDiff stat:")
        .next()
        .unwrap();
    assert!(commits.contains("feature-only sentinel"));
    assert!(!commits.contains("base-only sentinel"));
}
#[tokio::test]
async fn generation_failure_and_bad_schema_are_pre_mutation_errors() {
    for answer in [
        Err(GitActionError::Unavailable("private secret".into())),
        Ok(json!({"subject":1, "body":""})),
    ] {
        let (_dir, cwd) = repo();
        let text = FakeText::new(vec![answer]);
        let err = run_stacked_action_with_text(
            &Git::default(),
            &FakePr::default(),
            Some(&text),
            input(cwd.clone()),
        )
        .await
        .unwrap_err();
        assert_eq!(text.prompts.lock().unwrap().len(), 1);
        assert!(!err.mutated);
        assert!(!err.error.to_string().contains("private secret"));
        assert_eq!(git(&cwd, &["log", "-1", "--format=%s"]), "initial");
    }
}
#[tokio::test]
async fn no_generator_keeps_blank_message_rejection() {
    let (_dir, cwd) = repo();
    let err = run_stacked_action_with_text(&Git::default(), &FakePr::default(), None, input(cwd))
        .await
        .unwrap_err();
    assert!(matches!(err.error, GitActionError::InvalidRequest(_)));
    assert!(!err.mutated);
}

#[tokio::test]
async fn no_generator_and_no_message_keeps_branch_rejection() {
    let (_dir, cwd) = repo();
    let mut action = input(cwd.clone());
    action.feature_branch = true;
    let err = run_stacked_action_with_text(&Git::default(), &FakePr::default(), None, action)
        .await
        .unwrap_err();
    assert!(matches!(err.error, GitActionError::InvalidRequest(_)));
    assert!(!err.mutated);
    assert_eq!(git(&cwd, &["branch", "--show-current"]), "main");
}

#[tokio::test]
async fn pr_generation_failure_reports_prior_commit_and_does_not_create_pr() {
    let (_dir, cwd) = repo();
    git(&cwd, &["checkout", "-b", "feature/test"]);
    let text = FakeText::new(vec![Err(GitActionError::Unavailable(
        "private secret".into(),
    ))]);
    let mut action = input(cwd.clone());
    action.action = GitStackedAction::CommitPushPr;
    action.commit_message = Some("Commit".into());
    let pr = FakePr::default();
    let err = run_stacked_action_with_text(&Git::default(), &pr, Some(&text), action)
        .await
        .unwrap_err();
    assert!(err.mutated);
    assert_eq!(err.commit.subject.as_deref(), Some("Commit"));
    assert!(!err.error.to_string().contains("private secret"));
    assert!(pr.created.lock().unwrap().is_empty());
    assert_eq!(err.pr.status, GitPrStepStatus::Unknown("failed".into()));
}

#[cfg(unix)]
#[tokio::test]
async fn fork_parent_target_uses_fork_push_and_allows_same_named_branch() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, cwd) = repo();
    git(
        &cwd,
        &[
            "config",
            &format!("url.{}.insteadOf", dir.path().join("origin.git").display()),
            "https://github.com/fork/project.git",
        ],
    );
    git(
        &cwd,
        &[
            "remote",
            "add",
            "upstream",
            dir.path().join("origin.git").to_str().unwrap(),
        ],
    );
    git(&cwd, &["fetch", "upstream", "main"]);
    git(&cwd, &["remote", "set-head", "upstream", "main"]);
    git(&cwd, &["add", "file"]);
    git(&cwd, &["commit", "-m", "fork change"]);
    let wrapper = dir.path().join("git-wrapper");
    std::fs::write(
        &wrapper,
        r#"#!/bin/sh
HOME="$(dirname "$0")/isolated-home"
XDG_CONFIG_HOME="$HOME/.config"
GIT_CONFIG_GLOBAL="$HOME/gitconfig"
GIT_CONFIG_NOSYSTEM=1
export HOME XDG_CONFIG_HOME GIT_CONFIG_GLOBAL GIT_CONFIG_NOSYSTEM
mkdir -p "$HOME"
touch "$GIT_CONFIG_GLOBAL"
# The fixture rewrites the fake GitHub URL to its local bare repository.
if [ "$1" = config ] && [ "$2" = --null ] && [ "$3" = --get-regexp ]; then exit 1; fi
if [ "$1" = remote ] && [ "$2" = get-url ]; then
  for arg in "$@"; do last="$arg"; done
  case "$last" in
    origin) echo 'https://github.com/fork/project.git'; exit 0;;
    upstream) echo 'https://github.com/upstream/project.git'; exit 0;;
  esac
fi
exec git "$@"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let driver = FakePr::default();
    let mut action = input(cwd.clone());
    action.action = GitStackedAction::CreatePr;
    action.pr_title = Some("Fork change".into());
    action.pr_base_branch = Some("main".into());
    action.pr_target_parent = true;
    action.validated_fork_target = Some(ValidatedForkTarget {
        primary_remote: "origin".into(),
        remote: "upstream".into(),
        parent: "github.com/upstream/project".into(),
        fork: "github.com/fork/project".into(),
    });
    git(&cwd, &["config", "branch.main.pushRemote", "upstream"]);
    let refused = run_stacked_action_with_text_options(
        &Git::new(wrapper.clone()),
        &driver,
        None,
        action.clone(),
        &GitTextOptions::default(),
    )
    .await
    .unwrap_err();
    assert!(!refused.mutated);
    assert!(driver.created.lock().unwrap().is_empty());
    git(&cwd, &["config", "--unset", "branch.main.pushRemote"]);
    let result = run_stacked_action_with_text_options(
        &Git::new(wrapper.clone()),
        &driver,
        None,
        action.clone(),
        &GitTextOptions::default(),
    )
    .await;
    assert!(result.is_ok(), "{result:?}");
    let mut automatic = action;
    automatic.pr_base_branch = None;
    let result = run_stacked_action_with_text_options(
        &Git::new(wrapper),
        &driver,
        None,
        automatic,
        &GitTextOptions::default(),
    )
    .await;
    assert!(result.is_ok(), "{result:?}");
    let created = driver.created.lock().unwrap();
    assert_eq!(created[1].base_branch, "main");
    assert_eq!(created[0].base_remote, "upstream");
    assert_eq!(created[0].head_remote, "origin");
    assert_eq!(
        created[0].expected_base_repository.as_deref(),
        Some("github.com/upstream/project")
    );
    assert_eq!(
        created[0].expected_head_repository.as_deref(),
        Some("github.com/fork/project")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn differently_named_fork_preserves_pinned_head() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, cwd) = repo();
    git(
        &cwd,
        &[
            "config",
            &format!("url.{}.insteadOf", dir.path().join("origin.git").display()),
            "https://github.com/fork/renamed.git",
        ],
    );
    let bare = dir.path().join("origin.git");
    git(&cwd, &["remote", "add", "upstream", bare.to_str().unwrap()]);
    git(&cwd, &["fetch", "upstream", "main"]);
    let before = git(&bare, &["rev-parse", "refs/heads/main"]);
    git(&cwd, &["add", "file"]);
    git(&cwd, &["commit", "-m", "fork change"]);
    let wrapper = dir.path().join("git-wrapper");
    std::fs::write(
        &wrapper,
        r#"#!/bin/sh
HOME="$(dirname "$0")/isolated-home"
XDG_CONFIG_HOME="$HOME/.config"
GIT_CONFIG_GLOBAL="$HOME/gitconfig"
GIT_CONFIG_NOSYSTEM=1
export HOME XDG_CONFIG_HOME GIT_CONFIG_GLOBAL GIT_CONFIG_NOSYSTEM
mkdir -p "$HOME"
touch "$GIT_CONFIG_GLOBAL"
# The fixture rewrites the fake GitHub URL to its local bare repository.
if [ "$1" = config ] && [ "$2" = --null ] && [ "$3" = --get-regexp ]; then exit 1; fi
if [ "$1" = push ] && git config --get-all remote.origin.pushurl | grep -qx ""; then exit 87; fi
if [ "$1" = remote ] && [ "$2" = get-url ]; then
  for arg in "$@"; do last="$arg"; done
  case "$last" in
    origin) echo 'https://github.com/fork/renamed.git'; exit 0;;
    upstream) echo 'https://github.com/upstream/project.git'; exit 0;;
  esac
fi
exec git "$@"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let driver = FakePr::default();
    let mut action = input(cwd.clone());
    action.action = GitStackedAction::CreatePr;
    action.pr_title = Some("Fork change".into());
    action.pr_base_branch = Some("main".into());
    action.pr_target_parent = true;
    action.validated_fork_target = Some(ValidatedForkTarget {
        primary_remote: "origin".into(),
        remote: "upstream".into(),
        parent: "github.com/upstream/project".into(),
        fork: "github.com/fork/renamed".into(),
    });
    let result = run_stacked_action_with_text_options(
        &Git::new(wrapper),
        &driver,
        None,
        action,
        &GitTextOptions::default(),
    )
    .await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(
        driver.created.lock().unwrap()[0]
            .expected_head_repository
            .as_deref(),
        Some("github.com/fork/renamed")
    );
    assert_ne!(git(&bare, &["rev-parse", "refs/heads/main"]), before);
}

#[cfg(unix)]
#[tokio::test]
async fn fork_push_updates_only_the_configured_tracking_ref() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, cwd) = repo();
    git(
        &cwd,
        &[
            "config",
            "--replace-all",
            "remote.origin.fetch",
            "+refs/heads/*:refs/custom/fork/*",
        ],
    );
    git(&cwd, &["update-ref", "-d", "refs/remotes/origin/main"]);
    git(
        &cwd,
        &[
            "config",
            &format!("url.{}.insteadOf", dir.path().join("origin.git").display()),
            "https://github.com/fork/renamed.git",
        ],
    );
    let bare = dir.path().join("origin.git");
    git(&cwd, &["remote", "add", "upstream", bare.to_str().unwrap()]);
    git(&cwd, &["fetch", "upstream", "main"]);
    let before = git(&bare, &["rev-parse", "refs/heads/main"]);
    git(&cwd, &["add", "file"]);
    git(&cwd, &["commit", "-m", "fork change"]);
    let wrapper = dir.path().join("git-wrapper");
    std::fs::write(
        &wrapper,
        r#"#!/bin/sh
HOME="$(dirname "$0")/isolated-home"
XDG_CONFIG_HOME="$HOME/.config"
GIT_CONFIG_GLOBAL="$HOME/gitconfig"
GIT_CONFIG_NOSYSTEM=1
export HOME XDG_CONFIG_HOME GIT_CONFIG_GLOBAL GIT_CONFIG_NOSYSTEM
mkdir -p "$HOME"
touch "$GIT_CONFIG_GLOBAL"
# The fixture rewrites the fake GitHub URL to its local bare repository.
if [ "$1" = config ] && [ "$2" = --null ] && [ "$3" = --get-regexp ]; then exit 1; fi
if [ "$1" = push ] && git config --get-all remote.origin.pushurl | grep -qx ""; then exit 87; fi
if [ "$1" = remote ] && [ "$2" = get-url ]; then
  for arg in "$@"; do last="$arg"; done
  case "$last" in
    origin) echo 'https://github.com/fork/renamed.git'; exit 0;;
    upstream) echo 'https://github.com/upstream/project.git'; exit 0;;
  esac
fi
exec git "$@"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let driver = FakePr::default();
    let mut action = input(cwd.clone());
    action.action = GitStackedAction::CreatePr;
    action.pr_title = Some("Fork change".into());
    action.pr_base_branch = Some("main".into());
    action.pr_target_parent = true;
    action.validated_fork_target = Some(ValidatedForkTarget {
        primary_remote: "origin".into(),
        remote: "upstream".into(),
        parent: "github.com/upstream/project".into(),
        fork: "github.com/fork/renamed".into(),
    });
    let result = run_stacked_action_with_text_options(
        &Git::new(wrapper),
        &driver,
        None,
        action,
        &GitTextOptions::default(),
    )
    .await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(
        driver.created.lock().unwrap()[0]
            .expected_head_repository
            .as_deref(),
        Some("github.com/fork/renamed")
    );
    assert_ne!(git(&bare, &["rev-parse", "refs/heads/main"]), before);
    assert_eq!(
        git(&cwd, &["rev-parse", "refs/custom/fork/main"]),
        git(&cwd, &["rev-parse", "HEAD"])
    );
    assert_eq!(
        git(
            &cwd,
            &[
                "for-each-ref",
                "--format=%(refname)",
                "refs/remotes/origin/main"
            ]
        ),
        ""
    );
}

#[cfg(unix)]
#[tokio::test]
async fn fork_push_respects_a_negative_fetch_refspec() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, cwd) = repo();
    git(
        &cwd,
        &[
            "config",
            "--replace-all",
            "remote.origin.fetch",
            "+refs/heads/*:refs/custom/fork/*",
        ],
    );
    git(
        &cwd,
        &["config", "--add", "remote.origin.fetch", "^refs/heads/main"],
    );
    git(&cwd, &["update-ref", "-d", "refs/remotes/origin/main"]);
    git(
        &cwd,
        &[
            "config",
            &format!("url.{}.insteadOf", dir.path().join("origin.git").display()),
            "https://github.com/fork/renamed.git",
        ],
    );
    let bare = dir.path().join("origin.git");
    git(&cwd, &["remote", "add", "upstream", bare.to_str().unwrap()]);
    git(&cwd, &["fetch", "upstream", "main"]);
    let before = git(&bare, &["rev-parse", "refs/heads/main"]);
    git(&cwd, &["add", "file"]);
    git(&cwd, &["commit", "-m", "fork change"]);
    let wrapper = dir.path().join("git-wrapper");
    std::fs::write(
        &wrapper,
        r#"#!/bin/sh
HOME="$(dirname "$0")/isolated-home"
XDG_CONFIG_HOME="$HOME/.config"
GIT_CONFIG_GLOBAL="$HOME/gitconfig"
GIT_CONFIG_NOSYSTEM=1
export HOME XDG_CONFIG_HOME GIT_CONFIG_GLOBAL GIT_CONFIG_NOSYSTEM
mkdir -p "$HOME"
touch "$GIT_CONFIG_GLOBAL"
# The fixture rewrites the fake GitHub URL to its local bare repository.
if [ "$1" = config ] && [ "$2" = --null ] && [ "$3" = --get-regexp ]; then exit 1; fi
if [ "$1" = push ] && git config --get-all remote.origin.pushurl | grep -qx ""; then exit 87; fi
if [ "$1" = remote ] && [ "$2" = get-url ]; then
  for arg in "$@"; do last="$arg"; done
  case "$last" in
    origin) echo 'https://github.com/fork/renamed.git'; exit 0;;
    upstream) echo 'https://github.com/upstream/project.git'; exit 0;;
  esac
fi
exec git "$@"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let driver = FakePr::default();
    let mut action = input(cwd.clone());
    action.action = GitStackedAction::CreatePr;
    action.pr_title = Some("Fork change".into());
    action.pr_base_branch = Some("main".into());
    action.pr_target_parent = true;
    action.validated_fork_target = Some(ValidatedForkTarget {
        primary_remote: "origin".into(),
        remote: "upstream".into(),
        parent: "github.com/upstream/project".into(),
        fork: "github.com/fork/renamed".into(),
    });
    let result = run_stacked_action_with_text_options(
        &Git::new(wrapper),
        &driver,
        None,
        action,
        &GitTextOptions::default(),
    )
    .await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(
        driver.created.lock().unwrap()[0]
            .expected_head_repository
            .as_deref(),
        Some("github.com/fork/renamed")
    );
    assert_ne!(git(&bare, &["rev-parse", "refs/heads/main"]), before);
    assert_eq!(
        git(
            &cwd,
            &[
                "for-each-ref",
                "--format=%(refname)",
                "refs/custom/fork/main"
            ]
        ),
        ""
    );
    assert_eq!(
        git(
            &cwd,
            &[
                "for-each-ref",
                "--format=%(refname)",
                "refs/remotes/origin/main"
            ]
        ),
        ""
    );
}

#[cfg(unix)]
#[tokio::test]
async fn fork_push_keeps_the_validated_destination_when_config_changes() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, cwd) = repo();
    git(
        &cwd,
        &[
            "config",
            &format!("url.{}.insteadOf", dir.path().join("origin.git").display()),
            "https://github.com/fork/project.git",
        ],
    );
    let fork = dir.path().join("origin.git");
    let parent = dir.path().join("parent.git");
    git(
        dir.path(),
        &[
            "clone",
            "--bare",
            fork.to_str().unwrap(),
            parent.to_str().unwrap(),
        ],
    );
    git(
        &cwd,
        &["remote", "add", "upstream", parent.to_str().unwrap()],
    );
    git(&cwd, &["fetch", "upstream", "main"]);
    let parent_before = git(&parent, &["rev-parse", "refs/heads/main"]);
    git(&cwd, &["add", "file"]);
    git(&cwd, &["commit", "-m", "fork change"]);
    let marker = dir.path().join("seen");
    let wrapper = dir.path().join("git-wrapper");
    let quote = |path: &Path| format!("'{}'", path.display().to_string().replace('\'', "'\\''"));
    std::fs::write(
        &wrapper,
        format!(
            r#"#!/bin/sh
HOME="$(dirname "$0")/isolated-home"
XDG_CONFIG_HOME="$HOME/.config"
GIT_CONFIG_GLOBAL="$HOME/gitconfig"
GIT_CONFIG_NOSYSTEM=1
export HOME XDG_CONFIG_HOME GIT_CONFIG_GLOBAL GIT_CONFIG_NOSYSTEM
mkdir -p "$HOME"
touch "$GIT_CONFIG_GLOBAL"
# The fixture rewrites the fake GitHub URL to its local bare repository.
if [ "$1" = config ] && [ "$2" = --null ] && [ "$3" = --get-regexp ]; then exit 1; fi
if [ "$1" = remote ] && [ "$2" = get-url ]; then
  for arg in "$@"; do last="$arg"; done
  case "$last" in
    origin) echo 'https://github.com/fork/project.git'; exit 0;;
    upstream) echo 'https://github.com/upstream/project.git'; exit 0;;
  esac
fi
if [ "$1" = push ]; then : > {marker}; git config branch.main.pushRemote upstream; fi
exec git "$@"
"#,
            marker = quote(&marker)
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let driver = FakePr::default();
    let mut action = input(cwd.clone());
    action.action = GitStackedAction::CreatePr;
    action.pr_title = Some("Fork change".into());
    action.pr_base_branch = Some("main".into());
    action.pr_target_parent = true;
    action.validated_fork_target = Some(ValidatedForkTarget {
        primary_remote: "origin".into(),
        remote: "upstream".into(),
        parent: "github.com/upstream/project".into(),
        fork: "github.com/fork/project".into(),
    });
    let result = run_stacked_action_with_text_options(
        &Git::new(wrapper),
        &driver,
        None,
        action,
        &GitTextOptions::default(),
    )
    .await;
    assert!(result.is_ok(), "{result:?}");
    assert!(
        marker.exists(),
        "push configuration must change after the destination is pinned"
    );
    assert_eq!(git(&cwd, &["config", "branch.main.pushRemote"]), "upstream");
    assert_eq!(
        git(&fork, &["rev-parse", "refs/heads/main"]),
        git(&cwd, &["rev-parse", "HEAD"])
    );
    assert_eq!(
        git(&parent, &["rev-parse", "refs/heads/main"]),
        parent_before
    );
    assert_eq!(driver.created.lock().unwrap()[0].head_remote, "origin");
}

#[cfg(unix)]
#[tokio::test]
async fn fork_push_keeps_the_validated_url_when_remote_config_changes() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, cwd) = repo();
    let fork = dir.path().join("origin.git");
    let parent = dir.path().join("parent.git");
    git(
        dir.path(),
        &[
            "clone",
            "--bare",
            fork.to_str().unwrap(),
            parent.to_str().unwrap(),
        ],
    );
    git(
        &cwd,
        &["remote", "add", "upstream", parent.to_str().unwrap()],
    );
    git(&cwd, &["fetch", "upstream", "main"]);
    let parent_before = git(&parent, &["rev-parse", "refs/heads/main"]);
    git(&cwd, &["add", "file"]);
    git(&cwd, &["commit", "-m", "fork change"]);
    git(
        &cwd,
        &[
            "config",
            &format!("url.{}.insteadOf", fork.display()),
            "https://github.com/fork/project.git",
        ],
    );
    let wrapper = dir.path().join("git-wrapper");
    let quote = |path: &Path| format!("'{}'", path.display().to_string().replace('\'', "'\\''"));
    std::fs::write(
        &wrapper,
        format!(
            r#"#!/bin/sh
HOME="$(dirname "$0")/isolated-home"
XDG_CONFIG_HOME="$HOME/.config"
GIT_CONFIG_GLOBAL="$HOME/gitconfig"
GIT_CONFIG_NOSYSTEM=1
export HOME XDG_CONFIG_HOME GIT_CONFIG_GLOBAL GIT_CONFIG_NOSYSTEM
mkdir -p "$HOME"
touch "$GIT_CONFIG_GLOBAL"
# The fixture rewrites the fake GitHub URL to its local bare repository.
if [ "$1" = config ] && [ "$2" = --null ] && [ "$3" = --get-regexp ]; then exit 1; fi
if [ "$1" = remote ] && [ "$2" = get-url ]; then
  for arg in "$@"; do last="$arg"; done
  case "$last" in
    origin) echo 'https://github.com/fork/project.git'; exit 0;;
    upstream) echo 'https://github.com/upstream/project.git'; exit 0;;
  esac
fi
if [ "$1" = push ]; then git config remote.origin.pushurl {parent}; fi
exec git "$@"
"#,
            parent = quote(&parent)
        ),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let driver = FakePr::default();
    let mut action = input(cwd.clone());
    action.action = GitStackedAction::CreatePr;
    action.pr_title = Some("Fork change".into());
    action.pr_base_branch = Some("main".into());
    action.pr_target_parent = true;
    action.validated_fork_target = Some(ValidatedForkTarget {
        primary_remote: "origin".into(),
        remote: "upstream".into(),
        parent: "github.com/upstream/project".into(),
        fork: "github.com/fork/project".into(),
    });
    let result = run_stacked_action_with_text_options(
        &Git::new(wrapper),
        &driver,
        None,
        action,
        &GitTextOptions::default(),
    )
    .await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(
        git(&fork, &["rev-parse", "refs/heads/main"]),
        git(&cwd, &["rev-parse", "HEAD"])
    );
    assert_eq!(
        git(&parent, &["rev-parse", "refs/heads/main"]),
        parent_before
    );
}

#[cfg(unix)]
#[tokio::test]
async fn fork_push_reports_success_if_tracking_ref_changes_during_push() {
    fork_push_with_tracking_update("HEAD^").await;
}

#[cfg(unix)]
#[tokio::test]
async fn fork_push_accepts_git_updating_the_tracking_ref_to_the_pinned_commit() {
    fork_push_with_tracking_update("HEAD").await;
}

#[cfg(unix)]
async fn fork_push_with_tracking_update(tracking_commit: &str) {
    use std::os::unix::fs::PermissionsExt;
    let (dir, cwd) = repo();
    let fork = dir.path().join("origin.git");
    let parent = dir.path().join("parent.git");
    git(
        dir.path(),
        &[
            "clone",
            "--bare",
            fork.to_str().unwrap(),
            parent.to_str().unwrap(),
        ],
    );
    git(
        &cwd,
        &["remote", "add", "upstream", parent.to_str().unwrap()],
    );
    git(&cwd, &["fetch", "upstream", "main"]);
    let parent_before = git(&parent, &["rev-parse", "refs/heads/main"]);
    // HEAD^ differs from both the original tracking ref and the pushed commit.
    git(
        &cwd,
        &["commit", "--allow-empty", "-m", "concurrent update"],
    );
    git(&cwd, &["add", "file"]);
    git(&cwd, &["commit", "-m", "fork change"]);
    git(
        &cwd,
        &[
            "config",
            &format!("url.{}.insteadOf", fork.display()),
            "https://github.com/fork/project.git",
        ],
    );
    let wrapper = dir.path().join("git-wrapper");
    let script = r#"#!/bin/sh
HOME="$(dirname "$0")/isolated-home"
XDG_CONFIG_HOME="$HOME/.config"
GIT_CONFIG_GLOBAL="$HOME/gitconfig"
GIT_CONFIG_NOSYSTEM=1
export HOME XDG_CONFIG_HOME GIT_CONFIG_GLOBAL GIT_CONFIG_NOSYSTEM
mkdir -p "$HOME"
touch "$GIT_CONFIG_GLOBAL"
# The fixture rewrites the fake GitHub URL to its local bare repository.
if [ "$1" = config ] && [ "$2" = --null ] && [ "$3" = --get-regexp ]; then exit 1; fi
if [ "$1" = remote ] && [ "$2" = get-url ]; then
  for arg in "$@"; do last="$arg"; done
  case "$last" in
    origin) echo 'https://github.com/fork/project.git'; exit 0;;
    upstream) echo 'https://github.com/upstream/project.git'; exit 0;;
  esac
fi
if [ "$1" = push ]; then
  git "$@" || exit $?
  exec git update-ref refs/remotes/origin/main "$TRACKING_COMMIT"
fi
exec git "$@"
"#;
    std::fs::write(
        &wrapper,
        script.replace("$TRACKING_COMMIT", tracking_commit),
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let driver = FakePr::default();
    let mut action = input(cwd.clone());
    action.action = GitStackedAction::CreatePr;
    action.pr_title = Some("Fork change".into());
    action.pr_base_branch = Some("main".into());
    action.pr_target_parent = true;
    action.validated_fork_target = Some(ValidatedForkTarget {
        primary_remote: "origin".into(),
        remote: "upstream".into(),
        parent: "github.com/upstream/project".into(),
        fork: "github.com/fork/project".into(),
    });
    let result = run_stacked_action_with_text_options(
        &Git::new(wrapper),
        &driver,
        None,
        action,
        &GitTextOptions::default(),
    )
    .await;
    assert_eq!(
        git(&cwd, &["rev-parse", "refs/remotes/origin/main"]),
        git(&cwd, &["rev-parse", tracking_commit])
    );
    if tracking_commit == "HEAD" {
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(driver.created.lock().unwrap().len(), 1);
    } else {
        let failure = result.unwrap_err();
        assert_eq!(failure.push.status, GitPushStepStatus::Pushed);
        assert!(failure.error.to_string().contains("push succeeded"));
        assert!(driver.created.lock().unwrap().is_empty());
    }
    assert_eq!(
        git(&fork, &["rev-parse", "refs/heads/main"]),
        git(&cwd, &["rev-parse", "HEAD"])
    );
    assert_eq!(
        git(&parent, &["rev-parse", "refs/heads/main"]),
        parent_before
    );
}

#[cfg(unix)]
#[tokio::test]
async fn fork_parent_template_comes_from_parent_base_tree() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, cwd) = repo();
    git(&cwd, &["checkout", "--", "file"]);
    std::fs::create_dir_all(cwd.join(".github")).unwrap();
    std::fs::write(
        cwd.join(".github/pull_request_template.md"),
        "Fork template\n",
    )
    .unwrap();
    git(&cwd, &["add", ".github/pull_request_template.md"]);
    git(&cwd, &["commit", "-m", "fork template"]);
    git(&cwd, &["push", "origin", "main"]);
    git(&cwd, &["checkout", "-b", "parent-template-source"]);
    std::fs::write(
        cwd.join(".github/pull_request_template.md"),
        "Parent template\n",
    )
    .unwrap();
    git(&cwd, &["add", ".github/pull_request_template.md"]);
    git(&cwd, &["commit", "-m", "parent template"]);
    let parent = dir.path().join("parent.git");
    git(
        dir.path(),
        &[
            "init",
            "--bare",
            "--initial-branch=main",
            parent.to_str().unwrap(),
        ],
    );
    git(
        &cwd,
        &["remote", "add", "upstream", parent.to_str().unwrap()],
    );
    git(&cwd, &["push", "upstream", "HEAD:refs/heads/main"]);
    git(&cwd, &["fetch", "upstream", "main"]);
    git(&cwd, &["remote", "set-head", "upstream", "main"]);
    git(&cwd, &["checkout", "-b", "feature", "origin/main"]);
    git(
        &cwd,
        &[
            "config",
            &format!("url.{}.insteadOf", dir.path().join("origin.git").display()),
            "https://github.com/fork/project.git",
        ],
    );
    let wrapper = dir.path().join("git-wrapper");
    std::fs::write(
        &wrapper,
        r#"#!/bin/sh
HOME="$(dirname "$0")/isolated-home"
XDG_CONFIG_HOME="$HOME/.config"
GIT_CONFIG_GLOBAL="$HOME/gitconfig"
GIT_CONFIG_NOSYSTEM=1
export HOME XDG_CONFIG_HOME GIT_CONFIG_GLOBAL GIT_CONFIG_NOSYSTEM
mkdir -p "$HOME"
touch "$GIT_CONFIG_GLOBAL"
# The fixture rewrites the fake GitHub URL to its local bare repository.
if [ "$1" = config ] && [ "$2" = --null ] && [ "$3" = --get-regexp ]; then exit 1; fi
if [ "$1" = remote ] && [ "$2" = get-url ]; then
  for arg in "$@"; do last="$arg"; done
  case "$last" in
    origin) echo 'https://github.com/fork/project.git'; exit 0;;
    upstream) echo 'https://github.com/upstream/project.git'; exit 0;;
  esac
fi
exec git "$@"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    let driver = FakePr::default();
    let mut action = input(cwd.clone());
    action.action = GitStackedAction::CreatePr;
    action.pr_title = Some("Parent change".into());
    action.pr_base_branch = Some("main".into());
    action.pr_template_path = Some(".github/pull_request_template.md".into());
    action.pr_target_parent = true;
    action.validated_fork_target = Some(ValidatedForkTarget {
        primary_remote: "origin".into(),
        remote: "upstream".into(),
        parent: "github.com/upstream/project".into(),
        fork: "github.com/fork/project".into(),
    });
    run_stacked_action_with_text_options(
        &Git::new(wrapper.clone()),
        &driver,
        None,
        action.clone(),
        &GitTextOptions::default(),
    )
    .await
    .unwrap();
    assert_eq!(driver.created.lock().unwrap()[0].body, "Parent template");
    action.pr_title = None;
    let generator = FakeText::new(vec![Ok(
        json!({"title":"Generated", "body":"Generated body"}),
    )]);
    run_stacked_action_with_text_options(
        &Git::new(wrapper),
        &driver,
        Some(&generator),
        action,
        &GitTextOptions::default(),
    )
    .await
    .unwrap();
    let prompts = generator.prompts.lock().unwrap();
    assert!(prompts[0].contains("Parent template"));
    assert!(!prompts[0].contains("Fork template"));
}
