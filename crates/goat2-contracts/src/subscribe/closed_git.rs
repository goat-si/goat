//! Closed decoders of VCS read and git action frames.

use super::*;

pub(super) fn trimmed_bounded(
    raw: String,
    min: usize,
    max: usize,
    allow_newlines: bool,
) -> Option<String> {
    let trimmed = raw.trim_matches(crate::serde_util::is_ecmascript_whitespace);
    let units = trimmed.encode_utf16().count();
    if units < min || units > max {
        return None;
    }
    if trimmed.contains('\0') {
        return None;
    }
    if !allow_newlines && trimmed.chars().any(char::is_control) {
        return None;
    }
    Some(trimmed.to_owned())
}

pub(super) fn valid_pr_ref(pr: &crate::PullRequestRef) -> bool {
    let valid_host = !pr.host.is_empty()
        && pr.host.trim() == pr.host
        && pr.host.len() <= 512
        && !pr.host.chars().any(char::is_control)
        && !pr.host.contains(['/', '@', '?', '#', '\\']);
    let valid_repo = pr.repository.len() <= 2048
        && !pr.repository.chars().any(char::is_control)
        && pr.repository.split('/').count() >= 2
        && pr
            .repository
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != ".." && part == part.trim());
    valid_host && valid_repo
}

// discipline-allow: suppression-reason a closed decoder returns the variant's fields as one tuple, in wire order.
#[allow(clippy::type_complexity)]
pub(super) type VcsCommitsFields = (String, ThreadId, Option<RunId>, Option<crate::MachineRef>);

pub(super) fn closed_vcs_commits<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<VcsCommitsFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        thread_id: ThreadId,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        run_id: Option<RunId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((r.req_id, r.thread_id, r.run_id, r.machine))
}

pub(super) fn optional_commit_sha<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<String>, D::Error> {
    let value = crate::serde_util::present_nonnull::<D, String>(d)?;
    if value.as_ref().is_some_and(|s| {
        (s.len() != 40 && s.len() != 64) || !s.bytes().all(|b| b.is_ascii_hexdigit())
    }) {
        return Err(serde::de::Error::custom("invalid commit SHA"));
    }
    Ok(value)
}

pub(super) type VcsDiffFileContentsFields = (
    String,
    ThreadId,
    String,
    String,
    String,
    String,
    crate::vcs::DiffFileChangeType,
    Option<crate::MachineRef>,
);
pub(super) fn closed_vcs_diff_file_contents<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<VcsDiffFileContentsFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        thread_id: ThreadId,
        from: String,
        to: String,
        old_path: String,
        new_path: String,
        change_type: crate::vcs::DiffFileChangeType,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    if r.from.is_empty()
        || r.from.len() > 128
        || r.to.is_empty()
        || r.to.len() > 128
        || r.old_path.is_empty()
        || r.old_path.len() > 4096
        || r.new_path.is_empty()
        || r.new_path.len() > 4096
        || r.old_path.contains('\0')
        || r.new_path.contains('\0')
    {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok((
        r.req_id,
        r.thread_id,
        r.from,
        r.to,
        r.old_path,
        r.new_path,
        r.change_type,
        r.machine,
    ))
}

pub(super) type GitStatusFields = (
    String,
    String,
    crate::ProjectText,
    Option<ThreadId>,
    Option<bool>,
    Option<bool>,
    Option<bool>,
    Option<String>,
    Option<bool>,
    Option<bool>,
    Option<crate::MachineRef>,
);
pub(super) fn closed_git_status<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<GitStatusFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        include_pr: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        include_branch_changes: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        refresh_upstream: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        pr_templates_base: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        pr_templates_target_parent: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        include_repository_parent: Option<bool>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    if r.pr_templates_base
        .as_ref()
        .is_some_and(|base| base.contains('\0') || base.len() > 256)
    {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.thread_id,
        r.include_pr,
        r.include_branch_changes,
        r.refresh_upstream,
        r.pr_templates_base,
        r.pr_templates_target_parent,
        r.include_repository_parent,
        r.machine,
    ))
}

// discipline-allow: suppression-reason a closed decoder returns the variant's fields as one tuple, in wire order.
#[allow(clippy::type_complexity)]
pub(super) fn closed_git_pull<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<
    (
        String,
        String,
        crate::ProjectText,
        Option<ThreadId>,
        Option<crate::GitCwdOnlyIntent>,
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
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.thread_id,
        r.cwd_only_intent,
        r.machine,
    ))
}

