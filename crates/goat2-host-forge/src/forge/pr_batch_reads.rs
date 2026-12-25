//! Pull request reads of several files at once and of build artifacts.
use super::*;
use crate::forge::PrReadParams;

impl ForgeHost {
    /// A patchesDeferred or paths read. A forge without file lists answers patchesDeferred with an
    /// ordinary diff page, which has no files.
    pub(super) async fn pull_request_diff_batch(
        &self,
        cwd: PathBuf,
        args: goat2_contracts::PullRequestDiffArgs,
    ) -> Result<goat2_contracts::PullRequestDiffResult, ForgeHostError> {
        let batch = PrReadParams::DiffBatch {
            cursor: args.cursor.clone(),
            paths: args.paths.clone(),
        };
        let first = self
            .pr_read_typed(cwd.clone(), args.reference.clone(), batch)
            .await?;
        let read = match first {
            Err(ForgeError::Unavailable) if args.paths.is_none() => {
                let page = PrReadParams::Diff {
                    cursor: args.cursor,
                    commit: None,
                    path: None,
                    revision: None,
                };
                self.pr_read(cwd, args.reference, page).await?
            }
            Err(ForgeError::Invalidated) => {
                return Err(ForgeHostError::RetryablePrecondition(
                    "The pull request or the forge sign-in changed during the read. List the files again."
                        .into(),
                ));
            }
            read => read?,
        };
        match read {
            ForgeRead::Diff(mut value) => {
                value.merge_proof = None;
                Ok(value)
            }
            _ => Err(ForgeHostError::Failed(
                "unexpected forge diff response".into(),
            )),
        }
    }

    pub async fn pull_request_build_artifacts(
        &self,
        cwd: PathBuf,
        reference: goat2_contracts::PullRequestRef,
        query: goat2_contracts::PullRequestArtifactQuery,
    ) -> Result<goat2_contracts::PullRequestWorkflowRuns, ForgeHostError> {
        if !query.is_valid() {
            return Err(ForgeHostError::InvalidRequest(
                "invalid artifact query".into(),
            ));
        }
        let params = PrReadParams::BuildArtifacts { query };
        match self.pr_read(cwd, reference, params).await? {
            ForgeRead::WorkflowRuns(value) => Ok(value),
            _ => Err(ForgeHostError::Failed(
                "unexpected build artifacts response".into(),
            )),
        }
    }
}

#[cfg(test)]
#[path = "pr_batch_reads_tests.rs"]
mod tests;
