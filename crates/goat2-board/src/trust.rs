//! Trust partitions. Text from an external member is stamped as untrusted data, and no board event
//! except the person's own grants skill, approval or screen authority.

use crate::{AuthenticatedPrincipal, BoardError, BoardResult};
use goat2_contracts::{
    BoardEvent, BoardEventKind, BoardPrincipal, BoardProvenance, BoardTrustPartition,
};
pub fn provenance_for(principal: &AuthenticatedPrincipal) -> BoardProvenance {
    match principal {
        AuthenticatedPrincipal::Thread {
            partition: BoardTrustPartition::External,
            ..
        } => BoardProvenance::UntrustedData {
            source: "external_channel".into(),
        },
        _ => BoardProvenance::Trusted,
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventAuthority {
    pub may_invoke_skills: bool,
    pub may_grant_approval: bool,
    pub may_drive_screen: bool,
}
pub fn authority_of(event: &BoardEvent) -> EventAuthority {
    let allowed = matches!(event.author, BoardPrincipal::Person)
        && matches!(event.provenance, BoardProvenance::Trusted)
        && event.kind != BoardEventKind::System;
    EventAuthority {
        may_invoke_skills: allowed,
        may_grant_approval: allowed,
        may_drive_screen: allowed,
    }
}
pub fn check_join_partition(
    board_partition: BoardTrustPartition,
    member_partition: BoardTrustPartition,
) -> BoardResult<()> {
    if board_partition == BoardTrustPartition::External
        && member_partition == BoardTrustPartition::Personal
    {
        Err(BoardError::Forbidden(
            "personal member cannot join external board".into(),
        ))
    } else {
        Ok(())
    }
}
