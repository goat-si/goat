use super::super::{
    api,
    mapping::Key,
    transport::{Ctx, Rest, raw_failure},
};
use crate::forge::ForgeError;
use serde_json::{Value, json};
fn positive_id(v: &Value) -> Option<u64> {
    v.as_u64().filter(|n| *n > 0 && *n <= 9_007_199_254_740_991)
}
fn text(v: &Value) -> Result<String, ForgeError> {
    v.as_str()
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(512).collect())
        .ok_or(ForgeError::Transport)
}
fn nullable(v: Option<&Value>) -> Result<Value, ForgeError> {
    match v {
        Some(Value::Null) => Ok(Value::Null),
        Some(v) => Ok(json!(text(v)?)),
        None => Err(ForgeError::Transport),
    }
}
async fn get(cx: &Ctx, path: String) -> Result<Value, ForgeError> {
    let r = cx
        .rest(Rest::get("readWorkflowRuns", path).conditional())
        .await
        .map_err(|e| raw_failure(&e))?;
    if r.status != 200 || r.truncated || r.invalid_utf8() || r.body.len() > 2_000_000 {
        return Err(ForgeError::Transport);
    }
    r.json()
        .filter(Value::is_object)
        .ok_or(ForgeError::Transport)
}
fn matching(run: &Value, key: &Key<'_>, head: &str) -> bool {
    run["head_sha"] == head
        && run["repository"]["full_name"]
            .as_str()
            .is_some_and(|v| v.eq_ignore_ascii_case(key.repository))
}
fn safe_url(v: &Value, key: &Key<'_>, ident: u64) -> Option<String> {
    let raw = v.as_str().filter(|s| s.len() <= 2048)?;
    let u = url::Url::parse(raw).ok()?;
    let host = match u.port() {
        Some(p) => format!("{}:{p}", u.host_str()?),
        None => u.host_str()?.to_owned(),
    };
    let path = format!("/{}/actions/runs/{ident}", key.repository);
    (u.scheme() == "https"
        && host.eq_ignore_ascii_case(key.host)
        && u.username().is_empty()
        && u.password().is_none()
        && u.query().is_none()
        && u.fragment().is_none()
        && u.path().trim_end_matches('/').eq_ignore_ascii_case(&path))
    .then(|| u.to_string())
}
pub(super) async fn read(
    cx: &Ctx,
    key: &Key<'_>,
    head: &str,
    run_id: Option<u64>,
) -> Result<Value, ForgeError> {
    if !key
        .repository
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"/_.-".contains(&b))
    {
        return Err(ForgeError::Transport);
    }
    let prefix = format!(
        "{}/actions/runs",
        api::repo_route(key.repository).ok_or(ForgeError::Transport)?
    );
    if let Some(ident) = run_id {
        let path = format!("{prefix}/{ident}");
        let run = get(cx, path.clone()).await?;
        if !matching(&run, key, head) {
            return Err(ForgeError::NotFound);
        }
        let data = get(cx, format!("{path}/jobs?per_page=50")).await?;
        let rows = data["jobs"].as_array().ok_or(ForgeError::Transport)?;
        let total = data["total_count"]
            .as_u64()
            .filter(|n| *n <= 9_007_199_254_740_991)
            .ok_or(ForgeError::Transport)?;
        let mut jobs = Vec::new();
        for row in rows.iter().take(50) {
            let Some(id) = positive_id(&row["id"]) else {
                continue;
            };
            if row["run_id"].as_u64() != Some(ident) || row["head_sha"] != head {
                continue;
            }
            jobs.push(json!({"id":id,"name":text(&row["name"])?,"status":text(&row["status"])?,"conclusion":nullable(row.get("conclusion"))?,"startedAt":nullable(row.get("started_at"))?,"completedAt":nullable(row.get("completed_at"))?}));
        }
        return Ok(json!({"runs":[],"jobs":jobs,"truncated":total>50 || rows.len()>50}));
    }
    let data = get(cx, format!("{prefix}?head_sha={head}&per_page=30")).await?;
    let rows = data["workflow_runs"]
        .as_array()
        .ok_or(ForgeError::Transport)?;
    let total = data["total_count"]
        .as_u64()
        .filter(|n| *n <= 9_007_199_254_740_991)
        .ok_or(ForgeError::Transport)?;
    let mut runs = Vec::new();
    for row in rows.iter().take(30) {
        let Some(id) = positive_id(&row["id"]) else {
            continue;
        };
        if !matching(row, key, head) {
            continue;
        }
        let number = positive_id(&row["run_number"])
            .filter(|v| *v <= u64::from(u32::MAX))
            .ok_or(ForgeError::Transport)?;
        let attempt = positive_id(&row["run_attempt"])
            .filter(|v| *v <= u64::from(u32::MAX))
            .ok_or(ForgeError::Transport)?;
        runs.push(json!({"id":id,"name":text(&row["name"])?,"runNumber":number,"attempt":attempt,"status":text(&row["status"])?,"conclusion":nullable(row.get("conclusion"))?,"event":text(&row["event"])?,"startedAt":nullable(row.get("run_started_at"))?,"updatedAt":nullable(row.get("updated_at"))?,"url":safe_url(&row["html_url"],key,id)}));
    }
    Ok(json!({"runs":runs,"jobs":[],"truncated":total>30 || rows.len()>30}))
}

/// An empty listing needs no workflow source decoding. Active workflows require the YAML port.
pub(super) async fn dispatch_list(cx: &Ctx, key: &Key<'_>) -> Result<Value, ForgeError> {
    let prefix = api::repo_route(key.repository).ok_or(ForgeError::Transport)?;
    let response = cx
        .rest(
            Rest::get(
                "listDispatchWorkflows",
                format!("{prefix}/actions/workflows?per_page=30"),
            )
            .max_bytes(262144),
        )
        .await
        .map_err(|e| super::super::transport::tagged_failure(&e, ForgeError::Unauthenticated))?;
    if response.status != 200 || response.invalid_utf8() {
        return Err(ForgeError::Transport);
    }
    let data = response.json().ok_or(ForgeError::Transport)?;
    let rows = data["workflows"].as_array().ok_or(ForgeError::Transport)?;
    let total = data["total_count"]
        .as_u64()
        .filter(|n| *n <= 9_007_199_254_740_991)
        .ok_or(ForgeError::Transport)?;
    if !rows.is_empty() {
        return Err(ForgeError::Unavailable);
    }
    Ok(json!({"runs":[],"jobs":[],"workflows":[],"truncated":total > 30}))
}
