//! The v1 Azure DevOps decoders (`packages/v1/source-control-azure-devops/src/server/azureDevOpsPullRequestJson.ts`,
//! `azureDevOpsPullRequests.ts` `azureDevOpsPullRequestWebUrl`). Tolerant list decoders skip a row that fails
//! its schema; the policy decoder fails the whole page, as v1 does.

use serde_json::{Value, json};

use super::super::v1_wire::schema::{
    Checked, Invalid, Obj, nested, object, opt_bool, opt_int, opt_number, opt_obj, opt_str,
    req_int, req_obj, req_str, req_trimmed, trimmed,
};
use super::super::v1_wire::{Actor, Check, Label, js_trim};
use super::repo_ref::encode_segment;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Location {
    pub project: String,
    pub repository: String,
}

/// v1 `AzureDevOpsPullRequest`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PullRequest {
    pub number: i64,
    pub title: String,
    pub url: String,
    pub author: Option<Actor>,
    pub head_branch: String,
    pub base_branch: String,
    pub state: &'static str,
    pub is_draft: bool,
    pub mergeability: &'static str,
    pub created_at: String,
    pub updated_at: String,
    pub closed_at: Option<String>,
    pub body: String,
    pub reviewers: Vec<Actor>,
    pub labels: Vec<Label>,
    pub location: Option<Location>,
    pub auto_merge_enabled: bool,
    pub auto_merge_method: Option<&'static str>,
}

/// v1 `AzureDevOpsIteration`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Iteration {
    pub id: i64,
    pub head_commit: String,
    pub merge_base_commit: String,
}