// discipline-allow: suppression-reason a closed decoder returns the variant's fields as one tuple, in wire order.
#[allow(clippy::type_complexity)]
pub(super) type GitRunActionFields = (
    String,
    String,
    crate::ProjectText,
    crate::GitStackedAction,
    Option<String>,
    Option<bool>,
    Option<String>,
    Option<Vec<String>>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<bool>,
    Option<bool>,
    Option<ThreadId>,
    Option<crate::GitCwdOnlyIntent>,
    Option<crate::MachineRef>,
);
pub(super) fn closed_git_run_action<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<GitRunActionFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        action: crate::GitStackedAction,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        commit_message: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        feature_branch: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        branch_name: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        file_paths: Option<Vec<String>>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        pr_title: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        pr_body: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        pr_base_branch: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        pr_template_path: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        pr_target_parent: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        pr_draft: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let commit_message = match r.commit_message {
        Some(v) => Some(trimmed_bounded(v, 1, 10_000, true).ok_or_else(invalid)?),
        None => None,
    };
    let branch_name = match r.branch_name {
        Some(v) => Some(trimmed_bounded(v, 1, 256, false).ok_or_else(invalid)?),
        None => None,
    };
    let file_paths = match r.file_paths {
        Some(paths) => {
            if paths.is_empty()
                || paths.len() > 4096
                || paths.iter().any(|p| !valid_workspace_file_path(p))
            {
                return Err(invalid());
            }
            Some(paths)
        }
        None => None,
    };
    let pr_title = match r.pr_title {
        Some(v) => Some(trimmed_bounded(v, 1, 512, false).ok_or_else(invalid)?),
        None => None,
    };
    let pr_body = match r.pr_body {
        Some(v) => {
            if v.contains('\0') || v.encode_utf16().count() > 65_536 {
                return Err(invalid());
            }
            Some(v)
        }
        None => None,
    };
    let pr_base_branch = match r.pr_base_branch {
        Some(v) => Some(trimmed_bounded(v, 1, 256, false).ok_or_else(invalid)?),
        None => None,
    };
    let pr_template_path = match r.pr_template_path {
        Some(v)
            if valid_workspace_file_path(&v)
                && v.len() <= 4096
                && !v.contains(['\\', ':'])
                && v.split('/')
                    .all(|part| !part.is_empty() && part != "." && part != "..") =>
        {
            Some(v)
        }
        Some(_) => return Err(invalid()),
        None => None,
    };
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.action,
        commit_message,
        r.feature_branch,
        branch_name,
        file_paths,
        pr_title,
        pr_body,
        pr_base_branch,
        pr_template_path,
        r.pr_target_parent,
        r.pr_draft,
        r.thread_id,
        r.cwd_only_intent,
        r.machine,
    ))
}

// discipline-allow: suppression-reason a closed decoder returns the variant's fields as one tuple, in wire order.
#[allow(clippy::type_complexity)]
pub(super) type GitCreateBranchFields = (
    String,
    String,
    crate::ProjectText,
    String,
    Option<String>,
    Option<bool>,
    Option<ThreadId>,
    Option<crate::GitCwdOnlyIntent>,
    Option<crate::MachineRef>,
);
pub(super) fn closed_git_create_branch<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<GitCreateBranchFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        branch: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        start_point: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        checkout: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let branch = trimmed_bounded(r.branch, 1, 256, false).ok_or_else(invalid)?;
    let start_point = match r.start_point {
        Some(v) => Some(trimmed_bounded(v, 1, 256, false).ok_or_else(invalid)?),
        None => None,
    };
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        branch,
        start_point,
        r.checkout,
        r.thread_id,
        r.cwd_only_intent,
        r.machine,
    ))
}

pub(super) type GitPreparePullRequestThreadFields = (
    String,
    String,
    crate::ProjectText,
    crate::GitPullRequestReference,
    crate::GitPreparePullRequestThreadMode,
    Option<ThreadId>,
    Option<crate::MachineRef>,
);
pub(super) fn closed_pr_checkout<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<GitPreparePullRequestThreadFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        reference: crate::GitPullRequestReference,
        mode: crate::GitPreparePullRequestThreadMode,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d)?;
    if let crate::GitPullRequestReference::Text(text) = &r.reference
        && (text.is_empty() || text.trim() != text || text.chars().any(char::is_control))
    {
        return Err(serde::de::Error::custom("invalid pull request reference"));
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.reference,
        r.mode,
        r.thread_id,
        r.machine,
    ))
}

