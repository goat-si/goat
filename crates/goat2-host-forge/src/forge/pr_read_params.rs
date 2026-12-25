//! What a pull request read asks for.

use super::ForgeOperation;

/// All parameters that affect a PR read belong to its flight and cache key.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PrReadParams {
    Issue,
    CheckoutInfo,
    Timeline,
    ViewedFiles,
    CheckLog {
        check_url: String,
    },
    WorkflowRuns {
        run_id: Option<u64>,
        include_workflows: bool,
    },
    /// Build artifacts of the pull request's workflow runs, answered as [super::ForgeRead::WorkflowRuns].
    BuildArtifacts {
        query: goat2_contracts::PullRequestArtifactQuery,
    },
    Deployments,
    Diff {
        cursor: Option<String>,
        commit: Option<String>,
        path: Option<String>,
        revision: Option<(String, String)>,
    },
    /// A page of the changed files with large patches left out, or with paths the patches of some
    /// of them. A provider without it answers unavailable. Answered as [super::ForgeRead::Diff].
    DiffBatch {
        cursor: Option<String>,
        paths: Option<Vec<String>>,
    },
    Contents {
        commit: Option<String>,
        change_type: String,
        old_path: String,
        new_path: String,
    },
    IssueComments {
        page: u16,
    },
    IssueSearch {
        input: goat2_contracts::IssueSearchInput,
    },
}

impl PrReadParams {
    pub(in crate::forge) fn operation(&self) -> ForgeOperation {
        match self {
            Self::Issue => ForgeOperation::IssueGet,
            Self::IssueComments { .. } => ForgeOperation::IssueComments,
            Self::IssueSearch { .. } => ForgeOperation::IssueSearch,
            Self::CheckoutInfo => ForgeOperation::PullRequestCheckoutInfo,
            Self::Timeline => ForgeOperation::PullRequestTimeline,
            Self::ViewedFiles => ForgeOperation::PullRequestViewedFiles,
            Self::CheckLog { .. } => ForgeOperation::PullRequestCheckLog,
            Self::WorkflowRuns { .. } | Self::BuildArtifacts { .. } => {
                ForgeOperation::PullRequestWorkflowRuns
            }
            Self::Deployments => ForgeOperation::PullRequestDeployments,
            Self::Diff { .. } | Self::DiffBatch { .. } => ForgeOperation::PullRequestDiff,
            Self::Contents { .. } => ForgeOperation::PullRequestDiffFileContents,
        }
    }
}
