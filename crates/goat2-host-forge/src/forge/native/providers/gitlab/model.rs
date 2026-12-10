//! v1 GitLab merge request shapes (`gitLabMergeRequestJson.ts`, `gitLabDetailFields.ts`,
//! `gitLabMergeRequestMergeability.ts`) and lenient decoders that follow Effect Schema's rules:
//! an optional field may be absent or `null`, a present field of the wrong type fails the decode,
//! and fields the schema does not name are ignored.

use serde_json::{Map, Value, json};

pub(crate) type Obj = Map<String, Value>;

/// A decode failure (v1 `GitLabMergeRequestReadError` / a Schema failure). Carries no text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Invalid;

pub(crate) type Decoded<T> = Result<T, Invalid>;

pub(crate) fn object(value: &Value) -> Decoded<&Obj> {
    value.as_object().ok_or(Invalid)
}

/// `Schema.String` (required).
pub(crate) fn string(obj: &Obj, key: &str) -> Decoded<String> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or(Invalid)
}

/// `Schema.optional(Schema.NullOr(Schema.String))` (also `Schema.optional(Schema.String)`).
pub(crate) fn opt_string(obj: &Obj, key: &str) -> Decoded<Option<String>> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(Invalid),
    }
}

/// `Schema.Int`: a finite integral number (JavaScript numbers, so `7.0` counts).
pub(crate) fn as_int(value: &Value) -> Decoded<i64> {
    if let Some(value) = value.as_i64() {
        return Ok(value);
    }
    match value.as_f64() {
        Some(float) if float.fract() == 0.0 && float.abs() <= 9_007_199_254_740_991.0 => {
            #[allow(clippy::cast_possible_truncation)]
            // -- integral and within 2^53, so the cast is exact
            Ok(float as i64)
        }
        _ => Err(Invalid),
    }
}

/// `Schema.Int` (required).
pub(crate) fn int(obj: &Obj, key: &str) -> Decoded<i64> {
    obj.get(key).ok_or(Invalid).and_then(as_int)
}

/// `Schema.optional(Schema.NullOr(Schema.Int))`.
pub(crate) fn opt_int(obj: &Obj, key: &str) -> Decoded<Option<i64>> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => as_int(value).map(Some),
    }
}

/// `Schema.optional(Schema.NullOr(Schema.Boolean))`.
pub(crate) fn opt_bool(obj: &Obj, key: &str) -> Decoded<Option<bool>> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(Invalid),
    }
}

/// `Schema.optional(Schema.NullOr(Schema.Array(item)))`: absent or null is an empty list, and one
/// invalid item fails the whole decode.
pub(crate) fn opt_array<T>(
    obj: &Obj,
    key: &str,
    item: impl Fn(&Value) -> Decoded<T>,
) -> Decoded<Vec<T>> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items.iter().map(item).collect(),
        Some(_) => Err(Invalid),
    }
}

/// `Schema.optional(Schema.NullOr(Struct))`.
pub(crate) fn opt_object<'a>(obj: &'a Obj, key: &str) -> Decoded<Option<&'a Obj>> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(inner)) => Ok(Some(inner)),
        Some(_) => Err(Invalid),
    }
}

/// v1 `trimmed`: the trimmed text, or `None` when empty.
pub(crate) fn trimmed(value: Option<&str>) -> Option<String> {
    let text = value.unwrap_or("").trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// `PullRequestActor`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Actor {
    pub login: String,
    pub name: Option<String>,
    pub avatar_url: Option<String>,
    pub is_bot: bool,
}

impl Actor {
    /// `{login, name, avatarUrl, isBot?}`, `isBot` only when true (v1 `toActor`).
    pub fn to_json(&self) -> Value {
        let mut value =
            json!({"login": self.login, "name": self.name, "avatarUrl": self.avatar_url});
        if self.is_bot {
            value["isBot"] = json!(true);
        }
        value
    }
}

/// v1 `RawUserSchema`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RawUser {
    pub id: Option<i64>,
    pub username: String,
    pub name: Option<String>,
    pub avatar_url: Option<String>,
    pub bot: Option<bool>,
}

pub(crate) fn decode_user(value: &Value) -> Decoded<RawUser> {
    let obj = object(value)?;
    Ok(RawUser {
        // `Schema.optional(Schema.Int)`: null is not allowed here.
        id: match obj.get("id") {
            None => None,
            Some(value) => Some(as_int(value)?),
        },
        username: string(obj, "username")?,
        name: opt_string(obj, "name")?,
        avatar_url: opt_string(obj, "avatar_url")?,
        bot: opt_bool(obj, "bot")?,
    })
}

