//! Closed deserializers for PR read frames.
use super::*;

#[allow(clippy::type_complexity)] // reason: the closed frame decoder returns the frame fields as one tuple, like the sibling decoders
pub(super) fn closed_pr_workflow_runs<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<
    (
        String,
        String,
        crate::ProjectText,
        crate::PullRequestRef,
        Option<u64>,
        Option<bool>,
        Option<PullRequestArtifactQuery>,
        Option<ThreadId>,
        Option<crate::MachineRef>,
    ),
    D::Error,
> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        run_id: Option<u64>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        include_workflows: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        artifacts: Option<PullRequestArtifactQuery>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    if !valid_pr_ref(&r.pull_request)
        || (r.include_workflows == Some(true) && r.run_id.is_some())
        || r.artifacts.as_ref().is_some_and(|query| {
            !query.is_valid() || r.run_id.is_some() || r.include_workflows == Some(true)
        })
        || r.run_id
            .is_some_and(|id| id == 0 || id > 9_007_199_254_740_991)
    {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.pull_request,
        r.run_id,
        r.include_workflows,
        r.artifacts,
        r.thread_id,
        r.machine,
    ))
}

// discipline-allow: suppression-reason The closed frame deserializer returns the variant fields as a tuple.
#[allow(clippy::type_complexity)] // reason: the closed frame decoder returns the frame fields as one tuple, like the sibling decoders
pub(super) fn closed_pr_check_log<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<
    (
        String,
        String,
        crate::ProjectText,
        crate::PullRequestRef,
        String,
        Option<ThreadId>,
        Option<crate::MachineRef>,
    ),
    D::Error,
> {
    #[derive(Deserialize, Serialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        check_url: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    if !valid_pr_ref(&r.pull_request) || r.check_url.len() > 4096 || r.check_url.is_empty() {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.pull_request,
        r.check_url,
        r.thread_id,
        r.machine,
    ))
}
#[allow(clippy::type_complexity)] // reason: the closed frame decoder returns the frame fields as one tuple, like the sibling decoders
pub(super) fn closed_pr_timeline<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<
    (
        String,
        String,
        crate::ProjectText,
        crate::PullRequestRef,
        Option<ThreadId>,
        Option<crate::MachineRef>,
    ),
    D::Error,
> {
    #[derive(Deserialize, Serialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    if !valid_pr_ref(&r.pull_request) {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.pull_request,
        r.thread_id,
        r.machine,
    ))
}
#[allow(clippy::type_complexity)] // reason: the closed frame decoder returns the frame fields as one tuple, like the sibling decoders
pub(super) fn closed_pr_diff<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<
    (
        String,
        String,
        crate::ProjectText,
        crate::PullRequestRef,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<crate::PullRequestDiffRevision>,
        Option<bool>,
        Option<bool>,
        Option<Vec<String>>,
        Option<ThreadId>,
        Option<crate::MachineRef>,
    ),
    D::Error,
> {
    #[derive(Deserialize, Serialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        cursor: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        commit: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        path: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        revision: Option<crate::PullRequestDiffRevision>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        merge_proof: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        patches_deferred: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        paths: Option<Vec<String>>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    if !valid_pr_ref(&r.pull_request) {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    let mut args = serde_json::json!({"reference": r.pull_request.clone(), "commit": r.commit.clone(), "cursor": r.cursor.clone(), "path": r.path.clone(), "revision": r.revision.clone(), "mergeProof": r.merge_proof, "patchesDeferred": r.patches_deferred, "paths": r.paths.clone()});
    if let Some(obj) = args.as_object_mut() {
        obj.retain(|_, value| !value.is_null());
    }
    serde_json::from_value::<crate::PullRequestDiffArgs>(args)
        .ok()
        .filter(crate::PullRequestDiffArgs::options_agree)
        .ok_or_else(|| serde::de::Error::custom("invalid client frame"))?;
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.pull_request,
        r.cursor,
        r.commit,
        r.path,
        r.revision,
        r.merge_proof,
        r.patches_deferred,
        r.paths,
        r.thread_id,
        r.machine,
    ))
}
#[allow(clippy::type_complexity)] // reason: the closed frame decoder returns the frame fields as one tuple, like the sibling decoders
pub(super) fn closed_pr_diff_file_contents<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<
    (
        String,
        String,
        crate::ProjectText,
        crate::PullRequestRef,
        Option<String>,
        crate::PullRequestChangeType,
        String,
        String,
        Option<ThreadId>,
        Option<crate::MachineRef>,
    ),
    D::Error,
