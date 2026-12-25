//! What a person can do with a session now. The host refuses the same steps for the same reasons, and some that only it can know.

use goat2_contracts::{CloudAgentCapabilities, CloudAgentLifecycle, CloudAgentSessionState};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudSessionAction {
    Wake,
    RaiseBudget,
    Sleep,
    KeepAwake,
    CancelKeepAwake,
    Stop,
}

impl CloudSessionAction {
    /// The order a client shows them in.
    pub const ALL: [Self; 6] = [
        Self::Wake,
        Self::RaiseBudget,
        Self::Sleep,
        Self::KeepAwake,
        Self::CancelKeepAwake,
        Self::Stop,
    ];

    /// The step can start a sleeping machine.
    pub const fn wakes(self) -> bool {
        matches!(self, Self::Wake | Self::RaiseBudget)
    }

    /// Doing it twice can cost money twice.
    pub(super) const fn costs_money(self) -> bool {
        matches!(self.confirm(), Some(CloudActionConfirm::CostsMoney))
    }

    /// The action of a code, or nothing for a code this version does not know.
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| {
            serde_json::to_value(action).is_ok_and(|value| value.as_str() == Some(code))
        })
    }

    const fn confirm(self) -> Option<CloudActionConfirm> {
        match self {
            Self::Wake | Self::RaiseBudget | Self::KeepAwake => {
                Some(CloudActionConfirm::CostsMoney)
            }
            Self::Stop => Some(CloudActionConfirm::EndsSession),
            Self::Sleep | Self::CancelKeepAwake => None,
        }
    }
}

/// What a person agrees to before the step is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudActionConfirm {
    CostsMoney,
    EndsSession,
}

/// Why a step is not offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudActionReason {
    /// The provider has not confirmed the session.
    NotConfirmed,
    /// This machine cannot reach the provider's cloud, or its abilities are not loaded.
    ProviderUnavailable,
    NotSupported,
    /// The session is in a state this version does not know.
    StateUnknown,
    Ended,
    NotReady,
    Asleep,
    NotAsleep,
    NotAtLimit,
    AlreadyOn,
    AlreadyOff,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudActionView {
    pub action: CloudSessionAction,
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<CloudActionReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirm: Option<CloudActionConfirm>,
    pub wakes: bool,
}

/// The one thing to say about a session that offers little or nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudSessionNotice {
    /// It may run at the provider. Look there before starting another one.
    CheckProvider,
    ProviderUnavailable,
    StateUnknown,
}

pub(super) fn notice(
    state: &CloudAgentSessionState,
    can: Option<&CloudAgentCapabilities>,
) -> Option<CloudSessionNotice> {
    match &state.lifecycle {
        CloudAgentLifecycle::Unconfirmed => Some(CloudSessionNotice::CheckProvider),
        CloudAgentLifecycle::Expired | CloudAgentLifecycle::Failed => None,
        _ if can.is_none() => Some(CloudSessionNotice::ProviderUnavailable),
        CloudAgentLifecycle::Unknown(_) => Some(CloudSessionNotice::StateUnknown),
        _ => None,
    }
}

pub(super) fn actions(
    state: &CloudAgentSessionState,
    can: Option<&CloudAgentCapabilities>,
) -> Vec<CloudActionView> {
    (CloudSessionAction::ALL.into_iter())
        .map(|action| {
            let reason = refusal(action, state, can);
            CloudActionView {
                action,
                available: reason.is_none(),
                reason,
                confirm: action.confirm(),
                wakes: action.wakes(),
            }
        })
        .collect()
}

fn refusal(
    action: CloudSessionAction,
    state: &CloudAgentSessionState,
    can: Option<&CloudAgentCapabilities>,
) -> Option<CloudActionReason> {
    use CloudActionReason as R;
    use CloudAgentLifecycle as L;
    use CloudSessionAction as A;
    if state.session_id.is_none() {
        return Some(R::NotConfirmed);
    }
    let Some(can) = can else {
        return Some(R::ProviderUnavailable);
    };
    let supported = match action {
        A::Wake | A::Sleep => can.sleep,
        A::KeepAwake | A::CancelKeepAwake => can.keep_awake,
        A::RaiseBudget => can.spending_limit,
        A::Stop => can.stop != Some(false),
    };
    if !supported {
        return Some(R::NotSupported);
    }
    match (&state.lifecycle, action) {
        (L::Expired | L::Failed, _) => Some(R::Ended),
        // A session in a state nobody knows may still cost money, so stopping it stays possible.
        (_, A::Stop) => None,
        (L::Unconfirmed | L::Unknown(_), _) => Some(R::StateUnknown),
        (L::Sleeping, A::Wake) => None,
        (_, A::Wake) => Some(R::NotAsleep),
        (L::BudgetPaused, A::RaiseBudget) => None,
        (_, A::RaiseBudget) => Some(R::NotAtLimit),
        (L::Submitting | L::Booting, _) => Some(R::NotReady),
        (L::Sleeping, A::Sleep | A::KeepAwake) => Some(R::Asleep),
        (_, A::Sleep) => None,
        (_, A::KeepAwake) => (state.keep_awake == Some(true)).then_some(R::AlreadyOn),
        (_, A::CancelKeepAwake) => (state.keep_awake != Some(true)).then_some(R::AlreadyOff),
    }
}
