//! Shared GitHub activity reads used by timeline and activity RPCs.

use super::transport::{Ctx, GhError, Graphql};
use serde_json::{Value, json};

#[path = "activity_read_documents.rs"]
mod documents;

/// A pull request coordinate used by the activity readers.
pub(crate) struct ActivityKey {
    pub owner: String,
    pub name: String,
    pub number: u64,
}

impl ActivityKey {
    pub(crate) fn from_params(params: &Value) -> Option<Self> {
        for field in ["cwd", "host", "repository"] {
            params.get(field)?.as_str().filter(|s| !s.is_empty())?;
        }
        let repository = params.get("repository")?.as_str()?;
        let mut parts = repository.trim().split('/').filter(|s| !s.is_empty()).rev();
        let name = parts.next().unwrap_or("").to_owned();
        let owner = parts.next().unwrap_or("").to_owned();
        let number = params
            .get("number")?
            .as_u64()
            .filter(|n| *n > 0 && *n <= u32::MAX as u64)?;
        Some(Self {
            owner,
            name,
            number,
        })
    }
}

/// Read v1 change-request activity with its review-thread cursors left intact.
/// `pr.timeline` completes those cursors separately; callers of `pr.activity` can use this
/// projection directly and retain the provider's truncation flags.
pub(crate) async fn get_change_request_activity(
    cx: &Ctx,
    params: &Value,
) -> Result<goat2_contracts::PullRequestActivity, crate::forge::ForgeError> {
    let value = super::timeline::read_activity(cx, params).await?;
    serde_json::from_value(value).map_err(|_| crate::forge::ForgeError::Transport)
}

/// Construct the unmodified first activity request for concurrent admission.
pub(crate) fn raw_activity_first(key: &ActivityKey) -> Graphql {
    raw_activity_page(key, true, true, None, true, None)
}

/// Construct one activity page, preserving the helper's independent connection cursors.
pub(crate) fn raw_activity_page(
    key: &ActivityKey,
    head: bool,
    with_comments: bool,
    comments_after: Option<&str>,
    with_reviews: bool,
    reviews_after: Option<&str>,
) -> Graphql {
    Graphql::new(
        "getPullRequestActivity",
        documents::ACTIVITY,
        "PullRequestActivity",
        json!({"owner":key.owner,"name":key.name,"number":key.number,"head":head,"withComments":with_comments,"commentsAfter":comments_after,"withReviews":with_reviews,"reviewsAfter":reviews_after}),
    )
}

/// Unmodified GraphQL activity pages, plus whether either connection exceeded its page limit.
pub(crate) struct RawActivity {
    pub pages: Vec<Value>,
    comments_after: Option<String>,
    reviews_after: Option<String>,
}

impl RawActivity {
    /// Start from the first page already admitted alongside the review-thread read.
    pub(crate) fn new(first: Value) -> Result<Self, GhError> {
        let mut state = Self {
            pages: vec![first],
            comments_after: Some(String::new()),
            reviews_after: Some(String::new()),
        };
        state.advance_cursors()?;
        Ok(state)
    }

    fn advance_cursors(&mut self) -> Result<(), GhError> {
        let pr = self
            .pages
            .last()
            .and_then(|v| v.pointer("/repository/pullRequest"))
            .filter(|v| v.is_object())
            .ok_or(GhError::Invalid)?;
        let cursor = |field: &str| -> Result<Option<String>, GhError> {
            let info = &pr[field]["pageInfo"];
            match info.get("hasNextPage").and_then(Value::as_bool) {
                Some(false) => Ok(None),
                Some(true) => Ok(info["endCursor"].as_str().map(str::to_owned)),
                None => Err(GhError::Invalid),
            }
        };
        if self.comments_after.is_some() {
            self.comments_after = cursor("comments")?;
        }
        if self.reviews_after.is_some() {
            self.reviews_after = cursor("reviews")?;
        }
        Ok(())
    }

    /// Whether another page remains within v1's 10-page cap.
    pub(crate) fn has_next(&self) -> bool {
        self.pages.len() < 10 && (self.comments_after.is_some() || self.reviews_after.is_some())
    }

