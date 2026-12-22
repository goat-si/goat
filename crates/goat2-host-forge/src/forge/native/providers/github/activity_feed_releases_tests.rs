use serde_json::{Value, json};

use super::super::super::backend::GitHubBackend;
use super::super::super::testkit::{self, FIXED_NOW, TOKEN};
use crate::forge::ForgeError;
use crate::forge::native::replay::{Exchange, ReplayServer};
use crate::secrets::SecretValue;

const PULLS: &str =
    "/repos/acme/web/pulls?state=all&sort=updated&direction=desc&per_page=30&page=1";
const ISSUES: &str =
    "/repos/acme/web/issues?state=all&sort=updated&direction=asc&per_page=30&page=1";
const RELEASES: &str = "/repos/acme/web/releases?per_page=5";
const RUNS: &str = "/repos/acme/web/actions/runs?per_page=10&status=completed";
const REPOSITORY: &str = "/repos/acme/web";

fn get(path: &str, status: u16, body: Value) -> Exchange {
    Exchange::new("GET", path, status).json(body)
}

fn pulls(default_branch: &str) -> Exchange {
    get(
        PULLS,
        200,
        json!([{
            "number": 1,
            "title": "PR",
            "state": "open",
            "head": { "sha": "a".repeat(40) },
            "base": { "repo": { "full_name": "acme/web", "default_branch": default_branch } },
            "updated_at": "2026-12-10T10:00:00Z",
            "user": { "login": "octocat" },
            "html_url": "https://github.com/acme/web/pull/1",
        }]),
    )
}

fn issues() -> Exchange {
    get(ISSUES, 200, json!([]))
}

fn release(tag: &str, published_at: Option<&str>, draft: bool, prerelease: bool) -> Value {
    json!({
        "tag_name": tag,
        "name": format!("Release {tag}"),
        "published_at": published_at,
        "html_url": format!("https://github.com/acme/web/releases/tag/{tag}"),
        "draft": draft,
        "prerelease": prerelease,
        "assets": [{ "name": "app.dmg", "size": 1234, "download_count": 9 }],
    })
}

fn run(id: u64, event: &str, head: &str, conclusion: &str) -> Value {
    json!({
        "id": id,
        "name": "CI",
        "display_title": format!("Run {id}"),
        "event": event,
        "head_branch": head,
        "head_repository": { "full_name": "acme/web" },
        "repository": { "full_name": "acme/web" },
        "conclusion": conclusion,
        "updated_at": format!("2026-12-10T10:00:{:02}Z", id % 60),
        "html_url": format!("https://github.com/acme/web/actions/runs/{id}"),
    })
}

fn runs(rows: Vec<Value>) -> Exchange {
    get(
        RUNS,
        200,
        json!({ "total_count": rows.len(), "workflow_runs": rows }),
    )
}

async fn feed(
    exchanges: Vec<Exchange>,
    include: Option<Value>,
) -> (Result<Value, ForgeError>, usize) {
    let server = ReplayServer::start(exchanges, TOKEN).await;
    let backend = testkit::backend(server.origin(), None);
    let identity = testkit::identity("github.com", "octocat");
    let token = SecretValue::new(TOKEN);
    let mut params = json!({"cwd": "/synthetic", "host": "github.com", "repository": "acme/web"});
    if let Some(include) = include {
        params["includeReleasesAndRuns"] = include;
    }
    let reply = GitHubBackend::call(
        backend
            .test_context(&identity, &token, "github.com")
            .unwrap(),
        "repo.activity_feed",
        params,
    )
    .await;
    server.finish().unwrap();
    (reply, server.received().len())
}

fn ids(reply: &Value) -> Vec<(u64, bool, bool)> {
    reply["workflowRuns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| {
            (
                run["runId"].as_u64().unwrap(),
                run["isDefaultBranch"].as_bool().unwrap(),
                run["isRelease"].as_bool().unwrap(),
            )
        })
        .collect()
}

