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
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    if !valid_pr_ref(&r.pull_request)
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
    let mut args = serde_json::json!({"reference": r.pull_request.clone(), "commit": r.commit.clone(), "cursor": r.cursor.clone(), "path": r.path.clone(), "revision": r.revision.clone()});
    if let Some(obj) = args.as_object_mut() {
        obj.retain(|_, value| !value.is_null());
    }
    serde_json::from_value::<crate::PullRequestDiffArgs>(args)
        .map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.pull_request,
        r.cursor,
        r.commit,
        r.path,
        r.revision,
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
