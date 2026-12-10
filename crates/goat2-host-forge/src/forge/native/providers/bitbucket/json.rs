//! The v1 Bitbucket decoders (`packages/v1/source-control-bitbucket/src/server/bitbucketPullRequestJson.ts`).
//! Page decoders skip a row that fails its schema; a pull request that fails its schema fails the read.

use serde_json::{Value, json};

use super::super::v1_wire::schema::{
    Checked, Invalid, Obj, object, opt_bool, opt_int, opt_obj, opt_str, req_int, req_obj, req_str,
    req_trimmed, trimmed,
};
use super::super::v1_wire::{Actor, Check, js_trim};

/// v1 `BitbucketPullRequest`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PullRequest {
    pub number: i64,
    pub title: String,
    pub url: String,
    pub author: Option<Actor>,
    pub head_branch: String,
    pub head_sha: Option<String>,
    pub head_repository: Option<String>,
    pub base_branch: String,
    pub state: &'static str,
    pub is_draft: bool,
    pub created_at: String,
    pub updated_at: String,
    pub closed_at: Option<String>,
    pub body: String,
    pub reviewers: Vec<Actor>,
    pub reviewer_ids: Vec<String>,
    /// Participants' votes as timeline comments.
    pub reviews: Vec<Value>,
}

/// A page and its `next` link.
pub(super) struct Page<T> {
    pub items: Vec<T>,
    pub next: Option<String>,
}

/// v1 `toIsoUtc`: Bitbucket's microsecond `+00:00` stamps as millisecond UTC with `Z`.
pub(super) fn to_iso_utc(value: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(js_trim(value))
        .map(|at| {
            at.with_timezone(&chrono::Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        })
        .unwrap_or_else(|_| value.to_owned())
}

/// `RawUserSchema` → v1 `toActor`, and the user's UUID.
fn user(map: &Obj) -> Checked<(Option<Actor>, Option<String>)> {
    let uuid = opt_str(map, "uuid")?;
    let nickname = opt_str(map, "nickname")?;
    let display = opt_str(map, "display_name")?;
    let avatar = match opt_obj(map, "links")? {
        Some(links) => match opt_obj(links, "avatar")? {
            Some(avatar) => match avatar.get("href") {
                None => None,
                Some(Value::String(href)) => Some(href.as_str()),
                Some(_) => return Err(Invalid),
            },
            None => None,
        },
        None => None,
    };
    let actor = trimmed(nickname)
        .or_else(|| trimmed(display))
        .map(|login| Actor {
            login,
            name: trimmed(display),
            avatar_url: trimmed(avatar),
            is_bot: None,
        });
    Ok((actor, trimmed(uuid)))
}

fn opt_user(map: &Obj, key: &str) -> Checked<Option<(Option<Actor>, Option<String>)>> {
    opt_obj(map, key)?.map(user).transpose()
}

struct Branch {
    name: String,
    hash: Option<String>,
    repository: Option<String>,
}

fn branch(map: &Obj) -> Checked<Branch> {
    let name = req_trimmed(req_obj(map, "branch")?, "name")?.to_owned();
    let hash = match opt_obj(map, "commit")? {
        Some(commit) => opt_str(commit, "hash")?,
        None => None,
    };
    let repository = match opt_obj(map, "repository")? {
        Some(repository) => Some(req_trimmed(repository, "full_name")?.to_owned()),
        None => None,
    };
    Ok(Branch {
        name,
        hash: trimmed(hash),
        repository,
    })
}

fn array<'a>(map: &'a Obj, key: &str) -> Checked<Vec<&'a Obj>> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(rows)) => rows.iter().map(object).collect(),
        Some(_) => Err(Invalid),
    }
}

fn opt_strict_bool(map: &Obj, key: &str) -> Checked<Option<bool>> {
    // `Schema.optional(Schema.Boolean)`: present means a boolean (null fails).
    match map.get(key) {
        None => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(Invalid),
    }
}

