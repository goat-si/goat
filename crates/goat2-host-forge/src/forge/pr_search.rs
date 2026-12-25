//! Cross-repository pull request search (lane L5, docs/design/forge-cross-repo-search.md).
use super::*;
use crate::forge::PullRequestSearchRef;

pub struct PullRequestSearchInput {
    pub cwd: PathBuf,
    /// Defaults to `github.com`.
    pub host: Option<String>,
    pub relation: goat2_contracts::PullRequestSearchRelation,
    pub state: goat2_contracts::PullRequestListState,
    pub repositories: Option<Vec<String>>,
    pub organizations: Option<Vec<String>>,
    pub query: Option<String>,
    pub limit: u8,
    pub cursor: Option<goat2_contracts::PullRequestSearchCursor>,
    /// Bypass the 30 s credential-scoped cache.
    pub refresh: bool,
}

impl ForgeHost {
    /// One bounded search page under the host's admitted credential for that forge host. The
    /// credential lookup and its error mapping are the same as `pull_request_list`.
    pub async fn pull_request_search(
        &self,
        input: PullRequestSearchInput,
    ) -> Result<goat2_contracts::PullRequestSearchResult, ForgeError> {
        let PullRequestSearchInput {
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
        } = input;
        if !cwd.is_absolute() || !(1..=50).contains(&limit) {
            return Err(ForgeError::BadRequest);
        }
        let host = host
            .unwrap_or_else(|| "github.com".to_owned())
            .to_ascii_lowercase();
        let service = self.service.as_ref().ok_or(ForgeError::Unavailable)?;
        let (source, _) = self
            .resolve_credential_source_typed(Some(&host), None)
            .await
            .map_err(|error| match error {
                SourceFailure::Host(ForgeHostError::Unavailable(message))
                    if message == "forge credential unavailable"
                        || message == "forge credential store is unavailable" =>
                {
                    ForgeError::Unavailable
                }
                SourceFailure::Host(_) => ForgeError::Unauthenticated,
                SourceFailure::Cli(CliCredentialProblem::InvalidHost) => ForgeError::BadRequest,
                SourceFailure::Cli(
                    CliCredentialProblem::GhMissing { .. }
                    | CliCredentialProblem::NotSignedIn { .. }
                    | CliCredentialProblem::Rejected { .. },
                ) => ForgeError::Unauthenticated,
                SourceFailure::Cli(CliCredentialProblem::Unreachable { .. }) => {
                    ForgeError::Transport
                }
                SourceFailure::Cli(
                    CliCredentialProblem::Failed { .. } | CliCredentialProblem::Fenced { .. },
                ) => ForgeError::Unavailable,
                // A chosen gh account that is not available fails closed (no fallback to gh's active one).
                SourceFailure::Cli(CliCredentialProblem::ChosenAccountUnavailable { .. }) => {
                    ForgeError::Unauthenticated
                }
                SourceFailure::Azure(
                    AzureCredentialProblem::NotApplicable
                    | AzureCredentialProblem::AzMissing { .. }
                    | AzureCredentialProblem::NotSignedIn { .. }
                    | AzureCredentialProblem::Rejected { .. },
                ) => ForgeError::Unauthenticated,
                SourceFailure::Azure(AzureCredentialProblem::Unreachable { .. }) => {
                    ForgeError::Transport
                }
                SourceFailure::Azure(
                    AzureCredentialProblem::Failed { .. } | AzureCredentialProblem::Fenced { .. },
                ) => ForgeError::Unavailable,
            })?;
        let request = PullRequestSearchRef {
            cwd,
            host,
            relation,
            state,
            repositories,
            organizations,
            query: query.map(|q| q.trim().to_owned()).filter(|q| !q.is_empty()),
            limit,
            cursor,
        };
        match service
            .read_search_scoped(
                request,
                ExecutionContext {
                    execution: LOCAL_EXECUTION_CONTEXT.into(),
                    operation: ForgeOperation::PullRequestSearch,
                },
                source,
                refresh,
            )
            .await?
        {
            ForgeRead::Search(page) => Ok(*page),
            _ => Err(ForgeError::Transport),
        }
    }
}
