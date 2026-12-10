//! v1 provider shapes to the helper's closed DTOs: `apps/forge-helper/src/drivers/mapping.ts`
//! (`toSummary`, `toDetail`), `checkout-info.ts` (`checkoutInfo`) and `safeHttpUrl.ts`. Fields are
//! copied by name so a provider's extra keys never cross; v1 `null` means "not reported" and
//! becomes an absent optional field. Answers are the helper's wire JSON.

use serde_json::{Map, Value, json};

use crate::forge::ForgeError;

/// `safeHttpUrl`: an `http`/`https` URL with a host, no credentials, no whitespace or control
/// characters, normalized like WHATWG `URL.href`.
pub(crate) fn safe_http_url(raw: &Value) -> Option<String> {
    let raw = raw.as_str().filter(|raw| !raw.is_empty())?;
    if raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let parsed = url::Url::parse(raw).ok()?;
    if !matches!(parsed.scheme(), "http" | "https")
        || parsed.host_str().is_none_or(str::is_empty)
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return None;
    }
    Some(parsed.into())
}

/// A v1 field as the helper serialized it: an absent (`undefined`) key is dropped there; here it
/// reads as `null`, which the DTO decode refuses wherever the field is required.
fn field(object: &Map<String, Value>, key: &str) -> Value {
    object.get(key).cloned().unwrap_or(Value::Null)
}

fn actor(value: &Value) -> Result<Value, ForgeError> {
    let object = value.as_object().ok_or(ForgeError::Transport)?;
    let mut out = Map::new();
    out.insert("login".into(), field(object, "login"));
    out.insert("name".into(), field(object, "name"));
    out.insert("avatarUrl".into(), field(object, "avatarUrl"));
    if let Some(is_bot) = object.get("isBot") {
        out.insert("isBot".into(), is_bot.clone());
    }
    Ok(Value::Object(out))
}

fn check(value: &Value) -> Result<Value, ForgeError> {
    let object = value.as_object().ok_or(ForgeError::Transport)?;
    let mut out = Map::new();
    out.insert("name".into(), field(object, "name"));
    out.insert("status".into(), field(object, "status"));
    out.insert("description".into(), field(object, "description"));
    out.insert(
        "url".into(),
        safe_http_url(&field(object, "url")).map_or(Value::Null, Value::String),
    );
    for key in ["required", "placeholder"] {
        if let Some(value) = object.get(key) {
            out.insert(key.into(), value.clone());
        }
    }
    Ok(Value::Object(out))
}

fn merge_capabilities(value: &Value) -> Result<Value, ForgeError> {
    let object = value.as_object().ok_or(ForgeError::Transport)?;
    let mut out = Map::new();
    for key in ["merge", "squash", "rebase"] {
        out.insert(key.into(), field(object, key));
    }
    if let Some(value) = object.get("fast-forward") {
        out.insert("fast-forward".into(), value.clone());
    }
    Ok(Value::Object(out))
}

/// The first 20 labels whose trimmed name is non-empty, at most 512 bytes and free of control
/// characters, with a six-digit hex or null color.
fn labels(value: &Value) -> Option<Value> {
    let items = value.as_array()?;
    let kept = items
        .iter()
        .take(20)
        .filter_map(|label| {
            let name = label.get("name")?.as_str()?;
            let color = label.get("color").unwrap_or(&Value::Null);
            let color_ok = color.is_null()
                || color
                    .as_str()
                    .is_some_and(|c| c.len() == 6 && c.bytes().all(|b| b.is_ascii_hexdigit()));
            (!name.trim().is_empty()
                && name.len() <= 512
                && !name.chars().any(char::is_control)
                && color_ok)
                .then(|| json!({"name": name.trim(), "color": color}))
        })
        .collect();
    Some(Value::Array(kept))
}

