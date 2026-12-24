//! Repeated pr.list reads: what they ask GitHub again and what they cost.

use std::cell::Cell;

use serde_json::{Value, json};

use super::super::super::backend::GitHubBackend;
use super::super::super::testkit::{self, FIXED_NOW, TOKEN};
use super::*;
use crate::forge::ForgeError;
use crate::forge::native::replay::{Exchange, ReplayServer};
use crate::secrets::SecretValue;

thread_local! {
    static NOW: Cell<u64> = const { Cell::new(FIXED_NOW) };
}

/// The test's clock. Its runtime has one thread, so the backend reads the same cell.
fn clock() -> u64 {
    NOW.get()
}

const PROBE: &str = "/repos/acme/web/pulls?state=all&sort=updated&direction=desc&per_page=1";
const OLD: &str = "2026-12-10T00:00:00Z";
/// A minute and more after [OLD], still long before [FIXED_NOW].
const NEWER: &str = "2026-12-10T12:00:00Z";
/// Two seconds after a page read at [FIXED_NOW].
const SINCE: &str = "2026-12-11T00:00:02Z";

fn date(at: u64) -> String {
    chrono::DateTime::from_timestamp((at / 1000) as i64, 0)
        .unwrap()
        .format("%a, %d %b %Y %H:%M:%S GMT")
        .to_string()
}

fn checks(state: &str) -> Value {
    json!({"nodes": [{"commit": {"statusCheckRollup": {"state": state}}}]})
}

/// One full search row.
fn row(number: u64, updated: &str, title: &str, state: &str) -> Value {
    json!({"__typename": "PullRequest", "number": number, "title": title,
        "url": format!("https://github.com/acme/web/pull/{number}"),
        "author": {"__typename": "User", "login": "octocat", "name": null, "avatarUrl": "https://example.com/a"},
        "headRefName": format!("topic-{number}"), "baseRefName": "main", "state": "OPEN", "isDraft": false,
        "mergeable": "MERGEABLE", "reviewDecision": null, "latestReviews": {"nodes": []},
        "additions": number * 10, "deletions": number, "createdAt": "2026-12-01T00:00:00Z",
        "updatedAt": updated, "mergedAt": null, "repository": {"nameWithOwner": "acme/web"},
        "reviewRequests": {"nodes": []}, "labels": {"nodes": []}, "commits": checks(state)})
}

/// The same pull request as the index query names it.
fn entry(number: u64, updated: &str, title: &str, state: &str, head: &str) -> Value {
    json!({"__typename": "PullRequest", "id": format!("PR_{number}"), "number": number, "updatedAt": updated,
        "headRefOid": head, "baseRefOid": "base", "title": title, "isDraft": false, "state": "OPEN",
        "mergedAt": null, "headRefName": format!("topic-{number}"), "baseRefName": "main",
        "mergeable": "MERGEABLE", "reviewDecision": null, "labels": {"nodes": []}, "commits": checks(state)})
}

/// A row read again by id; without numbers when the query left them out.
fn detail(row: Value, head: &str, stats: bool) -> Value {
    let mut row = row;
    row["id"] = json!(format!("PR_{}", row["number"]));
    row["headRefOid"] = json!(head);
    row["baseRefOid"] = json!("base");
    if !stats {
        let row = row.as_object_mut().unwrap();
        row.remove("additions");
        row.remove("deletions");
    }
    row
}

fn user() -> Exchange {
    Exchange::new("GET", "/user", 200)
        .header("date", &date(clock()))
        .json(json!({"id": 42, "login": "octocat"}))
}

fn graphql(cost: u64, data: Value) -> Exchange {
    let mut data = data;
    data["goatRateLimit"] = json!({"cost": cost});
    Exchange::new("POST", "/graphql", 200).json(json!({"data": data}))
}

fn search(cost: u64, nodes: Vec<Value>) -> Exchange {
    graphql(
        cost,
        json!({"search": {"pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": nodes}}),
    )
}

fn by_id(nodes: Vec<Value>) -> Exchange {
    graphql(1, json!({"nodes": nodes}))
}

fn stacks() -> Exchange {
    graphql(2, json!({}))
}

fn probe(newest: &str) -> Exchange {
    Exchange::new("GET", PROBE, 200)
        .header("date", &date(clock()))
        .json(json!([{"number": 1, "updated_at": newest}]))
}