/// v1 `toActor`.
pub(crate) fn to_actor(raw: Option<&RawUser>) -> Option<Actor> {
    let raw = raw?;
    Some(Actor {
        login: trimmed(Some(&raw.username))?,
        name: trimmed(raw.name.as_deref()),
        avatar_url: trimmed(raw.avatar_url.as_deref()),
        is_bot: raw.bot == Some(true),
    })
}

/// `PullRequestLabel`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Label {
    pub name: String,
    pub color: Option<String>,
}

/// v1 `toLabels`.
pub(crate) fn to_labels(raw: &[String]) -> Vec<Label> {
    raw.iter()
        .filter_map(|label| trimmed(Some(label)).map(|name| Label { name, color: None }))
        .collect()
}

/// `PullRequestCheck`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Check {
    pub name: String,
    /// `PullRequestCheckStatus`: success, failure, cancelled, skipped, neutral, pending.
    pub status: String,
    pub description: Option<String>,
    pub url: Option<String>,
    pub required: Option<bool>,
    pub placeholder: Option<bool>,
}

/// v1 `toPipelineStatus`.
pub(crate) fn to_pipeline_status(value: Option<&str>) -> &'static str {
    match value.map(|v| v.trim().to_lowercase()).as_deref() {
        Some("success") => "success",
        Some("failed") => "failure",
        Some("canceled" | "canceling") => "cancelled",
        Some("skipped") => "skipped",
        Some("manual") => "neutral",
        _ => "pending",
    }
}

/// `GitLabDiffRefs`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DiffRefs {
    pub base_sha: String,
    pub head_sha: String,
    pub start_sha: String,
}

/// v1 `RawDiffRefs` (all three keys required strings).
pub(crate) fn decode_diff_refs_struct(obj: &Obj) -> Decoded<DiffRefs> {
    Ok(DiffRefs {
        base_sha: string(obj, "base_sha")?,
        head_sha: string(obj, "head_sha")?,
        start_sha: string(obj, "start_sha")?,
    })
}

/// v1 `decodeDiffRefsJson`: the `diff_refs` of a merge request, `None` when GitLab sent none.
pub(crate) fn decode_diff_refs(value: &Value) -> Decoded<Option<DiffRefs>> {
    let obj = object(value)?;
    opt_object(obj, "diff_refs")?
        .map(decode_diff_refs_struct)
        .transpose()
}

/// v1 `decodeCommitDiffRefsJson` (RawCommitSchema): `parent_ids[0]` against the commit.
pub(crate) fn decode_commit_diff_refs(value: &Value) -> Decoded<Option<DiffRefs>> {
    let obj = object(value)?;
    let id = string(obj, "id")?;
    // TrimmedNonEmptyString: the id must already be trimmed and non-empty.
    if id.is_empty() || id.trim() != id {
        return Err(Invalid);
    }
    let parents: Vec<String> = match obj.get("parent_ids") {
        None => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| item.as_str().map(str::to_owned).ok_or(Invalid))
            .collect::<Decoded<_>>()?,
        Some(_) => Err(Invalid)?,
    };
    // The rest of RawCommitSchema must still be well-typed.
    for key in [
        "title",
        "committed_date",
        "created_at",
        "author_name",
        "author_email",
    ] {
        opt_string(obj, key)?;
    }
    if let Some(stats) = opt_object(obj, "stats")? {
        for key in ["additions", "deletions"] {
            if let Some(value) = stats.get(key) {
                as_int(value)?;
            }
        }
    }
    let base = trimmed(parents.first().map(String::as_str));
    let head = trimmed(Some(&id));
    Ok(match (base, head) {
        (Some(base_sha), Some(head_sha)) => Some(DiffRefs {
            start_sha: base_sha.clone(),
            base_sha,
            head_sha,
        }),
        _ => None,
    })
}

/// The head pipeline a detail read follows (`headPipeline`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HeadPipeline {
    pub id: i64,
    pub project_id: i64,
}

