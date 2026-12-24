//! Repeated pull request lists: read again only what changed.
//!
//! GitHub bills at least one GraphQL point per query, and a full list of 50 rows costs four. So:
//!
//! 1. The first read of a page is the recorded helper query. Its rows are kept.
//! 2. An ordinary repeat within [UNCHANGED_WINDOW_MS] asks REST for the repository's newest pull
//!    request activity. When that lies [INDEX_LAG_MS] before the page was read, nothing in the
//!    repository changed since and the page is served again for no points.
//! 3. Any other repeat, and every refresh, sends one light index query. A row is kept when its
//!    `updatedAt` is the one it was read with. The others are read again by id.
//!
//! `updatedAt` does not move when checks finish or a base branch makes a pull request conflict. The
//! index names those values itself, so only step 2 can show them late, by its few seconds.
//!
//! Additions and deletions are fixed by the head and base commits. They are kept by those ids, so a
//! comment or a label does not make GitHub compute the diff again.

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};

use super::super::transport::{Ctx, GhError, Graphql, Rest};
use super::rows::{self, Page};

const INDEX: &str = include_str!("list_index.graphql");
const ROWS: &str = include_str!("list_rows_by_id.graphql");

/// How long a page may be served on the proof of step 2. Clients that do not mark a pressed
/// Refresh get this answer too, so it stays short.
const UNCHANGED_WINDOW_MS: u64 = 5_000;
/// A page, each row in it and its line counts are read in full again after this long. It bounds what no
/// `updatedAt` reveals, such as a renamed user.
const MAX_AGE_MS: u64 = 10 * 60_000;
/// The search index may show a change this much later than the pull request itself.
const INDEX_LAG_MS: u64 = 60_000;
/// `updatedAt` counts whole seconds: a row read this soon after it may miss a second change.
const SETTLED_MS: u64 = 10_000;
const MAX_PAGES: usize = 16;
const MAX_STATS: usize = 512;
/// GitHub's limit for `nodes(ids:)`.
const MAX_IDS: usize = 100;

/// The values the index reads live. They replace the kept row's own.
const INDEX_FIELDS: [&str; 11] = [
    "updatedAt",
    "title",
    "isDraft",
    "state",
    "mergedAt",
    "headRefName",
    "baseRefName",
    "mergeable",
    "reviewDecision",
    "labels",
    "commits",
];

/// A small least-recently-used map. The newest entry is last.
struct Lru<K, V> {
    limit: usize,
    entries: VecDeque<(K, V)>,
}

impl<K: Eq, V: Clone> Lru<K, V> {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            entries: VecDeque::new(),
        }
    }
    fn remove(&mut self, key: &K) -> Option<V> {
        let at = self.entries.iter().position(|(k, _)| k == key)?;
        self.entries.remove(at).map(|(_, value)| value)
    }
    fn insert(&mut self, key: K, value: V) {
        self.remove(&key);
        if self.entries.len() >= self.limit {
            self.entries.pop_front();
        }
        self.entries.push_back((key, value));
    }
    fn get(&mut self, key: &K) -> Option<V>
    where
        K: Clone,
    {
        let value = self.remove(key)?;
        self.entries.push_back((key.clone(), value.clone()));
        Some(value)
    }
}

/// One exact search under one credential.
#[derive(Clone, PartialEq, Eq, Hash)]
struct PageKey {
    scope: String,
    host: String,
    query: String,
    requested: usize,
}

/// One pull request's diff between two fixed commits.
#[derive(Clone, PartialEq, Eq, Hash)]
struct StatsKey {
    scope: String,
    host: String,
    repository: String,
    number: u64,
    head: String,
    base: String,
}

/// When something was read: this machine's clock for its age, and GitHub's for comparing with
/// `updatedAt` (absent until GitHub named its time).
#[derive(Clone, Copy)]
struct ReadAt {
    local: u64,
    github: Option<u64>,
}

impl ReadAt {
    /// `local` was taken before the request, so the read never looks newer than it is.
    fn new(cx: &Ctx, local: u64) -> Self {
        let github = cx
            .shared
            .clock_offset(&cx.host)
            .and_then(|offset| local.checked_add_signed(offset));
        Self { local, github }
    }
    /// Its age, unless the local clock was set back.
    fn age(self, now: u64) -> Option<u64> {
        now.checked_sub(self.local)
    }
}

#[derive(Clone)]
struct Row {
    value: Value,
    read: ReadAt,
    /// Head and base commit, once the index named them.
    commits: Option<(String, String)>,
}

struct Stored {
    rows: Vec<Row>,
    raw_count: usize,
    truncated: bool,
    read: ReadAt,
}

impl Stored {
    fn page(&self) -> Page {
        Page {
            rows: self.rows.iter().map(|row| row.value.clone()).collect(),
            raw_count: self.raw_count,
            truncated: self.truncated,
            short: false,
        }
    }
}

