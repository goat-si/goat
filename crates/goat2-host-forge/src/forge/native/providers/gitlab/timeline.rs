//! GitLab activity: `GitLabPullRequestProvider.getChangeRequestActivity`.
use super::{Call, api::GlError, reads};
use serde_json::{Value, json};
#[path = "timeline_awards.rs"]
mod awards;
#[path = "timeline_decode.rs"]
mod decode;

fn recover<T>(value: Result<T, GlError>, fallback: T) -> Result<T, GlError> {
    match value {
        Ok(v) => Ok(v),
        Err(e @ (GlError::RateLimited { .. } | GlError::Forge(_))) => Err(e),
        Err(_) => Ok(fallback),
    }
}

async fn pages(call: &Call, name: &str) -> Result<(Vec<Value>, bool), GlError> {
    let mut result = Vec::new();
    for page in 1..=10 {
        let suffix = if name == "notes" {
            "&order_by=created_at&sort=asc"
        } else {
            ""
        };
        let path = format!(
            "{}/{name}?per_page=100&page={page}{suffix}",
            reads::mr_path(call)
        );
        let value = call.api.get_json(&path).await?;
        let rows = value.as_array().ok_or(GlError::Decode)?;
        result.extend(rows.iter().cloned());
        if rows.len() < 100 {
            return Ok((result, false));
        }
    }
    Ok((result, true))
}

async fn commits(call: &Call) -> Result<Vec<Value>, GlError> {
    let value = call
        .api
        .get_json(&format!(
            "{}/commits?per_page=100&with_stats=true",
            reads::mr_path(call)
        ))
        .await?;
    Ok(decode::commits(value.as_array().ok_or(GlError::Decode)?))
}

const LABEL_QUERY: &str = "query($fullPath: ID!, $iid: String!) {\n  project(fullPath: $fullPath) {\n    mergeRequest(iid: $iid) {\n      userPermissions { adminMergeRequest }\n    }\n  }\n}";
const MAINTAINER_QUERY: &str = "query($fullPath: ID!, $iid: String!) {\n  currentUser { username }\n  project(fullPath: $fullPath) {\n    visibility\n    mergeRequest(iid: $iid) {\n      author { username }\n      userPermissions { pushToSourceBranch }\n      sourceBranchProtected\n      sourceProject { visibility }\n    }\n  }\n}";
async fn permission(call: &Call, query: &str) -> Result<(), GlError> {
    let answer = call
        .api
        .graphql(
            query,
            json!({"fullPath":call.key.repository,"iid":call.key.number.to_string()}),
        )
        .await;
    recover(answer.map(|_| ()), ())
}
async fn detail(call: &Call) -> Result<super::model::MergeRequest, GlError> {
    let (read, _) =
        futures_util::try_join!(reads::merge_request(call), permission(call, LABEL_QUERY))?;
    if read.state == "open" && read.maintainer_can_modify.is_some() {
        permission(call, MAINTAINER_QUERY).await?;
    }
    Ok(read)
}

/// `getChangeRequestActivity`: five concurrent optional reads with rate-limit and fence propagation.
pub(crate) async fn timeline(call: &Call) -> Result<Value, GlError> {
    let (notes, commits, discussions, awards, detail) = futures_util::try_join!(
        async { recover(pages(call, "notes").await, (vec![], true)) },
        async { recover(commits(call).await, vec![]) },
        async { recover(pages(call, "discussions").await, (vec![], true)) },
        async { recover(awards::read(call).await, awards::Awards::default()) },
        async { recover(detail(call).await.map(Some), None) },
    )?;
    let mut comments = decode::notes(&notes.0);
    let (mut threads, finding_ids) = decode::discussions(
        &discussions.0,
        detail.as_ref().and_then(|d| d.diff_refs.as_ref()),
    );
    let url = detail.as_ref().map(|d| d.url.as_str());
    for comment in &mut comments {
        if finding_ids.contains(comment["id"].as_str().unwrap_or("")) {
            comment["kind"] = json!("review-comment");
        }
        awards.decorate(comment, url);
    }
    let mut overview = Vec::new();
    let mut review = Vec::new();
    for mut thread in threads.drain(..) {
        if let Some(cs) = thread["comments"].as_array_mut() {
            for c in cs {
                awards.decorate(c, url);
            }
        }
        if thread["path"].is_null() {
            overview.push(thread);
        } else {
            review.push(thread);
        }
    }
    let mut result = json!({"reactions": awards.reactions, "commentCount":comments.len(), "comments":comments, "commentsTruncated":notes.1 || discussions.1, "reviewThreads":review, "commits":commits});
    if !overview.is_empty() {
        result["overviewThreads"] = json!(overview);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::ForgeError;
    #[test]
    fn recovery_never_swallows_fence_or_rate_limit() {
        assert_eq!(
            recover::<()>(Err(GlError::Http { status: 401 }), ()),
            Ok(())
        );
        let limited = GlError::RateLimited { retry_at: Some(5) };
        assert_eq!(recover::<()>(Err(limited), ()), Err(limited));
        let fence = GlError::Forge(ForgeError::Unavailable);
        assert_eq!(recover::<()>(Err(fence), ()), Err(fence));
    }
}