/// `RawPullRequestSchema` → v1 `toPullRequest`.
pub(super) fn pull_request(value: &Value) -> Checked<PullRequest> {
    let raw = object(value)?;
    let id = req_int(raw, "id")?;
    let title = req_str(raw, "title")?.to_owned();
    let description = opt_str(raw, "description")?;
    let state = opt_str(raw, "state")?;
    let draft = opt_strict_bool(raw, "draft")?;
    let author = opt_user(raw, "author")?;
    let source = branch(req_obj(raw, "source")?)?;
    let destination = branch(req_obj(raw, "destination")?)?;
    let created = req_str(raw, "created_on")?;
    let updated = req_str(raw, "updated_on")?;
    let closed = opt_str(raw, "closed_on")?;
    let reviewers = array(raw, "reviewers")?
        .into_iter()
        .map(user)
        .collect::<Checked<Vec<_>>>()?;
    let mut reviews = Vec::new();
    for participant in array(raw, "participants")? {
        let user = opt_user(participant, "user")?;
        opt_str(participant, "role")?;
        let approved = opt_strict_bool(participant, "approved")?;
        let state = opt_str(participant, "state")?;
        let voted = opt_str(participant, "participated_on")?;
        let author = user.and_then(|(actor, _)| actor);
        let review_state =
            trimmed(state).or_else(|| (approved == Some(true)).then(|| "approved".to_owned()));
        if let (Some(author), Some(voted), Some(review_state)) =
            (author, trimmed(voted), review_state)
        {
            reviews.push(json!({
                "id": format!("{id}:{}", author.login), "kind": "review", "author": author.to_wire(),
                "body": "", "createdAt": to_iso_utc(&voted), "url": null, "path": null,
                "reviewState": review_state,
            }));
        }
    }
    let html = req_trimmed(req_obj(req_obj(raw, "links")?, "html")?, "href")?.to_owned();
    let state = match state.map(|s| js_trim(s).to_uppercase()).as_deref() {
        Some("MERGED") => "merged",
        Some("DECLINED" | "SUPERSEDED") => "closed",
        _ => "open",
    };
    Ok(PullRequest {
        number: id,
        title,
        url: html,
        author: author.and_then(|(actor, _)| actor),
        head_branch: source.name,
        head_sha: source.hash,
        head_repository: source.repository,
        base_branch: destination.name,
        state,
        is_draft: draft.unwrap_or(false),
        created_at: to_iso_utc(created),
        updated_at: to_iso_utc(updated),
        closed_at: closed.map(to_iso_utc),
        body: description.unwrap_or("").to_owned(),
        reviewer_ids: reviewers
            .iter()
            .filter_map(|(_, uuid)| uuid.clone())
            .collect(),
        reviewers: reviewers
            .into_iter()
            .filter_map(|(actor, _)| actor)
            .collect(),
        reviews,
    })
}

/// `RawPageSchema`.
fn page(value: &Value) -> Checked<(&Vec<Value>, Option<String>)> {
    let raw = object(value)?;
    let values = raw.get("values").and_then(Value::as_array).ok_or(Invalid)?;
    opt_int(raw, "size")?;
    let next = trimmed(opt_str(raw, "next")?);
    Ok((values, next))
}

/// `decodeViewerJson`.
pub(super) fn viewer(value: &Value) -> Checked<Option<String>> {
    let raw = object(value)?;
    let nickname = opt_str(raw, "nickname")?;
    let display = opt_str(raw, "display_name")?;
    Ok(trimmed(nickname).or_else(|| trimmed(display)))
}

/// `decodeRepositoryPermissionJson`: write access, or no stated permission.
pub(super) fn repository_permission(value: &Value) -> Checked<bool> {
    let raw = object(value)?;
    let rows = array(raw, "values")?;
    let first = match rows.first() {
        Some(row) => opt_str(row, "permission")?,
        None => None,
    };
    for row in rows.iter().skip(1) {
        opt_str(row, "permission")?;
    }
    let permission = trimmed(first).map(|p| p.to_lowercase());
    Ok(permission.is_none_or(|p| p == "admin" || p == "write"))
}