/// Two pull requests read in full: 4 points, what 50 rows cost on GitHub.
fn cold() -> Vec<Exchange> {
    vec![
        user(),
        search(
            2,
            vec![row(2, OLD, "Two", "PENDING"), row(1, OLD, "One", "SUCCESS")],
        ),
        stacks(),
    ]
}

struct Listing {
    server: ReplayServer,
    backend: GitHubBackend,
}

impl Listing {
    async fn start(exchanges: Vec<Exchange>) -> Self {
        let server = ReplayServer::start(exchanges, TOKEN).await;
        let backend = testkit::backend_with_clock(server.origin(), clock);
        Self { server, backend }
    }

    async fn call(
        &self,
        token: &str,
        method: &'static str,
        params: Value,
    ) -> Result<Value, ForgeError> {
        let cx = self.backend.test_context(
            &testkit::identity("github.com", "octocat"),
            &SecretValue::new(token),
            "github.com",
        )?;
        GitHubBackend::call(cx, method, params).await
    }

    async fn read(&self, extra: Value) -> Value {
        self.call(TOKEN, "pr.list", params(extra)).await.unwrap()
    }

    async fn points(&self) -> u64 {
        let spend = self.call(TOKEN, "quota.spend", json!({})).await.unwrap();
        spend["windows"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|w| w["operations"].as_array().unwrap())
            .map(|o| o["graphqlPoints"].as_u64().unwrap())
            .sum()
    }

    /// Each request so far: the GraphQL operation, or the REST path.
    fn asked(&self) -> Vec<String> {
        self.server
            .received()
            .iter()
            .map(|r| match serde_json::from_slice::<Value>(&r.body) {
                Ok(body) => body["operationName"].as_str().unwrap().to_owned(),
                Err(_) => r.target.clone(),
            })
            .collect()
    }

    fn variables(&self, at: usize) -> Value {
        let body: Value = serde_json::from_slice(&self.server.received()[at].body).unwrap();
        body["variables"].clone()
    }
}

fn params(extra: Value) -> Value {
    let mut params = json!({"cwd": "/synthetic", "host": "github.com", "repository": "acme/web",
        "scopeId": "scope", "state": "open", "involvement": "all", "limit": 50});
    for (key, value) in extra.as_object().unwrap() {
        params[key] = value.clone();
    }
    params
}

fn item(page: &Value, number: u64) -> &Value {
    page["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["number"] == number)
        .unwrap_or_else(|| panic!("no #{number} in {page}"))
}

#[tokio::test]
async fn an_unchanged_repeat_costs_no_points() {
    let mut exchanges = cold();
    exchanges.extend([user(), probe(OLD)]);
    let list = Listing::start(exchanges).await;
    let first = list.read(json!({})).await;
    let paid = list.points().await;
    assert_eq!(paid, 4);
    NOW.set(FIXED_NOW + 4_000);
    let second = list.read(json!({})).await;
    list.server.finish().unwrap();
    // syncedAt included: nobody read these rows again.
    assert_eq!(first, second);
    assert_eq!(
        list.points().await,
        paid,
        "an unchanged repeat is under 25% of {paid}"
    );
}

#[tokio::test]
async fn a_changed_pull_request_is_the_only_one_read_again() {
    let mut exchanges = cold();
    exchanges.extend([
        user(),
        probe(SINCE),
        search(
            1,
            vec![
                entry(2, SINCE, "Two renamed", "PENDING", "h2"),
                entry(1, OLD, "One", "FAILURE", "h1"),
            ],
        ),
        by_id(vec![detail(
            row(2, SINCE, "Two renamed", "PENDING"),
            "h2",
            true,
        )]),
    ]);
    let list = Listing::start(exchanges).await;
    list.read(json!({})).await;
    NOW.set(FIXED_NOW + 4_000);
    let page = list.read(json!({})).await;
    list.server.finish().unwrap();
    assert_eq!(list.asked()[5..], ["PullRequestIndex", "PullRequestRows"]);
    assert_eq!(list.variables(6)["ids"], json!(["PR_2"]));
    assert_eq!(item(&page, 2)["title"], "Two renamed");
    // updatedAt did not move, the checks did.
    assert_eq!(item(&page, 1)["checksState"], "failing");
    assert_eq!(item(&page, 1)["additions"], 10);
    let numbers: Vec<_> = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| &i["number"])
        .collect();
    assert_eq!(numbers, [2, 1], "the index decides the order");
    assert_eq!(list.points().await, 4 + 2);
}