#[tokio::test]
async fn releases_and_runs_are_parsed_and_filtered() {
    let mut fork = run(7, "pull_request", "trunk", "failure");
    fork["head_repository"]["full_name"] = json!("stranger/web");
    let mut fork_target = run(8, "pull_request_target", "trunk", "failure");
    fork_target["head_repository"]["full_name"] = json!("stranger/web");
    let (reply, requests) = feed(
        vec![
            pulls("trunk"),
            issues(),
            get(
                RELEASES,
                200,
                json!([
                    release("v2.0.0-rc.1", Some("2026-12-09T00:00:00Z"), false, true),
                    release("nightly", None, true, false),
                    release("v1.0.0", Some("2026-12-01T00:00:00Z"), false, false),
                ]),
            ),
            runs(vec![
                run(1, "push", "trunk", "failure"),
                run(2, "schedule", "trunk", "timed_out"),
                run(3, "push", "trunk", "success"),
                run(4, "push", "feature/x", "failure"),
                run(5, "release", "v1.0.0", "action_required"),
                run(6, "push", "nightly", "failure"),
                fork,
                fork_target,
                run(9, "pull_request", "trunk", "failure"),
                run(10, "push", "v3.1.0", "failure"),
                run(11, "push", "trunk", "cancelled"),
            ]),
        ],
        Some(json!(true)),
    )
    .await;
    let reply = reply.unwrap();
    assert_eq!(requests, 4, "no repository or per-run request");
    assert_eq!(
        reply["releases"],
        json!([
            {
                "tag": "v1.0.0", "name": "Release v1.0.0",
                "publishedAt": "2026-12-01T00:00:00Z",
                "htmlUrl": "https://github.com/acme/web/releases/tag/v1.0.0",
                "draft": false, "prerelease": false,
                "assets": [{ "name": "app.dmg", "size": 1234 }],
            },
            {
                "tag": "v2.0.0-rc.1", "name": "Release v2.0.0-rc.1",
                "publishedAt": "2026-12-09T00:00:00Z",
                "htmlUrl": "https://github.com/acme/web/releases/tag/v2.0.0-rc.1",
                "draft": false, "prerelease": true,
                "assets": [{ "name": "app.dmg", "size": 1234 }],
            },
        ])
    );
    assert_eq!(
        ids(&reply),
        vec![
            (1, true, false),
            (2, true, false),
            (5, false, true),
            (6, false, true),
            (10, false, true),
        ]
    );
    assert_eq!(
        reply["workflowRuns"][0],
        json!({
            "runId": 1, "runName": "Run 1", "workflowName": "CI", "headRef": "trunk",
            "htmlUrl": "https://github.com/acme/web/actions/runs/1",
            "conclusion": "failure", "updatedAt": "2026-12-10T10:00:01Z",
            "isDefaultBranch": true, "isRelease": false,
        })
    );
}

#[tokio::test]
async fn default_branch_comes_from_the_run_repository_or_one_repository_read() {
    let mut named = run(1, "push", "trunk", "failure");
    named["repository"]["default_branch"] = json!("trunk");
    let (reply, requests) = feed(
        vec![
            get(PULLS, 200, json!([])),
            issues(),
            get(RELEASES, 200, json!([])),
            runs(vec![named]),
        ],
        Some(json!(true)),
    )
    .await;
    assert_eq!(ids(&reply.unwrap()), vec![(1, true, false)]);
    assert_eq!(requests, 4);

    let (reply, requests) = feed(
        vec![
            get(PULLS, 200, json!([])),
            issues(),
            get(RELEASES, 200, json!([])),
            runs(vec![
                run(1, "push", "trunk", "failure"),
                run(2, "push", "other", "failure"),
            ]),
            get(
                REPOSITORY,
                200,
                json!({"full_name": "acme/web", "default_branch": "trunk"}),
            ),
        ],
        Some(json!(true)),
    )
    .await;
    assert_eq!(ids(&reply.unwrap()), vec![(1, true, false)]);
    assert_eq!(requests, 5);
}

#[tokio::test]
async fn refused_releases_or_runs_leave_pulls_and_issues() {
    for (releases_status, runs_status) in [(403, 404), (404, 403)] {
        let refusal = json!({"message": "Resource not accessible by integration"});
        let (reply, _) = feed(
            vec![
                pulls("trunk"),
                issues(),
                get(RELEASES, releases_status, refusal.clone()),
                get(RUNS, runs_status, refusal),
            ],
            Some(json!(true)),
        )
        .await;
        let reply = reply.unwrap();
        assert_eq!(reply["pullRequests"].as_array().unwrap().len(), 1);
        assert_eq!(reply["releases"], json!([]));
        assert_eq!(reply["workflowRuns"], json!([]));
    }
}

