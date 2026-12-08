//! Private `pr.search` frame (lane L5, docs/design/forge-cross-repo-search.md). Credential
//! admission, the scope id and the answer check follow `dispatch_list` in helper.rs.
use super::*;
use crate::forge::PullRequestSearchRef;
use sha2::{Digest, Sha256};

fn lower_sorted(values: Option<&Vec<String>>) -> Vec<String> {
    let mut out: Vec<String> = values
        .map(|values| values.iter().map(|v| v.to_ascii_lowercase()).collect())
        .unwrap_or_default();
    out.sort();
    out.dedup();
    out
}

/// Same digest as the helper's `searchScopeHash` (github-search.ts).
pub(crate) fn search_scope_hash(
    scope_id: &str,
    request: &PullRequestSearchRef,
) -> Result<String, ForgeError> {
    let bytes = serde_json::to_vec(&json!([
        scope_id,
        request.relation,
        request.state,
        lower_sorted(request.repositories.as_ref()),
        lower_sorted(request.organizations.as_ref()),
        request.query.as_deref().map(str::trim).unwrap_or(""),
    ]))
    .map_err(|_| ForgeError::Transport)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn validate(
    value: Value,
    request: &PullRequestSearchRef,
    scope_id: &str,
    scope_hash: &str,
) -> Result<ForgeRead, ForgeError> {
    let page: goat2_contracts::PullRequestSearchResult =
        serde_json::from_value(value.clone()).map_err(|_| ForgeError::Transport)?;
    let requested = lower_sorted(request.repositories.as_ref());
    if page.scope_id != scope_id
        || page.host != request.host
        || page.query.len() > 4096
        || page.items.len() > usize::from(request.limit)
        || page.unresolved.as_ref().is_some_and(|unresolved| {
            unresolved
                .iter()
                .any(|repo| !requested.contains(&repo.to_ascii_lowercase()))
        })
        || page.next_cursor.as_ref().is_some_and(|cursor| {
            cursor.scope_hash != scope_hash
                || !goat2_contracts::valid_pull_request_search_cursor(cursor)
        })
    {
        return Err(ForgeError::Transport);
    }
    for (item, raw) in page
        .items
        .iter()
        .zip(value["items"].as_array().ok_or(ForgeError::Transport)?)
    {
        if item.repository.split('/').count() != 2 {
            return Err(ForgeError::Transport);
        }
        validate_summary(
            raw.clone(),
            &PullRequestRef {
                cwd: request.cwd.clone(),
                host: request.host.clone(),
                repository: item.repository.clone(),
                number: item.number,
            },
        )?;
    }
    Ok(ForgeRead::Search(Box::new(page)))
}

pub(super) fn dispatch(
    backend: &HelperBackend,
    request: &PullRequestSearchRef,
    context: &ExecutionContext,
    identity: &CredentialIdentity,
    value: Option<&SecretValue>,
    fence: DispatchFence,
) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
    if context.operation != ForgeOperation::PullRequestSearch || identity.is_gitlab_cli() {
        return Err(Box::new(ForgeError::Unavailable));
    }
    let cwd = request
        .cwd
        .to_str()
        .filter(|s| !s.is_empty())
        .ok_or(ForgeError::Transport)?;
    // The scope binds every cursor to this execution context, host and complete credential identity.
    let scope_id = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&json!([
                "search",
                context.execution,
                request.host.to_ascii_lowercase(),
                identity.provider(),
                identity.origin(),
                identity.account(),
                identity.source_fingerprint(),
                identity
                    .configured()
                    .map(|(id, generation)| (id.as_str(), generation))
            ]))
            .map_err(|_| ForgeError::Transport)?
        )
    );
    let scope_hash = search_scope_hash(&scope_id, request)?;
    if request
        .cursor
        .as_ref()
        .is_some_and(|cursor| cursor.scope_hash != scope_hash)
    {
        return Err(Box::new(ForgeError::BadRequest));
    }
    let mut credential = json!({"provider":identity.provider(),"origin":identity.origin(),"account":identity.account(),"sourceFingerprint":identity.source_fingerprint()});
    credential["value"] = json!(value.ok_or(ForgeError::Unauthenticated)?.expose());
    if let Some(kind) = identity.secret_kind() {
        credential["secretKind"] = serde_json::to_value(kind).map_err(|_| ForgeError::Transport)?;
    }
    if let Some((id, generation)) = identity.configured() {
        if generation > MAX_ID {
            return Err(Box::new(ForgeError::Unavailable));
        }
        credential["credentialId"] = json!(id.as_str());
        credential["generation"] = json!(generation);
    }
    let mut params = json!({"cwd":cwd,"host":request.host,"scopeId":scope_id,"relation":request.relation,"state":request.state,"limit":request.limit,"credential":credential});
    if let Some(repositories) = &request.repositories {
        params["repositories"] = json!(repositories);
    }
    if let Some(organizations) = &request.organizations {
        params["organizations"] = json!(organizations);
    }
    if let Some(query) = &request.query {
        params["query"] = json!(query);
    }
    if let Some(cursor) = &request.cursor {
        params["cursor"] = json!(cursor);
    }
    let id = next_id()?;
    let frame = PreparedFrame {
        id,
        bytes: encode(id, "pr.search", params)?,
        fence: Some(fence),
        identity: Some(identity.clone()),
    };
    let inner = backend.inner.clone();
    let request = request.clone();
    let deadline = tokio::time::Instant::now() + inner.config.timeout;
    Ok(async move {
        let result = tokio::time::timeout_at(deadline, async {
            let generation = inner.ready(deadline).await?;
            let frame = inner.restore_frame(&generation, frame)?;
            let value = generation.call_prepared(frame, false, deadline).await?;
            let result = validate(value, &request, &scope_id, &scope_hash);
            if result.is_err() {
                generation.retire(ForgeError::Transport);
            }
            result
        })
        .await
        .unwrap_or(Err(ForgeError::Timeout));
        result.map_err(|error| Box::new(error) as ForgeBackendError)
    }
    .boxed())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same vector is checked by the helper (`test/v1/github-search.test.ts`): a cursor is only
    /// accepted on the next page if both sides hash the search identically.
    #[test]
    fn scope_hash_matches_the_helper() {
        let request = PullRequestSearchRef {
            cwd: "/w".into(),
            host: "github.com".into(),
            relation: goat2_contracts::PullRequestSearchRelation::ReviewRequested,
            state: goat2_contracts::PullRequestListState::Open,
            repositories: Some(vec!["Acme/Web".into(), "acme/api".into()]),
            organizations: Some(vec!["Tools".into()]),
            query: Some(" fix \"login\" ü ".into()),
            limit: 20,
            cursor: None,
        };
        assert_eq!(
            search_scope_hash("scope-1", &request).unwrap(),
            "bd5266103b9cc933121202a83c88917acbe4639b3253305a38d1e715e1e02bd0"
        );
    }
}
