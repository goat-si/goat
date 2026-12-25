//! PR read dispatch, adapted from v1 apps/server/src/ws.ts:2564-2600.
use super::*;

pub enum PrRead {
    Issue(goat2_contracts::PullRequestRef),
    IssueComments(goat2_contracts::PullRequestRef, u16),
    IssueSearch(goat2_contracts::IssueSearchInput),
    Timeline(goat2_contracts::PullRequestRef),
    ViewedFiles(goat2_contracts::PullRequestRef),
    CheckLog(goat2_contracts::PullRequestRef, String),
    WorkflowRuns(goat2_contracts::PullRequestRef, Option<u64>, bool),
    BuildArtifacts(
        goat2_contracts::PullRequestRef,
        goat2_contracts::PullRequestArtifactQuery,
    ),
    Deployments(goat2_contracts::PullRequestRef),
    Diff(goat2_contracts::PullRequestDiffArgs),
    Contents(goat2_contracts::PullRequestDiffFileContentsArgs),
    LinkedThreads(goat2_contracts::PullRequestRef),
}

#[allow(clippy::result_large_err)]
pub fn take(frame: ClientFrame, args: Value) -> Result<TakenRead, ClientFrame> {
    let (req_id, key, cwd, thread_id, read) = match frame {
        ClientFrame::IssueSearch {
            req_id,
            client_request_id,
            cwd,
            input,
            thread_id,
            ..
        } => (
            req_id,
            client_request_id,
            cwd,
            thread_id,
            PrRead::IssueSearch(input),
        ),
        ClientFrame::IssueComments {
            req_id,
            client_request_id,
            cwd,
            issue,
            page,
            thread_id,
            ..
        } => (
            req_id,
            client_request_id,
            cwd,
            thread_id,
            PrRead::IssueComments(issue.into(), page),
        ),
        ClientFrame::PullRequestDeployments {
            req_id,
            client_request_id,
            cwd,
            pull_request,
            thread_id,
            ..
        } => (
            req_id,
            client_request_id,
            cwd,
            thread_id,
            PrRead::Deployments(pull_request),
        ),
        ClientFrame::IssueGet {
            req_id,
            client_request_id,
            cwd,
            issue,
            thread_id,
            ..
        } => (
            req_id,
            client_request_id,
            cwd,
            thread_id,
            PrRead::Issue(issue.into()),
        ),
        ClientFrame::PullRequestWorkflowRuns {
            req_id,
            client_request_id,
            cwd,
            pull_request,
            run_id,
            include_workflows,
            artifacts,
            thread_id,
            ..
        } => (
            req_id,
            client_request_id,
            cwd,
            thread_id,
            match artifacts {
                Some(query) => PrRead::BuildArtifacts(pull_request, query),
                None => {
                    PrRead::WorkflowRuns(pull_request, run_id, include_workflows.unwrap_or(false))
                }
            },
        ),
        ClientFrame::PullRequestCheckLog {
            req_id,
            client_request_id,
            cwd,
            pull_request,
            check_url,
            thread_id,
            ..
        } => (
            req_id,
            client_request_id,
            cwd,
            thread_id,
            PrRead::CheckLog(pull_request, check_url),
        ),
        ClientFrame::PullRequestTimeline {
            req_id,
            client_request_id,
            cwd,
            pull_request,
            thread_id,
            ..
        } => (
            req_id,
            client_request_id,
            cwd,
            thread_id,
            PrRead::Timeline(pull_request),
        ),
        ClientFrame::PullRequestViewedFiles {
            req_id,
            client_request_id,
            cwd,
            pull_request,
            thread_id,
            ..
        } => (
            req_id,
            client_request_id,
            cwd,
            thread_id,
            PrRead::ViewedFiles(pull_request),
        ),
        ClientFrame::PullRequestLinkedThreads {
            req_id,
            client_request_id,
            cwd,
            pull_request,
            thread_id,
            ..
        } => (
            req_id,
            client_request_id,
            cwd,
            thread_id,
            PrRead::LinkedThreads(pull_request),
        ),
        ClientFrame::PullRequestDiff {
            req_id,
            client_request_id,
            cwd,
            pull_request,
            thread_id,
            cursor,
            commit,
            path,
            revision,
            merge_proof,
            patches_deferred,
            paths,
            ..
        } => (
            req_id,
            client_request_id,
            cwd,
            thread_id,
            PrRead::Diff(goat2_contracts::PullRequestDiffArgs {
                reference: pull_request,
                cursor,
                commit,
                path,
                revision,
                merge_proof,
                patches_deferred,
                paths,
            }),
        ),
        ClientFrame::PullRequestDiffFileContents {
            req_id,
            client_request_id,
            cwd,
            pull_request,
            thread_id,
            commit,
            change_type,
            old_path,
            new_path,
            ..
        } => (
            req_id,
            client_request_id,
            cwd,
            thread_id,
            PrRead::Contents(goat2_contracts::PullRequestDiffFileContentsArgs {
                reference: pull_request,
                commit,
                change_type,
                old_path,
                new_path,
            }),
        ),
        other => return Err(other),
    };
    Ok(TakenRead {
        req_id,
        key,
        args,
        request: ForgeReadRequest::PrRead {
            cwd: PathBuf::from(cwd.as_str()),
            thread_id,
            read,
        },
    })
}

