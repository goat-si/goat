//! Closed decoders of forge provider, pull request, VCS subscription and upstream refresh frames.

use super::*;

pub(super) type ForgeProvidersFields = (
    String,
    String,
    Option<crate::ProjectText>,
    Option<ThreadId>,
    Option<crate::MachineRef>,
);
pub(super) fn closed_forge_providers<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<ForgeProvidersFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cwd: Option<crate::ProjectText>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((r.req_id, r.client_request_id, r.cwd, r.thread_id, r.machine))
}

pub(super) type ForgeGithubAppFields = (
    String,
    String,
    crate::ForgeGithubAppAction,
    Option<String>,
    Option<crate::MachineRef>,
);
/// `host` is required for every action except `status`, and is a bare host name (the host
/// validates it again against its allowlist).
pub(super) fn closed_forge_github_app<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<ForgeGithubAppFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        action: crate::ForgeGithubAppAction,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        host: Option<String>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    let host_ok = match &r.host {
        Some(host) => {
            !host.is_empty()
                && host.len() <= 253
                && host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':'))
        }
        None => r.action == crate::ForgeGithubAppAction::Status,
    };
    if !host_ok {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok((r.req_id, r.client_request_id, r.action, r.host, r.machine))
}

// discipline-allow: suppression-reason a closed decoder returns the variant's fields as one tuple, in wire order.
#[allow(clippy::type_complexity)]
pub(super) type PullRequestListFields = (
    String,
    String,
    crate::ProjectText,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<bool>,
    Option<String>,
    Option<String>,
    Option<Vec<String>>,
    crate::PullRequestListState,
    crate::PullRequestInvolvement,
    u8,
    Option<crate::PullRequestListCursor>,
    Option<ThreadId>,
    Option<crate::MachineRef>,
    Option<bool>,
);
pub(super) fn closed_pull_request_list<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<PullRequestListFields, D::Error> {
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
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        repository: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        query: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        author: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        draft: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        review: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        checks: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        labels: Option<Vec<String>>,
        state: crate::PullRequestListState,
        involvement: crate::PullRequestInvolvement,
        limit: u8,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cursor: Option<crate::PullRequestListCursor>,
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
    let repository = r.repository.as_deref().unwrap_or("owner/name");
    let reference = crate::PullRequestRef {
        host: host.to_owned(),
        repository: repository.to_owned(),
        number: std::num::NonZeroU32::MIN,
    };
    if !valid_pr_ref(&reference)
        || repository.split('/').count() != 2
        || !(1..=50).contains(&r.limit)
        || r.author.as_ref().is_some_and(|a| {
            a.is_empty()
                || a.len() > 39
                || a.starts_with('-')
                || a.ends_with('-')
                || a.contains("--")
                || !a.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        || r.review.as_deref().is_some_and(|v| {
            !["approved", "changes-requested", "review-required", "none"].contains(&v)
        })
        || r.checks
            .as_deref()
            .is_some_and(|v| !["passing", "failing", "pending"].contains(&v))
        || r.labels.as_ref().is_some_and(|labels| {
            labels.is_empty()
                || labels.len() > 10
                || labels.iter().any(|v| {
                    v.is_empty()
                        || v.encode_utf16().count() > 100
                        || v.trim() != v
                        || v.chars().any(|c| {
                            c.is_control()
                                || c == '"'
                                || c == '\\'
                                || c == '\u{2028}'
                                || c == '\u{2029}'
                        })
                })
        })
        || r.query
            .as_ref()
            .is_some_and(|q| q.trim().encode_utf16().count() > 200)
        || r.cursor.as_ref().is_some_and(|cursor| {
            !crate::serde_util::is_rfc3339(&cursor.updated_before)
                || cursor.scope_hash.len() != 64
                || !cursor
                    .scope_hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                || cursor
                    .seen_at
                    .as_ref()
                    .is_some_and(|seen| seen.len() > 128 || seen.contains(&0))
                || cursor
                    .resume_after
                    .as_ref()
                    .is_some_and(|s| s.is_empty() || s.len() > 4096)
        })
    {
        return Err(invalid());
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.host,
        r.repository,
        r.query.map(|q| q.trim().to_owned()),
        r.author,
        r.draft,
        r.review,
        r.checks,
        r.labels,
        r.state,
        r.involvement,
        r.limit,
        r.cursor,
        r.thread_id,
        r.machine,
        r.refresh,
    ))
}

// discipline-allow: suppression-reason a closed decoder returns the variant's fields as one tuple, in wire order.
#[allow(clippy::type_complexity)]
pub(super) type PullRequestGetFields = (
    String,
    String,
    crate::ProjectText,
    crate::PullRequestRef,
    Option<bool>,
    Option<bool>,
    Option<ThreadId>,
    Option<crate::MachineRef>,
);
pub(super) fn closed_pull_request_get<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<PullRequestGetFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct RawPrRef {
        host: String,
        repository: String,
        number: std::num::NonZeroU32,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        pull_request: RawPrRef,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        include_detail: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        refresh: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let pr = crate::PullRequestRef {
        host: r.pull_request.host,
        repository: r.pull_request.repository,
        number: r.pull_request.number,
    };
    if !valid_pr_ref(&pr) {
        return Err(invalid());
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        pr,
        r.include_detail,
        r.refresh,
        r.thread_id,
        r.machine,
    ))
}