/// v1 `AzureDevOpsChangeEntry`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Change {
    pub path: String,
    pub old_path: String,
    /// `new`, `deleted`, `change`, `rename-pure` or `rename-changed`.
    pub kind: &'static str,
    pub object_id: Option<String>,
    pub original_object_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ChangePage {
    pub changes: Vec<Change>,
    pub next_skip: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ItemContent {
    pub contents: String,
    pub is_binary: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ListBatch {
    pub items: Vec<PullRequest>,
    pub raw_indexes: Vec<usize>,
    pub raw_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PolicyPage {
    pub checks: Vec<Check>,
    pub raw_count: usize,
}

/// `RawIdentitySchema` → v1 `toActor`.
fn identity(map: &Obj) -> Checked<Option<Actor>> {
    let display = opt_str(map, "displayName")?;
    let unique = opt_str(map, "uniqueName")?;
    let image = opt_str(map, "imageUrl")?;
    let Some(login) = trimmed(unique).or_else(|| trimmed(display)) else {
        return Ok(None);
    };
    Ok(Some(Actor {
        login,
        name: trimmed(display),
        avatar_url: trimmed(image),
        is_bot: None,
    }))
}

fn opt_identity(map: &Obj, key: &str) -> Checked<Option<Option<Actor>>> {
    opt_obj(map, key)?.map(identity).transpose()
}

fn label_names(rows: &[&Obj]) -> Checked<Vec<Label>> {
    let mut labels = Vec::new();
    for row in rows {
        if let Some(name) = trimmed(opt_str(row, "name")?) {
            labels.push(Label { name, color: None });
        }
    }
    Ok(labels)
}

fn normalize_ref(name: &str) -> String {
    let name = js_trim(name);
    name.strip_prefix("refs/heads/").unwrap_or(name).to_owned()
}

/// `azureDevOpsOrganizationBaseFromRestApiUrl`.
fn organization_base(rest_api_url: Option<&str>) -> Option<String> {
    let raw = trimmed(rest_api_url)?;
    let url = url::Url::parse(&raw).ok()?;
    let host = url.host_str()?.to_ascii_lowercase();
    let segments: Vec<&str> = url.path().split('/').filter(|s| !s.is_empty()).collect();
    if !segments.iter().any(|s| s.eq_ignore_ascii_case("_apis")) {
        return None;
    }
    let origin = url.origin().ascii_serialization();
    if host == "dev.azure.com" {
        return segments.first().map(|org| format!("{origin}/{org}"));
    }
    host.ends_with(".visualstudio.com").then_some(origin)
}

/// `azureDevOpsPullRequestWebUrl`.
fn web_url(
    number: i64,
    web_link: Option<&str>,
    repository_web_url: Option<&str>,
    rest_api_url: Option<&str>,
    project: Option<&str>,
    repository: Option<&str>,
) -> String {
    if let Some(link) = trimmed(web_link) {
        return link;
    }
    if let Some(base) = trimmed(repository_web_url) {
        return format!("{}/pullrequest/{number}", base.trim_end_matches('/'));
    }
    if let (Some(base), Some(project), Some(repository)) = (
        organization_base(rest_api_url),
        trimmed(project),
        trimmed(repository),
    ) {
        return format!(
            "{base}/{}/_git/{}/pullrequest/{number}",
            encode_segment(&project),
            encode_segment(&repository)
        );
    }
    trimmed(rest_api_url).unwrap_or_default()
}

fn lower_trimmed(value: Option<&str>) -> String {
    value.map(|v| js_trim(v).to_lowercase()).unwrap_or_default()
}

/// `RawPullRequestSchema` → v1 `toPullRequest`. `Ok(None)`: Azure answered too little.
pub(super) fn pull_request(value: &Value) -> Checked<Option<PullRequest>> {
    let raw = object(value)?;
    let number = req_int(raw, "pullRequestId")?;
    let title = req_str(raw, "title")?.to_owned();
    let description = opt_str(raw, "description")?;
    let status = opt_str(raw, "status")?;
    let is_draft = opt_bool(raw, "isDraft")?;
    let auto_complete = opt_identity(raw, "autoCompleteSetBy")?;
    let completion = opt_obj(raw, "completionOptions")?;
    let (strategy, squash) = match completion {
        Some(options) => (
            opt_str(options, "mergeStrategy")?,
            opt_bool(options, "squashMerge")?,
        ),
        None => (None, None),
    };
    let merge_status = opt_str(raw, "mergeStatus")?;
    let author = opt_identity(raw, "createdBy")?.flatten();
    let reviewers = match raw.get("reviewers") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(rows)) => {
            let mut actors = Vec::new();
            for row in rows {
                if let Some(actor) = identity(object(row)?)? {
                    actors.push(actor);
                }
            }
            actors
        }
        Some(_) => return Err(Invalid),
    };
    let labels = match raw.get("labels") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(rows)) => {
            let rows = rows.iter().map(object).collect::<Checked<Vec<_>>>()?;
            label_names(&rows)?
        }
        Some(_) => return Err(Invalid),
    };
    let source = req_trimmed(raw, "sourceRefName")?;
    let target = req_trimmed(raw, "targetRefName")?;
    let created = req_trimmed(raw, "creationDate")?.to_owned();
    let closed = opt_str(raw, "closedDate")?;
    let rest_url = opt_str(raw, "url")?;
    let repository = opt_obj(raw, "repository")?;
    let (repository_name, repository_web, project_name) = match repository {
        Some(repository) => (
            opt_str(repository, "name")?,
            opt_str(repository, "webUrl")?,
            match opt_obj(repository, "project")? {
                Some(project) => opt_str(project, "name")?,
                None => None,
            },
        ),
        None => (None, None, None),
    };
    let web_link = match nested(raw, &["_links"])?
        .map(|links| opt_obj(links, "web"))
        .transpose()?
        .flatten()
    {
        // `href: Schema.optional(Schema.String)`: present means a string.
        Some(web) => match web.get("href") {
            None => None,
            Some(Value::String(href)) => Some(href.as_str()),
            Some(_) => return Err(Invalid),
        },
        None => None,
    };
    let url = trimmed(Some(&web_url(
        number,
        web_link,
        repository_web,
        rest_url,
        project_name,
        repository_name,
    )));
    let head = trimmed(Some(&normalize_ref(source)));
    let base = trimmed(Some(&normalize_ref(target)));
    let (Some(url), Some(head_branch), Some(base_branch)) = (url, head, base) else {
        return Ok(None);
    };
    let closed_at = trimmed(closed);
    let state = match lower_trimmed(status).as_str() {
        "completed" => "merged",
        "abandoned" => "closed",
        _ => "open",
    };
    let mergeability = match lower_trimmed(merge_status).as_str() {
        "succeeded" => "mergeable",
        "conflicts" | "failure" | "rejectedbypolicy" => "conflicting",
        _ => "unknown",
    };
    let auto_merge_method = if auto_complete.is_none() {
        None
    } else {
        match lower_trimmed(strategy).as_str() {
            "squash" => Some("squash"),
            "rebase" | "rebasemerge" => Some("rebase"),
            "nofastforward" => Some("merge"),
            _ => (squash == Some(true)).then_some("squash"),
        }
    };
    let location = match (trimmed(project_name), trimmed(repository_name)) {
        (Some(project), Some(repository)) => Some(Location {
            project,
            repository,
        }),
        _ => None,
    };
    Ok(Some(PullRequest {
        number,
        title,
        url,
        author,
        head_branch,
        base_branch,
        state,
        is_draft: is_draft.unwrap_or(false),
        mergeability,
        updated_at: closed_at.clone().unwrap_or_else(|| created.clone()),
        created_at: created,
        closed_at,
        body: description.unwrap_or("").to_owned(),
        reviewers,
        labels,
        location,
        auto_merge_enabled: auto_complete.is_some(),
        auto_merge_method,
    }))
}