#[tokio::test]
async fn a_refresh_and_an_older_page_read_checks_again() {
    for (later, extra) in [(1_000, json!({"refresh": true})), (5_000, json!({}))] {
        NOW.set(FIXED_NOW);
        let mut exchanges = cold();
        exchanges.extend([
            user(),
            search(
                1,
                vec![
                    entry(2, OLD, "Two", "SUCCESS", "h2"),
                    entry(1, OLD, "One", "SUCCESS", "h1"),
                ],
            ),
        ]);
        let list = Listing::start(exchanges).await;
        assert_eq!(
            item(&list.read(json!({})).await, 2)["checksState"],
            "pending"
        );
        NOW.set(FIXED_NOW + later);
        let page = list.read(extra).await;
        list.server.finish().unwrap();
        assert_eq!(item(&page, 2)["checksState"], "passing");
        assert_eq!(list.points().await, 4 + 1);
    }
}

#[tokio::test]
async fn recent_activity_or_an_unknown_clock_is_not_proof() {
    // 30 s before the read: the search index may not have shown it yet.
    let recent = "2026-12-10T23:59:30Z";
    let index = || {
        search(
            1,
            vec![
                entry(2, OLD, "Two", "PENDING", "h2"),
                entry(1, OLD, "One", "SUCCESS", "h1"),
            ],
        )
    };
    NOW.set(FIXED_NOW);
    let mut exchanges = cold();
    exchanges.extend([user(), probe(recent), index()]);
    let list = Listing::start(exchanges).await;
    list.read(json!({})).await;
    list.read(json!({})).await;
    list.server.finish().unwrap();

    // GitHub named no time: no probe, and no row can be trusted by its updatedAt.
    let silent = || Exchange::new("GET", "/user", 200).json(json!({"id": 42, "login": "octocat"}));
    let mut exchanges = cold();
    exchanges[0] = silent();
    exchanges.extend([
        silent(),
        index(),
        by_id(vec![
            detail(row(2, OLD, "Two", "PENDING"), "h2", true),
            detail(row(1, OLD, "One", "SUCCESS"), "h1", true),
        ]),
    ]);
    let list = Listing::start(exchanges).await;
    list.read(json!({})).await;
    list.read(json!({})).await;
    list.server.finish().unwrap();
}

#[tokio::test]
async fn line_counts_of_a_known_head_are_not_asked_again() {
    const NEWEST: &str = "2026-12-10T13:00:00Z";
    let index = |updated, head| {
        search(
            1,
            vec![
                entry(2, updated, "Two", "PENDING", head),
                entry(1, OLD, "One", "SUCCESS", "h1"),
            ],
        )
    };
    let mut exchanges = cold();
    exchanges.extend([
        user(),
        index(NEWER, "h2"),
        by_id(vec![detail(row(2, NEWER, "Two", "PENDING"), "h2", true)]),
        user(),
        // A comment: updatedAt moves, the head does not.
        index(NEWEST, "h2"),
        by_id(vec![detail(row(2, NEWEST, "Two", "PENDING"), "h2", false)]),
        user(),
        // A push: a new head needs its own numbers.
        index("2026-12-10T14:00:00Z", "h3"),
        by_id(vec![detail(
            row(2, "2026-12-10T14:00:00Z", "Two", "PENDING"),
            "h3",
            true,
        )]),
    ]);
    let list = Listing::start(exchanges).await;
    list.read(json!({})).await;
    for (request, stats) in [(5, true), (8, false), (11, true)] {
        let page = list.read(json!({"refresh": true})).await;
        assert_eq!(list.variables(request)["stats"], stats, "request {request}");
        assert_eq!(item(&page, 2)["additions"], 20);
        assert_eq!(item(&page, 2)["deletions"], 2);
    }
    list.server.finish().unwrap();
}

