//! GitCafe v1 response mappings. Inputs are untrusted JSON; malformed fields return `Err(())`.
//! References below are to `packages/v1/source-control-gitcafe/src/server/gitCafePullRequestJson.ts`.

use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub(crate) type MappingResult<T> = Result<T, ()>;

fn field<'a>(v: &'a Value, k: &str) -> MappingResult<&'a Value> {
    v.as_object().and_then(|o| o.get(k)).ok_or(())
}
fn string<'a>(v: &'a Value, k: &str) -> MappingResult<&'a str> {
    field(v, k)?.as_str().ok_or(())
}
fn nonempty<'a>(v: &'a Value, k: &str) -> MappingResult<&'a str> {
    let s = string(v, k)?;
    let s = s.trim();
    if s.is_empty() { Err(()) } else { Ok(s) }
}
fn boolean(v: &Value, k: &str) -> MappingResult<bool> {
    field(v, k)?.as_bool().ok_or(())
}
fn nullable_string<'a>(v: &'a Value, k: &str) -> MappingResult<Option<&'a str>> {
    let x = field(v, k)?;
    if x.is_null() {
        Ok(None)
    } else {
        x.as_str().map(Some).ok_or(())
    }
}
fn optional_string<'a>(v: &'a Value, k: &str) -> MappingResult<Option<&'a str>> {
    match v.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(x) => x.as_str().map(Some).ok_or(()),
    }
}
fn optional_bool(v: &Value, k: &str) -> MappingResult<Option<bool>> {
    match v.get(k) {
        None => Ok(None),
        Some(x) => x.as_bool().map(Some).ok_or(()),
    }
}
fn array<'a>(v: &'a Value, k: &str) -> MappingResult<&'a [Value]> {
    field(v, k)?.as_array().map(Vec::as_slice).ok_or(())
}
fn page(v: &Value) -> MappingResult<&[Value]> {
    nullable_string(v, "next")?;
    array(v, "items")
}
fn positive(v: &Value, k: &str) -> MappingResult<u64> {
    field(v, k)?
        .as_u64()
        .filter(|n| *n > 0 && *n <= 9_007_199_254_740_991)
        .ok_or(())
}
fn date(v: &Value, k: &str) -> MappingResult<&str> {
    let s = string(v, k)?;
    chrono::DateTime::parse_from_rfc3339(s).map_err(|_| ())?;
    Ok(s)
}
fn nullable_date(v: &Value, k: &str) -> MappingResult<()> {
    if let Some(s) = nullable_string(v, k)? {
        chrono::DateTime::parse_from_rfc3339(s).map_err(|_| ())?;
    }
    Ok(())
}
fn avatar(raw: Option<&str>, host: &str) -> MappingResult<Value> {
    match raw {
        None => Ok(Value::Null),
        Some(s) => {
            let base = url::Url::parse(&format!("https://{host}")).map_err(|_| ())?;
            Ok(json!(base.join(s).map_err(|_| ())?.as_str()))
        }
    }
}
fn state(v: &Value, k: &str) -> MappingResult<&str> {
    let s = string(v, k)?;
    if ["open", "closed", "merged"].contains(&s) {
        Ok(s)
    } else {
        Err(())
    }
}

