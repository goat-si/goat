//! OpenCode 2 capability flags.
//!
//! Ported from `apps/engine-helper/src/engines/opencode2/capabilities.ts:1-108` (adapted there from
//! `provider-opencode/src/server/v2/capabilities.ts` at 916b5ccc1b): the static 2.x set, with
//! native goals switched on from OpenCode 2.2.5 (`driver.ts:197-209`).

use std::sync::OnceLock;

use goat2_contracts::ProviderCapabilities;
use regex::Regex;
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

/// Whether `version` is OpenCode 2.2.5 or newer (a 2.2.5 pre-release is not).
fn native_goals(version: &str) -> bool {
    static SEMVER: OnceLock<Option<Regex>> = OnceLock::new();
    let Some(pattern) = SEMVER
        .get_or_init(|| Regex::new(r"^(\d+)\.(\d+)\.(\d+)(?:-([^+]+))?(?:\+.*)?$").ok())
        .as_ref()
    else {
        return false;
    };
    let trimmed = version.trim();
    let trimmed = trimmed.strip_prefix('v').unwrap_or(trimmed);
    let Some(found) = pattern.captures(trimmed) else {
        return false;
    };
    let part = |index: usize| {
        found
            .get(index)
            .and_then(|m| m.as_str().parse::<f64>().ok())
            .unwrap_or(0.0)
    };
    let (major, minor, patch) = (part(1), part(2), part(3));
    let prerelease = found.get(4).is_some();
    major > 2.0
        || (major == 2.0
            && (minor > 2.0 || (minor == 2.0 && (patch > 5.0 || (patch == 5.0 && !prerelease)))))
}

/// `capabilities.ts:104-108` `capabilitiesForOpenCode2`.
pub(super) fn for_version(version: &str) -> Option<ProviderCapabilities> {
    let mut value = base();
    value["turns"]["supportsNativeGoals"] = json!(native_goals(version));
    serde_json::from_value(value).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_goals_start_at_2_2_5() {
        for on in ["2.2.5", "v2.2.5", "2.2.6", "2.3.0", "3.0.0", "2.2.5+build"] {
            assert!(native_goals(on), "{on}");
        }
        for off in ["2.2.4", "2.2.5-beta.1", "2.0.28", "1.15.13", "nonsense"] {
            assert!(!native_goals(off), "{off}");
        }
    }

    #[test]
    fn the_flags_parse_into_the_contract_with_the_goal_switch() {
        let on = for_version("2.2.5").expect("capabilities parse");
        assert_eq!(on.turns.supports_native_goals, Some(true));
        let off = for_version("2.0.28").expect("capabilities parse");
        assert_eq!(off.turns.supports_native_goals, Some(false));
        let round = serde_json::to_value(&off).unwrap();
        assert_eq!(
            round["approvals"]["approvalsCanOriginateFromSubagents"],
            true
        );
        assert_eq!(round["sessions"]["ownsProcess"], false);
    }
}
