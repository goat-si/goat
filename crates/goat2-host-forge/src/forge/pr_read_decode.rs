//! The closed check of a pull request read answer (issue, timeline, checkout info, logs, workflow
//! runs, deployments, diff and file contents), shared by every native provider that answers these reads.

use serde_json::Value;

use super::{ForgeError, ForgeRead, PrReadParams};

pub(in crate::forge) fn decode_pr_read(
    operation: &PrReadParams,
    value: Value,
) -> Result<ForgeRead, ForgeError> {
    let decoded = match operation {
        PrReadParams::Issue => {
            serde_json::from_value(value).map(|issue| ForgeRead::Issue(Box::new(issue)))
        }
        PrReadParams::IssueComments { .. } => {
            serde_json::from_value(value).map(|page| ForgeRead::IssueComments(Box::new(page)))
        }
        PrReadParams::IssueSearch { .. } => {
            serde_json::from_value(value).map(|page| ForgeRead::IssueSearch(Box::new(page)))
        }
        PrReadParams::CheckoutInfo => serde_json::from_value(value).map(ForgeRead::CheckoutInfo),
        PrReadParams::Timeline => serde_json::from_value(value).map(ForgeRead::Timeline),
        PrReadParams::ViewedFiles => serde_json::from_value(value).map(ForgeRead::ViewedFiles),
        PrReadParams::CheckLog { .. } => serde_json::from_value(value).map(ForgeRead::CheckLog),
        PrReadParams::WorkflowRuns { .. } | PrReadParams::BuildArtifacts { .. } => {
            serde_json::from_value(value).map(ForgeRead::WorkflowRuns)
        }
        PrReadParams::Deployments => {
            serde_json::from_value(value).map(|v| ForgeRead::Deployments(Box::new(v)))
        }
        PrReadParams::Diff { .. } | PrReadParams::DiffBatch { .. } => {
            serde_json::from_value(value).map(ForgeRead::Diff)
        }
        PrReadParams::Contents { .. } => {
            serde_json::from_value(value).map(ForgeRead::DiffFileContents)
        }
    }
    .map_err(|_| ForgeError::Transport)?;
    if let ForgeRead::WorkflowRuns(result) = &decoded {
        let allows_workflows = matches!(
            operation,
            PrReadParams::WorkflowRuns {
                include_workflows: true,
                run_id: None
            }
        );
        if let Some(workflows) = &result.workflows {
            if !allows_workflows
                || workflows.len() > 30
                || serde_json::to_vec(workflows).map_or(true, |body| body.len() > 128 * 1024)
                || workflows.iter().any(|workflow| {
                    workflow.id == 0
                        || workflow.id > 9_007_199_254_740_991
                        || workflow.name.is_empty()
                        || workflow.name.encode_utf16().count() > 256
                        || workflow.name.chars().any(char::is_control)
                        || workflow.inputs.len() > 10
                        || workflow.inputs.iter().any(|input| {
                            input.name.is_empty()
                                || input.name.len() > 100
                                || !input.name.bytes().enumerate().all(|(i, c)| {
                                    c.is_ascii_alphabetic()
                                        || c == b'_'
                                        || (i > 0 && (c.is_ascii_digit() || c == b'-'))
                                })
                                || input.description.encode_utf16().count() > 512
                                || input.description.chars().any(char::is_control)
                                || match input.kind {
                                    goat2_contracts::WorkflowDispatchInputKind::Choice => {
                                        input.options.as_ref().is_none_or(Vec::is_empty)
                                    }
                                    _ => input.options.is_some(),
                                }
                                || input.default_value.as_ref().is_some_and(|v| {
                                    v.encode_utf16().count() > 1024
                                        || v.chars().any(char::is_control)
                                })
                                || input.options.as_ref().is_some_and(|v| {
                                    v.len() > 50
                                        || v.iter().any(|option| {
                                            option.encode_utf16().count() > 256
                                                || option.chars().any(char::is_control)
                                        })
                                })
                        })
                })
            {
                return Err(ForgeError::Transport);
            }
        } else if allows_workflows {
            return Err(ForgeError::Transport);
        }
    }
    if let ForgeRead::Deployments(value) = &decoded {
        let valid_id = |id: u64| id > 0 && id <= 9_007_199_254_740_991;
        let valid_text = |s: &str| {
            !s.is_empty() && s.trim() == s && s.len() <= 256 && !s.chars().any(char::is_control)
        };
        if !(40..=64).contains(&value.head_sha.len())
            || !value.head_sha.bytes().all(|byte| byte.is_ascii_hexdigit())
            || value.deployments.len() > 30
            || value.pending_reviews.len() > 30
            || value
                .deployments
                .iter()
                .map(|item| item.id)
                .collect::<std::collections::HashSet<_>>()
                .len()
                != value.deployments.len()
            || !value.deployments.iter().all(|item| {
                valid_id(item.id)
                    && valid_text(&item.environment)
                    && item.state.as_deref().is_none_or(valid_text)
                    && item.environment_url.as_deref().is_none_or(|s| {
                        s.len() <= 2048
                            && url::Url::parse(s).ok().is_some_and(|url| {
                                url.scheme() == "https"
                                    && url.username().is_empty()
                                    && url.password().is_none()
                            })
                    })
            })
            || !value.pending_reviews.iter().all(|review| {
                valid_id(review.run_id)
                    && !review.environments.is_empty()
                    && review.environments.len() <= 30
                    && review
                        .environments
                        .iter()
                        .all(|env| valid_id(env.id) && valid_text(&env.name))
            })
        {
            return Err(ForgeError::Transport);
        }
        let mut seen = std::collections::HashSet::new();
        for review in &value.pending_reviews {
            for environment in &review.environments {
                if !seen.insert((review.run_id, environment.id)) {
                    return Err(ForgeError::Transport);
                }
            }
        }
    }
    if let ForgeRead::Timeline(activity) = &decoded {
        let comments = activity
            .review_threads
            .iter()
            .flat_map(|thread| &thread.comments)
            .chain(
                activity
                    .overview_threads
                    .iter()
                    .flatten()
                    .flat_map(|thread| &thread.comments),
            );
        let mut used = 0usize;
        for hunk in comments.filter_map(|comment| comment.diff_hunk.as_ref()) {
            let bytes = serde_json::to_string(hunk)
                .map_err(|_| ForgeError::Transport)?
                .len();
            used = used.checked_add(bytes + 96).ok_or(ForgeError::Transport)?;
            if used > 128 * 1024 {
                return Err(ForgeError::Transport);
            }
        }
    }
    Ok(decoded)
}