/// v1 `GitLabMergeRequestDetail` (list item + maintainer edits + reviewer details + detail fields).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MergeRequest {
    pub number: i64,
    pub title: String,
    pub url: String,
    pub author: Option<Actor>,
    pub head_branch: String,
    pub base_branch: String,
    /// `open`, `closed` or `merged`.
    pub state: &'static str,
    pub is_draft: bool,
    /// `mergeable`, `conflicting` or `unknown`.
    pub mergeability: &'static str,
    pub rebase_required: Option<bool>,
    pub additions: u64,
    pub deletions: u64,
    pub created_at: String,
    pub updated_at: String,
    pub review_request_logins: Vec<String>,
    pub labels: Vec<Label>,
    /// Present only for a fork (source and target projects differ).
    pub maintainer_can_modify: Option<bool>,
    /// Set by the detail read (GraphQL), never by the REST decode.
    pub viewer_can_edit_maintainer_edits: Option<bool>,
    pub reviewer_users: Vec<(Actor, i64)>,
    pub reviewer_ids: Vec<i64>,
    pub body: String,
    pub changed_files: u64,
    pub merged_at: Option<String>,
    pub closed_at: Option<String>,
    pub reviewers: Vec<Actor>,
    pub checks: Vec<Check>,
    pub viewer_can_merge: bool,
    /// Set by the detail read (GraphQL), never by the REST decode.
    pub viewer_can_edit_labels: Option<bool>,
    pub auto_merge_enabled: Option<bool>,
    pub auto_merge_method: Option<&'static str>,
    pub diverged_commits: Option<i64>,
    pub head_sha: Option<String>,
    pub diff_refs: Option<DiffRefs>,
    pub head_pipeline: Option<HeadPipeline>,
}

/// v1 `toMergeability`.
fn to_mergeability(has_conflicts: Option<bool>, merge_status: Option<&str>) -> &'static str {
    if has_conflicts == Some(true) {
        return "conflicting";
    }
    match merge_status.map(|s| s.trim().to_lowercase()).as_deref() {
        Some("can_be_merged") => "mergeable",
        Some("cannot_be_merged") => "conflicting",
        _ => "unknown",
    }
}

/// v1 `rebaseRequiredFromStatus`.
fn rebase_required(status: Option<&str>) -> Option<bool> {
    match status.map(|s| s.trim().to_lowercase()).as_deref() {
        Some("need_rebase") => Some(true),
        Some("mergeable") => Some(false),
        _ => None,
    }
}

/// v1 `toState`.
fn to_state(state: Option<&str>, merged_at: Option<&str>) -> &'static str {
    if trimmed(merged_at).is_some() {
        return "merged";
    }
    match state.map(|s| s.trim().to_lowercase()).as_deref() {
        Some("merged") => "merged",
        Some("closed") => "closed",
        _ => "open",
    }
}

/// v1 `toChangedFiles`: `Number.parseInt` of `changes_count` ("1000+" counts as 1000).
fn to_changed_files(value: Option<&str>) -> u64 {
    let text = value.unwrap_or("").trim();
    let digits: String = text
        .strip_prefix('+')
        .unwrap_or(text)
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    if text.starts_with('-') {
        return 0;
    }
    digits.parse::<u64>().ok().filter(|n| *n > 0).unwrap_or(0)
}