/// `decodePullRequestListJson` over the rows of a list page.
pub(super) fn pull_request_list(rows: &[Value]) -> ListBatch {
    let mut items = Vec::new();
    let mut raw_indexes = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        if let Ok(Some(pull_request)) = pull_request(row) {
            items.push(pull_request);
            raw_indexes.push(index);
        }
    }
    ListBatch {
        items,
        raw_indexes,
        raw_count: rows.len(),
    }
}

/// v1 `toRepositoryPath`: leading slashes off, whitespace kept.
fn repository_path(value: Option<&str>) -> Option<String> {
    let path = value?.trim_start_matches('/');
    (!path.is_empty()).then(|| path.to_owned())
}

/// `decodeThreadsJson`: the visible comments of every thread, oldest first.
pub(super) fn threads(page: &Value) -> Checked<Vec<Value>> {
    let rows = object(page)?
        .get("value")
        .and_then(Value::as_array)
        .ok_or(Invalid)?;
    let mut comments: Vec<(String, Value)> = Vec::new();
    for row in rows {
        let Ok(Some(thread)) = thread_comments(row) else {
            continue;
        };
        comments.extend(thread);
    }
    comments.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(comments.into_iter().map(|(_, comment)| comment).collect())
}

fn thread_comments(row: &Value) -> Checked<Option<Vec<(String, Value)>>> {
    let thread = object(row)?;
    let id = req_int(thread, "id")?;
    let deleted = opt_bool(thread, "isDeleted")?;
    let file_path = match opt_obj(thread, "threadContext")? {
        Some(context) => opt_str(context, "filePath")?,
        None => None,
    };
    let rows = match thread.get("comments") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(rows)) => rows.iter().map(object).collect::<Checked<Vec<_>>>()?,
        Some(_) => return Err(Invalid),
    };
    struct Raw<'a> {
        id: Option<i64>,
        content: Option<&'a str>,
        author: Option<Option<Actor>>,
        published: Option<&'a str>,
        deleted: Option<bool>,
        kind: Option<&'a str>,
    }
    let mut raw = Vec::new();
    for comment in rows {
        raw.push(Raw {
            id: opt_int(comment, "id")?,
            content: opt_str(comment, "content")?,
            author: opt_identity(comment, "author")?,
            published: opt_str(comment, "publishedDate")?,
            deleted: opt_bool(comment, "isDeleted")?,
            kind: opt_str(comment, "commentType")?,
        });
    }
    if deleted == Some(true) {
        return Ok(None);
    }
    let path = repository_path(file_path);
    let mut comments = Vec::new();
    for comment in raw {
        let published = trimmed(comment.published);
        let content = comment.content.unwrap_or("");
        let Some(created_at) = published else {
            continue;
        };
        if comment.deleted == Some(true)
            || lower_trimmed(comment.kind) == "system"
            || js_trim(content).is_empty()
        {
            continue;
        }
        comments.push((
            created_at.clone(),
            json!({
                "id": format!("{id}:{}", comment.id.unwrap_or(0)),
                "kind": if path.is_none() { "issue-comment" } else { "review-comment" },
                "author": comment.author.flatten().map(|actor| actor.to_wire()),
                "body": content,
                "createdAt": created_at,
                "url": null,
                "path": path,
                "reviewState": null,
            }),
        ));
    }
    Ok(Some(comments))
}

