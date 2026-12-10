//! OpenCode 2 capability flags.
//!
//! Ported from `apps/engine-helper/src/engines/opencode2/capabilities.ts:1-108` (adapted there from
//! `provider-opencode/src/server/v2/capabilities.ts` at 916b5ccc1b): the static 2.x set, with
//! native goals switched on from OpenCode 2.2.5 (`driver.ts:197-209`).

use std::cmp::Ordering;

use goat2_contracts::ProviderCapabilities;
use serde_json::{Value, json};

/// `capabilities.ts:4-101` `openCode2Capabilities`.
fn base() -> Value {
    json!({
        "sessions": {"sourceRestriction": "published-ref", "executionLocation": "local", "followUp": {"supported": true}, "ownsProcess": false, "supportsMultipleProviderThreadsPerSession": true, "supportsModelSwitchInSession": true, "supportsProviderSwitchingViaHandoff": true, "supportsRuntimeModeSwitchInSession": true, "pendingRequestsSurviveRestart": false},
        "threads": {"canCreateEmptyThread": true, "canReadThreadSnapshot": true, "canRollbackThread": true, "canForkThread": true, "canForkFromTurn": true, "canForkFromSubagentThread": false, "exposesNativeThreadId": true},
        "turns": {"exposesNativeTurnId": false, "emitsTurnStarted": true, "emitsTurnCompleted": true, "supportsInterrupt": true, "supportsNativeResume": true, "supportsActiveSteering": true, "supportsSteeringByInterruptRestart": true, "supportsQueuedMessages": true, "terminalStatusQuality": "strong"},
        "streaming": {"streamsAssistantText": true, "streamsReasoning": true, "streamsToolOutput": false, "streamsPlanText": false, "emitsMessageCompleted": true},
        "tools": {"exposesToolItemIds": true, "emitsToolStarted": true, "emitsToolCompleted": true, "emitsToolOutput": true, "supportsMcpTools": false, "supportsDynamicToolCallbacks": false},
        "approvals": {"supportsCommandApproval": true, "supportsFileReadApproval": true, "supportsFileChangeApproval": true, "supportsApplyPatchApproval": true, "approvalsHaveNativeRequestIds": true, "approvalCallbacksAreLiveOnly": true, "approvalsCanOriginateFromSubagents": true},
        "planning": {"emitsPlanUpdated": true, "emitsTodoList": true, "emitsProposedPlan": false, "supportsStructuredQuestions": true, "planDeltasHaveItemIds": false},
        "subagents": {"supportsSubagents": true, "exposesSubagentThreadIds": true, "emitsSubagentLifecycle": true, "canWaitForSubagents": true, "canCloseSubagents": false, "canForkSubagentThread": false},
        "context": {"acceptsSystemContext": false, "acceptsDeveloperContext": false, "acceptsSyntheticUserContext": true, "canGenerateSummaries": false, "canConsumeHandoffSummaries": true, "supportsDeltaHandoff": true, "supportsFullThreadHandoff": true, "maxRecommendedHandoffChars": null},
        "checkpointing": {"appCanCheckpointFilesystem": true, "supportsNestedCheckpointScopes": true, "providerCanRollbackConversation": true, "providerRollbackReturnsSnapshot": true, "providerCanReadConversationSnapshot": true},
        "identity": {"nativeThreadIds": "strong", "nativeTurnIds": "weak", "nativeItemIds": "strong", "nativeRequestIds": "strong"},
        "runtimePolicy": {"enforcement": "native"}
    })
}

/// `capabilities.ts:105-106`: whether `version` is OpenCode 2.2.5 or newer (a 2.2.5 pre-release is
/// not). The TS regex is matched by hand: only ASCII digits count (JS `\d`), and a build suffix may
/// not hold a line break (JS `.`); numbers of any length compare without overflow.
pub(super) fn supports_native_goals(version: &str) -> bool {
    let value = version.trim().strip_prefix('v').unwrap_or(version.trim());
    if value.split_once('+').is_some_and(|(_, build)| {
        build
            .chars()
            .any(|ch| matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
    }) {
        return false;
    }
    let without_build = value.split_once('+').map_or(value, |(version, _)| version);
    let (numbers, prerelease) = match without_build.split_once('-') {
        Some((numbers, suffix)) if !suffix.is_empty() => (numbers, true),
        Some(_) => return false,
        None => (without_build, false),
    };
    let parts: Vec<&str> = numbers.split('.').collect();
    if parts.len() != 3
        || parts
            .iter()
            .any(|part| part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return false;
    }
    let compare = |value: &str, baseline: &str| {
        let value = value.trim_start_matches('0');
        value
            .len()
            .cmp(&baseline.len())
            .then_with(|| value.cmp(baseline))
    };
    match compare(parts[0], "2") {
        Ordering::Greater => true,
        Ordering::Less => false,
        Ordering::Equal => match compare(parts[1], "2") {
            Ordering::Greater => true,
            Ordering::Less => false,
            Ordering::Equal => match compare(parts[2], "5") {
                Ordering::Greater => true,
                Ordering::Less => false,
                Ordering::Equal => !prerelease,
            },
        },
    }
}

/// Native goals need [goat2_engine_api::EngineSession::goal_control] and goal events (GOAT 1
/// `provider-opencode/src/server/v2/adapter.ts:209-376`, the `opencode.goal` RPC). The helper
/// advertised the flag from 2.2.5 on without implementing either, so the host's goal controls got
/// `Unsupported`; this driver advertises it only once it implements goal control. Until then the
/// flag stays false whatever the version, and [supports_native_goals] is the gate it will use.
pub(super) const GOAL_CONTROL_IMPLEMENTED: bool = false;

/// Whether to advertise native goals for `version` ([GOAL_CONTROL_IMPLEMENTED]).
pub(super) fn advertised_native_goals(version: &str) -> bool {
    GOAL_CONTROL_IMPLEMENTED && supports_native_goals(version)
}

/// `capabilities.ts:104-108` `capabilitiesForOpenCode2`.
pub(super) fn for_version(version: &str) -> Option<ProviderCapabilities> {
    let mut value = base();
    value["turns"]["supportsNativeGoals"] = json!(advertised_native_goals(version));
    serde_json::from_value(value).ok()
}

#[cfg(test)]
#[path = "capabilities_tests.rs"]
mod tests;