/// v1 `decodeMergeRequestDetailJson` (`RawMergeRequestSchema` then `toDetail`).
pub(crate) fn decode_merge_request(value: &Value) -> Decoded<MergeRequest> {
    let raw = object(value)?;
    let source_project_id = opt_int(raw, "source_project_id")?;
    let target_project_id = opt_int(raw, "target_project_id")?;
    let allow_collaboration = opt_bool(raw, "allow_collaboration")?;
    let number = int(raw, "iid")?;
    let title = string(raw, "title")?;
    let url = string(raw, "web_url")?;
    let description = opt_string(raw, "description")?;
    let author = match raw.get("author") {
        None | Some(Value::Null) => None,
        Some(value) => Some(decode_user(value)?),
    };
    let head_branch = string(raw, "source_branch")?;
    let base_branch = string(raw, "target_branch")?;
    let sha = opt_string(raw, "sha")?;
    let state = opt_string(raw, "state")?;
    let draft = match raw.get("draft") {
        None => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(Invalid),
    };
    let work_in_progress = match raw.get("work_in_progress") {
        None => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(Invalid),
    };
    let detailed_merge_status = opt_string(raw, "detailed_merge_status")?;
    let merge_status = opt_string(raw, "merge_status")?;
    let has_conflicts = opt_bool(raw, "has_conflicts")?;
    let created_at = string(raw, "created_at")?;
    let updated_at = string(raw, "updated_at")?;
    let merged_at = opt_string(raw, "merged_at")?;
    let closed_at = opt_string(raw, "closed_at")?;
    let reviewers = opt_array(raw, "reviewers", decode_user)?;
    let labels = opt_array(raw, "labels", |v| {
        v.as_str().map(str::to_owned).ok_or(Invalid)
    })?;
    let changes_count = opt_string(raw, "changes_count")?;
    let head_pipeline = match opt_object(raw, "head_pipeline")? {
        None => None,
        Some(pipeline) => Some((
            opt_int(pipeline, "id")?,
            opt_int(pipeline, "project_id")?,
            opt_string(pipeline, "status")?,
            opt_string(pipeline, "web_url")?,
            opt_string(pipeline, "source")?,
        )),
    };
    let can_merge = match opt_object(raw, "user")? {
        None => None,
        Some(user) => match user.get("can_merge") {
            None => None,
            Some(Value::Bool(b)) => Some(*b),
            Some(_) => return Err(Invalid),
        },
    };
    let merge_when_pipeline_succeeds = opt_bool(raw, "merge_when_pipeline_succeeds")?;
    let auto_merge_enabled = opt_bool(raw, "auto_merge_enabled")?;
    let squash_on_merge = opt_bool(raw, "squash_on_merge")?;
    opt_bool(raw, "squash")?;
    let diverged = opt_int(raw, "diverged_commits_count")?;
    let diff_refs = match opt_object(raw, "diff_refs")? {
        None => None,
        Some(refs) => {
            // RawMergeRequestDiffRefs: three required keys, each a string or null.
            let field = |key: &str| -> Decoded<Option<String>> {
                match refs.get(key) {
                    Some(Value::Null) => Ok(None),
                    Some(Value::String(s)) => Ok(Some(s.clone())),
                    _ => Err(Invalid),
                }
            };
            match (field("base_sha")?, field("head_sha")?, field("start_sha")?) {
                (Some(base_sha), Some(head_sha), Some(start_sha)) => Some(DiffRefs {
                    base_sha,
                    head_sha,
                    start_sha,
                }),
                _ => None,
            }
        }
    };

    let auto_merge = if merge_when_pipeline_succeeds.is_none() && auto_merge_enabled.is_none() {
        None
    } else {
        Some(merge_when_pipeline_succeeds == Some(true) || auto_merge_enabled == Some(true))
    };
    let checks = head_pipeline
        .as_ref()
        .map(|(_, _, status, web_url, source)| Check {
            name: "Pipeline".to_owned(),
            status: to_pipeline_status(status.as_deref()).to_owned(),
            description: trimmed(source.as_deref()),
            url: trimmed(web_url.as_deref()),
            required: None,
            placeholder: None,
        })
        .into_iter()
        .collect();
    Ok(MergeRequest {
        number,
        title,
        url,
        author: to_actor(author.as_ref()),
        head_branch,
        base_branch,
        state: to_state(state.as_deref(), merged_at.as_deref()),
        is_draft: draft.or(work_in_progress).unwrap_or(false),
        mergeability: to_mergeability(has_conflicts, merge_status.as_deref()),
        rebase_required: rebase_required(detailed_merge_status.as_deref()),
        additions: 0,
        deletions: 0,
        created_at,
        updated_at,
        review_request_logins: reviewers
            .iter()
            .filter_map(|r| trimmed(Some(&r.username)))
            .collect(),
        labels: to_labels(&labels),
        maintainer_can_modify: match (source_project_id, target_project_id) {
            (Some(source), Some(target)) if source != target => {
                Some(allow_collaboration == Some(true))
            }
            _ => None,
        },
        viewer_can_edit_maintainer_edits: None,
        reviewer_ids: reviewers.iter().filter_map(|r| r.id).collect(),
        reviewer_users: reviewers
            .iter()
            .filter_map(|r| Some((to_actor(Some(r))?, r.id?)))
            .collect(),
        body: description.unwrap_or_default(),
        changed_files: to_changed_files(changes_count.as_deref()),
        merged_at: trimmed(merged_at.as_deref()),
        closed_at: trimmed(closed_at.as_deref()),
        reviewers: reviewers.iter().filter_map(|r| to_actor(Some(r))).collect(),
        checks,
        viewer_can_merge: can_merge != Some(false),
        viewer_can_edit_labels: None,
        auto_merge_enabled: auto_merge,
        auto_merge_method: (auto_merge == Some(true) && squash_on_merge == Some(true))
            .then_some("squash"),
        diverged_commits: diverged,
        head_sha: trimmed(sha.as_deref()),
        diff_refs,
        head_pipeline: head_pipeline.and_then(|(id, project_id, ..)| {
            Some(HeadPipeline {
                id: id?,
                project_id: project_id?,
            })
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal() -> Value {
        json!({"iid": 7, "title": "T", "web_url": "https://g.test/a/b/-/merge_requests/7",
            "source_branch": "f", "target_branch": "main",
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-02T00:00:00Z"})
    }

    #[test]
    fn a_minimal_merge_request_decodes_with_v1_defaults() {
        let mr = decode_merge_request(&minimal()).unwrap();
        assert_eq!(mr.state, "open");
        assert_eq!(mr.mergeability, "unknown");
        assert!(mr.viewer_can_merge);
        assert!(!mr.is_draft);
        assert_eq!(mr.body, "");
        assert!(mr.checks.is_empty());
        assert_eq!(mr.auto_merge_enabled, None);
    }

    #[test]
    fn wrong_types_fail_and_unknown_fields_are_ignored() {
        let mut value = minimal();
        value["extra"] = json!({"anything": 1});
        assert!(decode_merge_request(&value).is_ok());
        value["draft"] = Value::Null;
        assert_eq!(decode_merge_request(&value), Err(Invalid));
        let mut value = minimal();
        value["reviewers"] = json!([{"username": "a"}, {"username": 3}]);
        assert_eq!(decode_merge_request(&value), Err(Invalid));
        let mut value = minimal();
        value["iid"] = json!(7.5);
        assert_eq!(decode_merge_request(&value), Err(Invalid));
    }

    #[test]
    fn detail_fields_follow_v1() {
        let mut value = minimal();
        value["merged_at"] = json!(" 2026-01-03T00:00:00Z ");
        value["has_conflicts"] = json!(true);
        value["detailed_merge_status"] = json!("need_rebase");
        value["changes_count"] = json!("1000+");
        value["source_project_id"] = json!(2);
        value["target_project_id"] = json!(1);
        value["merge_when_pipeline_succeeds"] = json!(false);
        value["auto_merge_enabled"] = json!(true);
        value["squash_on_merge"] = json!(true);
        value["user"] = json!({"can_merge": false});
        value["head_pipeline"] = json!({"id": 11, "project_id": 5, "status": "failed", "web_url": " https://p ", "source": ""});
        value["diff_refs"] = json!({"base_sha": "a", "head_sha": "b", "start_sha": null});
        value["reviewers"] = json!([{"id": 4, "username": " r ", "bot": true}, {"username": "x"}]);
        let mr = decode_merge_request(&value).unwrap();
        assert_eq!(mr.state, "merged");
        assert_eq!(mr.mergeability, "conflicting");
        assert_eq!(mr.rebase_required, Some(true));
        assert_eq!(mr.changed_files, 1000);
        assert_eq!(mr.maintainer_can_modify, Some(false));
        assert_eq!(mr.auto_merge_enabled, Some(true));
        assert_eq!(mr.auto_merge_method, Some("squash"));
        assert!(!mr.viewer_can_merge);
        assert_eq!(
            mr.head_pipeline,
            Some(HeadPipeline {
                id: 11,
                project_id: 5
            })
        );
        assert_eq!(mr.checks[0].status, "failure");
        assert_eq!(mr.checks[0].description, None);
        assert_eq!(mr.checks[0].url.as_deref(), Some("https://p"));
        assert_eq!(mr.diff_refs, None);
        assert_eq!(mr.reviewer_ids, vec![4]);
        assert_eq!(mr.reviewer_users.len(), 1);
        assert_eq!(
            mr.reviewers[1].to_json(),
            json!({"login": "x", "name": null, "avatarUrl": null})
        );
        assert_eq!(mr.reviewers[0].to_json()["isBot"], json!(true));
    }

    #[test]
    fn commit_refs_use_the_first_parent() {
        let refs =
            decode_commit_diff_refs(&json!({"id": "abc", "parent_ids": ["p1", "p2"]})).unwrap();
        assert_eq!(refs.unwrap().start_sha, "p1");
        assert_eq!(
            decode_commit_diff_refs(&json!({"id": "abc", "parent_ids": []})),
            Ok(None)
        );
        assert_eq!(
            decode_commit_diff_refs(&json!({"id": " abc"})),
            Err(Invalid)
        );
    }
}
