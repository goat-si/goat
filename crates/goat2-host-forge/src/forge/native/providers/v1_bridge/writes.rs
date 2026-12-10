//! Pull request writes: `apps/forge-helper/src/drivers/provider-writes.ts` `runProviderWrite` and
//! the answer rules of `server.ts` `dispatch` (`isWriteResult`, credential scan, run-action
//! identity, and the conservative outcome of a failed mutation).

use serde_json::{Map, Value, json};

use super::{
    Call, Optional, ProviderKind, V1Error, V1Provider,
    backend::{decode_summary, forge_error},
    credential_guard::contains_credential,
    hold, mapping, write_results, write_rules, write_scope,
};
use crate::forge::{ForgeError, PullRequestRef};

/// Run one validated write and check its answer. A failed mutation may have been applied by an
/// earlier request of the same operation, so any failure other than a proven precondition is
/// reported as an unknown outcome (`Transport`, the host's form of `result_unknown`).
pub(super) async fn write<P: V1Provider>(
    provider: &P,
    call: &Call,
    request: &PullRequestRef,
    method: &str,
    input: &Map<String, Value>,
) -> Result<Value, ForgeError> {
    let mutation = write_rules::is_mutation_method(method);
    let result = match run(provider, call, request, method, input).await {
        Ok(result) => result,
        Err(V1Error::Forge(ForgeError::WritePrecondition)) => {
            return Err(ForgeError::WritePrecondition);
        }
        Err(_) if mutation => return Err(ForgeError::Transport),
        Err(error) => return Err(forge_error(provider, error, false)),
    };
    let summary_ok = method != "pr.run_action"
        || result
            .get("summary")
            .filter(|summary| summary.is_object())
            .is_none_or(|summary| decode_summary(summary.clone(), request).is_ok());
    if !write_results::is_write_result(method, &result)
        || contains_credential(&result, call.token.expose())
        || !summary_ok
    {
        return Err(ForgeError::Transport);
    }
    Ok(result)
}

fn text<'a>(input: &'a Map<String, Value>, key: &str) -> &'a str {
    input.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn link<P: V1Provider>(
    provider: &P,
    call: &Call,
    request: &PullRequestRef,
    value: &Value,
) -> Result<(), ForgeError> {
    let url = value.get("url").and_then(Value::as_str).unwrap_or_default();
    provider.check_link(&call.origin, &request.repository, request.number.get(), url)
}

fn require<P: V1Provider>(provider: &P, member: Optional) -> Result<(), V1Error> {
    if provider.supports(member) {
        Ok(())
    } else {
        Err(ForgeError::Unavailable.into())
    }
}

/// `runProviderWrite` (`provider-writes.ts:16-66`).
async fn run<P: V1Provider>(
    provider: &P,
    call: &Call,
    request: &PullRequestRef,
    method: &str,
    input: &Map<String, Value>,
) -> Result<Value, V1Error> {
    let number = request.number.get();
    write_scope::check_write_scope(provider, call, number, method, input).await?;
    match method {
        "pr.routing_identity" => {
            require(provider, Optional::RoutingIdentity)?;
            return provider.routing_identity(call).await;
        }
        "pr.capabilities" => {
            let mut viewer = provider.viewer_permissions(call, number, true).await?;
            // v1 Forgejo permits close/reopen exactly when its per-PR canEdit check passes.
            let edit = if provider.kind() == ProviderKind::Forgejo {
                Some(Value::Bool(
                    viewer
                        .get("actions")
                        .and_then(Value::as_array)
                        .is_some_and(|actions| actions.iter().any(|a| a == "close")),
                ))
            } else {
                viewer.get("editChangeRequest").cloned()
            };
            let detail = provider.change_request(call, number).await?;
            link(provider, call, request, &detail)?;
            let identity = if provider.supports(Optional::RoutingIdentity) {
                Some(provider.routing_identity(call).await?)
            } else {
                None
            };
            if let (Some(edit), Some(object)) = (edit, viewer.as_object_mut()) {
                object.insert("editChangeRequest".into(), edit);
            }
            let mut result = Map::new();
            result.insert("capabilities".into(), provider.capabilities());
            result.insert(
                "viewerPermissions".into(),
                write_rules::fail_closed_permissions(viewer),
            );
            result.extend(write_rules::capability_metadata(&detail, identity.as_ref()));
            return Ok(Value::Object(result));
        }
        "pr.merge_hold" => {
            let detail = provider.change_request(call, number).await?;
            link(provider, call, request, &detail)?;
            return Ok(json!({"reason": hold::hold_reason(&detail)}));
        }
        "pr.run_action" => {
            let Some(result) = provider.run_action(call, number, input).await? else {
                return Ok(json!({}));
            };
            link(provider, call, request, &result)?;
            let summary = mapping::to_summary(
                &request.host,
                &request.repository,
                number,
                &result,
                &call.now_iso(),
            )?;
            return Ok(json!({"summary": summary}));
        }
        "pr.update" => {
            require(provider, Optional::UpdateChangeRequest)?;
            provider.update_change_request(call, number, input).await?;
        }
        "pr.comment" => provider.comment(call, number, text(input, "body")).await?,
        "pr.update_comment" => {
            require(provider, Optional::UpdateComment)?;
            provider.update_comment(call, number, input).await?;
        }
        "pr.submit_review" => provider.submit_review(call, number, input).await?,
        "pr.reply_thread" => {
            provider
                .reply_to_thread(call, number, text(input, "threadId"), text(input, "body"))
                .await?;
        }
        "pr.set_thread_resolution" => {
            let resolved = input.get("resolved") == Some(&Value::Bool(true));
            provider
                .set_thread_resolution(call, number, text(input, "threadId"), resolved)
                .await?;
        }
        "pr.set_reaction" => provider.set_reaction(call, number, input).await?,
        "pr.reviewer_candidates" => {
            let query = input.get("query").and_then(Value::as_str);
            return provider.reviewer_candidates(call, number, query).await;
        }
        "pr.request_reviewers" => provider.set_reviewer_request(call, number, input).await?,
        "pr.label_candidates" => {
            require(provider, Optional::LabelCandidates)?;
            return provider.label_candidates(call, number).await;
        }
        "pr.set_labels" => {
            require(provider, Optional::SetLabels)?;
            provider.set_labels(call, number, input).await?;
        }
        // pr.set_file_viewed, pr.base_candidates and the GitHub-only methods.
        _ => return Err(ForgeError::Unavailable.into()),
    }
    Ok(json!({}))
}