/// `decodeLabelsJson`.
pub(super) fn labels(page: &Value) -> Checked<Vec<Label>> {
    let rows = object(page)?
        .get("value")
        .and_then(Value::as_array)
        .ok_or(Invalid)?;
    let mut kept = Vec::new();
    for row in rows {
        let Ok(label) = object(row) else { continue };
        if opt_str(label, "name").is_ok() {
            kept.push(label);
        }
    }
    label_names(&kept)
}

const BUILD_POLICY_TYPE: &str = "0609b952-1397-4640-95ec-e00a01b2c241";
const STATUS_POLICY_TYPE: &str = "cbdc66da-9728-4af8-aada-9a5a32e4a226";

struct Evaluation<'a> {
    status: &'a str,
    build_id: Option<i64>,
    build_definition: Option<&'a str>,
    expired: Option<bool>,
    url: Option<&'a str>,
    blocking: Option<bool>,
    enabled: Option<bool>,
    deleted: Option<bool>,
    type_id: &'a str,
    type_name: Option<&'a str>,
    display_name: Option<&'a str>,
    default_display_name: Option<&'a str>,
    status_name: Option<&'a str>,
    manual_queue_only: Option<bool>,
}

fn evaluation(value: &Value) -> Checked<Evaluation<'_>> {
    let raw = object(value)?;
    let status = req_str(raw, "status")?;
    let context = opt_obj(raw, "context")?;
    let (build_id, build_definition, expired) = match context {
        Some(context) => (
            opt_int(context, "buildId")?,
            opt_str(context, "buildDefinitionName")?,
            opt_bool(context, "isExpired")?,
        ),
        None => (None, None, None),
    };
    let configuration = req_obj(raw, "configuration")?;
    let kind = req_obj(configuration, "type")?;
    let settings = opt_obj(configuration, "settings")?;
    let (display_name, default_display_name, status_name, manual_queue_only) = match settings {
        Some(settings) => (
            opt_str(settings, "displayName")?,
            opt_str(settings, "defaultDisplayName")?,
            opt_str(settings, "statusName")?,
            opt_bool(settings, "manualQueueOnly")?,
        ),
        None => (None, None, None, None),
    };
    Ok(Evaluation {
        status,
        build_id,
        build_definition,
        expired,
        url: opt_str(configuration, "url")?,
        blocking: opt_bool(configuration, "isBlocking")?,
        enabled: opt_bool(configuration, "isEnabled")?,
        deleted: opt_bool(configuration, "isDeleted")?,
        type_id: req_str(kind, "id")?,
        type_name: opt_str(kind, "displayName")?,
        display_name,
        default_display_name,
        status_name,
        manual_queue_only,
    })
}