/// `decodeWorkspaceMembersJson`: reviewer candidates.
pub(super) fn workspace_members(value: &Value) -> Checked<Page<Value>> {
    let (rows, next) = page(value)?;
    let mut items = Vec::new();
    for row in rows {
        let Ok(member) = object(row) else { continue };
        let Ok(user) = opt_user(member, "user") else {
            continue;
        };
        let Some((Some(actor), Some(uuid))) = user else {
            continue;
        };
        let mut candidate = actor.to_wire();
        if let Some(object) = candidate.as_object_mut() {
            object.insert("id".into(), json!(uuid));
            object.insert("kind".into(), json!("user"));
            object.insert("isRequested".into(), json!(false));
        }
        items.push(candidate);
    }
    Ok(Page { items, next })
}

/// One comment as Bitbucket sent it (kept for thread assembly).
#[derive(Clone, Debug)]
pub(super) struct RawComment {
    pub id: i64,
    pub raw: Option<String>,
    pub user: Option<Actor>,
    pub created_on: String,
    pub parent: Option<i64>,
    pub inline_path: Option<String>,
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub outdated: Option<bool>,
    pub resolved: bool,
    pub html: Option<String>,
}

fn raw_comment(value: &Value) -> Checked<(RawComment, bool)> {
    let raw = object(value)?;
    let id = req_int(raw, "id")?;
    let content = match opt_obj(raw, "content")? {
        Some(content) => match content.get("raw") {
            None => None,
            Some(Value::String(text)) => Some(text.clone()),
            Some(_) => return Err(Invalid),
        },
        None => None,
    };
    let user = opt_user(raw, "user")?.and_then(|(actor, _)| actor);
    let created_on = req_str(raw, "created_on")?.to_owned();
    let deleted = opt_strict_bool(raw, "deleted")? == Some(true);
    let pending = opt_strict_bool(raw, "pending")? == Some(true);
    let parent = match opt_obj(raw, "parent")? {
        Some(parent) => Some(req_int(parent, "id")?),
        None => None,
    };
    let (inline_path, from, to, outdated) = match opt_obj(raw, "inline")? {
        Some(inline) => (
            opt_str(inline, "path")?.map(str::to_owned),
            opt_int(inline, "from")?,
            opt_int(inline, "to")?,
            opt_bool(inline, "outdated")?,
        ),
        None => (None, None, None, None),
    };
    let resolved = !matches!(raw.get("resolution"), None | Some(Value::Null));
    let html = match opt_obj(raw, "links")? {
        Some(links) => match opt_obj(links, "html")? {
            Some(html) => match html.get("href") {
                None => None,
                Some(Value::String(href)) => Some(href.as_str()),
                Some(_) => return Err(Invalid),
            },
            None => None,
        },
        None => None,
    };
    Ok((
        RawComment {
            id,
            raw: content,
            user,
            created_on,
            parent,
            inline_path,
            from,
            to,
            outdated,
            resolved,
            html: trimmed(html),
        },
        deleted || pending,
    ))
}

/// `decodeCommentsJson`: visible comments, and the raw entries threads are built from.
pub(super) fn comments(value: &Value) -> Checked<(Vec<Value>, Vec<RawComment>, Option<String>)> {
    let (rows, next) = page(value)?;
    let mut comments = Vec::new();
    let mut kept = Vec::new();
    for row in rows {
        let Ok((comment, hidden)) = raw_comment(row) else {
            continue;
        };
        let body = comment.raw.clone().unwrap_or_default();
        if hidden || js_trim(&body).is_empty() {
            continue;
        }
        let path = trimmed(comment.inline_path.as_deref());
        comments.push(json!({
            "id": comment.id.to_string(),
            "kind": if path.is_none() { "issue-comment" } else { "review-comment" },
            "author": comment.user.as_ref().map(Actor::to_wire),
            "body": body,
            "createdAt": to_iso_utc(&comment.created_on),
            "url": comment.html,
            "path": path,
            "reviewState": null,
        }));
        kept.push(comment);
    }
    Ok((comments, kept, next))
}

