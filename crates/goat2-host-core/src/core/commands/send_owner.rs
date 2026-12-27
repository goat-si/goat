//! Admission of a person's SendInput. The caller supplies an expectation only.
//! The local applied view decides readiness, roster membership and which machine owns it.

use goat2_contracts::{ExpectedPoolOwner, PoolOwner, PoolOwnerPhase, ThreadId, ThreadKind};

use super::{Host, Reason, Refusal, WsHost};
use goat2_host_ports::bot::brain_fence::HubNow;

fn matches_owner(owner: &PoolOwner, expected: &ExpectedPoolOwner, destination: &str) -> bool {
    owner.v == 1
        && owner.phase == PoolOwnerPhase::Ready
        && owner.node_id == destination
        && owner.node_id == expected.node_id
        && owner.cluster_id == expected.cluster_id
        && owner.generation == expected.generation
        && owner.roster_revision == expected.roster_revision
}

/// [unavailable] for a chat whose Hub is known: a Hub that moves or is locked says so. The mailbox
/// logs the refusals that got past here.
fn not_ready(host: &Host) -> Refusal {
    let now = host.hub_now();
    tracing::warn!(
        ?now,
        waited_ms = 0,
        "Hub refused a person's message to a bot"
    );
    match now {
        HubNow::Ready => unavailable(),
        now => Refusal::passing(Reason::NotAvailable, now.refusal("")),
    }
}

fn unavailable() -> Refusal {
    Refusal::passing(
        Reason::NotAvailable,
        "The Hub or its bot list changed or is unavailable. Reopen the chat before sending.",
    )
}

/// Before forwarding attachments or clearing the outer machine scope, bind it to the
/// selected Hub. Ordinary peer thread commands retain their existing admission path.
pub(super) fn check_forwarded_owner(
    host: &Host,
    destination: &str,
    expected: &ExpectedPoolOwner,
) -> Result<(), Refusal> {
    let owner = host
        .host_status()
        .and_then(|s| s.pool_owner)
        .ok_or_else(unavailable)?;
    matches_owner(&owner, expected, destination)
        .then_some(())
        .ok_or_else(unavailable)
}

pub(in crate::core) fn check_send_owner(
    host: &Host,
    thread: &ThreadId,
    expected: Option<&ExpectedPoolOwner>,
) -> Result<(), Refusal> {
    if !host.hub_managed() {
        return if expected.is_none() {
            Ok(())
        } else {
            Err(unavailable())
        };
    }
    let card = host.store().card(thread);
    let Some(bot) = crate::bot::registry::bot_of_thread(host, thread) else {
        // An orphaned bot card cannot become an ordinary local thread during install.
        return if expected.is_none() && card.is_none_or(|c| c.kind != ThreadKind::Bot) {
            Ok(())
        } else {
            Err(unavailable())
        };
    };
    let me = host.this_machine().ok_or_else(unavailable)?;
    let owner = host
        .host_status()
        .and_then(|s| s.pool_owner)
        .ok_or_else(unavailable)?;
    if !accepts_bot(&owner, expected, &me.node_id, bot.bot_id.as_str())
        || card.is_none_or(|c| c.kind != ThreadKind::Bot || c.bot_id.as_ref() != Some(&bot.bot_id))
        || bot.archived_at.is_some()
    {
        return Err(not_ready(host));
    }
    Ok(())
}

fn accepts_bot(
    owner: &PoolOwner,
    expected: Option<&ExpectedPoolOwner>,
    destination: &str,
    bot: &str,
) -> bool {
    expected.is_some_and(|expected| matches_owner(owner, expected, destination))
        && owner.roster.values().any(|id| id == bot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_current_local_ready_roster_accepts_the_exact_owner_tuple() {
        let owner = PoolOwner {
            v: 1,
            cluster_id: "cluster".into(),
            node_id: "a".into(),
            generation: 3,
            roster_revision: 4,
            phase: PoolOwnerPhase::Ready,
            roster: [("origin/goat".into(), "goat-2".into())].into(),
        };
        let expected = ExpectedPoolOwner {
            cluster_id: "cluster".into(),
            node_id: "a".into(),
            generation: 3,
            roster_revision: 4,
        };
        let valid = |view: &PoolOwner| accepts_bot(view, Some(&expected), "a", "goat-2");
        assert!(valid(&owner));
        assert!(!accepts_bot(&owner, None, "a", "goat-2"));
        assert!(!accepts_bot(&owner, Some(&expected), "b", "goat-2"));
        assert!(!accepts_bot(&owner, Some(&expected), "a", "goat"));
        for stale in [
            PoolOwner {
                generation: 5,
                ..owner.clone()
            },
            PoolOwner {
                roster_revision: 5,
                ..owner.clone()
            },
            PoolOwner {
                node_id: "b".into(),
                ..owner.clone()
            },
            PoolOwner {
                cluster_id: "other".into(),
                ..owner.clone()
            },
            PoolOwner {
                phase: PoolOwnerPhase::Preparing,
                ..owner.clone()
            },
            PoolOwner {
                phase: PoolOwnerPhase::Unavailable,
                ..owner
            },
        ] {
            assert!(!valid(&stale));
        }
    }
}