// discipline-allow: suppression-reason the closed decoder returns frame fields in wire order.
#[allow(clippy::type_complexity)]
pub(super) type IssueGetFields = (
    String,
    String,
    crate::ProjectText,
    crate::IssueRef,
    Option<ThreadId>,
    Option<crate::MachineRef>,
);
pub(super) fn closed_issue_get<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<IssueGetFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        issue: crate::IssueRef,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    if !valid_pr_ref(&r.issue.clone().into()) {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.issue,
        r.thread_id,
        r.machine,
    ))
}

// discipline-allow: suppression-reason the closed decoder returns frame fields in wire order.
#[allow(clippy::type_complexity)]
pub(super) fn closed_issue_write<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<
    (
        String,
        String,
        crate::ProjectText,
        crate::IssueRef,
        Box<crate::IssueWriteInput>,
        Option<String>,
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
        issue: crate::IssueRef,
        input: Box<crate::IssueWriteInput>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        expected_account_id: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    let repository_only = matches!(&*r.input, crate::IssueWriteInput::Create { .. });
    let account_valid = r.expected_account_id.as_deref().is_some_and(|value| {
        !value.is_empty()
            && value.trim() == value
            && value.encode_utf16().count() <= 512
            && !value.chars().any(char::is_control)
    });
    if !valid_pr_ref(&r.issue.clone().into())
        || !r.input.valid()
        || (repository_only && r.issue.number.get() != 1)
        || (r.expected_account_id.is_some() && !account_valid)
        || (!matches!(&*r.input, crate::IssueWriteInput::Capabilities) && !account_valid)
    {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.issue,
        r.input,
        r.expected_account_id,
        r.thread_id,
        r.machine,
    ))
}

pub(super) type ThreadPullRequestFields = (
    String,
    String,
    ThreadId,
    Option<bool>,
    Option<crate::MachineRef>,
);
pub(super) fn closed_thread_pull_request<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<ThreadPullRequestFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        thread_id: ThreadId,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        refresh: Option<bool>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((
        r.req_id,
        r.client_request_id,
        r.thread_id,
        r.refresh,
        r.machine,
    ))
}