/// `toActor`, gitCafePullRequestJson.ts:303. Unavailable actors map to null.
pub(crate) fn to_actor(actor: &Value, host: &str) -> MappingResult<Value> {
    string(actor, "actorId")?;
    let kind = string(actor, "kind")?;
    if kind == "unavailable" {
        return Ok(Value::Null);
    }
    let (login, name, bot) = match kind {
        "local" => (
            nonempty(actor, "handle")?,
            nullable_string(actor, "displayName")?,
            optional_bool(actor, "bot")? == Some(true),
        ),
        "github" => {
            let account = optional_string(actor, "accountType")?;
            if let Some(link) = actor.get("linkedProfile").filter(|x| !x.is_null()) {
                nonempty(link, "handle")?;
                optional_string(link, "actorId")?;
            }
            (nonempty(actor, "login")?, None, account == Some("bot"))
        }
        _ => return Err(()),
    };
    let mut result = json!({"login":login,"name":name,"avatarUrl":avatar(nullable_string(actor,"avatarUrl")?,host)?});
    if bot {
        result["isBot"] = json!(true);
    }
    Ok(result)
}
/// `toPeople`, gitCafePullRequestJson.ts:287.
pub(crate) fn to_people(data: &Value, host: &str) -> MappingResult<Value> {
    let mut out = Vec::new();
    for p in page(data)? {
        out.push(json!({"login":nonempty(p,"handle")?,"name":optional_string(p,"displayName")?,"avatarUrl":avatar(optional_string(p,"avatarUrl")?,host)?}));
    }
    Ok(json!(out))
}
/// `toReviewers`, gitCafePullRequestJson.ts:318.
pub(crate) fn to_reviewers(pull: &Value, host: &str) -> MappingResult<Value> {
    let mut out = Vec::new();
    if let Some(values) = pull.get("reviewers") {
        for reviewer in values.as_array().ok_or(())? {
            let a = to_actor(field(reviewer, "actor")?, host)?;
            if !a.is_null() {
                out.push(a);
            }
        }
    }
    Ok(json!(out))
}
/// `toReviewerCandidates`, gitCafePullRequestJson.ts:328.
pub(crate) fn to_reviewer_candidates(
    data: &Value,
    requested: &HashSet<String>,
    author: &str,
    host: &str,
) -> MappingResult<Value> {
    let mut out = Vec::new();
    for item in page(data)? {
        let id = nonempty(item, "id")?;
        let mut actor = to_actor(field(item, "actor")?, host)?;
        if id != author && !actor.is_null() {
            actor["id"] = json!(id);
            actor["kind"] = json!("user");
            actor["isRequested"] = json!(requested.contains(id));
            out.push(actor);
        }
    }
    Ok(json!(out))
}
/// `toChangeRequest` and `reviewerLogins`, gitCafePullRequestJson.ts:344,352.
pub(crate) fn to_change_request(
    pull: &Value,
    repository: &str,
    host: &str,
) -> MappingResult<Value> {
    nonempty(pull, "id")?;
    let number = positive(pull, "number")?;
    let title = nonempty(pull, "title")?;
    let st = state(pull, "state")?;
    let draft = boolean(pull, "draft")?;
    nullable_string(pull, "headOid")?;
    let version = field(pull, "version")?
        .as_u64()
        .filter(|n| *n <= 9_007_199_254_740_991)
        .ok_or(())?;
    let _ = version;
    let mut logins = Vec::new();
    if let Some(reviewers) = pull.get("reviewers") {
        for reviewer in reviewers.as_array().ok_or(())? {
            let raw = field(reviewer, "actor")?;
            let actor = to_actor(raw, host)?;
            if !actor.is_null() {
                logins.push(string(&actor, "login")?.to_owned());
                if string(raw, "kind")? == "github" {
                    if let Some(link) = raw.get("linkedProfile").filter(|x| !x.is_null()) {
                        logins.push(nonempty(link, "handle")?.to_owned());
                    }
                }
            }
        }
    }
    let mut labels = Vec::new();
    if let Some(items) = pull.get("labels") {
        for l in items.as_array().ok_or(())? {
            labels.push(json!({"name":nonempty(l,"name")?,"color":nullable_string(l,"color")?}));
        }
    }
    Ok(
        json!({"number":number,"title":title,"url":format!("https://{host}/{repository}/pulls/{number}"),"author":to_actor(field(pull,"author")?,host)?,"headBranch":string(pull,"sourceBranch")?,"baseBranch":string(pull,"targetBranch")?,"state":st,"isDraft":draft,"mergeability":"unknown","additions":0,"deletions":0,"createdAt":date(pull,"createdAt")?,"updatedAt":date(pull,"updatedAt")?,"reviewRequestLogins":logins,"labels":labels}),
    )
}
/// `toViewerPermissions` and `isViewerAuthor`, gitCafePullRequestJson.ts:377,387.
pub(crate) fn to_viewer_permissions(detail: &Value) -> MappingResult<Value> {
    let cap = field(detail, "capabilities")?;
    let comment = boolean(cap, "comment")?;
    let edit = boolean(cap, "edit")?;
    let review = boolean(cap, "review")?;
    let merge = boolean(cap, "merge")?;
    let moderate = boolean(cap, "moderate")?;
    let locked = optional_string(detail, "lockedAt")?;
    if let Some(s) = locked {
        chrono::DateTime::parse_from_rfc3339(s).map_err(|_| ())?;
    }
    let viewer = optional_string(detail, "viewerActorId")?;
    let author = field(detail, "author")?;
    let author_id = string(author, "actorId")?;
    let linked = match author.get("linkedProfile").filter(|x| !x.is_null()) {
        Some(x) => optional_string(x, "actorId")?,
        None => None,
    };
    let is_author = viewer.is_some()
        && (viewer == Some(author_id) || (string(author, "kind")? == "github" && viewer == linked));
    let st = state(detail, "state")?;
    let draft = boolean(detail, "draft")?;
    let mut actions = Vec::new();
    if edit && st == "open" {
        actions.push(if draft { "ready" } else { "draft" });
        actions.push("close");
    } else if edit && st == "closed" {
        actions.push("reopen");
    }
    if merge && st == "open" && !draft {
        actions.push("merge");
    }
    let verdicts = if !review {
        vec![]
    } else if is_author {
        vec!["comment"]
    } else {
        vec!["approve", "request-changes", "comment"]
    };
    let open = comment && (locked.is_none() || moderate);
    Ok(
        json!({"actions":actions,"stackRebase":merge,"comment":open,"resolve":open,"verdicts":verdicts,"requestReviewers":edit && st=="open","labels":edit && st=="open","editChangeRequest":edit,"updateMethods":[]}),
    )
}
/// `reactionContent`, gitCafePullRequestJson.ts:438.
pub(crate) fn reaction_content(emoji: &str) -> Option<&'static str> {
    match emoji.replace('\u{fe0f}', "").as_str() {
        "👍" => Some("thumbs-up"),
        "👎" => Some("thumbs-down"),
        "😄" => Some("laugh"),
        "🎉" => Some("hooray"),
        "😕" => Some("confused"),
        "❤" => Some("heart"),
        "🚀" => Some("rocket"),
        "👀" => Some("eyes"),
        _ => None,
    }
}
/// `toReactions`, gitCafePullRequestJson.ts:442. The tuple is (pull reactions, comment reactions).
pub(crate) fn to_reactions(
    data: &Value,
    host: &str,
) -> MappingResult<(Vec<Value>, HashMap<String, Vec<Value>>)> {
    let mut reactions = Vec::new();
    let mut by_comment: HashMap<String, Vec<Value>> = HashMap::new();
    for item in page(data)? {
        let subject = field(item, "subject")?;
        let kind = string(subject, "kind")?;
        if ![
            "issue",
            "issue_comment",
            "pull_request",
            "pull_request_comment",
        ]
        .contains(&kind)
        {
            return Err(());
        }
        let id = nonempty(subject, "id")?;
        let emoji = field(item, "emoji")?;
        let content = match string(emoji, "kind")? {
            "unicode" => reaction_content(nonempty(emoji, "value")?),
            "custom" => {
                nonempty(emoji, "id")?;
                None
            }
            _ => return Err(()),
        };
        let count = positive(item, "count")?;
        let viewer = nullable_string(item, "viewerReactionId")?;
        let mut actors = Vec::new();
        for a in array(item, "reactors")? {
            let mapped = to_actor(a, host)?;
            if !mapped.is_null() {
                actors.push(string(&mapped, "login")?.to_owned());
            }
        }
        if let Some(content) = content {
            let reaction = json!({"content":content,"count":count,"actors":actors,"viewerHasReacted":viewer.is_some()});
            if kind == "pull_request" {
                reactions.push(reaction);
            } else if kind == "pull_request_comment" {
                by_comment.entry(id.to_owned()).or_default().push(reaction);
            }
        }
    }
    Ok((reactions, by_comment))
}
/// `toStack`, gitCafePullRequestJson.ts:551.
pub(crate) fn to_stack(stack: &Value, repository: &str, host: &str) -> MappingResult<Value> {
    let id = nonempty(stack, "id")?;
    let number = positive(stack, "number")?;
    positive(stack, "revision")?;
    let mut layers = Vec::new();
    for m in array(stack, "members")? {
        let pos = positive(m, "position")?;
        let mut layer = json!({"number":positive(m,"pullRequestNumber")?,"title":string(m,"title")?,"headBranch":string(m,"sourceBranch")?,"state":state(m,"state")?,"isDraft":boolean(m,"draft")?});
        if let Some(oid) = m.get("headOid") {
            layer["headSha"] = json!(oid.as_str().ok_or(())?);
        }
        layers.push((pos, layer));
    }
    layers.sort_by_key(|x| x.0);
    Ok(
        json!({"id":id,"number":number,"url":format!("https://{host}/{repository}/stacks/{number}"),"base":string(stack,"landingBase")?,"layers":layers.into_iter().map(|x|x.1).collect::<Vec<_>>() }),
    )
}
fn check_status(c: &Value) -> MappingResult<&'static str> {
    let status = string(c, "status")?;
    let conclusion = nullable_string(c, "conclusion")?;
    match status {
        "queued" | "in_progress" => Ok("pending"),
        "completed" => Ok(match conclusion {
            Some("success") => "success",
            Some("neutral") => "neutral",
            Some("skipped") => "skipped",
            Some("cancelled") => "cancelled",
            Some("action_required") => "action-required",
            _ => "failure",
        }),
        _ => Err(()),
    }
}
// Decimal strings compare without a fixed integer limit, matching JavaScript BigInt.
fn order(id: Option<&str>) -> Option<&str> {
    let s = id?;
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = s.trim_start_matches('0');
    Some(if n.is_empty() { "0" } else { n })
}
/// `toChecks`, `runOrder`, and `checkStatus`, gitCafePullRequestJson.ts:649,670,680.
pub(crate) fn to_checks(data: &Value) -> MappingResult<Value> {
    let mut kept: Vec<(Value, Option<String>)> = Vec::new();
    let mut newest: HashMap<(Option<String>, Option<String>, String), usize> = HashMap::new();
    for check in page(data)? {
        let id = optional_string(check, "id")?;
        let provider = optional_string(check, "provider")?;
        let app = optional_string(check, "githubApp")?;
        let name = nonempty(check, "name")?;
        let status = check_status(check)?;
        let description = nullable_string(check, "summary")?;
        let url = nullable_string(check, "detailsUrl")?;
        let mapped = json!({"name":name,"status":status,"description":description,"url":url});
        if let Some(n) = order(id) {
            let key = (
                provider.map(str::to_owned),
                app.map(str::to_owned),
                name.to_owned(),
            );
            if let Some(&idx) = newest.get(&key) {
                let old = kept[idx].1.as_deref().ok_or(())?;
                if (n.len(), n) > (old.len(), old) {
                    kept[idx] = (mapped, Some(n.to_owned()));
                }
            } else {
                newest.insert(key, kept.len());
                kept.push((mapped, Some(n.to_owned())));
            }
        } else {
            kept.push((mapped, None));
        }
    }
    kept.sort_by_key(|(v, _)| {
        !matches!(
            v.get("status").and_then(Value::as_str),
            Some("failure" | "cancelled")
        )
    });
    Ok(json!(kept.into_iter().map(|x| x.0).collect::<Vec<_>>()))
}
/// `checksStateOf`, gitCafePullRequestJson.ts:709.
pub(crate) fn checks_state_of(checks: &Value) -> MappingResult<Value> {
    let mut pending = false;
    let mut success = false;
    let mut failing = false;
    for check in checks.as_array().ok_or(())? {
        match string(check, "status")? {
            "failure" | "cancelled" => failing = true,
            "pending" | "action-required" => pending = true,
            "success" => success = true,
            "neutral" | "skipped" => {}
            _ => return Err(()),
        }
    }
    Ok(json!(if failing {
        Some("failing")
    } else if pending {
        Some("pending")
    } else if success {
        Some("passing")
    } else {
        None
    }))
}