pub(super) type GitCheckoutBranchFields = (
    String,
    String,
    crate::ProjectText,
    String,
    Option<ThreadId>,
    Option<crate::GitCwdOnlyIntent>,
    Option<crate::MachineRef>,
);
pub(super) fn closed_git_checkout_branch<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<GitCheckoutBranchFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        branch: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let branch = trimmed_bounded(r.branch, 1, 256, false).ok_or_else(invalid)?;
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        branch,
        r.thread_id,
        r.cwd_only_intent,
        r.machine,
    ))
}

pub(super) type PublishRepositoryFields = (
    String,
    String,
    crate::ProjectText,
    String,
    String,
    String,
    crate::PublishVisibility,
    String,
    crate::PublishProtocol,
    Option<ThreadId>,
    Option<crate::GitCwdOnlyIntent>,
    Option<crate::MachineRef>,
);
pub(super) fn closed_publish_repository<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<PublishRepositoryFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        provider: String,
        repository: String,
        expected_account: String,
        visibility: crate::PublishVisibility,
        remote_name: String,
        protocol: crate::PublishProtocol,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let provider = trimmed_bounded(r.provider, 1, 32, false).ok_or_else(invalid)?;
    let repository = trimmed_bounded(r.repository, 1, 256, false).ok_or_else(invalid)?;
    let expected_account =
        trimmed_bounded(r.expected_account, 1, 100, false).ok_or_else(invalid)?;
    let remote_name = trimmed_bounded(r.remote_name, 1, 256, false).ok_or_else(invalid)?;
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        provider,
        repository,
        expected_account,
        r.visibility,
        remote_name,
        r.protocol,
        r.thread_id,
        r.cwd_only_intent,
        r.machine,
    ))
}

pub(super) type GitInitFields = (
    String,
    String,
    crate::ProjectText,
    Option<ThreadId>,
    Option<crate::GitCwdOnlyIntent>,
    Option<crate::MachineRef>,
);
pub(super) fn closed_git_init<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<GitInitFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.thread_id,
        r.cwd_only_intent,
        r.machine,
    ))
}

pub(super) type GitApplyPatchFields = (
    String,
    String,
    crate::ProjectText,
    Option<ThreadId>,
    Option<crate::GitCwdOnlyIntent>,
    String,
    crate::GitApplyPatchAction,
    Option<crate::MachineRef>,
);
pub(super) fn closed_git_apply_patch<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<GitApplyPatchFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
        patch: String,
        action: crate::GitApplyPatchAction,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    if r.patch.is_empty() || r.patch.len() > crate::GIT_APPLY_PATCH_MAX_BYTES {
        return Err(invalid());
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.thread_id,
        r.cwd_only_intent,
        r.patch,
        r.action,
        r.machine,
    ))
}

pub(super) type GitDeleteBranchFields = (
    String,
    String,
    crate::ProjectText,
    String,
    Option<bool>,
    Option<ThreadId>,
    Option<crate::GitCwdOnlyIntent>,
    Option<crate::MachineRef>,
);
pub(super) fn closed_git_delete_branch<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<GitDeleteBranchFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        branch: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        force: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cwd_only_intent: Option<crate::GitCwdOnlyIntent>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let branch = trimmed_bounded(r.branch, 1, 256, false).ok_or_else(invalid)?;
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        branch,
        r.force,
        r.thread_id,
        r.cwd_only_intent,
        r.machine,
    ))
}
pub(super) type CheckpointRestoreFields = (
    String,
    ThreadId,
    String,
    bool,
    Option<String>,
    Option<crate::MachineRef>,
);
pub(super) fn closed_checkpoint_restore<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<CheckpointRestoreFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        thread_id: ThreadId,
        checkpoint_id: String,
        dry_run: bool,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        expected_plan_hash: Option<String>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    if crate::checkpoint_restore_turn(&r.checkpoint_id).is_none()
        || (!r.dry_run && r.expected_plan_hash.is_none())
        || r.expected_plan_hash
            .as_deref()
            .is_some_and(|hash| !crate::is_checkpoint_plan_hash(hash))
    {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok((
        r.req_id,
        r.thread_id,
        r.checkpoint_id,
        r.dry_run,
        r.expected_plan_hash,
        r.machine,
    ))
}

pub(super) type CheckpointRedoFields = (String, ThreadId, String, Option<crate::MachineRef>);
pub(super) fn closed_checkpoint_redo<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<CheckpointRedoFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        thread_id: ThreadId,
        redo_id: String,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    if !crate::is_checkpoint_object_id(&r.redo_id) {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok((r.req_id, r.thread_id, r.redo_id, r.machine))
}
