//! `repository.parent` (`github-repository-parent.ts`).
//!
//! Owner: GitHub lane worker W5. Scaffold: every handler answers `Unavailable` until ported.

use serde_json::{Value, json};

use super::api::repo_route;
use super::transport::{Ctx, Rest, raw_failure};
use crate::forge::ForgeError;

fn part(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
}

fn repository(s: &str) -> bool {
    let mut parts = s.split('/');
    matches!((parts.next(), parts.next(), parts.next()), (Some(a), Some(b), None) if part(a) && part(b))
}

pub(crate) async fn rpc_repository_parent(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    if params.as_object().is_none_or(|o| {
        o.keys()
            .any(|k| !["cwd", "host", "repository", "pauses"].contains(&k.as_str()))
    }) || ["cwd", "host"]
        .iter()
        .any(|k| params[*k].as_str().is_none_or(str::is_empty))
    {
        return Err(ForgeError::Transport);
    }
    let name = params
        .get("repository")
        .and_then(Value::as_str)
        .filter(|name| repository(name))
        .ok_or(ForgeError::Transport)?;
    let route = repo_route(name).ok_or(ForgeError::Transport)?;
    let reply = cx
        .rest(Rest::get("repositoryParent", &route))
        .await
        .map_err(|e| raw_failure(&e))?;
    if reply.status != 200
        || reply.truncated
        || reply.invalid_utf8()
        || reply.text().encode_utf16().count() > 2_000_000
    {
        return Err(ForgeError::Transport);
    }
    let row = reply.json().ok_or(ForgeError::Transport)?;
    if !row["full_name"]
        .as_str()
        .is_some_and(|s| s.eq_ignore_ascii_case(name))
    {
        return Err(ForgeError::Transport);
    }
    let parent = match row["fork"].as_bool() {
        Some(false) => None,
        Some(true) => {
            let parent = &row["parent"];
            let full = parent["full_name"]
                .as_str()
                .filter(|p| repository(p) && !p.eq_ignore_ascii_case(name))
                .ok_or(ForgeError::Transport)?;
            let owner = parent["owner"]["login"]
                .as_str()
                .filter(|s| part(s))
                .ok_or(ForgeError::Transport)?;
            let repo = parent["name"]
                .as_str()
                .filter(|s| part(s))
                .ok_or(ForgeError::Transport)?;
            if !full.eq_ignore_ascii_case(&format!("{owner}/{repo}")) {
                return Err(ForgeError::Transport);
            }
            Some(full)
        }
        None => return Err(ForgeError::Transport),
    };
    Ok(json!({"repository": name, "parent": parent}))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn recorded_w5() {
        for fixture in super::super::testkit::fixtures("w5") {
            if fixture.ends_with("providers-enterprise.json") {
                continue;
            }
            super::super::testkit::replay(&fixture).await;
        }
    }
}