fn policy_check(raw: &Evaluation<'_>, is_draft: bool) -> Option<Check> {
    let type_id = raw.type_id.to_lowercase();
    if (type_id != BUILD_POLICY_TYPE && type_id != STATUS_POLICY_TYPE)
        || raw.enabled == Some(false)
        || raw.deleted == Some(true)
    {
        return None;
    }
    let status = js_trim(raw.status).to_lowercase();
    if is_draft && status == "queued" && raw.build_id.is_none() {
        return None;
    }
    let name = trimmed(raw.display_name)
        .or_else(|| trimmed(raw.default_display_name))
        .or_else(|| trimmed(raw.build_definition))
        .or_else(|| trimmed(raw.status_name))
        .or_else(|| trimmed(raw.type_name))
        .unwrap_or_else(|| "Policy".to_owned());
    let (status, description) = match status.as_str() {
        "approved" => ("success", None),
        "rejected" | "broken" => ("failure", None),
        "running" => ("pending", None),
        "notapplicable" => ("skipped", None),
        "queued" => {
            let expired = raw.expired == Some(true);
            if !expired && raw.manual_queue_only != Some(true) {
                ("pending", None)
            } else {
                (
                    if raw.blocking == Some(true) {
                        "action-required"
                    } else {
                        "skipped"
                    },
                    Some(if expired {
                        "Expired. Queue it again on Azure DevOps."
                    } else {
                        "Queue it on Azure DevOps."
                    }),
                )
            }
        }
        _ => ("pending", None),
    };
    // Build results use the project URL before the first `/_apis/` segment.
    let url = raw.build_id.and_then(|build| {
        let (project_url, _) = raw.url.unwrap_or("").split_once("/_apis/")?;
        Some(format!("{project_url}/_build/results?buildId={build}"))
    });
    Some(Check {
        name,
        status: status.to_owned(),
        description: description.map(str::to_owned),
        url,
        required: Some(raw.blocking == Some(true)),
        placeholder: None,
    })
}

/// `decodePolicyChecksJson`: one row that fails its schema fails the page.
pub(super) fn policy_checks(rows: &[Value], is_draft: bool) -> Checked<PolicyPage> {
    let evaluations = rows.iter().map(evaluation).collect::<Checked<Vec<_>>>()?;
    Ok(PolicyPage {
        checks: evaluations
            .iter()
            .filter_map(|raw| policy_check(raw, is_draft))
            .collect(),
        raw_count: rows.len(),
    })
}

/// `decodeIterationsJson`, sorted by id.
pub(super) fn iterations(page: &Value) -> Checked<Vec<Iteration>> {
    let rows = object(page)?
        .get("value")
        .and_then(Value::as_array)
        .ok_or(Invalid)?;
    let mut iterations = Vec::new();
    for row in rows {
        let Ok(raw) = object(row) else { continue };
        let commit = |key: &str| -> Checked<Option<String>> {
            Ok(match opt_obj(raw, key)? {
                Some(commit) => trimmed(opt_str(commit, "commitId")?),
                None => None,
            })
        };
        let (Ok(id), Ok(head), Ok(base)) = (
            req_int(raw, "id"),
            commit("sourceRefCommit"),
            commit("commonRefCommit"),
        ) else {
            continue;
        };
        if let (Some(head_commit), Some(merge_base_commit)) = (head, base) {
            iterations.push(Iteration {
                id,
                head_commit,
                merge_base_commit,
            });
        }
    }
    iterations.sort_by_key(|iteration| iteration.id);
    Ok(iterations)
}

fn change_kind(raw: Option<&str>, renamed: bool) -> &'static str {
    let lowered = raw.unwrap_or("").to_lowercase();
    let parts: Vec<&str> = lowered
        .split(',')
        .map(js_trim)
        .filter(|part| !part.is_empty())
        .collect();
    let has = |part: &str| parts.contains(&part);
    if has("delete") {
        "deleted"
    } else if renamed || has("rename") {
        if has("edit") {
            "rename-changed"
        } else {
            "rename-pure"
        }
    } else if has("add") {
        "new"
    } else {
        "change"
    }
}

