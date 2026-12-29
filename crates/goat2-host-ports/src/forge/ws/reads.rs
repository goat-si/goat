//! Read-only forge/git WebSocket frame extraction and execution outside the host command lock.

use std::path::PathBuf;

use goat2_contracts::{ClientFrame, CommandError, CommandValue, HostFrame, ThreadId};
use serde_json::Value;

use super::super::github_app::GithubAppError;
use super::super::host::{
    ForgeHost, ForgeHostError, GitStatusReadOptions, PullRequestListInput, PullRequestSearchInput,
};
use super::{
    map_forge_error, map_list_error, missing_forge_error, pr_reads, pr_writes, thread_cwd_for_card,
    validate_cwd_and_thread,
};
use crate::api::{Reason, WsHost, command_error};

pub enum ForgeReadRequest {
    PrWriteRead(pr_writes::PrWriteRequest),
    PrRead {
        cwd: PathBuf,
        thread_id: Option<ThreadId>,
        read: pr_reads::PrRead,
    },
    PullRequestList {
        cwd: PathBuf,
        host: Option<String>,
        repository: Option<String>,
        query: Option<String>,
        author: Option<String>,
        draft: Option<bool>,
        review: Option<String>,
        checks: Option<String>,
        labels: Option<Vec<String>>,
        state: goat2_contracts::PullRequestListState,
        involvement: goat2_contracts::PullRequestInvolvement,
        limit: u8,
        cursor: Option<goat2_contracts::PullRequestListCursor>,
        refresh: bool,
    },
    PullRequestSearch {
        cwd: PathBuf,
        input: PullRequestSearchInput,
    },
    GitStatus {
        cwd: PathBuf,
        thread_id: Option<ThreadId>,
        include_pr: bool,
        include_branch_changes: bool,
        refresh_upstream: bool,
        pr_templates_base: Option<String>,
        pr_templates_target_parent: bool,
        include_repository_parent: bool,
    },
    VcsRefreshUpstream {
        cwd: PathBuf,
        thread_id: Option<ThreadId>,
        include_pr: bool,
        include_branch_changes: bool,
    },
    ForgeProviders {
        cwd: Option<PathBuf>,
    },
    /// GitHub App device sign-in (forge lane L2). Local host only.
    GithubApp {
        action: goat2_contracts::ForgeGithubAppAction,
        host: Option<String>,
    },
    PullRequestGet {
        cwd: PathBuf,
        pull_request: goat2_contracts::PullRequestRef,
        include_detail: bool,
        refresh: bool,
    },
    ThreadPullRequest {
        thread_id: ThreadId,
        refresh: bool,
    },
}

/// One forge/git read frame taken apart for execution outside the host command lock.
pub struct TakenRead {
    pub req_id: String,
    pub(super) key: String,
    pub(super) args: Value,
    pub request: ForgeReadRequest,
}

impl TakenRead {
    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn args(&self) -> Value {
        self.args.clone()
    }
}