> {
    #[derive(Deserialize, Serialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        commit: Option<String>,
        change_type: crate::PullRequestChangeType,
        old_path: String,
        new_path: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    if !valid_pr_ref(&r.pull_request) {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    let mut args = serde_json::json!({"reference": r.pull_request.clone(), "commit": r.commit.clone(), "changeType": r.change_type.clone(), "oldPath": r.old_path.clone(), "newPath": r.new_path.clone()});
    if let Some(obj) = args.as_object_mut() {
        obj.retain(|_, value| !value.is_null());
    }
    serde_json::from_value::<crate::PullRequestDiffFileContentsArgs>(args)
        .map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.pull_request,
        r.commit,
        r.change_type,
        r.old_path,
        r.new_path,
        r.thread_id,
        r.machine,
    ))
}
#[allow(clippy::type_complexity)] // reason: the closed frame decoder returns the frame fields as one tuple, like the sibling decoders
pub(super) fn closed_pr_linked_threads<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<
    (
        String,
        String,
        crate::ProjectText,
        crate::PullRequestRef,
        Option<ThreadId>,
        Option<crate::MachineRef>,
    ),
    D::Error,
> {
    #[derive(Deserialize, Serialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: crate::PullRequestRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        thread_id: Option<ThreadId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "closed_optional_machine_ref"
        )]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    if !valid_pr_ref(&r.pull_request) {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.pull_request,
        r.thread_id,
        r.machine,
    ))
}

fn valid_search_repository(value: &str) -> bool {
    let mut parts = value.split('/');
    let (Some(owner), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    value.len() <= 201
        && [owner, name].iter().all(|part| {
            !part.is_empty()
                && *part != "."
                && *part != ".."
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
        })
}

fn valid_search_organization(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 39
        && bytes[0].is_ascii_alphanumeric()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
}

/// Bounds shared by the client frame and the host's helper answer check.
pub fn valid_pull_request_search_cursor(cursor: &crate::PullRequestSearchCursor) -> bool {
    crate::serde_util::is_rfc3339(&cursor.updated_before)
        && cursor.scope_hash.len() == 64
        && cursor
            .scope_hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && cursor.seen_at.len() <= 128
        && cursor
            .seen_at
            .iter()
            .all(|seen| valid_search_repository(&seen.repository))
}

// discipline-allow: suppression-reason The closed frame deserializer returns the variant fields as a tuple.
#[allow(clippy::type_complexity)]
type PullRequestSearchFields = (
    String,
    String,
    crate::ProjectText,
    Option<String>,
    crate::PullRequestSearchRelation,
    crate::PullRequestListState,
    Option<Vec<String>>,
    Option<Vec<String>>,
    Option<String>,
    u8,
    Option<crate::PullRequestSearchCursor>,
    Option<ThreadId>,
    Option<crate::MachineRef>,
    Option<bool>,
);

pub(super) fn closed_pr_search<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<PullRequestSearchFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        host: Option<String>,
        relation: crate::PullRequestSearchRelation,
        state: crate::PullRequestListState,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        repositories: Option<Vec<String>>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        organizations: Option<Vec<String>>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        query: Option<String>,
        limit: u8,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cursor: Option<crate::PullRequestSearchCursor>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        refresh: Option<bool>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let host = r.host.as_deref().unwrap_or("github.com");
    let reference = crate::PullRequestRef {
        host: host.to_owned(),
        repository: "owner/name".to_owned(),
        number: std::num::NonZeroU32::MIN,
    };
    let repositories_ok = r.repositories.as_ref().is_none_or(|list| {
        (1..=25).contains(&list.len()) && list.iter().all(|repo| valid_search_repository(repo))
    });
    let organizations_ok = r.organizations.as_ref().is_none_or(|list| {
        (1..=10).contains(&list.len()) && list.iter().all(|org| valid_search_organization(org))
    });
    let query = r
        .query
        .map(|q| q.trim().to_owned())
        .filter(|q| !q.is_empty());
    let bounded = r.relation != crate::PullRequestSearchRelation::All
        || r.repositories.is_some()
        || r.organizations.is_some();
    if !valid_pr_ref(&reference)
        || !repositories_ok
        || !organizations_ok
        || !bounded
        || !(1..=50).contains(&r.limit)
        || query
            .as_ref()
            .is_some_and(|q| q.encode_utf16().count() > 200 || q.chars().any(char::is_control))
        || r.cursor
            .as_ref()
            .is_some_and(|cursor| !valid_pull_request_search_cursor(cursor))
    {
        return Err(invalid());
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.host,
        r.relation,
        r.state,
        r.repositories,
        r.organizations,
        query,
        r.limit,
        r.cursor,
        r.thread_id,
        r.machine,
        r.refresh,
    ))
}