fn comment_capabilities(v: &Value) -> MappingResult<()> {
    for key in ["edit", "hide", "unhide", "delete", "resolve", "unresolve"] {
        boolean(v, key)?;
    }
    Ok(())
}
fn remark(
    c: &Value,
    host: &str,
    reactions: Option<&HashMap<String, Vec<Value>>>,
) -> MappingResult<Value> {
    let id = nonempty(c, "id")?;
    nonempty(c, "threadId")?;
    if let Some(version) = c.get("version") {
        version
            .as_u64()
            .filter(|n| *n <= 9_007_199_254_740_991)
            .ok_or(())?;
    }
    let mut out = json!({"id":id,"author":to_actor(field(c,"author")?,host)?,"body":nullable_string(c,"body")?.unwrap_or(""),"createdAt":date(c,"createdAt")?,"url":null});
    nullable_string(c, "path")?;
    let line = field(c, "line")?;
    if !line.is_null() {
        line.as_i64().ok_or(())?;
    }
    let side = nullable_string(c, "side")?;
    if side.is_some_and(|s| !["left", "right"].contains(&s)) {
        return Err(());
    }
    nullable_string(c, "commitOid")?;
    nullable_date(c, "resolvedAt")?;
    if let Some(cap) = c.get("capabilities") {
        comment_capabilities(cap)?;
        out["canEdit"] = json!(boolean(cap, "edit")?);
    }
    if let Some(reactions) = reactions {
        out["reactions"] = json!(reactions.get(id).cloned().unwrap_or_default());
    }
    Ok(out)
}
/// `toActivity`, gitCafePullRequestJson.ts:470. `reactions` and `head_oid` represent optional inputs.
pub(crate) fn to_activity(
    comments: &Value,
    reviews: &Value,
    commits: &Value,
    reactions: Option<&Value>,
    head_oid: Option<&str>,
    host: &str,
) -> MappingResult<Value> {
    let comment_items = page(comments)?;
    let review_items = page(reviews)?;
    let reaction_data = reactions.map(|r| to_reactions(r, host)).transpose()?;
    let by_comment = reaction_data.as_ref().map(|x| &x.1);
    let mut ordered = Vec::new();
    for c in comment_items {
        let mapped = remark(c, host, by_comment)?;
        ordered.push((c, mapped));
    }
    ordered.sort_by(|a, b| a.1["createdAt"].as_str().cmp(&b.1["createdAt"].as_str()));
    let mut groups: Vec<(&str, Vec<&Value>)> = Vec::new();
    let mut group_index = HashMap::new();
    for (c, _) in &ordered {
        let path = nullable_string(c, "path")?;
        let line = field(c, "line")?.as_i64();
        let side = nullable_string(c, "side")?;
        if path.is_none_or(str::is_empty) || line.is_none_or(|n| n < 1) || side.is_none() {
            continue;
        }
        let id = nonempty(c, "threadId")?;
        let idx = *group_index.entry(id).or_insert_with(|| {
            groups.push((id, Vec::new()));
            groups.len() - 1
        });
        groups[idx].1.push(c);
    }
    let mut threads = Vec::new();
    for (id, group) in groups {
        let first = group.first().ok_or(())?;
        let latest = group.last().ok_or(())?;
        let root = group
            .iter()
            .find(|c| c.get("id").and_then(Value::as_str) == Some(id))
            .copied();
        let resolved = match root {
            Some(c) => nullable_string(c, "resolvedAt")?.is_some(),
            None => false,
        };
        let outdated = head_oid.is_some()
            && nullable_string(latest, "commitOid")?.is_some_and(|oid| Some(oid) != head_oid);
        let mut thread = json!({"id":id,"path":field(first,"path")?,"line":field(first,"line")?,"side":field(first,"side")?,"isResolved":resolved,"isOutdated":outdated,"comments":group.iter().map(|c|remark(c,host,by_comment)).collect::<MappingResult<Vec<_>>>()?});
        if let Some(cap) = root.and_then(|r| r.get("capabilities")) {
            thread["canResolve"] = json!(boolean(
                cap,
                if resolved { "unresolve" } else { "resolve" }
            )?);
        }
        threads.push(thread);
    }
    let mut all = Vec::new();
    for (c, mut mapped) in ordered {
        mapped["kind"] = json!(if field(c, "path")?.is_null() {
            "issue-comment"
        } else {
            "review-comment"
        });
        mapped["path"] = field(c, "path")?.clone();
        mapped["reviewState"] = Value::Null;
        all.push(mapped);
    }
    for r in review_items {
        let verdict = match string(r, "verdict")? {
            "approve" => "approved",
            "request_changes" => "changes_requested",
            "comment" => "commented",
            _ => return Err(()),
        };
        nullable_date(r, "dismissedAt")?;
        all.push(json!({"id":nonempty(r,"id")?,"kind":"review","author":to_actor(field(r,"author")?,host)?,"body":nullable_string(r,"body")?.unwrap_or(""),"createdAt":date(r,"createdAt")?,"url":null,"path":null,"reviewState":if field(r,"dismissedAt")?.is_null(){verdict}else{"dismissed"}}));
    }
    all.sort_by(|a, b| a["createdAt"].as_str().cmp(&b["createdAt"].as_str()));
    boolean(commits, "truncated")?;
    nullable_string(commits, "next")?;
    string(commits, "headOid")?;
    let mut mapped_commits = Vec::new();
    for c in array(commits, "items")? {
        let time = field(c, "time")?
            .as_f64()
            .filter(|x| x.is_finite())
            .ok_or(())?;
        let millis = (time * 1000.0).trunc();
        if millis < i64::MIN as f64 || millis > i64::MAX as f64 {
            return Err(());
        }
        let date = chrono::DateTime::from_timestamp_millis(millis as i64).ok_or(())?;
        mapped_commits.push(json!({"oid":nonempty(c,"oid")?,"messageHeadline":string(c,"summary")?,"committedDate":date.to_rfc3339_opts(chrono::SecondsFormat::Millis,true)}));
    }
    let mut out = json!({"comments":all,"commentCount":comment_items.len()+review_items.len(),"commentsTruncated":!field(comments,"next")?.is_null() || !field(reviews,"next")?.is_null(),"reviewThreads":threads,"commits":mapped_commits});
    if let Some((pull, _)) = reaction_data {
        out["reactions"] = json!(pull);
    }
    Ok(out)
}

