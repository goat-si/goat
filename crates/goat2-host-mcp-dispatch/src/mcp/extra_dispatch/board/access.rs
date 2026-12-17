//! Who the caller is on a board: its principal and partition, the owner's tree, lazy creation and
//! enrolment, the explicit-join gate, and the history boundary on replays and their errors.

use std::collections::HashSet;

use goat2_contracts::{
    BoardErrorCode, BoardId, BoardMembersInput, BoardMembership, BoardMembershipOrigin,
    BoardTrustPartition, ThreadCard, ThreadId,
};
use goat2_host_ports::board::{
    AuthenticatedPrincipal, BoardCaller, BoardEffectiveWakePolicy, BoardError, BoardServiceError,
    BoardServiceResult, BoardStore, BoardTool,
};

use crate::api::Caller;
use crate::core::Host;

/// Serialises the membership changes MCP makes (implicit enrolment, join, leave) host-wide.
pub(super) static MEMBERSHIP: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// How many threads the explicit-join gate visits walking up display and lineage links.
const TREE_WALK_MAX: usize = 256;

const CROSS_PARTITION: &str = "the calling thread is in another trust partition than this board";

/// The caller as the host resolved it for one board.
pub(super) struct Access {
    pub(super) principal: BoardCaller,
    pub(super) board: BoardId,
    pub(super) owner: ThreadId,
    card: ThreadCard,
    pub(super) partition: BoardTrustPartition,
}

/// The trust partition of a thread on this host
/// ([goat2_host_core::bot::capabilities::board_partition]).
pub(super) fn partition_of(host: &Host, thread: &ThreadId) -> BoardTrustPartition {
    goat2_host_core::bot::capabilities::board_partition(host, thread)
}

fn forbidden(message: &str) -> BoardServiceError {
    BoardError::Forbidden(message.to_owned()).into()
}

impl Access {
    /// The caller's principal from the authenticated thread and its card.
    pub(super) fn resolve(
        host: &Host,
        caller: &Caller,
        board: &BoardId,
    ) -> BoardServiceResult<Self> {
        let owner = board.owner_thread_id().ok_or(BoardError::NotFound)?;
        let card = host
            .store()
            .card(&caller.thread_id)
            .ok_or_else(|| forbidden("the calling thread has no card on this host"))?;
        let partition = partition_of(host, &caller.thread_id);
        Ok(Self {
            principal: AuthenticatedPrincipal::thread(caller.thread_id.clone(), partition),
            board: board.clone(),
            owner,
            card,
            partition,
        })
    }

    fn thread(&self) -> &ThreadId {
        &self.card.id
    }

    pub(super) fn is_owner(&self) -> bool {
        self.thread() == &self.owner
    }

    /// A direct execution child of the owner (`parent`, a local launch or `launchedBy`). The sidebar's
    /// `organizedParentThreadId` never counts.
    fn is_direct_child(&self, host: &Host) -> bool {
        !self.is_owner() && host.is_owned_child_or_launch(&self.owner, &self.card)
    }

    /// Every membership the board ever had, or None when the board does not exist.
    async fn roster(&self, host: &Host) -> BoardServiceResult<Option<Vec<BoardMembership>>> {
        let board = self.board.clone();
        host.board()
            .with_store(move |store| {
                let input = BoardMembersInput {
                    board_id: board,
                    include_inactive: true,
                };
                match store.members(&AuthenticatedPrincipal::System, &input) {
                    Ok(result) => Ok(Some(result.members)),
                    Err(BoardError::NotFound) => Ok(None),
                    Err(error) => Err(error),
                }
            })
            .await
    }

    /// The board's partition: its owner membership's, else the owner thread's.
    fn board_partition(&self, host: &Host, roster: &[BoardMembership]) -> BoardTrustPartition {
        roster
            .iter()
            .find(|member| member.origin == BoardMembershipOrigin::Owner)
            .map(|member| member.trust_partition)
            .unwrap_or_else(|| partition_of(host, &self.owner))
    }

