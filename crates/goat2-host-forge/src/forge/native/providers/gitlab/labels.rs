//! GitLab labels (v1 `GitLabPullRequestCli.ts` `listLabelCandidates` and `setLabels`).

use futures_util::{StreamExt, TryStreamExt, stream};
use serde_json::{Value, json};

use super::{
    Call,
    api::{GlError, encode_component},
    model::{self, Obj},
    reads,
};
use crate::forge::native::ForgeMethod;

/// Decode one entry like `gitLabProjectLabels.ts` `decodeProjectLabelsJson`.
fn label(value: &Value) -> Option<(String, Option<String>, Option<String>, bool)> {
    let obj = value.as_object()?;
    let name = model::trimmed(obj.get("name")?.as_str())?;
    let color = model::opt_string(obj, "color").ok()?;
    let description = model::opt_string(obj, "description").ok()?;
    let archived = match obj.get("archived") {
        None => false,
        Some(Value::Bool(v)) => *v,
        _ => return None,
    };
    Some((
        name,
        model::trimmed(color.as_deref()),
        model::trimmed(description.as_deref()),
        archived,
    ))
}

/// v1 `listLabelCandidates`: preserve applied labels beyond the first project page.
pub(crate) async fn candidates(call: &Call) -> Result<Value, GlError> {
    let path = format!(
        "{}/labels?per_page=100&include_ancestor_groups=true",
        reads::project(call)
    );
    let (mr, result) = futures_util::join!(reads::merge_request(call), call.api.get_json(&path));
    let mr = mr.map_err(|e| {
        if matches!(e, GlError::Http { status: 401 }) {
            GlError::Transport
        } else {
            e
        }
    })?;
    let result = result?;
    let raw = result.as_array().ok_or(GlError::Decode)?;
    let labels: Vec<_> = raw.iter().filter_map(label).collect();
    let mut candidates = Vec::new();
    for applied in &mr.labels {
        if !labels.iter().any(|(name, ..)| name == &applied.name) {
            candidates.push(json!({"name": applied.name, "color": applied.color, "description": null, "isApplied": true}));
        }
    }
    for (name, color, description, archived) in labels {
        let applied = mr.labels.iter().any(|item| item.name == name);
        if !archived || applied {
            candidates.push(json!({"name": name, "color": color, "description": description, "isApplied": applied}));
        }
    }
    Ok(json!({"candidates": candidates, "truncated": raw.len() >= 100}))
}

/// v1 `setLabels`: look up additions first to avoid GitLab creating unknown labels.
pub(crate) async fn set_labels(call: &Call, input: &Obj) -> Result<Value, GlError> {
    let names: Vec<String> = input
        .get("labels")
        .and_then(Value::as_array)
        .ok_or(GlError::Decode)?
        .iter()
        .map(|v| v.as_str().map(str::to_owned).ok_or(GlError::Decode))
        .collect::<Result<_, _>>()?;
    let applied = input
        .get("applied")
        .and_then(Value::as_bool)
        .ok_or(GlError::Decode)?;
    if applied {
        let found: Vec<bool> = stream::iter(names.clone().into_iter().map(|name| async move {
            let path = format!(
                "{}/labels/{}?include_ancestor_groups=true",
                reads::project(call),
                encode_component(&name)
            );
            match call.api.get_json(&path).await {
                Ok(value) => Ok(label(&value).is_some_and(|(found, ..)| found == name)),
                Err(error) if error.is_not_found() => Ok(false),
                Err(error) => Err(error),
            }
        }))
        .buffered(4)
        .try_collect()
        .await?;
        if found.iter().any(|found| !found) {
            return Err(GlError::Decode);
        }
    }
    let key = if applied {
        "add_labels"
    } else {
        "remove_labels"
    };
    let body = json!({key: names.join(",")});
    call.api
        .mutate(ForgeMethod::Put, &reads::mr_path(call), Some(&body))
        .await?;
    Ok(json!({}))
}