fn quote_path(path: &str) -> String {
    let mut out = String::new();
    let mut quoted = false;
    for c in path.chars() {
        let escape = match c {
            '"' => Some("\\\""),
            '\\' => Some("\\\\"),
            '\u{7}' => Some("\\a"),
            '\u{8}' => Some("\\b"),
            '\t' => Some("\\t"),
            '\n' => Some("\\n"),
            '\u{b}' => Some("\\v"),
            '\u{c}' => Some("\\f"),
            '\r' => Some("\\r"),
            _ => None,
        };
        if let Some(e) = escape {
            quoted = true;
            out.push_str(e);
        } else if (c as u32) < 32 || c == '\u{7f}' {
            quoted = true;
            out.push_str(&format!("\\{:03o}", c as u32));
        } else {
            out.push(c);
        }
    }
    if quoted { format!("\"{out}\"") } else { out }
}
fn nonnegative(v: &Value, k: &str) -> MappingResult<u64> {
    field(v, k)?
        .as_u64()
        .filter(|n| *n <= 9_007_199_254_740_991)
        .ok_or(())
}
fn optional_nonnegative(v: &Value, k: &str) -> MappingResult<u64> {
    if v.get(k).is_some() {
        nonnegative(v, k)
    } else {
        Ok(0)
    }
}
fn eof_marker(s: &str) -> bool {
    ["=", ">", "<"].contains(&s)
}
/// `toDiff` and `isEOFMarker`, gitCafePullRequestJson.ts:570,574.
pub(crate) fn to_diff(diff: &Value) -> MappingResult<Value> {
    let truncated = optional_bool(diff, "truncated")?.unwrap_or(false);
    let mut chunks = Vec::new();
    let mut omitted = Vec::new();
    for file in array(diff, "items")? {
        let path = nonempty(file, "path")?;
        let old = optional_string(file, "oldPath")?.unwrap_or(path);
        let status = match file.get("status") {
            None => None,
            Some(v) => Some(v.as_str().ok_or(())?),
        };
        if status.is_some_and(|s| {
            ![
                "added",
                "deleted",
                "modified",
                "typeChanged",
                "conflicted",
                "renamed",
                "copied",
            ]
            .contains(&s)
        }) {
            return Err(());
        }
        let additions = optional_nonnegative(file, "additions")?;
        let deletions = optional_nonnegative(file, "deletions")?;
        let binary = optional_bool(file, "binary")?.unwrap_or(false);
        let large = optional_bool(file, "tooLarge")?.unwrap_or(false);
        let omit = optional_bool(file, "hunksOmitted")?.unwrap_or(false);
        let submodule = optional_bool(file, "isSubmodule")?.unwrap_or(false);
        let old_oid = match file.get("oldOid") {
            None => None,
            Some(v) => Some(v.as_str().ok_or(())?),
        };
        let new_oid = match file.get("newOid") {
            None => None,
            Some(v) => Some(v.as_str().ok_or(())?),
        };
        let hunks = match file.get("hunks") {
            None => &[][..],
            Some(v) => v.as_array().ok_or(())?.as_slice(),
        };
        // Validate hunks even when binary or omitted: v1 decodes the entire payload before mapping.
        for h in hunks {
            for key in ["oldStart", "oldLines", "newStart", "newLines"] {
                nonnegative(h, key)?;
            }
            for l in array(h, "lines")? {
                string(l, "origin")?;
                string(l, "content")?;
            }
        }
        let a = quote_path(&format!("a/{old}"));
        let b = quote_path(&format!("b/{path}"));
        let before = if status == Some("added") {
            "/dev/null"
        } else {
            &a
        };
        let after = if status == Some("deleted") {
            "/dev/null"
        } else {
            &b
        };
        let mode = if submodule { "160000" } else { "100644" };
        let mut lines = vec![format!("diff --git {a} {b}")];
        if status == Some("added") {
            lines.push(format!("new file mode {mode}"));
        }
        if status == Some("deleted") {
            lines.push(format!("deleted file mode {mode}"));
        }
        if matches!(status, Some("renamed" | "copied")) {
            let action = if status == Some("renamed") {
                "rename"
            } else {
                "copy"
            };
            let changed =
                !hunks.is_empty() || additions > 0 || deletions > 0 || binary || large || omit;
            lines.push(format!(
                "similarity index {}%",
                if changed { 0 } else { 100 }
            ));
            lines.push(format!("{action} from {}", quote_path(old)));
            lines.push(format!("{action} to {}", quote_path(path)));
        }
        if binary {
            lines.push(format!("Binary files {before} and {after} differ"));
        } else if large || omit {
            omitted.push(json!({"path":path,"additions":additions,"deletions":deletions}));
        } else if submodule {
            let has_old = status != Some("added") && old_oid.is_some();
            let has_new = status != Some("deleted") && new_oid.is_some();
            lines.push(format!("--- {before}"));
            lines.push(format!("+++ {after}"));
            lines.push(format!(
                "@@ -{} +{} @@",
                if has_old { "1" } else { "0,0" },
                if has_new { "1" } else { "0,0" }
            ));
            if has_old {
                lines.push(format!("-Subproject commit {}", old_oid.ok_or(())?));
            }
            if has_new {
                lines.push(format!("+Subproject commit {}", new_oid.ok_or(())?));
            }
        } else {
            if !hunks.is_empty() {
                lines.push(format!("--- {before}"));
                lines.push(format!("+++ {after}"));
            }
            for h in hunks {
                lines.push(format!(
                    "@@ -{},{} +{},{} @@",
                    nonnegative(h, "oldStart")?,
                    nonnegative(h, "oldLines")?,
                    nonnegative(h, "newStart")?,
                    nonnegative(h, "newLines")?
                ));
                let entries = array(h, "lines")?;
                for (i, l) in entries.iter().enumerate() {
                    let origin = string(l, "origin")?;
                    let content = string(l, "content")?;
                    if eof_marker(origin) {
                        lines.push("\\ No newline at end of file".into());
                    } else {
                        lines.push(format!(
                            "{origin}{}",
                            content.strip_suffix('\n').unwrap_or(content)
                        ));
                        let next = entries
                            .get(i + 1)
                            .and_then(|v| v.get("origin"))
                            .and_then(Value::as_str)
                            .is_some_and(eof_marker);
                        if ["+", "-", " "].contains(&origin) && !content.ends_with('\n') && !next {
                            lines.push("\\ No newline at end of file".into());
                        }
                    }
                }
            }
        }
        chunks.push(lines.join("\n"));
    }
    let mut out = json!({"patch":if chunks.is_empty(){String::new()}else{format!("{}\n",chunks.join("\n"))},"truncated":truncated || !omitted.is_empty(),"nextCursor":null});
    if !omitted.is_empty() {
        out["omittedFileStats"] = json!(omitted);
    }
    Ok(out)
}
