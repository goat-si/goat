//! The badge of a session's lifecycle.

use goat2_contracts::CloudAgentLifecycle;
use serde::Serialize;

/// How a badge is drawn. A client maps it to its own colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudBadgeTone {
    Working,
    NeedsYou,
    Done,
    Quiet,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudBadge {
    /// The message key. A lifecycle of a newer host is `unrecognized`.
    pub key: &'static str,
    pub tone: CloudBadgeTone,
}

pub(super) fn badge(lifecycle: &CloudAgentLifecycle) -> CloudBadge {
    use CloudAgentLifecycle as L;
    use CloudBadgeTone as T;
    let (key, tone) = match lifecycle {
        L::Submitting => ("submitting", T::Working),
        L::Booting => ("booting", T::Working),
        L::Running => ("running", T::Working),
        L::WaitingInput => ("waiting_input", T::NeedsYou),
        L::BudgetPaused => ("budget_paused", T::NeedsYou),
        L::PrReady => ("pr_ready", T::Done),
        L::Sleeping => ("sleeping", T::Quiet),
        L::Expired => ("expired", T::Quiet),
        L::Failed => ("failed", T::Failed),
        // The provider may be running it, so a person should look.
        L::Unconfirmed => ("unconfirmed", T::NeedsYou),
        L::Unknown(_) => ("unrecognized", T::Quiet),
    };
    CloudBadge { key, tone }
}