#[tokio::test]
async fn a_rate_limit_on_releases_or_runs_fails_the_feed_with_its_retry_time() {
    let reset = FIXED_NOW / 1000 + 1800;
    let limited = |path: &str| {
        get(path, 403, json!({"message": "API rate limit exceeded"}))
            .header("x-ratelimit-resource", "core")
            .header("x-ratelimit-limit", "5000")
            .header("x-ratelimit-remaining", "0")
            .header("x-ratelimit-reset", &reset.to_string())
    };
    for exchanges in [
        vec![pulls("trunk"), issues(), limited(RELEASES)],
        vec![
            pulls("trunk"),
            issues(),
            get(RELEASES, 200, json!([])),
            limited(RUNS),
        ],
    ] {
        let (reply, _) = feed(exchanges, Some(json!(true))).await;
        assert_eq!(
            reply.unwrap_err(),
            ForgeError::RateLimited {
                retry_at: Some(reset * 1000)
            }
        );
    }
}

#[tokio::test]
async fn without_the_option_only_pulls_and_issues_are_read() {
    for include in [None, Some(json!(false))] {
        let (reply, requests) = feed(vec![pulls("trunk"), issues()], include).await;
        let reply = reply.unwrap();
        assert_eq!(requests, 2);
        assert_eq!(reply["releases"], json!([]));
        assert_eq!(reply["workflowRuns"], json!([]));
    }
    let (reply, requests) = feed(Vec::new(), Some(json!("yes"))).await;
    assert_eq!(reply.unwrap_err(), ForgeError::BadRequest);
    assert_eq!(requests, 0);
}

#[tokio::test]
async fn urls_outside_the_repository_are_rejected() {
    let mut foreign_release = release("v1.0.0", Some("2026-12-01T00:00:00Z"), false, false);
    foreign_release["html_url"] = json!("https://evil.example/acme/web/releases/tag/v1.0.0");
    let mut foreign_run = run(1, "push", "trunk", "failure");
    foreign_run["html_url"] = json!("https://github.com/acme/other/actions/runs/1");
    for exchanges in [
        vec![
            pulls("trunk"),
            issues(),
            get(RELEASES, 200, json!([foreign_release])),
        ],
        vec![
            pulls("trunk"),
            issues(),
            get(RELEASES, 200, json!([])),
            runs(vec![foreign_run]),
        ],
    ] {
        let (reply, _) = feed(exchanges, Some(json!(true))).await;
        assert_eq!(reply.unwrap_err(), ForgeError::Transport);
    }
}

#[tokio::test]
async fn unchanged_releases_and_runs_answer_from_the_etag_cache() {
    let paths = [PULLS, ISSUES, RELEASES, RUNS];
    let first = [
        pulls("trunk"),
        issues(),
        get(
            RELEASES,
            200,
            json!([release(
                "v1.0.0",
                Some("2026-12-01T00:00:00Z"),
                false,
                false
            )]),
        ),
        runs(vec![run(1, "push", "trunk", "failure")]),
    ];
    let mut exchanges: Vec<Exchange> = first
        .into_iter()
        .enumerate()
        .map(|(index, exchange)| exchange.header("etag", &format!("\"e-{index}\"")))
        .collect();
    exchanges.extend(paths.iter().enumerate().map(|(index, path)| {
        Exchange::new("GET", path, 304).expect_header("if-none-match", &format!("\"e-{index}\""))
    }));
    let server = ReplayServer::start(exchanges, TOKEN).await;
    let backend = testkit::backend(server.origin(), None);
    let identity = testkit::identity("github.com", "octocat");
    let token = SecretValue::new(TOKEN);
    let mut replies = Vec::new();
    for _ in 0..2 {
        replies.push(
            GitHubBackend::call(
                backend
                    .test_context(&identity, &token, "github.com")
                    .unwrap(),
                "repo.activity_feed",
                json!({
                    "cwd": "/synthetic", "host": "github.com", "repository": "acme/web",
                    "includeReleasesAndRuns": true,
                }),
            )
            .await
            .unwrap(),
        );
    }
    server.finish().unwrap();
    assert_eq!(replies[0], replies[1]);
    assert_eq!(replies[1]["releases"].as_array().unwrap().len(), 1);
    assert_eq!(ids(&replies[1]), vec![(1, true, false)]);
}