struct ListCache {
    pages: Mutex<Lru<PageKey, Arc<Stored>>>,
    /// Additions, deletions and when they were read.
    stats: Mutex<Lru<StatsKey, (Value, Value, u64)>>,
}

impl Default for ListCache {
    fn default() -> Self {
        Self {
            pages: Mutex::new(Lru::new(MAX_PAGES)),
            stats: Mutex::new(Lru::new(MAX_STATS)),
        }
    }
}

impl ListCache {
    fn page(&self, key: &PageKey) -> Option<Arc<Stored>> {
        self.pages
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
    }
    fn keep(&self, key: PageKey, page: Stored, now: u64) {
        let mut pages = self.pages.lock().unwrap_or_else(PoisonError::into_inner);
        // A read that started later may have finished first. One from the future is from before the
        // local clock was set back.
        if pages
            .get(&key)
            .is_none_or(|kept| kept.read.local <= page.read.local || kept.read.local > now)
        {
            pages.insert(key, Arc::new(page));
        }
    }
    fn forget(&self, key: &PageKey) {
        self.pages
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(key);
    }
    fn stats(&self, key: &StatsKey, now: u64) -> Option<(Value, Value)> {
        let (additions, deletions, read) = self
            .stats
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)?;
        now.checked_sub(read)
            .is_some_and(|age| age < MAX_AGE_MS)
            .then_some((additions, deletions))
    }
    fn keep_stats(&self, key: StatsKey, (additions, deletions): (Value, Value), now: u64) {
        self.stats
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, (additions, deletions, now));
    }
}

/// One answered list search.
pub(super) struct Listing {
    pub page: Page,
    /// Every row was read in full by the recorded query.
    pub full: bool,
    /// Set when the rows were served without reading them now: when they were read.
    pub served_from: Option<u64>,
}

/// The rows of `query` in `repository`, as [rows::search_pages] answers them.
pub(super) async fn search(
    cx: &Ctx,
    repository: &str,
    query: &str,
    requested: usize,
    refresh: bool,
) -> Result<Listing, GhError> {
    let cache = cx.shared.extension::<ListCache>();
    let key = PageKey {
        scope: cx.scope().to_owned(),
        host: cx.host.clone(),
        query: query.to_owned(),
        requested,
    };
    let kept = cache
        .page(&key)
        .and_then(|page| Some((page.read.age(cx.now())?, page)))
        .filter(|(age, _)| *age < MAX_AGE_MS);
    if let Some((age, kept)) = kept {
        if !refresh && age < UNCHANGED_WINDOW_MS && unchanged(cx, repository, kept.read).await? {
            return Ok(Listing {
                page: kept.page(),
                full: false,
                served_from: Some(kept.read.local),
            });
        }
        match delta(cx, &cache, repository, query, requested, &kept).await {
            Ok(Some(next)) => {
                let page = next.page();
                cache.keep(key, next, cx.now());
                return Ok(Listing {
                    page,
                    full: false,
                    served_from: None,
                });
            }
            // A row that cannot be read by id, or an answer in another shape: ask the full query.
            Ok(None) | Err(GhError::Invalid | GhError::NotFound { .. }) => cache.forget(&key),
            Err(error) => return Err(error),
        }
    }
    let started = cx.now();
    let page = rows::search_pages(cx, query, requested, "listPullRequests", false, true).await?;
    // An empty search makes the caller ask the repository's own list, so there is nothing to keep.
    if !page.rows.is_empty() {
        let read = ReadAt::new(cx, started);
        cache.keep(
            key,
            Stored {
                rows: page
                    .rows
                    .iter()
                    .map(|value| Row {
                        value: value.clone(),
                        read,
                        commits: None,
                    })
                    .collect(),
                raw_count: page.raw_count,
                truncated: page.truncated,
                read,
            },
            cx.now(),
        );
    }
    Ok(Listing {
        page,
        full: true,
        served_from: None,
    })
}

/// Whether the repository's newest pull request activity lies safely before `read`. Only a proof
/// counts: a failed or unclear answer is "no", and the index query reports real errors.
async fn unchanged(cx: &Ctx, repository: &str, read: ReadAt) -> Result<bool, GhError> {
    let Some(read) = read.github else {
        return Ok(false);
    };
    let route =
        format!("repos/{repository}/pulls?state=all&sort=updated&direction=desc&per_page=1");
    let reply = match cx.rest(Rest::get("listPullRequests", route)).await {
        Ok(reply) => reply,
        Err(error) if error.fence().is_some() => return Err(error),
        Err(_) => return Ok(false),
    };
    let newest = reply
        .json()
        .and_then(|list| millis(list.pointer("/0/updated_at")?));
    Ok(newest.is_some_and(|newest| newest.saturating_add(INDEX_LAG_MS) <= read))
}