#[tokio::test]
async fn an_unreadable_row_or_index_falls_back_to_a_full_read() {
    for broken in [
        vec![
            search(1, vec![entry(2, NEWER, "Two", "PENDING", "h2")]),
            by_id(vec![Value::Null]),
        ],
        vec![
            search(1, vec![entry(2, NEWER, "Two", "PENDING", "h2")]),
            Exchange::new("POST", "/graphql", 200).json(json!({"data": {"nodes": [null]},
                "errors": [{"type": "NOT_FOUND", "path": ["nodes", 0], "message": "gone"}]})),
        ],
        vec![graphql(1, json!({"search": null}))],
    ] {
        let mut exchanges = cold();
        exchanges.push(user());
        exchanges.extend(broken);
        exchanges.extend(cold().into_iter().skip(1));
        let list = Listing::start(exchanges).await;
        let first = list.read(json!({})).await;
        let again = list.read(json!({"refresh": true})).await;
        list.server.finish().unwrap();
        assert_eq!(first["items"], again["items"]);
    }
}

#[tokio::test]
async fn errors_of_a_repeat_stay_errors() {
    let mut exchanges = cold();
    exchanges.extend([
        user(),
        Exchange::new("POST", "/graphql", 401).json(json!({"message": "Bad credentials"})),
    ]);
    let list = Listing::start(exchanges).await;
    list.read(json!({})).await;
    let error = list
        .call(TOKEN, "pr.list", params(json!({"refresh": true})))
        .await
        .unwrap_err();
    assert_eq!(error, ForgeError::Unauthenticated);
    list.server.finish().unwrap();
}

#[tokio::test]
async fn another_filter_and_an_old_page_are_read_in_full() {
    let mut exchanges = cold();
    exchanges.extend(cold());
    exchanges.extend(cold());
    let list = Listing::start(exchanges).await;
    list.read(json!({})).await;
    list.read(json!({"state": "merged"})).await;
    NOW.set(FIXED_NOW + 10 * 60_000);
    list.read(json!({})).await;
    list.server.finish().unwrap();
    assert_eq!(list.points().await, 12);
}

#[tokio::test]
async fn a_clock_set_back_does_not_switch_the_cache_off() {
    let mut exchanges = cold();
    exchanges.extend(cold());
    exchanges.extend([user(), probe(OLD)]);
    let list = Listing::start(exchanges).await;
    NOW.set(FIXED_NOW + 3_600_000);
    list.read(json!({})).await;
    NOW.set(FIXED_NOW);
    list.read(json!({})).await;
    list.read(json!({})).await;
    list.server.finish().unwrap();
}

#[test]
fn line_counts_expire_like_rows() {
    let cache = ListCache::default();
    let key = StatsKey {
        scope: "s".into(),
        host: "h".into(),
        repository: "acme/web".into(),
        number: 1,
        head: "h1".into(),
        base: "b1".into(),
    };
    let stats = (json!(1), json!(2));
    cache.keep_stats(key.clone(), stats.clone(), 1_000);
    assert_eq!(cache.stats(&key, 1_000 + MAX_AGE_MS - 1), Some(stats));
    assert_eq!(cache.stats(&key, 1_000 + MAX_AGE_MS), None);
    assert_eq!(cache.stats(&key, 0), None);
}

#[tokio::test]
async fn another_credential_never_sees_the_page() {
    const OTHER: &str = "other-github-token-CANARY";
    let mut exchanges = cold();
    exchanges.extend(cold());
    let list = Listing::start(exchanges).await;
    list.read(json!({})).await;
    list.call(OTHER, "pr.list", params(json!({})))
        .await
        .unwrap();
    list.server.finish().unwrap();
    assert_eq!(
        list.asked()[3..],
        ["/user", "PullRequestSearch", "PullRequestStackMembership"]
    );
}

#[test]
fn the_row_query_reads_the_same_fields_as_the_search() {
    let fragment = |doc: &'static str| doc.trim().split_once("fragment PullRequestRow").unwrap().1;
    assert_eq!(fragment(ROWS), fragment(include_str!("list_query.graphql")));
}

#[test]
fn the_least_recently_used_entry_goes_first() {
    let mut lru = Lru::new(2);
    lru.insert("a", 1);
    lru.insert("b", 2);
    assert_eq!(lru.get(&"a"), Some(1));
    lru.insert("c", 3);
    assert_eq!(
        (lru.get(&"a"), lru.get(&"b"), lru.get(&"c")),
        (Some(1), None, Some(3))
    );
    lru.insert("a", 4);
    assert_eq!((lru.get(&"a"), lru.entries.len()), (Some(4), 2));
}
