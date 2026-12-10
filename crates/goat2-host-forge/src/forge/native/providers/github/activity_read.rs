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

/// The unmodified first activity page; downstream helpers may need missing fields and cursors.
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

/// Read the first review-thread page independently of the activity page.
pub(crate) fn review_threads_first(key: &ActivityKey) -> Graphql {
    Graphql::new(
        "listReviewThreadComments",
        documents::REVIEW_THREADS,
        "ReviewThreads",
        json!({"owner":key.owner,"name":key.name,"number":key.number,"requestedReviewers":50}),
    )
}

/// Read one comment page for a thread; the caller verifies pull request ownership.
pub(crate) async fn review_thread_comments(
    cx: &Ctx,
    key: &ActivityKey,
    thread_id: &str,
    after: &str,
) -> Result<Value, GhError> {
    cx.graphql(Graphql::new(
        "getReviewThreadComments",
        documents::THREAD_COMMENTS,
        "ReviewThreadComments",
        json!({"owner":key.owner,"name":key.name,"number":key.number,"threadId":thread_id,"after":after}),
    )).await
}