/// `buildReviewThreads`: inline roots with their replies, oldest first.
pub(super) fn review_threads(entries: &[RawComment]) -> Vec<Value> {
    let by_id = |id: i64| entries.iter().find(|comment| comment.id == id);
    let root_of = |comment: &RawComment| -> RawComment {
        let mut current = comment.clone();
        for _ in 0..entries.len() {
            match current.parent.and_then(by_id) {
                Some(parent) => current = parent.clone(),
                None => break,
            }
        }
        current
    };
    let mut threads: Vec<(i64, Value)> = Vec::new();
    let mut replies: Vec<(i64, Vec<RawComment>)> = Vec::new();
    for comment in entries {
        let root = root_of(comment);
        let Some(path) = trimmed(root.inline_path.as_deref()) else {
            continue;
        };
        if root.id == comment.id {
            let side = if root.to.is_none() { "left" } else { "right" };
            let line = if side == "left" { root.from } else { root.to };
            let thread = json!({
                "id": root.id.to_string(), "path": path,
                "line": line.filter(|line| *line > 0), "side": side,
                "isResolved": root.resolved, "isOutdated": root.outdated == Some(true),
                "comments": [],
            });
            match threads.iter_mut().find(|(id, _)| *id == root.id) {
                Some(held) => held.1 = thread,
                None => threads.push((root.id, thread)),
            }
        }
        match replies.iter_mut().find(|(id, _)| *id == root.id) {
            Some((_, bucket)) => bucket.push(comment.clone()),
            None => replies.push((root.id, vec![comment.clone()])),
        }
    }
    threads
        .into_iter()
        .filter_map(|(id, mut thread)| {
            let mut bucket = replies.iter().find(|(held, _)| *held == id)?.1.clone();
            bucket.sort_by(|left, right| left.created_on.cmp(&right.created_on));
            let comments: Vec<Value> = bucket
                .iter()
                .map(|comment| {
                    json!({
                        "id": comment.id.to_string(),
                        "author": comment.user.as_ref().map(Actor::to_wire),
                        "body": comment.raw.clone().unwrap_or_default(),
                        "createdAt": to_iso_utc(&comment.created_on),
                        "url": comment.html,
                    })
                })
                .collect();
            if comments.is_empty() {
                return None;
            }
            thread["comments"] = Value::Array(comments);
            Some(thread)
        })
        .collect()
}

/// `decodeCommitsJson`: a page's commits, oldest first.
pub(super) fn commits(value: &Value) -> Checked<Page<Value>> {
    let (rows, next) = page(value)?;
    let mut commits = Vec::new();
    for row in rows {
        let Ok(commit) = commit(row) else { continue };
        if let Some(commit) = commit {
            commits.push(commit);
        }
    }
    commits.reverse();
    Ok(Page {
        items: commits,
        next,
    })
}

fn commit(row: &Value) -> Checked<Option<Value>> {
    let raw = object(row)?;
    let hash = req_trimmed(raw, "hash")?.to_owned();
    let message = opt_str(raw, "message")?;
    let date = opt_str(raw, "date")?;
    let (raw_author, linked) = match opt_obj(raw, "author")? {
        Some(author) => (
            opt_str(author, "raw")?,
            opt_user(author, "user")?.and_then(|(actor, _)| actor),
        ),
        None => (None, None),
    };
    let Some(date) = trimmed(date) else {
        return Ok(None);
    };
    let authors = match (linked, trimmed(raw_author)) {
        (Some(actor), _) => vec![actor.to_wire()],
        (None, Some(raw)) => vec![json!({"login": raw, "name": raw, "avatarUrl": null})],
        (None, None) => Vec::new(),
    };
    Ok(Some(json!({
        "oid": hash,
        "messageHeadline": message.unwrap_or("").split('\n').next().unwrap_or(""),
        "committedDate": to_iso_utc(&date),
        "authors": authors,
    })))
}