    /// Creates the owner's board for the owner or a direct child, and enrols a direct child that was
    /// never a member. A child that left is not enrolled again (it joins explicitly). Run under
    /// [MEMBERSHIP].
    pub(super) async fn ensure_tree_membership(&self, host: &Host) -> BoardServiceResult<()> {
        let direct_child = self.is_direct_child(host);
        if !self.is_owner() && !direct_child {
            return Ok(());
        }
        let roster = match self.roster(host).await? {
            Some(roster) => roster,
            None => {
                self.create_board(host).await?;
                self.roster(host).await?.unwrap_or_default()
            }
        };
        if !direct_child {
            return Ok(());
        }
        if self.board_partition(host, &roster) != self.partition {
            return Err(forbidden(CROSS_PARTITION));
        }
        if roster
            .iter()
            .any(|member| member.thread_key == *self.thread())
        {
            return Ok(());
        }
        let (board, child, partition) = (self.board.clone(), self.thread().clone(), self.partition);
        let mut member = host
            .board()
            .with_store(move |store| store.add_child(&board, &child, partition))
            .await?;
        self.decorate(host, &mut member).await
    }

    pub(super) async fn decorate(
        &self,
        host: &Host,
        member: &mut BoardMembership,
    ) -> BoardServiceResult<()> {
        if self.partition == BoardTrustPartition::External {
            return Ok(());
        }
        let name = goat2_host_ports::board::local_board_host(host);
        let alias = member
            .alias
            .is_none()
            .then(|| {
                self.card
                    .title
                    .split(|c: char| !c.is_ascii_alphanumeric())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("-")
                    .to_ascii_lowercase()
            })
            .filter(|s| s.len() <= 32 && s.as_bytes().first().is_some_and(u8::is_ascii_alphabetic));
        let (board, id) = (self.board.clone(), member.member_id.clone());
        let label = name.clone();
        let assigned = host
            .board()
            .with_store(move |store| {
                store.set_member_host(&board, &id, Some(label))?;
                if alias.is_some() {
                    match store.set_member_alias(&board, &id, alias.clone()) {
                        // The title can be reserved, in use or recently released. An automatic alias is optional.
                        Err(BoardError::InvalidInput(_)) => return Ok(None),
                        result => result?,
                    }
                }
                Ok(alias)
            })
            .await?;
        member.host_name = Some(name);
        if assigned.is_some() {
            member.alias = assigned;
        }
        Ok(())
    }

    /// Creates the owner's board in the owner's partition. A direct child creates it only when it is
    /// in that partition itself.
    async fn create_board(&self, host: &Host) -> BoardServiceResult<()> {
        let owner_partition = if self.is_owner() {
            self.partition
        } else {
            if host.store().card(&self.owner).is_none() {
                return Err(BoardError::NotFound.into());
            }
            let owner_partition = partition_of(host, &self.owner);
            if owner_partition != self.partition {
                return Err(forbidden(CROSS_PARTITION));
            }
            owner_partition
        };
        // board_only unless the creating child's link to the owner is escalation_only.
        let link = (self.card.parent.as_ref()).filter(|parent| parent.thread_id == self.owner);
        let wake = BoardEffectiveWakePolicy::for_new_board(link.map(|parent| &parent.wake_policy));
        host.board()
            .create_board(self.owner.clone(), owner_partition, wake)
            .await?;
        Ok(())
    }