/// Validate a client-supplied pull request URL against `pr`: requires `https://`, matching
/// authority host (stripping optional `:443`, no userinfo), path starting with
/// `/{pr.repository}/` (ASCII case-insensitive), and `/{pr.number}` as a complete path segment.
pub fn valid_pr_url(url: &str, pr: &crate::PullRequestRef) -> bool {
    if url.is_empty()
        || url.len() > 2048
        || url.trim() != url
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return false;
    }
    let Some(stripped) = url.strip_prefix("https://") else {
        return false;
    };
    let Some((authority, after_slash)) = stripped.split_once('/') else {
        return false;
    };
    if authority.is_empty() || authority.contains(['@', '?', '#', '\\']) {
        return false;
    }
    let authority_host = authority.strip_suffix(":443").unwrap_or(authority);
    let pr_host = pr.host.strip_suffix(":443").unwrap_or(&pr.host);
    if !authority_host.eq_ignore_ascii_case(pr_host) {
        return false;
    }
    let path_no_query = after_slash.split(['?', '#']).next().unwrap_or("");
    let repo_prefix = format!("{}/", pr.repository);
    let Some(prefix) = path_no_query.get(..repo_prefix.len()) else {
        return false;
    };
    if !prefix.eq_ignore_ascii_case(&repo_prefix) {
        return false;
    }
    let tail = &path_no_query[repo_prefix.len()..];
    if tail.is_empty() || tail.starts_with('/') {
        return false;
    }
    let num_str = pr.number.get().to_string();
    let segments: Vec<&str> = tail.split('/').collect();
    segments.iter().enumerate().any(|(idx, seg)| {
        idx >= 1 && *seg == num_str && !segments[..idx].iter().any(|s| s.is_empty())
    })
}

pub(super) type LinkThreadPullRequestFields = (
    String,
    String,
    ThreadId,
    crate::PullRequestRef,
    Option<String>,
    Option<crate::MachineRef>,
);
pub(super) fn closed_link_thread_pull_request<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<LinkThreadPullRequestFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct RawPrRef {
        host: String,
        repository: String,
        number: std::num::NonZeroU32,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        thread_id: ThreadId,
        pull_request: RawPrRef,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        url: Option<String>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let pr = crate::PullRequestRef {
        host: r.pull_request.host,
        repository: r.pull_request.repository,
        number: r.pull_request.number,
    };
    if !valid_pr_ref(&pr) {
        return Err(invalid());
    }
    if let Some(ref url) = r.url
        && !valid_pr_url(url, &pr)
    {
        return Err(serde::de::Error::custom("invalid pull request url"));
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.thread_id,
        pr,
        r.url,
        r.machine,
    ))
}

pub(super) type UnlinkThreadPullRequestFields = (
    String,
    String,
    ThreadId,
    crate::PullRequestRef,
    Option<crate::MachineRef>,
);
pub(super) fn closed_unlink_thread_pull_request<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<UnlinkThreadPullRequestFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct RawPrRef {
        host: String,
        repository: String,
        number: std::num::NonZeroU32,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        thread_id: ThreadId,
        pull_request: RawPrRef,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let pr = crate::PullRequestRef {
        host: r.pull_request.host,
        repository: r.pull_request.repository,
        number: r.pull_request.number,
    };
    if !valid_pr_ref(&pr) {
        return Err(invalid());
    }
    Ok((r.req_id, r.client_request_id, r.thread_id, pr, r.machine))
}

pub(super) type WatchThreadPullRequestFields = (
    String,
    String,
    ThreadId,
    crate::PullRequestRef,
    bool,
    Option<String>,
    Option<crate::MachineRef>,
);
pub(super) fn closed_watch_thread_pull_request<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<WatchThreadPullRequestFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct RawPrRef {
        host: String,
        repository: String,
        number: std::num::NonZeroU32,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        thread_id: ThreadId,
        pull_request: RawPrRef,
        watching: bool,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        url: Option<String>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let pr = crate::PullRequestRef {
        host: r.pull_request.host,
        repository: r.pull_request.repository,
        number: r.pull_request.number,
    };
    if !valid_pr_ref(&pr) {
        return Err(invalid());
    }
    if let Some(ref url) = r.url
        && !valid_pr_url(url, &pr)
    {
        return Err(serde::de::Error::custom("invalid pull request url"));
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.thread_id,
        pr,
        r.watching,
        r.url,
        r.machine,
    ))
}