/// `decodeStatusesJson`: build statuses as checks, later reruns of a key winning.
pub(super) fn statuses(value: &Value) -> Checked<Page<Check>> {
    let (rows, next) = page(value)?;
    let mut newest: Vec<((String, String), Check)> = Vec::new();
    for row in rows {
        let Ok(raw) = object(row) else { continue };
        let fields = (|| -> Checked<_> {
            Ok((
                opt_str(raw, "key")?,
                opt_str(raw, "name")?,
                opt_str(raw, "state")?,
                opt_str(raw, "description")?,
                opt_str(raw, "url")?,
            ))
        })();
        let Ok((key, name, state, description, url)) = fields else {
            continue;
        };
        let Some(name) = trimmed(name).or_else(|| trimmed(key)) else {
            continue;
        };
        let status = match state.map(|s| js_trim(s).to_uppercase()).as_deref() {
            Some("SUCCESSFUL") => "success",
            Some("FAILED") => "failure",
            Some("STOPPED") => "cancelled",
            Some("INPROGRESS") => "pending",
            _ => "neutral",
        };
        let workflow = trimmed(key).unwrap_or_default();
        let check = Check {
            name: name.clone(),
            status: status.to_owned(),
            description: trimmed(description),
            url: trimmed(url),
            required: None,
            placeholder: None,
        };
        // v1 dedupeChecks with no timestamps: a later entry of the same workflow and name wins in place.
        match newest
            .iter_mut()
            .find(|(held, _)| *held == (workflow.clone(), name.clone()))
        {
            Some(entry) => entry.1 = check,
            None => newest.push(((workflow, name), check)),
        }
    }
    let named = |name: &str| {
        newest
            .iter()
            .filter(|(_, check)| check.name == name)
            .count()
    };
    let checks: Vec<Check> = newest
        .iter()
        .map(|((workflow, _), check)| {
            let mut check = check.clone();
            if !workflow.is_empty() && named(&check.name) > 1 {
                check.name = format!("{workflow} / {}", check.name);
            }
            check
        })
        .collect();
    Ok(Page {
        items: sort_checks(checks),
        next,
    })
}

/// v1 `sortChecks`: failures first, otherwise in order.
pub(super) fn sort_checks(mut checks: Vec<Check>) -> Vec<Check> {
    checks.sort_by_key(|check| !(check.status == "failure" || check.status == "cancelled"));
    checks
}

/// Totals of one diffstat page.
pub(super) struct DiffStat {
    pub additions: u64,
    pub deletions: u64,
    pub changed_files: u64,
}

/// `decodeDiffstatJson`.
pub(super) fn diffstat(value: &Value) -> Checked<(DiffStat, Option<String>)> {
    let (rows, next) = page(value)?;
    let mut totals = DiffStat {
        additions: 0,
        deletions: 0,
        changed_files: 0,
    };
    for row in rows {
        let Ok(raw) = object(row) else { continue };
        let (Ok(added), Ok(removed)) = (opt_int(raw, "lines_added"), opt_int(raw, "lines_removed"))
        else {
            continue;
        };
        totals.additions = totals.additions.saturating_add_signed(added.unwrap_or(0));
        totals.deletions = totals.deletions.saturating_add_signed(removed.unwrap_or(0));
        totals.changed_files += 1;
    }
    Ok((totals, next))
}

/// `decodeConflictsJson`.
pub(super) fn conflicts(value: &Value) -> Checked<&'static str> {
    let (rows, _) = page(value)?;
    Ok(if rows.is_empty() {
        "mergeable"
    } else {
        "conflicting"
    })
}

#[cfg(test)]
#[path = "json_tests.rs"]
mod tests;