/// Extract a read-only forge/git frame, or return any other frame untouched.
#[allow(clippy::result_large_err)] // reason: returns the unconsumed ClientFrame untouched
pub fn take_read_frame(frame: ClientFrame) -> Result<TakenRead, ClientFrame> {
    let issue_read =
        matches!(&frame, ClientFrame::IssueWrite { input, .. } if !input.is_mutation());
    if !issue_read
        && !matches!(
            frame,
            ClientFrame::GitStatus { .. }
                | ClientFrame::VcsRefreshUpstream { .. }
                | ClientFrame::ForgeProviders { .. }
                | ClientFrame::ForgeGithubApp { .. }
                | ClientFrame::PullRequestList { .. }
                | ClientFrame::PullRequestSearch { .. }
                | ClientFrame::PullRequestGet { .. }
                | ClientFrame::PullRequestCapabilities { .. }
                | ClientFrame::PullRequestReviewerCandidates { .. }
                | ClientFrame::PullRequestLabelCandidates { .. }
                | ClientFrame::PullRequestBaseCandidates { .. }
                | ClientFrame::PullRequestMilestoneCandidates { .. }
                | ClientFrame::PullRequestAssigneeCandidates { .. }
                | ClientFrame::PullRequestCheckLog { .. }
                | ClientFrame::IssueGet { .. }
                | ClientFrame::IssueComments { .. }
                | ClientFrame::IssueSearch { .. }
                | ClientFrame::PullRequestWorkflowRuns { .. }
                | ClientFrame::PullRequestDeployments { .. }
                | ClientFrame::PullRequestTimeline { .. }
                | ClientFrame::PullRequestViewedFiles { .. }
                | ClientFrame::PullRequestDiff { .. }
                | ClientFrame::PullRequestDiffFileContents { .. }
                | ClientFrame::PullRequestLinkedThreads { .. }
                | ClientFrame::ThreadPullRequest { .. }
        )
    {
        return Err(frame);
    }
    let mut args = serde_json::to_value(&frame).unwrap_or(Value::Null);
    if let Some(obj) = args.as_object_mut() {
        obj.remove("reqId");
    }
    let frame = match pr_writes::take_read(frame, args.clone()) {
        Ok(taken) => return Ok(taken),
        Err(frame) => frame,
    };
    match frame {
        ClientFrame::GitStatus {
            req_id,
            client_request_id,
            cwd,
            thread_id,
            include_pr,
            include_branch_changes,
            refresh_upstream,
            pr_templates_base,
            pr_templates_target_parent,
            include_repository_parent,
            ..
        } => Ok(TakenRead {
            req_id,
            key: client_request_id,
            args,
            request: ForgeReadRequest::GitStatus {
                cwd: PathBuf::from(cwd.as_str()),
                thread_id,
                include_pr: include_pr == Some(true),
                include_branch_changes: include_branch_changes == Some(true),
                refresh_upstream: refresh_upstream == Some(true),
                pr_templates_base,
                pr_templates_target_parent: pr_templates_target_parent == Some(true),
                include_repository_parent: include_repository_parent == Some(true),
            },
        }),
        ClientFrame::VcsRefreshUpstream {
            req_id,
            client_request_id,
            cwd,
            thread_id,
            include_pr,
            include_branch_changes,
            ..
        } => Ok(TakenRead {
            req_id,
            key: client_request_id,
            args,
            request: ForgeReadRequest::VcsRefreshUpstream {
                cwd: PathBuf::from(cwd.as_str()),
                thread_id,
                include_pr: include_pr == Some(true),
                include_branch_changes: include_branch_changes == Some(true),
            },
        }),
        ClientFrame::ForgeProviders {
            req_id,
            client_request_id,
            cwd,
            ..
        } => Ok(TakenRead {
            req_id,
            key: client_request_id,
            args,
            request: ForgeReadRequest::ForgeProviders {
                cwd: cwd.map(|c| PathBuf::from(c.as_str())),
            },
        }),
        // `machine` naming another machine is routed there before this (ws remote_settings); one
        // naming this machine runs here.
        ClientFrame::ForgeGithubApp {
            req_id,
            client_request_id,
            action,
            host,
            ..
        } => Ok(TakenRead {
            req_id,
            key: client_request_id,
            args,
            request: ForgeReadRequest::GithubApp { action, host },
        }),
        ClientFrame::PullRequestList {
            req_id,
            client_request_id,
            cwd,
            host,
            repository,
            query,
            author,
            draft,
            review,
            checks,
            labels,
            state,
            involvement,
            limit,
            cursor,
            refresh,
            ..
        } => Ok(TakenRead {
            req_id,
            key: client_request_id,
            args,
            request: ForgeReadRequest::PullRequestList {
                cwd: PathBuf::from(cwd.as_str()),
                host,
                repository,
                query,
                author,
                draft,
                review,
                checks,
                labels,
                state,
                involvement,
                limit,
                cursor,
                refresh: refresh == Some(true),
            },
        }),
        ClientFrame::PullRequestSearch {
            req_id,
            client_request_id,
            cwd,
            host,
            relation,
            state,
            repositories,
            organizations,
            query,
            limit,
            cursor,
            refresh,
            ..
        } => Ok(TakenRead {
            req_id,
            key: client_request_id,
            args,
            request: ForgeReadRequest::PullRequestSearch {
                cwd: PathBuf::from(cwd.as_str()),
                input: PullRequestSearchInput {
                    cwd: PathBuf::from(cwd.as_str()),
                    host,
                    relation,
                    state,
                    repositories,
                    organizations,
                    query,
                    limit,
                    cursor,
                    refresh: refresh == Some(true),
                },
            },
        }),
        ClientFrame::PullRequestGet {
            req_id,
            client_request_id,
            cwd,
            pull_request,
            include_detail,
            refresh,
            ..
        } => Ok(TakenRead {
            req_id,
            key: client_request_id,
            args,
            request: ForgeReadRequest::PullRequestGet {
                cwd: PathBuf::from(cwd.as_str()),
                pull_request,
                include_detail: include_detail == Some(true),
                refresh: refresh == Some(true),
            },
        }),
        ClientFrame::ThreadPullRequest {
            req_id,
            client_request_id,
            thread_id,
            refresh,
            ..
        } => Ok(TakenRead {
            req_id,
            key: client_request_id,
            args,
            request: ForgeReadRequest::ThreadPullRequest {
                thread_id,
                refresh: refresh == Some(true),
            },
        }),
        other => pr_reads::take(other, args),
    }
}

