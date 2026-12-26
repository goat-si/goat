//! What one thread is to the rollups: its group, what it adds to the counts and its read state.

use std::sync::Arc;

use goat2_contracts::{
    BotId, Epoch, GroupKind, GroupRollupCounts, ProjectId, ThreadCard, ThreadId, ThreadStatus,
};

use super::{Key, ReadState};

/// A thread's group: a function of its own card only, so a change to an owner never moves its threads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GroupRef {
    pub(super) key: Key,
    pub(super) kind: GroupKind,
    pub(super) owner: Option<ThreadId>,
    pub(super) owner_node: Option<String>,
    pub(super) bot: Option<BotId>,
    pub(super) project: Option<ProjectId>,
}

/// The group key of the threads under `owner` on the same machine.
pub fn owner_group_key(owner: &str) -> String {
    format!("thread:{owner}")
}

impl GroupRef {
    pub(super) fn of(card: &ThreadCard) -> Self {
        let under = |owner: &str, node: Option<&str>| GroupRef {
            key: match node {
                None => owner_group_key(owner).into(),
                Some(node) => format!("thread:{owner}@{node}").into(),
            },
            kind: GroupKind::Thread,
            owner: Some(ThreadId::new(owner)),
            owner_node: node.map(str::to_owned),
            bot: None,
            project: None,
        };
        match &card.organized_parent_thread_id {
            Some(Some(owner)) => return under(owner.as_str(), None),
            // moved to the top level by the person
            Some(None) => {}
            None => {
                if let Some(parent) = &card.parent {
                    return under(parent.thread_id.as_str(), None);
                }
                if let Some(owner) = &card.side_chat_of {
                    return under(owner.as_str(), None);
                }
                if let Some(launch) = &card.launched_by {
                    let node = launch
                        .environment_id
                        .as_ref()
                        .map(|id| id.as_str().trim())
                        .filter(|id| !id.is_empty());
                    return under(launch.thread_id.as_str(), node);
                }
            }
        }
        let top = |key: String, kind, bot, project| GroupRef {
            key: key.into(),
            kind,
            owner: None,
            owner_node: None,
            bot,
            project,
        };
        if let Some(bot) = &card.bot_id {
            top(
                format!("bot:{}", bot.as_str()),
                GroupKind::Bot,
                Some(bot.clone()),
                None,
            )
        } else if let Some(project) = &card.project_id {
            top(
                format!("project:{}", project.as_str()),
                GroupKind::Project,
                None,
                Some(project.clone()),
            )
        } else {
            top("other".to_owned(), GroupKind::Other, None, None)
        }
    }
}

/// The thread on the same machine this one is under, if any.
pub fn local_owner(card: &ThreadCard) -> Option<ThreadId> {
    let group = GroupRef::of(card);
    group.owner.filter(|_| group.owner_node.is_none())
}

/// Whether a thread is under no other one.
pub fn card_is_top_level(card: &ThreadCard) -> bool {
    GroupRef::of(card).kind != GroupKind::Thread
}

/// Running, queued, needing the person, failed and unread, or pinned: a card every first answer holds. Takes the
/// card's own `unread`, so it is for a card as clients see it.
pub fn card_is_urgent(card: &ThreadCard) -> bool {
    let share = Share::of(card);
    share.active() || share.pinned || (share.failed && card.unread)
}

/// What one thread adds to its group.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Share {
    pub(super) live: bool,
    pub(super) running: bool,
    pub(super) needs_you: bool,
    pub(super) failed: bool,
    pub(super) pinned: bool,
}

impl Share {
    pub(super) fn of(card: &ThreadCard) -> Self {
        let live = card.archived_at.is_none();
        let needs_you = live
            && (card.status == ThreadStatus::NeedsYou
                || card.needs_you.is_some()
                || card.open_asks > 0
                || card.open_resends.unwrap_or_default() > 0);
        Self {
            live,
            needs_you,
            running: live
                && !needs_you
                && (matches!(card.status, ThreadStatus::Running | ThreadStatus::Queued)
                    || card.active_run_id.is_some()),
            failed: live && card.status == ThreadStatus::Failed,
            pinned: live && card.pinned_at.is_some(),
        }
    }

    pub(super) fn active(self) -> bool {
        self.running || self.needs_you
    }
}

#[derive(Debug, Clone)]
pub(super) struct Entry {
    pub(super) group: Arc<GroupRef>,
    pub(super) share: Share,
    pub(super) updated: i64,
    pub(super) bot: bool,
    pub(super) applied: u64,
    pub(super) epoch: Epoch,
    pub(super) marks: ReadState,
    /// The index sequence of the thread's newest news or of its joining the group.
    pub(super) stamp: u64,
}

impl Entry {
    pub(super) fn unread(&self) -> bool {
        self.share.live && self.marks.news > self.marks.read
    }

    /// Lines nobody looked at could still hold news above the read mark.
    pub(super) fn pending(&self) -> bool {
        self.share.live
            && !self.unread()
            && self.applied > 1
            && self.marks.through < self.applied
            && self.marks.read < self.applied
    }

    pub(super) fn urgent(&self) -> bool {
        self.share.active() || self.share.pinned || (self.share.failed && self.unread())
    }

    pub(super) fn counts(&self) -> GroupRollupCounts {
        let unread = self.unread();
        GroupRollupCounts {
            total: u32::from(self.share.live),
            running: u32::from(self.share.running),
            needs_you: u32::from(self.share.needs_you),
            failed_unread: u32::from(self.share.failed && unread),
            unread: u32::from(unread),
        }
    }
}