pub(super) fn closed_subscribe_pull_request_refreshes<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<String, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        sub_id: String,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok(r.sub_id)
}

pub(super) type SubscribePullRequestFields = (
    String,
    crate::ProjectText,
    crate::PullRequestRef,
    Option<ThreadId>,
    Option<crate::MachineRef>,
);
pub(super) fn closed_subscribe_pull_request<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<SubscribePullRequestFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct RawPrRef {
        host: String,
        repository: String,
        number: std::num::NonZeroU32,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        sub_id: String,
        cwd: crate::ProjectText,
        pull_request: RawPrRef,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let pr = crate::PullRequestRef {
        host: r.pull_request.host,
        repository: r.pull_request.repository,
        number: r.pull_request.number,
    };
    if !valid_pr_ref(&pr) {
        return Err(invalid());
    }
    Ok((r.sub_id, r.cwd, pr, r.thread_id, r.machine))
}

pub(super) type SubscribeVcsStatusFields = (
    String,
    crate::ProjectText,
    Option<ThreadId>,
    Option<bool>,
    Option<bool>,
    Option<crate::MachineRef>,
);
pub(super) fn closed_subscribe_vcs_status<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<SubscribeVcsStatusFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        sub_id: String,
        cwd: crate::ProjectText,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        include_pr: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        include_branch_changes: Option<bool>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((
        r.sub_id,
        r.cwd,
        r.thread_id,
        r.include_pr,
        r.include_branch_changes,
        r.machine,
    ))
}

pub(super) type SubscribeVcsBranchFields = (
    String,
    crate::ProjectText,
    Option<ThreadId>,
    Option<crate::MachineRef>,
);
pub(super) fn closed_subscribe_vcs_branch<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<SubscribeVcsBranchFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        sub_id: String,
        cwd: crate::ProjectText,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((r.sub_id, r.cwd, r.thread_id, r.machine))
}

pub(super) type VcsRefreshUpstreamFields = (
    String,
    String,
    crate::ProjectText,
    Option<ThreadId>,
    Option<bool>,
    Option<bool>,
    Option<crate::MachineRef>,
);
pub(super) fn closed_vcs_refresh_upstream<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<VcsRefreshUpstreamFields, D::Error> {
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
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.thread_id,
        r.include_pr,
        r.include_branch_changes,
        r.machine,
    ))
}

#[allow(clippy::type_complexity)]
pub(super) fn closed_issue_search<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<
    (
        String,
        String,
        crate::ProjectText,
        crate::IssueSearchInput,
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
        input: crate::IssueSearchInput,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    let q = &r.input;
    if !(1..=34).contains(&q.page)
        || !q.valid_created_since()
        || q.offset.is_some_and(|offset| offset > 29)
        || q.query.encode_utf16().count() > 256
        || q.query.chars().any(char::is_control)
        || q.labels.len() > 10
        || q.labels.iter().any(|s| {
            s.is_empty() || s.encode_utf16().count() > 100 || s.chars().any(char::is_control)
        })
    {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.input,
        r.thread_id,
        r.machine,
    ))
}
#[allow(clippy::type_complexity)]
pub(super) fn closed_issue_comments<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<
    (
        String,
        String,
        crate::ProjectText,
        crate::IssueRef,
        u16,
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
        issue: crate::IssueRef,
        page: u16,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    if !valid_pr_ref(&r.issue.clone().into()) || r.page > 15000 {
        return Err(serde::de::Error::custom("invalid client frame"));
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.issue,
        r.page,
        r.thread_id,
        r.machine,
    ))
}