/// Reserve `clientRequestId` and execute one forge/git read outside the host command lock.
pub async fn serve_read(host: &dyn WsHost, taken: TakenRead) -> HostFrame {
    if let Err(error) = host.reserve_read(&taken.key, taken.args).await {
        return HostFrame::command_err(taken.req_id, error);
    }
    let Some(forge) = host.forge() else {
        return HostFrame::command_err(taken.req_id, missing_forge_error(&taken.request));
    };
    match execute_read(host, &forge, taken.request).await {
        Ok(value) => HostFrame::command_ok(taken.req_id, value),
        Err(error) => HostFrame::command_err(taken.req_id, error),
    }
}

pub async fn execute_read(
    host: &dyn WsHost,
    forge: &ForgeHost,
    request: ForgeReadRequest,
) -> Result<CommandValue, CommandError> {
    execute_read_scoped(host, forge, request, None).await
}

/// A peer panel read is scoped to the thread authorized by the receiving host.
pub async fn execute_read_scoped(
    host: &dyn WsHost,
    forge: &ForgeHost,
    request: ForgeReadRequest,
    visible_thread: Option<&ThreadId>,
) -> Result<CommandValue, CommandError> {
    match request {
        ForgeReadRequest::PrWriteRead(request) => pr_writes::execute(host, forge, request).await,
        ForgeReadRequest::PrRead {
            cwd,
            thread_id,
            read,
        } => pr_reads::execute(host, forge, cwd, thread_id, read, visible_thread).await,
        ForgeReadRequest::PullRequestList {
            cwd,
            host: requested_host,
            repository,
            query,
            author,
            draft,
            review,
            checks,
            labels,
            state,
            involvement,
            limit,
            cursor,
            refresh,
        } => {
            validate_cwd_and_thread(host, cwd.clone(), None).await?;
            if !forge.serves_forge() {
                return Err(map_forge_error(ForgeHostError::Disabled(
                    "forge service is not configured on this host".into(),
                )));
            }
            let input = PullRequestListInput {
                cwd,
                host: requested_host,
                repository,
                query,
                author,
                draft,
                review,
                checks,
                labels,
                state,
                involvement,
                limit,
                cursor,
            };
            let page = if refresh {
                forge.pull_request_list_refresh(input).await
            } else {
                forge.pull_request_list(input).await
            }
            .map_err(map_list_error)?;
            Ok(CommandValue {
                pull_request_list: Some(Box::new(page)),
                ..Default::default()
            })
        }
        ForgeReadRequest::PullRequestSearch { cwd, input } => {
            validate_cwd_and_thread(host, cwd, None).await?;
            if !forge.serves_forge() {
                return Err(map_forge_error(ForgeHostError::Disabled(
                    "forge service is not configured on this host".into(),
                )));
            }
            let page = forge
                .pull_request_search(input)
                .await
                .map_err(|error| map_list_error(error.into()))?;
            Ok(CommandValue {
                pull_request_search: Some(Box::new(page)),
                ..Default::default()
            })
        }
        ForgeReadRequest::GitStatus {
            cwd,
            thread_id,
            include_pr,
            include_branch_changes,
            refresh_upstream,
            pr_templates_base,
            pr_templates_target_parent,
            include_repository_parent,
        } => {
            validate_cwd_and_thread(host, cwd.clone(), thread_id.as_ref()).await?;
            let mut status = forge
                .git_status_with_options(
                    &cwd,
                    thread_id.as_ref(),
                    GitStatusReadOptions {
                        include_pr,
                        include_branch_changes,
                        refresh_upstream,
                    },
                )
                .await
                .map_err(map_forge_error)?;
            let parent = if include_repository_parent
                || (pr_templates_target_parent && pr_templates_base.is_some())
            {
                Some(
                    forge
                        .git_repository_parent(&cwd)
                        .await
                        .map_err(map_forge_error)?,
                )
            } else {
                None
            };
            let parent_remote = if let Some(parent) = parent.as_ref() {
                forge
                    .git_repository_parent_remote(&cwd, parent)
                    .await
                    .map_err(map_forge_error)?
            } else {
                None
            };
            if let Some(base) = pr_templates_base {
                let base = (!base.is_empty()).then_some(base.as_str());
                let templates = if pr_templates_target_parent {
                    let remote = parent_remote.as_deref().ok_or_else(|| {
                        map_forge_error(ForgeHostError::Precondition(
                            "Add and fetch a remote for the fork parent before reading its templates."
                                .into(),
                        ))
                    })?;
                    forge.git_pr_templates_from_remote(&cwd, base, remote).await
                } else {
                    forge.git_pr_templates(&cwd, base).await
                };
                status.pr_templates = Some(templates.map_err(map_forge_error)?);
            }
            if include_repository_parent && let Some(parent) = parent {
                status.repository_parent_remote = parent_remote;
                status.repository_parent = Some((parent.repository, parent.parent));
            }
            Ok(CommandValue {
                git_status: Some(Box::new(status)),
                ..Default::default()
            })
        }
        ForgeReadRequest::VcsRefreshUpstream {
            cwd,
            thread_id,
            include_pr,
            include_branch_changes,
        } => {
            validate_cwd_and_thread(host, cwd.clone(), thread_id.as_ref()).await?;
            let status = forge
                .vcs_refresh_upstream(&cwd, thread_id.as_ref(), include_pr, include_branch_changes)
                .await
                .map_err(map_forge_error)?;
            Ok(CommandValue {
                git_status: Some(Box::new(status)),
                ..Default::default()
            })
        }
        ForgeReadRequest::ForgeProviders { cwd } => {
            if let Some(ref cwd_path) = cwd {
                validate_cwd_and_thread(host, cwd_path.clone(), None).await?;
            }
            let providers = forge.forge_providers(cwd).await.map_err(map_forge_error)?;
            Ok(CommandValue {
                forge_providers: Some(providers),
                ..Default::default()
            })
        }
        ForgeReadRequest::GithubApp { action, host } => {
            let Some(app) = forge.github_app() else {
                return Err(command_error(
                    Reason::NotAvailable,
                    "GitHub App sign-in is not available on this host",
                ));
            };
            let status = app.handle(action, host.as_deref()).await.map_err(|error| {
                let reason = match error {
                    GithubAppError::InvalidRequest(_) => Reason::InvalidRequest,
                    GithubAppError::NotConfigured(_) | GithubAppError::Unavailable(_) => {
                        Reason::NotAvailable
                    }
                };
                command_error(reason, error.to_string())
            })?;
            Ok(CommandValue {
                forge_github_app: Some(Box::new(status)),
                ..Default::default()
            })
        }
        ForgeReadRequest::PullRequestGet {
            cwd,
            pull_request,
            include_detail,
            refresh,
        } => {
            validate_cwd_and_thread(host, cwd.clone(), None).await?;
            let (summary, detail) = forge
                .pull_request_get(cwd, pull_request, include_detail, refresh)
                .await
                .map_err(map_forge_error)?;
            Ok(CommandValue {
                pull_request: Some(Box::new(summary)),
                pull_request_detail: detail.map(Box::new),
                ..Default::default()
            })
        }
        ForgeReadRequest::ThreadPullRequest { thread_id, refresh } => {
            let Some(card) = host.store().card(&thread_id) else {
                return Err(command_error(Reason::ThreadNotFound, "no such thread"));
            };
            if card.archived_at.is_some() {
                return Err(command_error(Reason::NotAllowed, "thread is archived"));
            }
            let thread_cwd = thread_cwd_for_card(&card).await?;
            let status = forge
                .thread_pull_request(&thread_id, thread_cwd, refresh)
                .await
                .map_err(map_forge_error)?;
            Ok(CommandValue {
                thread_pull_request: Some(Box::new(status)),
                ..Default::default()
            })
        }
    }
}