/// Read the page's index and only the rows it shows as changed. `None`: a row could not be read.
async fn delta(
    cx: &Ctx,
    cache: &ListCache,
    repository: &str,
    query: &str,
    requested: usize,
    kept: &Stored,
) -> Result<Option<Stored>, GhError> {
    let started = cx.now();
    let index = rows::pages(
        cx,
        "listPullRequests",
        (INDEX, "PullRequestIndex"),
        |first, after| json!({"q": query, "first": first, "after": after}),
        requested,
        false,
        |_| true,
    )
    .await?;
    let read = ReadAt::new(cx, started);
    let known: HashMap<u64, &Row> = kept
        .rows
        .iter()
        .filter_map(|row| Some((row.value["number"].as_u64()?, row)))
        .collect();
    let stats_key = |node: &Value| {
        Some(StatsKey {
            scope: cx.scope().to_owned(),
            host: cx.host.clone(),
            repository: repository.to_owned(),
            number: node["number"].as_u64()?,
            head: node["headRefOid"].as_str()?.to_owned(),
            base: node["baseRefOid"].as_str()?.to_owned(),
        })
    };

    // Each index entry is a kept row or an id to read. Entries without either are not readable
    // pull requests, and the full query leaves those out as well.
    let mut slots: Vec<Result<Row, String>> = Vec::new();
    let mut stats_known = true;
    for entry in &index.rows {
        let row = entry["number"]
            .as_u64()
            .and_then(|number| known.get(&number))
            .and_then(|row| confirmed(row, entry, started));
        if let Some(row) = row {
            slots.push(Ok(row));
        } else if let Some(id) = entry["id"].as_str() {
            stats_known &= stats_key(entry).is_some_and(|key| cache.stats(&key, started).is_some());
            slots.push(Err(id.to_owned()));
        }
    }

    let ids: Vec<&String> = slots
        .iter()
        .filter_map(|slot| slot.as_ref().err())
        .collect();
    let mut changed: HashMap<String, Value> = HashMap::new();
    for ids in ids.chunks(MAX_IDS) {
        let data = cx
            .graphql(Graphql::new(
                "listPullRequests",
                ROWS,
                "PullRequestRows",
                json!({"ids": ids, "stacks": false, "stats": !stats_known}),
            ))
            .await?;
        for node in data["nodes"].as_array().ok_or(GhError::Invalid)? {
            let (Some(id), Some(key)) = (node["id"].as_str(), stats_key(node)) else {
                return Ok(None);
            };
            let mut node = node.clone();
            if stats_known {
                // The head may have moved since the index named it.
                let Some((additions, deletions)) = cache.stats(&key, started) else {
                    return Ok(None);
                };
                node["additions"] = additions;
                node["deletions"] = deletions;
            } else {
                cache.keep_stats(
                    key,
                    (node["additions"].clone(), node["deletions"].clone()),
                    started,
                );
            }
            changed.insert(id.to_owned(), node);
        }
    }

    let mut rows = Vec::with_capacity(slots.len());
    for slot in slots {
        match slot {
            Ok(row) => rows.push(row),
            Err(id) => {
                let Some(value) = changed.remove(&id) else {
                    return Ok(None);
                };
                if rows::valid_row(&value) {
                    rows.push(Row {
                        commits: commits(&value),
                        value,
                        read,
                    });
                }
            }
        }
    }
    Ok(Some(Stored {
        rows,
        raw_count: index.raw_count,
        truncated: index.truncated,
        read,
    }))
}

/// The kept row with the index's live values, when the index shows it did not change.
fn confirmed(row: &Row, entry: &Value, now: u64) -> Option<Row> {
    let updated = millis(entry.get("updatedAt")?)?;
    let commits = commits(entry)?;
    let same = row.value["updatedAt"] == entry["updatedAt"]
        && row.commits.as_ref().is_none_or(|known| *known == commits)
        && row.read.age(now).is_some_and(|age| age < MAX_AGE_MS)
        && row
            .read
            .github
            .is_some_and(|read| read >= updated.saturating_add(SETTLED_MS));
    if !same {
        return None;
    }
    let mut row = row.clone();
    for field in INDEX_FIELDS {
        row.value[field] = entry.get(field)?.clone();
    }
    row.commits = Some(commits);
    rows::valid_row(&row.value).then_some(row)
}

fn commits(node: &Value) -> Option<(String, String)> {
    Some((
        node["headRefOid"].as_str()?.to_owned(),
        node["baseRefOid"].as_str()?.to_owned(),
    ))
}

fn millis(time: &Value) -> Option<u64> {
    let time = chrono::DateTime::parse_from_rfc3339(time.as_str()?).ok()?;
    u64::try_from(time.timestamp_millis()).ok()
}

#[cfg(test)]
#[path = "list_delta_tests.rs"]
mod tests;
