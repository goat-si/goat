//! The parent link written on a child thread, and when the child's results wake that parent.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::{ItemId, ThreadId};
use crate::log::ChildResultStatus;

/// Id prefix of every Slack conversation thread (`thr_slack_<hash>`,
/// `thr_slack_unlinked_<hash>`). Threads created before [ParentWakePolicy] existed carry no
/// policy; this prefix still marks them as channel conversations.
pub const SLACK_CONVERSATION_THREAD_PREFIX: &str = "thr_slack_";

crate::open_enum! {
    /// When a finished child wakes its parent's model. Absent on the wire = `always`.
    pub enum ParentWakePolicy {
    /// Every result wakes the parent (workers and subagents the parent started).
    Always => "always",
    /// Only a result the parent has to act on wakes it: a failure, a blocked report or an
    /// outcome the host could not tell. A routine completion or a stop is recorded on the
    /// parent without a model turn (channel conversations such as a Slack thread, which
    /// already answered where the person asked).
    EscalationOnly => "escalation_only",
    }
}

impl Default for ParentWakePolicy {
    fn default() -> Self {
        Self::Always
    }
}

impl ParentWakePolicy {
    pub fn is_always(&self) -> bool {
        *self == Self::Always
    }

    /// Whether a child result with `status` wakes the parent. A policy or status written by a
    /// newer build wakes it: a result is never dropped because it was not understood.
    pub fn wakes_parent_for(&self, status: &ChildResultStatus) -> bool {
        match self {
            Self::EscalationOnly => matches!(
                status,
                ChildResultStatus::Failed
                    | ChildResultStatus::KnownUnknown
                    | ChildResultStatus::Unknown(_)
            ),
            Self::Always | Self::Unknown(_) => true,
        }
    }
}

/// Parent link, written on the child (`parent: {threadId, byItemId}`).
/// For forks, `forkedFrom` records lineage for merge-back; `parent` controls child admission,
/// the child budget and a bot parent's worker brief.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ParentRef {
    pub thread_id: ThreadId,
    /// The parent's tool-call item that started this child.
    pub by_item_id: ItemId,
    /// When this child's results wake the parent; absent = `always`.
    #[serde(default, skip_serializing_if = "ParentWakePolicy::is_always")]
    #[ts(optional, as = "Option<ParentWakePolicy>")]
    pub wake_policy: ParentWakePolicy,
}

impl ParentRef {
    /// A link whose every result wakes the parent.
    pub fn new(thread_id: ThreadId, by_item_id: ItemId) -> Self {
        Self {
            thread_id,
            by_item_id,
            wake_policy: ParentWakePolicy::Always,
        }
    }

    /// A channel conversation's link: only escalations wake the parent.
    pub fn escalation_only(thread_id: ThreadId, by_item_id: ItemId) -> Self {
        Self {
            wake_policy: ParentWakePolicy::EscalationOnly,
            ..Self::new(thread_id, by_item_id)
        }
    }
}

/// The policy that applies to `child`'s results: its link's own, or [ParentWakePolicy::EscalationOnly]
/// for a Slack conversation thread created before links carried a policy.
pub fn effective_parent_wake_policy(child: &ThreadId, parent: &ParentRef) -> ParentWakePolicy {
    if parent.wake_policy.is_always()
        && child.as_str().starts_with(SLACK_CONVERSATION_THREAD_PREFIX)
    {
        ParentWakePolicy::EscalationOnly
    } else {
        parent.wake_policy.clone()
    }
}

/// Whether `child`'s result with `status` wakes the parent its `parent` link names. A child
/// without a link (a launched thread) has no parent to spare: always true.
pub fn child_result_wakes_parent(
    child: &ThreadId,
    parent: Option<&ParentRef>,
    status: &ChildResultStatus,
) -> bool {
    parent.is_none_or(|parent| effective_parent_wake_policy(child, parent).wakes_parent_for(status))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn link(policy: ParentWakePolicy) -> ParentRef {
        ParentRef {
            wake_policy: policy,
            ..ParentRef::new(ThreadId::new("thr_parent"), ItemId::new("item"))
        }
    }

    #[test]
    fn escalation_only_wakes_only_for_failures_and_unknown_outcomes() {
        let quiet = ParentWakePolicy::EscalationOnly;
        for status in [
            ChildResultStatus::Completed,
            ChildResultStatus::Interrupted,
            ChildResultStatus::InterruptedByRestart,
            ChildResultStatus::NotStarted,
        ] {
            assert!(!quiet.wakes_parent_for(&status), "{status:?}");
            assert!(ParentWakePolicy::Always.wakes_parent_for(&status));
        }
        for status in [
            ChildResultStatus::Failed,
            ChildResultStatus::KnownUnknown,
            ChildResultStatus::Unknown("newer".into()),
        ] {
            assert!(quiet.wakes_parent_for(&status), "{status:?}");
        }
        assert!(
            ParentWakePolicy::Unknown("newer".into())
                .wakes_parent_for(&ChildResultStatus::Completed)
        );
    }

    #[test]
    fn wire_omits_always_and_reads_legacy_links_as_always() {
        let legacy: ParentRef =
            serde_json::from_value(json!({"threadId": "thr_p", "byItemId": "it"})).unwrap();
        assert_eq!(legacy.wake_policy, ParentWakePolicy::Always);
        assert_eq!(
            serde_json::to_value(&legacy).unwrap(),
            json!({"threadId": "thr_p", "byItemId": "it"})
        );
        let quiet = ParentRef::escalation_only(ThreadId::new("thr_p"), ItemId::new("it"));
        let wire = serde_json::to_value(&quiet).unwrap();
        assert_eq!(wire["wakePolicy"], json!("escalation_only"));
        assert_eq!(serde_json::from_value::<ParentRef>(wire).unwrap(), quiet);
    }

    #[test]
    fn legacy_slack_conversation_threads_count_as_escalation_only() {
        let always = link(ParentWakePolicy::Always);
        assert_eq!(
            effective_parent_wake_policy(&ThreadId::new("thr_slack_ab12"), &always),
            ParentWakePolicy::EscalationOnly
        );
        assert_eq!(
            effective_parent_wake_policy(&ThreadId::new("thr_slack_unlinked_ab12"), &always),
            ParentWakePolicy::EscalationOnly
        );
        assert_eq!(
            effective_parent_wake_policy(&ThreadId::new("thr_worker"), &always),
            ParentWakePolicy::Always
        );
        assert_eq!(
            effective_parent_wake_policy(
                &ThreadId::new("thr_worker"),
                &link(ParentWakePolicy::EscalationOnly)
            ),
            ParentWakePolicy::EscalationOnly
        );
    }
}