    /// Read exactly one next page; callers interleave it with the review reader.
    pub(crate) async fn next(&mut self, cx: &Ctx, key: &ActivityKey) -> Result<(), GhError> {
        if !self.has_next() {
            return Ok(());
        }
        let next = cx
            .graphql(raw_activity_page(
                key,
                false,
                self.comments_after.is_some(),
                self.comments_after.as_deref(),
                self.reviews_after.is_some(),
                self.reviews_after.as_deref(),
            ))
            .await?;
        self.pages.push(next);
        self.advance_cursors()
    }

    /// Whether either connection still has a cursor at the cap.
    pub(crate) fn truncated(&self) -> bool {
        self.comments_after.is_some() || self.reviews_after.is_some()
    }
}

/// Read the first review-thread page independently of the activity page.
pub(crate) fn review_threads_first(key: &ActivityKey) -> Graphql {
    review_threads_requested(key, 50)
}

/// Construct the first thread page with the requested-reviewer limit selected by the caller.
pub(crate) fn review_threads_requested(key: &ActivityKey, requested: u32) -> Graphql {
    Graphql::new(
        "listReviewThreadComments",
        documents::REVIEW_THREADS,
        "ReviewThreads",
        json!({"owner":key.owner,"name":key.name,"number":key.number,"requestedReviewers":requested}),
    )
}

/// A verified page of raw GitHub review comments and its pagination state.
pub(crate) struct ThreadCommentsPage {
    pub viewer: Option<String>,
    pub comments: Vec<Value>,
    pub next_cursor: Option<String>,
}

/// Read a review thread page and verify it belongs to the requested pull request.
pub(crate) async fn review_thread_comments(
    cx: &Ctx,
    key: &ActivityKey,
    thread_id: &str,
    after: &str,
) -> Result<ThreadCommentsPage, GhError> {
    let page = cx.graphql(Graphql::new(
        "getReviewThreadComments",
        documents::THREAD_COMMENTS,
        "ReviewThreadComments",
        json!({"owner":key.owner,"name":key.name,"number":key.number,"threadId":thread_id,"after":after}),
    )).await?;
    let pr = page
        .pointer("/repository/pullRequest/id")
        .and_then(Value::as_str)
        .ok_or(GhError::Invalid)?;
    if page.pointer("/node/__typename").and_then(Value::as_str) != Some("PullRequestReviewThread")
        || page.pointer("/node/pullRequest/id").and_then(Value::as_str) != Some(pr)
    {
        return Err(GhError::Invalid);
    }
    let comments = page
        .pointer("/node/comments/nodes")
        .and_then(Value::as_array)
        .ok_or(GhError::Invalid)?
        .clone();
    let info = &page["node"]["comments"]["pageInfo"];
    let next_cursor = if info["hasNextPage"] == true {
        info["endCursor"].as_str().map(str::to_owned)
    } else {
        None
    };
    Ok(ThreadCommentsPage {
        viewer: page
            .pointer("/viewer/login")
            .and_then(Value::as_str)
            .map(str::to_owned),
        comments,
        next_cursor,
    })
}

/// Read stats for non-merge commits in the first activity page.
pub(crate) async fn commit_stats(cx: &Ctx, ids: &[String]) -> Result<Value, GhError> {
    cx.graphql(Graphql::new(
        "getPullRequestActivity",
        documents::COMMIT_STATS,
        "PullRequestCommitStats",
        json!({"ids":ids}),
    ))
    .await
}

/// Continue the review-thread connection after the initial page.
pub(crate) async fn review_thread_page(
    cx: &Ctx,
    key: &ActivityKey,
    after: &str,
) -> Result<Value, GhError> {
    cx.graphql(Graphql::new(
        "listReviewThreadComments",
        documents::THREAD_PAGES,
        "ReviewThreadPages",
        json!({"owner":key.owner,"name":key.name,"number":key.number,"after":after}),
    ))
    .await
}

/// Continue the review dismissal event connection.
pub(crate) async fn review_dismissals(
    cx: &Ctx,
    key: &ActivityKey,
    after: &str,
) -> Result<Value, GhError> {
    cx.graphql(Graphql::new(
        "listReviewThreadComments",
        documents::DISMISSALS,
        "ReviewDismissals",
        json!({"owner":key.owner,"name":key.name,"number":key.number,"after":after}),
    ))
    .await
}