fn change(row: &Value) -> Checked<Option<Change>> {
    let raw = object(row)?;
    let change_type = opt_str(raw, "changeType")?;
    let source_server_item = opt_str(raw, "sourceServerItem")?;
    let original_path = opt_str(raw, "originalPath")?;
    let item = opt_obj(raw, "item")?;
    let (item_path, object_id, original_object_id, is_folder, object_type) = match item {
        Some(item) => (
            opt_str(item, "path")?,
            opt_str(item, "objectId")?,
            opt_str(item, "originalObjectId")?,
            opt_bool(item, "isFolder")?,
            opt_str(item, "gitObjectType")?,
        ),
        None => (None, None, None, None, None),
    };
    let source = repository_path(source_server_item).or_else(|| repository_path(original_path));
    let deleted = change_kind(change_type, false) == "deleted";
    let Some(path) =
        repository_path(item_path).or_else(|| if deleted { source.clone() } else { None })
    else {
        return Ok(None);
    };
    if is_folder == Some(true) || object_type.unwrap_or("blob").to_lowercase() != "blob" {
        return Ok(None);
    }
    let old_path = source.unwrap_or_else(|| path.clone());
    Ok(Some(Change {
        kind: change_kind(change_type, old_path != path),
        object_id: if deleted { None } else { trimmed(object_id) },
        original_object_id: trimmed(original_object_id),
        path,
        old_path,
    }))
}

/// `decodeIterationChangesJson`.
pub(super) fn iteration_changes(page: &Value) -> Checked<ChangePage> {
    let raw = object(page)?;
    let rows = raw
        .get("changeEntries")
        .and_then(Value::as_array)
        .ok_or(Invalid)?;
    let next_skip = opt_number(raw, "nextSkip")?;
    let changes = rows
        .iter()
        .filter_map(|row| change(row).ok().flatten())
        .collect();
    Ok(ChangePage {
        changes,
        next_skip: next_skip
            .filter(|skip| skip.fract() == 0.0 && *skip > 0.0 && *skip <= 9_007_199_254_740_991.0)
            .map(|skip| skip as u64),
    })
}

/// `decodeItemContentJson`.
pub(super) fn item_content(value: &Value) -> Checked<ItemContent> {
    let raw = object(value)?;
    let content = opt_str(raw, "content")?;
    let binary = match opt_obj(raw, "contentMetadata")? {
        Some(metadata) => opt_bool(metadata, "isBinary")?,
        None => None,
    };
    Ok(ItemContent {
        contents: content.unwrap_or("").to_owned(),
        is_binary: binary == Some(true),
    })
}

fn is_guid(value: &str) -> bool {
    let groups: Vec<&str> = value.split('-').collect();
    groups.len() == 5
        && groups
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(group, len)| group.len() == len && group.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(super) fn guid(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|id| is_guid(id))
        .map(str::to_lowercase)
}

/// The identity behind one admitted snapshot (connectionData).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Viewer {
    pub id: String,
    pub login: String,
}

/// `parseConnectionData`: the anonymous or public identity is no identity.
pub(super) fn connection_data(raw: &Value) -> Option<Viewer> {
    let user = raw.get("authenticatedUser")?.as_object()?;
    let id = user.get("id")?.as_str()?;
    if !is_guid(id) || id.chars().all(|c| c == '-' || c.eq_ignore_ascii_case(&'a')) {
        return None;
    }
    if let Some(descriptor) = user.get("descriptor").and_then(Value::as_str) {
        let lowered = descriptor.to_ascii_lowercase();
        if lowered.starts_with("system:publicaccess")
            || lowered.starts_with("system:anonymousrequest")
        {
            return None;
        }
    }
    let clean = |value: Option<&Value>| {
        let text = value?.as_str()?;
        (!js_trim(text).is_empty()
            && text.encode_utf16().count() <= 256
            && !text.chars().any(char::is_control))
        .then(|| js_trim(text).to_owned())
    };
    let account = user
        .get("properties")
        .and_then(|properties| properties.get("Account"))
        .and_then(|account| account.get("$value"));
    let login = clean(account)
        .or_else(|| clean(user.get("providerDisplayName")))
        .unwrap_or_else(|| id.to_owned());
    Some(Viewer {
        id: id.to_lowercase(),
        login,
    })
}

#[cfg(test)]
#[path = "json_tests.rs"]
mod tests;
