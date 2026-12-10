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
pub(crate) async fn raw_activity_first(cx: &Ctx, key: &ActivityKey) -> Result<Value, GhError> {
    cx.graphql(Graphql::new("getPullRequestActivity", documents::ACTIVITY, "PullRequestActivity", json!({"owner":key.owner,"name":key.name,"number":key.number,"head":true,"withComments":true,"commentsAfter":null,"withReviews":true,"reviewsAfter":null}))).await
}

/// Read the first review-thread page independently of the activity page.
pub(crate) async fn review_threads_first(cx: &Ctx, key: &ActivityKey) -> Result<Value, GhError> {
    cx.graphql(Graphql::new(
        "listReviewThreadComments",
        documents::REVIEW_THREADS,
        "ReviewThreads",
        json!({"owner":key.owner,"name":key.name,"number":key.number,"requestedReviewers":50}),
    ))
    .await
}
