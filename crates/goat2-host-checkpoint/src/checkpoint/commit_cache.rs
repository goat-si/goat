use super::{CheckpointService, GitError, IndexTurn, local_commits};
use goat2_contracts::{LocalGitCommitList, ThreadId};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The enclosing index entry supplies the end checkpoint OID. The start OID distinguishes
/// a rebuilt or replaced start ref at the same turn number.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TurnCommits {
    from: String,
    head_sha: Option<String>,
    list: LocalGitCommitList,
}

impl TurnCommits {
    pub(super) async fn read(cwd: &Path, from: &str, to: &str) -> Result<Self, GitError> {
        let (head_sha, list) = local_commits::turn_commits(cwd, from, to).await?;
        Ok(Self {
            from: from.to_owned(),
            head_sha,
            list,
        })
    }
}

impl CheckpointService {
    pub(super) async fn cached_turn_commits(
        &self,
        thread: &ThreadId,
        cwd: &Path,
        entry: &IndexTurn,
        from: &str,
        to: &str,
    ) -> Result<LocalGitCommitList, GitError> {
        if let Some(saved) = &entry.local_commits
            && saved.from == from
            && entry.commit.as_deref() == Some(to)
        {
            return Ok(saved.list.clone());
        }
        let saved = TurnCommits::read(cwd, from, to).await?;
        let list = saved.list.clone();
        self.update_index(thread, |index| {
            if let Some(current) = index.turns.iter_mut().find(|current| {
                current.turn == entry.turn
                    && current.run_id == entry.run_id
                    && current.start == entry.start
                    && current.commit.as_deref() == Some(to)
            }) {
                current.local_commits = Some(saved);
            }
        });
        Ok(list)
    }
}