    /// The explicit-join gate. The owner and direct children are enrolled as for any other tool.
    /// Anyone else must be in the owner's tree (its display parent chain or its execution lineage
    /// reaches the owner), in the board's partition, and must already hold what a membership gives:
    /// the owner's history (the `thread.read` rule) and messaging a thread that does not run above
    /// its own runtime mode (the `thread.send` / `thread.organize` rule). A display parent alone is no
    /// authority: an agent may set its own. Only a caller that passed every check creates an owner's
    /// board that does not exist yet (#6220: the owner may never have used it); a refused join
    /// creates nothing. Run under [MEMBERSHIP].
    pub(super) async fn prepare_join(
        &self,
        host: &Host,
        caller: &Caller,
    ) -> BoardServiceResult<()> {
        if self.is_owner() || self.is_direct_child(host) {
            return self.ensure_tree_membership(host).await;
        }
        if !self.in_owner_tree(host) {
            return Err(forbidden(
                "only a thread placed under the board's owner can join its board",
            ));
        }
        crate::core::cross_thread_access::authorize_history_access(
            host,
            caller,
            &self.owner,
            false,
            false,
        )
        .await
        .map_err(|refusal| forbidden(&refusal.message))?;
        let owner = host.store().card(&self.owner).ok_or(BoardError::NotFound)?;
        if crate::bot::routing::exceeds(&self.card.engine.runtime_mode, &owner.engine.runtime_mode)
        {
            return Err(forbidden(
                "the board's owner runs in a higher runtime mode than the calling thread",
            ));
        }
        let roster = match self.roster(host).await? {
            Some(roster) => roster,
            None => {
                // Refuses a caller in another partition than the owner before writing anything.
                self.create_board(host).await?;
                self.roster(host).await?.ok_or(BoardError::NotFound)?
            }
        };
        if self.board_partition(host, &roster) != self.partition {
            return Err(forbidden(CROSS_PARTITION));
        }
        Ok(())
    }

    /// Whether the owner is above the caller by `organizedParentThreadId`, `parent` or a local
    /// `launchedBy`, on this host.
    fn in_owner_tree(&self, host: &Host) -> bool {
        let mut seen = HashSet::new();
        let mut pending = vec![self.card.clone()];
        while let Some(card) = pending.pop() {
            if seen.len() >= TREE_WALK_MAX || !seen.insert(card.id.clone()) {
                continue;
            }
            let mut ups: Vec<ThreadId> = Vec::new();
            if let Some(Some(display)) = &card.organized_parent_thread_id {
                ups.push(display.clone());
            }
            if let Some(parent) = &card.parent {
                ups.push(parent.thread_id.clone());
            }
            if let Some(launch) = card
                .launched_by
                .as_ref()
                .filter(|l| l.environment_id.is_none())
            {
                ups.push(ThreadId::new(launch.thread_id.as_str()));
            }
            for up in ups {
                if up == self.owner {
                    return true;
                }
                if let Some(next) = host.store().card(&up) {
                    pending.push(next);
                }
            }
        }
        false
    }

    /// The caller's current active membership, if any.
    async fn current_membership(&self, host: &Host) -> BoardServiceResult<Option<BoardMembership>> {
        Ok(self.roster(host).await?.and_then(|roster| {
            roster
                .into_iter()
                .find(|member| member.active && member.thread_key == *self.thread())
        }))
    }

    /// A replayed post is shown only when its event is not older than the caller's current join.
    pub(super) async fn check_replay_visible(
        &self,
        host: &Host,
        seq: u64,
    ) -> BoardServiceResult<()> {
        match self.current_membership(host).await? {
            Some(member) if seq >= member.joined_at_seq => Ok(()),
            _ => Err(BoardError::HistoryBlocked.into()),
        }
    }

    /// Keeps a post's replay errors from naming an event the caller's current membership cannot see.
    /// The service body carries no seq for them, so for a membership that is not the thread's first
    /// full-history one (an explicit join, or any membership after a leave) `event_compacted` becomes
    /// `history_blocked` and `idempotency_conflict` drops its event id.
    pub(super) async fn screen_error(
        &self,
        host: &Host,
        tool: BoardTool,
        mut error: BoardServiceError,
    ) -> BoardServiceError {
        let code = error.code();
        if tool != BoardTool::Post
            || !matches!(
                code,
                BoardErrorCode::EventCompacted | BoardErrorCode::IdempotencyConflict
            )
        {
            return error;
        }
        let rejoined = match self.current_membership(host).await {
            Ok(Some(member)) => member.joined_at_seq > 1 || member.membership_generation > 1,
            // No current membership (or it cannot be read): name nothing.
            _ => true,
        };
        if !rejoined {
            return error;
        }
        if code == BoardErrorCode::EventCompacted {
            return BoardError::HistoryBlocked.into();
        }
        error.body.event_id = None;
        error
    }
}