/// `toSummary`: the provider must answer for the requested pull request, with a safe URL.
pub(crate) fn to_summary(
    host: &str,
    repository: &str,
    number: u32,
    value: &Value,
    synced_at: &str,
) -> Result<Value, ForgeError> {
    let object = value.as_object().ok_or(ForgeError::Transport)?;
    if object.get("number").and_then(Value::as_u64) != Some(u64::from(number)) {
        return Err(ForgeError::Transport);
    }
    let url = safe_http_url(&field(object, "url")).ok_or(ForgeError::Transport)?;
    let mut out = Map::new();
    out.insert("host".into(), json!(host));
    out.insert("repository".into(), json!(repository));
    out.insert("number".into(), json!(number));
    out.insert("url".into(), json!(url));
    for key in ["state", "title", "headBranch", "baseBranch"] {
        out.insert(key.into(), field(object, key));
    }
    out.insert(
        "isDraft".into(),
        object
            .get("isDraft")
            .filter(|v| !v.is_null())
            .cloned()
            .unwrap_or(Value::Bool(false)),
    );
    out.insert("updatedAt".into(), field(object, "updatedAt"));
    out.insert("syncedAt".into(), json!(synced_at));
    if let Some(labels) = object.get("labels").and_then(labels) {
        out.insert("labels".into(), labels);
    }
    if let Some(author) = object.get("author").filter(|a| !a.is_null()) {
        out.insert("author".into(), actor(author)?);
    }
    for key in ["additions", "deletions", "changedFiles"] {
        if let Some(value) = object.get(key) {
            out.insert(key.into(), value.clone());
        }
    }
    for key in ["reviewDecision", "checksState"] {
        if let Some(value) = object.get(key).filter(|v| !v.is_null()) {
            out.insert(key.into(), value.clone());
        }
    }
    for key in ["mergeability", "rebaseRequired"] {
        if let Some(value) = object.get(key) {
            out.insert(key.into(), value.clone());
        }
    }
    Ok(Value::Object(out))
}

/// `toDetail`. `mergeQueueRemoval` is GitHub-only and never set for these providers.
pub(crate) fn to_detail(
    host: &str,
    repository: &str,
    number: u32,
    value: &Value,
    synced_at: &str,
) -> Result<Value, ForgeError> {
    let summary = to_summary(host, repository, number, value, synced_at)?;
    let object = value.as_object().ok_or(ForgeError::Transport)?;
    let mut out = Map::new();
    out.insert("summary".into(), summary);
    for key in ["mergeStateStatus", "behindBy"] {
        if let Some(value) = object.get(key) {
            out.insert(key.into(), value.clone());
        }
    }
    out.insert("body".into(), field(object, "body"));
    if let Some(head) = object.get("headSha").filter(|v| !v.is_null()) {
        out.insert("headSha".into(), head.clone());
    }
    let reviewers = object
        .get("reviewers")
        .and_then(Value::as_array)
        .ok_or(ForgeError::Transport)?
        .iter()
        .map(actor)
        .collect::<Result<Vec<_>, _>>()?;
    out.insert("reviewers".into(), Value::Array(reviewers));
    let checks = object
        .get("checks")
        .and_then(Value::as_array)
        .ok_or(ForgeError::Transport)?
        .iter()
        .map(check)
        .collect::<Result<Vec<_>, _>>()?;
    out.insert("checks".into(), Value::Array(checks));
    out.insert(
        "mergeCapabilities".into(),
        merge_capabilities(
            object
                .get("mergeCapabilities")
                .ok_or(ForgeError::Transport)?,
        )?,
    );
    Ok(Value::Object(out))
}

/// `checkoutInfo` (`checkout-info.ts`) from a v1 change request detail and the head ref.
pub(crate) fn checkout_info(
    repository: &str,
    number: u32,
    source: &Value,
    head_ref: &str,
) -> Result<Value, ForgeError> {
    let object = source.as_object().ok_or(ForgeError::Transport)?;
    if object.get("number").and_then(Value::as_u64) != Some(u64::from(number)) {
        return Err(ForgeError::Transport);
    }
    let head_repo = object
        .get("headRepositoryNameWithOwner")
        .and_then(Value::as_str);
    let declared_cross = object.get("isCrossRepository") == Some(&Value::Bool(true));
    if declared_cross && head_repo.is_some_and(|head| head.eq_ignore_ascii_case(repository)) {
        return Err(ForgeError::Transport);
    }
    let cross =
        declared_cross || head_repo.is_some_and(|head| !head.eq_ignore_ascii_case(repository));
    let head_repo = match (cross, head_repo) {
        (true, Some(head)) => json!(head),
        _ => Value::Null,
    };
    Ok(json!({
        "number": number,
        "title": field(object, "title"),
        "url": field(object, "url"),
        "baseBranch": field(object, "baseBranch"),
        "headBranch": field(object, "headBranch"),
        "headSha": field(object, "headSha"),
        "headRepositoryNameWithOwner": head_repo,
        "isCrossRepository": cross,
        "headRef": head_ref,
        "headRepositoryCloneUrl": Value::Null,
    }))
}
