//! GitHub issue reads, adapted from the helper's github-issue.ts.
use super::api::{percent_decode, repo_route, split_repository};
use super::transport::{Ctx, Rest, raw_failure, tagged_failure};
use crate::forge::ForgeError;
use serde_json::{Value, json};

pub(crate) fn validate_params(params: &Value, extra: &[&str]) -> Result<(), ForgeError> {
    let object = params.as_object().ok_or(ForgeError::Transport)?;
    if object.keys().any(|k| {
        !["cwd", "host", "repository", "number", "pauses"].contains(&k.as_str())
            && !extra.contains(&k.as_str())
    }) {
        return Err(ForgeError::Transport);
    }
    for name in ["cwd", "host", "repository"] {
        if params
            .get(name)
            .and_then(Value::as_str)
            .is_none_or(|s| s.is_empty())
        {
            return Err(ForgeError::Transport);
        }
    }
    if !params
        .get("number")
        .and_then(Value::as_u64)
        .is_some_and(|n| n > 0 && n <= u32::MAX as u64)
    {
        return Err(ForgeError::Transport);
    }
    Ok(())
}
fn text(value: &Value, max: usize) -> Result<&str, ForgeError> {
    value
        .as_str()
        .filter(|s| s.encode_utf16().count() <= max)
        .ok_or(ForgeError::Transport)
}
fn actor(value: &Value) -> Result<Value, ForgeError> {
    if value.is_null() {
        return Ok(Value::Null);
    }
    let login = text(&value["login"], 100)?;
    if login.trim().is_empty() {
        return Err(ForgeError::Transport);
    }
    let name = match value.get("name") {
        None | Some(Value::Null) => Value::Null,
        Some(v) => json!(text(v, 256)?),
    };
    let avatar = match value.get("avatar_url") {
        None | Some(Value::Null) => Value::Null,
        Some(v) => {
            let s = text(v, 2048)?;
            let url = url::Url::parse(s).map_err(|_| ForgeError::Transport)?;
            if url.scheme() != "https"
                || !url.username().is_empty()
                || url.password().is_some()
                || url.as_str().len() > 2048
            {
                return Err(ForgeError::Transport);
            }
            json!(url.as_str())
        }
    };
    Ok(json!({"login":login,"name":name,"avatarUrl":avatar}))
}
fn issue(value: &Value, host: &str, repository: &str, number: u64) -> Result<Value, ForgeError> {
    let fail = || ForgeError::Transport;
    let object = value.as_object().ok_or_else(fail)?;
    if object.contains_key("pull_request") || value["number"].as_u64() != Some(number) {
        return Err(fail());
    }
    let title = text(&value["title"], 1024)?;
    if title.trim().is_empty() {
        return Err(fail());
    }
    let state = value["state"]
        .as_str()
        .filter(|s| matches!(*s, "open" | "closed"))
        .ok_or_else(fail)?;
    let reason = match value.get("state_reason") {
        None | Some(Value::Null) => Value::Null,
        Some(v) => json!(text(v, 100)?),
    };
    let raw_body = match value.get("body") {
        Some(Value::Null) => "",
        Some(Value::String(s)) => s.as_str(),
        _ => return Err(fail()),
    };
    let mut end = raw_body.len().min(4096);
    while !raw_body.is_char_boundary(end) {
        end -= 1;
    }
    let comments = value["comments"]
        .as_u64()
        .filter(|n| *n <= u32::MAX as u64)
        .ok_or_else(fail)?;
    let raw_url = text(&value["html_url"], 2048)?;
    let url = url::Url::parse(raw_url).map_err(|_| fail())?;
    let expected = url::Url::parse(&format!("https://{host}/{repository}/issues/{number}"))
        .map_err(|_| fail())?;
    let segments: Vec<String> = url
        .path_segments()
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .map(percent_decode)
        .collect();
    let (owner, name) = split_repository(repository).ok_or_else(fail)?;
    let same_path = segments.len() == 4
        && segments[0].eq_ignore_ascii_case(owner)
        && segments[1].eq_ignore_ascii_case(name)
        && segments[2] == "issues"
        && segments[3] == number.to_string();
    if url.scheme() != "https"
        || url.host_str() != expected.host_str()
        || url.port_or_known_default() != expected.port_or_known_default()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !same_path
    {
        return Err(fail());
    }
    let labels = value["labels"]
        .as_array()
        .filter(|a| a.len() <= 100)
        .ok_or_else(fail)?
        .iter()
        .map(|v| {
            let name = text(&v["name"], 256)?;
            let color = text(&v["color"], 6)?;
            if name.trim().is_empty()
                || color.len() != 6
                || !color.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err(fail());
            }
            Ok(json!({"name":name,"color":color}))
        })
        .collect::<Result<Vec<_>, ForgeError>>()?;
    let assignees = value["assignees"]
        .as_array()
        .filter(|a| a.len() <= 100)
        .ok_or_else(fail)?
        .iter()
        .map(|v| {
            if v.is_null() {
                Err(ForgeError::Transport)
            } else {
                actor(v)
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    if value.get("user").is_none() {
        return Err(fail());
    }
    let mut result = json!({"host":host,"repository":repository,"number":number,"url":raw_url,"title":title,"state":state,"stateReason":reason,"body":&raw_body[..end],"commentCount":comments,"author":actor(&value["user"])? ,"labels":labels,"assignees":assignees});
    if end < raw_body.len() {
        result["bodyTruncated"] = json!(true);
    }
    if serde_json::to_vec(&result).map_err(|_| fail())?.len() > 900_000 {
        return Err(fail());
    }
    Ok(result)
}
pub(crate) async fn rpc_issue_get(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    validate_params(params, &[])?;
    let repo = params
        .get("repository")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let (owner, name) = split_repository(repo).ok_or(ForgeError::Transport)?;
    if ![owner, name].iter().all(|s| {
        s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    }) {
        return Err(ForgeError::Transport);
    }
    let number = params
        .get("number")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0 && *n <= u32::MAX as u64)
        .ok_or(ForgeError::Transport)?;
    let route = repo_route(repo).ok_or(ForgeError::Transport)?;
    let reply = cx
        .rest(Rest::get("getIssue", format!("{route}/issues/{number}")).max_bytes(16777216))
        .await
        .map_err(|e| tagged_failure(&e, ForgeError::Unauthenticated))?;
    if reply.status != 200 {
        return Err(ForgeError::Transport);
    }
    let raw = reply.json().ok_or(ForgeError::Transport)?;
    if raw["number"].as_u64() == Some(number)
        && raw.get("pull_request").is_some_and(Value::is_object)
    {
        return Err(ForgeError::NotFound);
    }
    let host = params
        .get("host")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    issue(&raw, host, repo, number)
}
fn comment_page(
    raw: &Value,
    host: &str,
    repo: &str,
    number: u64,
    page: u64,
) -> Result<Value, ForgeError> {
    let fail = || ForgeError::Transport;
    let rows = raw.as_array().filter(|a| a.len() <= 20).ok_or_else(fail)?;
    let mut items = Vec::new();
    for row in rows {
        let id = row["id"]
            .as_u64()
            .filter(|n| *n > 0 && *n <= 9_007_199_254_740_991)
            .ok_or_else(fail)?;
        let body = row["body"].as_str().ok_or_else(fail)?;
        let date = text(&row["created_at"], 64)?;
        chrono::DateTime::parse_from_rfc3339(date).map_err(|_| fail())?;
        let href = text(&row["html_url"], 2048)?;
        let url = url::Url::parse(href).map_err(|_| fail())?;
        let expected = url::Url::parse(&format!(
            "https://{host}/{repo}/issues/{number}#issuecomment-{id}"
        ))
        .map_err(|_| fail())?;
        if url.scheme() != "https"
            || url.host_str() != expected.host_str()
            || url.port_or_known_default() != expected.port_or_known_default()
            || !url.username().is_empty()
            || url.password().is_some()
            || !url.path().eq_ignore_ascii_case(expected.path())
            || url.query().is_some()
            || url.fragment() != expected.fragment()
        {
            return Err(fail());
        }
        if row.get("user").is_none() {
            return Err(fail());
        }
        let mut end = body.len().min(4096);
        while !body.is_char_boundary(end) {
            end -= 1;
        }
        let mut item = json!({"id":id,"url":href,"body":&body[..end],"createdAt":date,"author":actor(&row["user"])?});
        if end < body.len() {
            item["truncated"] = json!(true);
        }
        items.push(item);
    }
    let result = json!({"items":items,"hasOlder":page>1,"page":page});
    if serde_json::to_vec(&result).map_err(|_| fail())?.len() > 900_000 {
        return Err(fail());
    }
    Ok(result)
}
fn comment_links(
    header: Option<&str>,
    endpoint: &str,
) -> Result<(Option<u64>, Option<u64>), ForgeError> {
    let Some(header) = header else {
        return Ok((None, None));
    };
    if header.len() > 8192 {
        return Err(ForgeError::Transport);
    }
    let expected = url::Url::parse(endpoint).map_err(|_| ForgeError::Transport)?;
    let mut next = None;
    let mut last = None;
    for part in header.split(", <") {
        let part = part.trim();
        let part = part.strip_prefix('<').unwrap_or(part);
        let (href, rel) = part.split_once('>').ok_or(ForgeError::Transport)?;
        let rel = rel
            .trim()
            .strip_prefix("; rel=\"")
            .and_then(|s| s.strip_suffix('"'))
            .ok_or(ForgeError::Transport)?;
        if rel != "next" && rel != "last" {
            continue;
        }
        let url = url::Url::parse(href).map_err(|_| ForgeError::Transport)?;
        if url.origin() != expected.origin()
            || url.path() != expected.path()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
        {
            return Err(ForgeError::Transport);
        }
        let pairs: Vec<_> = url.query_pairs().collect();
        if pairs.len() != 2
            || pairs.iter().filter(|(k, _)| k == "per_page").count() != 1
            || !pairs.iter().any(|(k, v)| k == "per_page" && v == "20")
        {
            return Err(ForgeError::Transport);
        }
        let page = pairs
            .iter()
            .find(|(k, _)| k == "page")
            .map(|(_, v)| v.as_ref())
            .ok_or(ForgeError::Transport)?;
        if page.starts_with('0') || page.is_empty() || !page.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ForgeError::Transport);
        }
        let page = page
            .parse::<u64>()
            .ok()
            .filter(|n| (1..=15000).contains(n))
            .ok_or(ForgeError::Transport)?;
        let slot = if rel == "next" { &mut next } else { &mut last };
        if slot.replace(page).is_some() {
            return Err(ForgeError::Transport);
        }
    }
    Ok((next, last))
}
pub(crate) async fn rpc_issue_comments(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    validate_params(params, &["page"])?;
    let repo = params
        .get("repository")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let (owner, name) = split_repository(repo).ok_or(ForgeError::Transport)?;
    if ![owner, name].iter().all(|s| {
        s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    }) {
        return Err(ForgeError::Transport);
    }
    let number = params
        .get("number")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0 && *n <= u32::MAX as u64)
        .ok_or(ForgeError::Transport)?;
    let requested = params
        .get("page")
        .and_then(Value::as_u64)
        .filter(|n| *n <= 15000)
        .ok_or(ForgeError::Transport)?;
    let host = params
        .get("host")
        .and_then(Value::as_str)
        .ok_or(ForgeError::Transport)?;
    let route = format!(
        "{}/issues/{number}/comments",
        repo_route(repo).ok_or(ForgeError::Transport)?
    );
    let endpoint = cx.urls.rest_url(&route);
    let mut page = requested.max(1);
    for _ in 0..4 {
        let reply = cx
            .rest(
                Rest::get(
                    "getIssueComments",
                    format!("{route}?per_page=20&page={page}"),
                )
                .max_bytes(16777216),
            )
            .await
            .map_err(|e| raw_failure(&e))?;
        if reply.status != 200 {
            return Err(ForgeError::Transport);
        }
        let parsed = comment_page(
            &reply.json().ok_or(ForgeError::Transport)?,
            host,
            repo,
            number,
            page,
        )?;
        if requested != 0 {
            return Ok(parsed);
        }
        let (next, last) = comment_links(reply.header("link"), &endpoint)?;
        let target = last.filter(|n| *n > page).or(next);
        match target {
            None => return Ok(parsed),
            Some(n) if n > page => page = n,
            _ => return Err(ForgeError::Transport),
        }
    }
    Err(ForgeError::Transport)
}
pub(crate) async fn rpc_issue_search(cx: &Ctx, params: &Value) -> Result<Value, ForgeError> {
    validate_params(
        params,
        &[
            "page",
            "offset",
            "state",
            "query",
            "labels",
            "assignedToMe",
            "createdSince",
            "expectedAccountId",
        ],
    )?;
    let fail = || ForgeError::Transport;
    let repo = params
        .get("repository")
        .and_then(Value::as_str)
        .ok_or_else(fail)?;
    let (owner, name) = split_repository(repo).ok_or_else(fail)?;
    if ![owner, name].iter().all(|s| {
        s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    }) {
        return Err(fail());
    }
    let host = params
        .get("host")
        .and_then(Value::as_str)
        .ok_or_else(fail)?;
    let number = params
        .get("number")
        .and_then(Value::as_u64)
        .filter(|n| *n > 0 && *n <= u32::MAX as u64)
        .ok_or_else(fail)?;
    let page = params
        .get("page")
        .and_then(Value::as_u64)
        .filter(|n| (1..=34).contains(n))
        .ok_or_else(fail)?;
    let offset = match params.get("offset") {
        None => 0,
        Some(v) => v.as_u64().filter(|n| *n <= 29).ok_or_else(fail)?,
    };
    let state = params
        .get("state")
        .and_then(Value::as_str)
        .filter(|s| matches!(*s, "open" | "closed"))
        .ok_or_else(fail)?;
    let query = text(&params["query"], 256)?;
    if query.chars().any(char::is_control) {
        return Err(fail());
    }
    let labels = params
        .get("labels")
        .and_then(Value::as_array)
        .filter(|a| a.len() <= 10)
        .ok_or_else(fail)?;
    let assigned = params
        .get("assignedToMe")
        .and_then(Value::as_bool)
        .ok_or_else(fail)?;
    let quote = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    let created = params.get("createdSince");
    let mut terms = vec![format!("repo:{repo}"), "is:issue".to_owned()];
    if let Some(created) = created {
        let date = created.as_str().ok_or_else(fail)?;
        let parsed = chrono::DateTime::parse_from_rfc3339(date).map_err(|_| fail())?;
        if date.len() != 20
            || parsed.format("%Y-%m-%dT%H:%M:%SZ").to_string() != date
            || state != "open"
            || page != 1
            || params.get("offset").is_some()
            || !query.is_empty()
            || !labels.is_empty()
            || assigned
        {
            return Err(fail());
        }
        let account = params
            .get("expectedAccountId")
            .and_then(Value::as_str)
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 512
                    && s.trim() == *s
                    && !s.chars().any(char::is_control)
            })
            .ok_or_else(fail)?;
        let permissions = super::issue_writes::permissions(cx, params).await?;
        if permissions["accountId"].as_str() != Some(account) {
            return Err(ForgeError::Forbidden);
        }
        terms.push("author:@me".to_owned());
        terms.push(format!("created:>={date}"));
    } else {
        if params.get("expectedAccountId").is_some() {
            return Err(fail());
        }
        terms.push(format!("is:{state}"));
        if assigned {
            terms.push("assignee:@me".to_owned());
        }
        for label in labels {
            let s = text(label, 100)?;
            if s.is_empty() || s.chars().any(char::is_control) {
                return Err(fail());
            }
            terms.push(format!("label:{}", quote(s)));
        }
        terms.extend(query.split_whitespace().map(quote));
    }
    let route = {
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        serializer
            .append_pair("q", &terms.join(" "))
            .append_pair("per_page", "30")
            .append_pair("page", &page.to_string());
        if created.is_some() {
            serializer
                .append_pair("sort", "created")
                .append_pair("order", "desc");
        }
        format!("search/issues?{}", serializer.finish())
    };
    let reply = cx
        .rest(Rest::get("searchIssues", route).max_bytes(16777216))
        .await
        .map_err(|e| raw_failure(&e))?;
    if reply.status != 200 {
        return Err(fail());
    }
    let raw = reply.json().ok_or_else(fail)?;
    let rows = raw
        .get("items")
        .and_then(Value::as_array)
        .filter(|a| a.len() <= 30)
        .ok_or_else(fail)?;
    let total = raw
        .get("total_count")
        .and_then(Value::as_u64)
        .filter(|n| *n <= 9_007_199_254_740_991)
        .ok_or_else(fail)?;
    let incomplete = raw
        .get("incomplete_results")
        .and_then(Value::as_bool)
        .ok_or_else(fail)?;
    if offset as usize > rows.len() {
        return Err(fail());
    }
    let mut output = Vec::new();
    for item in rows.iter().skip(offset as usize) {
        let row_number = item
            .get("number")
            .and_then(Value::as_u64)
            .filter(|n| *n > 0 && *n <= u32::MAX as u64)
            .ok_or_else(fail)?;
        let date = text(&item["updated_at"], 64)?;
        chrono::DateTime::parse_from_rfc3339(date).map_err(|_| fail())?;
        let mut input = item.clone();
        input["body"] = Value::Null;
        let mut row = issue(&input, host, repo, row_number)?;
        if created.is_none() && row["state"].as_str() != Some(state) {
            return Err(fail());
        }
        let obj = row.as_object_mut().ok_or_else(fail)?;
        obj.remove("body");
        obj.remove("bodyTruncated");
        obj.insert("updatedAt".into(), json!(date));
        let mut candidate = output.clone();
        candidate.push(row.clone());
        if serde_json::to_vec(&candidate).map_err(|_| fail())?.len() > 900_000 {
            break;
        }
        output.push(row);
    }
    if output.is_empty() && (offset as usize) < rows.len() {
        return Err(fail());
    }
    let next_offset = offset + output.len() as u64;
    let within = next_offset < rows.len() as u64;
    let next = if within {
        Some(page)
    } else if page < 34 && page * 30 < total.min(1000) {
        Some(page + 1)
    } else {
        None
    };
    let mut result =
        json!({"items":output,"hasMore":next.is_some(),"incomplete":incomplete||total>1000});
    if let Some(next) = next {
        result["nextPage"] = json!(next);
    }
    if within {
        result["nextOffset"] = json!(next_offset);
    }
    let _ = number;
    Ok(result)
}
#[cfg(test)]
#[path = "issues_tests.rs"]
mod tests;