pub async fn execute(
    host: &dyn WsHost,
    forge: &ForgeHost,
    cwd: PathBuf,
    thread_id: Option<ThreadId>,
    read: PrRead,
    visible_thread: Option<&ThreadId>,
) -> Result<CommandValue, CommandError> {
    validate_cwd_and_thread(host, cwd.clone(), thread_id.as_ref()).await?;
    let mut result = CommandValue::default();
    match read {
        PrRead::IssueSearch(input) => {
            result.issue_search = Some(Box::new(
                forge
                    .issue_search(cwd, input)
                    .await
                    .map_err(map_forge_error)?,
            ));
        }
        PrRead::IssueComments(reference, page) => {
            result.issue_comments = Some(Box::new(
                forge
                    .issue_comments(cwd, reference, page)
                    .await
                    .map_err(map_forge_error)?,
            ));
        }
        PrRead::Deployments(reference) => {
            result.pull_request_deployments = Some(Box::new(
                forge
                    .pull_request_deployments(cwd, reference)
                    .await
                    .map_err(map_forge_error)?,
            ));
        }
        PrRead::Issue(reference) => {
            result.issue = Some(Box::new(
                forge
                    .issue_get(cwd, reference)
                    .await
                    .map_err(map_forge_error)?,
            ));
        }
        PrRead::WorkflowRuns(reference, run_id, include_workflows) => {
            result.pull_request_workflow_runs = Some(Box::new(
                forge
                    .pull_request_workflow_runs(cwd, reference, run_id, include_workflows)
                    .await
                    .map_err(map_forge_error)?,
            ));
        }
        PrRead::BuildArtifacts(reference, query) => {
            result.pull_request_workflow_runs = Some(Box::new(
                forge
                    .pull_request_build_artifacts(cwd, reference, query)
                    .await
                    .map_err(map_forge_error)?,
            ));
        }
        PrRead::CheckLog(reference, check_url) => {
            result.pull_request_check_log = Some(Box::new(
                forge
                    .pull_request_check_log(cwd, reference, check_url)
                    .await
                    .map_err(map_forge_error)?,
            ));
        }
        PrRead::ViewedFiles(reference) => {
            result.pull_request_viewed_files = Some(Box::new(
                forge
                    .pull_request_viewed_files(cwd, reference)
                    .await
                    .map_err(map_forge_error)?,
            ));
        }
        PrRead::Timeline(reference) => {
            result.pull_request_timeline = Some(Box::new(
                forge
                    .pull_request_timeline(cwd, reference)
                    .await
                    .map_err(map_forge_error)?,
            ))
        }
        PrRead::Diff(args) => {
            result.pull_request_diff = Some(Box::new(
                forge
                    .pull_request_diff(cwd, args)
                    .await
                    .map_err(map_forge_error)?,
            ))
        }
        PrRead::Contents(args) => {
            result.pull_request_diff_file_contents = Some(Box::new(
                forge
                    .pull_request_diff_file_contents(cwd, args)
                    .await
                    .map_err(map_forge_error)?,
            ))
        }
        PrRead::LinkedThreads(reference) => {
            let mut threads: Vec<_> = forge
                .pull_request_linked_threads(&reference)
                .into_iter()
                .filter(|id| visible_thread.is_none_or(|visible| visible == id))
                .filter_map(|id| {
                    let card = host.store().card(&id)?;
                    let updated_at = card.updated_at.clone();
                    Some((
                        updated_at,
                        goat2_contracts::PullRequestLinkedThread {
                            id,
                            project_id: card.project_id,
                            title: card.title,
                            archived_at: card.archived_at,
                            // v1 apps/server/src/pullRequest/linkedThreads.ts:40-41.
                            settled: Some(
                                card.settled_at.is_some()
                                    || card.settled_override
                                        == Some(goat2_contracts::SettledOverride::Settled),
                            ),
                        },
                    ))
                })
                .collect();
            // v1 linkedThreads.ts:47-56 sorts newest first; the host's id ordering breaks ties.
            threads.sort_by(|a, b| b.0.cmp(&a.0));
            result.pull_request_linked_threads =
                Some(Box::new(goat2_contracts::PullRequestLinkedThreads {
                    threads: threads.into_iter().map(|(_, thread)| thread).collect(),
                }));
        }
    }
    Ok(result)
}
