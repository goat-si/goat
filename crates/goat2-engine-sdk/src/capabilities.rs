//! Capability flags per driver kind, kept as JSON objects.
//!
//! `cursor.json` holds the flags of the native ACP driver (goat2-engine-cursor `capabilities::native`),
//! which replaced the v1 SDK driver. goat2-host-engines `engine::sdk` tests that the two are equal.
//!
//! Every other file is the literal v1 object from goat origin/dev `916b5ccc1b2`, extracted with
//! `eval` of the TypeScript literal (no edits):
//! - `opencode.json`: `packages/provider-opencode/src/server/adapterProtocol.ts:27-122`
//! - `muse.json`: `packages/provider-muse/src/server/capabilities.ts:3-97`, and native goals, which the
//!   native driver controls
//! - `pi.json`: `packages/provider-pi/src/server/piToolOutput.ts:7-103` (v1 Pi adapter returns it for
//!   both the Pi and OmO profiles, `provider-pi/src/server/adapter.ts:138-139`)
//!
//! `omo.json` starts from `pi.json` and is GOAT 2's own.

use goat2_contracts::{EngineDriver, ProviderCapabilities};

const CURSOR: &str = include_str!("capabilities/cursor.json");
const OPENCODE: &str = include_str!("capabilities/opencode.json");
const OPENCODE2: &str = include_str!("capabilities/opencode2.json");
const MUSE: &str = include_str!("capabilities/muse.json");
const PI: &str = include_str!("capabilities/pi.json");
/// OmO asks before file reads in the modes whose preset does (GOAT 2; no v1 literal).
const OMO: &str = include_str!("capabilities/omo.json");

fn parse(json: &str) -> ProviderCapabilities {
    serde_json::from_str(json).expect("v1 capability literal matches ProviderCapabilities")
}

/// mhc is Pi's literal, and a child of its delegation tools asks through the session's own prompts.
fn mhc() -> ProviderCapabilities {
    let mut capabilities = parse(PI);
    capabilities
        .approvals
        .approvals_can_originate_from_subagents = true;
    capabilities
}

/// The v1 flags for a driver this crate serves; `None` for any other driver.
pub fn for_driver(driver: &EngineDriver) -> Option<ProviderCapabilities> {
    let json = match driver {
        EngineDriver::Cursor => CURSOR,
        EngineDriver::Opencode => OPENCODE,
        EngineDriver::Muse => MUSE,
        EngineDriver::Pi => PI,
        EngineDriver::Mhc => return Some(mhc()),
        EngineDriver::Omo => OMO,
        _ => return None,
    };
    Some(parse(json))
}

/// The OpenCode 1.x flags (`opencode.json`), what [for_driver] answers for OpenCode.
pub fn opencode() -> ProviderCapabilities {
    parse(OPENCODE)
}

/// The OpenCode 2.x flags (v1 `provider-opencode/src/server/v2/capabilities.ts:3-96`, the literal the
/// helper's `engines/opencode2/capabilities.ts` starts from): the native OpenCode driver reports
/// them for a 2.x server and sets its version-specific flags on top.
pub fn opencode2() -> ProviderCapabilities {
    parse(OPENCODE2)
}

/// The v1 Muse flags (the native Muse driver, crate::muse).
pub fn muse() -> ProviderCapabilities {
    parse(MUSE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// `subset` holds in `full`: every field of the v1 literal is present with the same value.
    fn contained(subset: &Value, full: &Value) -> bool {
        match (subset, full) {
            (Value::Object(small), Value::Object(big)) => small
                .iter()
                .all(|(key, value)| big.get(key).is_some_and(|other| contained(value, other))),
            _ => subset == full,
        }
    }

    /// Every v1 field survives the trip through the Rust type: nothing dropped, nothing renamed.
    /// The type adds only v1's own decoding defaults (`sessions.executionLocation` etc.).
    #[test]
    fn v1_literals_round_trip_unchanged() {
        for json in [CURSOR, OPENCODE, OPENCODE2, MUSE, PI, OMO] {
            let original: Value = serde_json::from_str(json).unwrap();
            let typed = parse(json);
            let back = serde_json::to_value(&typed).unwrap();
            assert!(contained(&original, &back), "{original} not in {back}");
            assert_eq!(parse(&back.to_string()), typed);
        }
    }

    #[test]
    fn steering_flags_match_v1() {
        let muse = for_driver(&EngineDriver::Muse).unwrap();
        assert!(muse.turns.supports_active_steering);
        assert!(!muse.turns.supports_steering_by_interrupt_restart);
        assert!(for_driver(&EngineDriver::Codex).is_none());
    }

    /// `cursor.json` says what the native ACP driver can do (goat2-engine-cursor
    /// `capabilities::native`), so nothing that reads these flags offers what a turn then refuses.
    #[test]
    fn cursor_flags_match_the_native_acp_driver() {
        let cursor = for_driver(&EngineDriver::Cursor).unwrap();
        assert!(!cursor.turns.supports_active_steering);
        assert_eq!(cursor.turns.active_steering_interrupts_tools, None);
        assert!(cursor.turns.supports_steering_by_interrupt_restart);
        assert!(!cursor.turns.exposes_native_turn_id);
        assert!(cursor.sessions.supports_runtime_mode_switch_in_session);
        assert!(!cursor.streaming.streams_plan_text);
        assert!(cursor.approvals.supports_command_approval);
        assert!(cursor.approvals.supports_file_read_approval);
        assert!(cursor.approvals.supports_file_change_approval);
        assert!(cursor.approvals.approval_callbacks_are_live_only);
        assert!(cursor.planning.supports_structured_questions);
        assert!(!cursor.planning.plan_deltas_have_item_ids);
        assert!(!cursor.subagents.can_wait_for_subagents);
        assert_eq!(
            cursor.runtime_policy.enforcement,
            goat2_contracts::RuntimePolicyEnforcement::ClientBoundary
        );
    }

    #[test]
    fn omo_differs_from_pi_only_in_file_read_approval() {
        let pi = for_driver(&EngineDriver::Pi).unwrap();
        let mut omo = for_driver(&EngineDriver::Omo).unwrap();
        assert!(omo.approvals.supports_file_read_approval);
        assert!(!pi.approvals.supports_file_read_approval);
        omo.approvals.supports_file_read_approval = false;
        assert_eq!(omo, pi);
    }

    #[test]
    fn mhc_differs_from_pi_only_in_approvals_from_subagents() {
        let pi = for_driver(&EngineDriver::Pi).unwrap();
        let mut mhc = for_driver(&EngineDriver::Mhc).unwrap();
        assert!(mhc.approvals.approvals_can_originate_from_subagents);
        assert!(!pi.approvals.approvals_can_originate_from_subagents);
        mhc.approvals.approvals_can_originate_from_subagents = false;
        assert_eq!(mhc, pi);
    }
}
