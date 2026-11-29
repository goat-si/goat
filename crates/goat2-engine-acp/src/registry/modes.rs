//! The ACP session mode a registry agent runs in for GOAT's runtime mode.
//!
//! v1 at 916b5ccc1b2 gives registry agents no session mode for a runtime policy: only fx defines
//! `sessionModeForPolicy` (`packages/provider-acp/src/server/adapter.ts:6047,6115`,
//! `packages/provider-fx/src/server/adapter.ts:216`), so a registry agent kept the mode it started
//! in, and v1 has no per-agent mode table for them. GOAT 2's owner decision: full access runs the
//! agent in its widest mode, picked from the modes (or the `category: "mode"` select option) the
//! agent reports at session start. The write itself is v1 `AcpSessionRuntime.setMode`
//! ([crate::flavor::runtime_set_mode]). An agent with no full-access mode gets the closest one and a
//! note on its provider entry ([full_access_note]).

use goat2_contracts::RuntimeMode;
use serde_json::Value;

use crate::flavor::{ModeContext, ModeWrite, runtime_set_mode};
use crate::wire::{ModeState, select_values};

/// How much a mode lets the agent do without asking, from its id and name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ModeReach {
    /// Asks, plans, or is not recognized.
    Asks,
    /// Accepts file edits on its own (`acceptEdits`, `auto-edit`).
    Edits,
    /// Decides on its own which actions need a person (`auto`, `autopilot`).
    Auto,
    /// Runs everything without asking (`yolo`, `bypassPermissions`, `full-access`, "Accept all").
    Full,
}

/// Lowercase letters and digits of the last segment of `text`: `#autopilot` mode URLs and
/// `bypassPermissions` / `full-access` / "Accept all" compare alike.
fn key(text: &str) -> String {
    text.rsplit(['#', '/'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

const FULL: &[&str] = &[
    "yolo",
    "bypass",
    "fullaccess",
    "autoapprove",
    "alwaysapprove",
    "approveall",
    "acceptall",
    "allowall",
    "alwaysallow",
    "dangerous",
    "skippermission",
    "nopermission",
    "unrestricted",
];

fn reach_of_key(key: &str) -> ModeReach {
    // Claude's `dontAsk` denies what is not pre-approved; plan modes never act.
    if key.is_empty() || key.contains("dontask") || key.contains("plan") {
        return ModeReach::Asks;
    }
    if FULL.iter().any(|word| key.contains(word)) {
        return ModeReach::Full;
    }
    if matches!(key, "auto" | "automode" | "autopilot" | "autonomous") {
        return ModeReach::Auto;
    }
    if key.contains("edit") && (key.contains("accept") || key.contains("auto")) {
        return ModeReach::Edits;
    }
    ModeReach::Asks
}

/// The reach of a mode, the wider of what its id and its name say.
pub fn mode_reach(id: &str, name: &str) -> ModeReach {
    reach_of_key(&key(id)).max(reach_of_key(&key(name)))
}

/// The modes a session offers as (id, name) and the current one: the `category: "mode"` select
/// option when there is one (v1 `setMode` writes it), otherwise the reported modes.
pub fn mode_choices(
    modes: Option<&ModeState>,
    config_options: &[Value],
) -> (Vec<(String, String)>, Option<String>) {
    let option = config_options.iter().find(|option| {
        option.get("category").and_then(Value::as_str) == Some("mode")
            && option.get("type").and_then(Value::as_str) == Some("select")
    });
    match (option, modes) {
        (Some(option), _) => (
            select_values(option),
            option
                .get("currentValue")
                .and_then(Value::as_str)
                .map(str::to_owned),
        ),
        (None, Some(modes)) => (modes.available.clone(), Some(modes.current_mode_id.clone())),
        (None, None) => (Vec::new(), None),
    }
}

/// The widest offered mode that reaches past asking, the first one on a tie.
pub fn widest_mode(choices: &[(String, String)]) -> Option<(&str, &str, ModeReach)> {
    let mut best: Option<(&str, &str, ModeReach)> = None;
    for (id, name) in choices {
        let reach = mode_reach(id, name);
        if reach > ModeReach::Asks && best.is_none_or(|(_, _, b)| reach > b) {
            best = Some((id, name, reach));
        }
    }
    best
}

/// The mode write for a registry agent. Full access writes the widest mode. A runtime mode this
/// build does not know (`RuntimeMode::Unknown`) gets the most restrictive mode that still works:
/// any session mode that acts without asking is left for the first offered mode that asks and is
/// not a plan mode (a plan mode never carries out the turn). Any other runtime mode leaves only a
/// full-access mode the session is in (a resumed or loaded session can report one) for that same
/// mode; otherwise the agent's mode stays.
pub fn registry_mode_write(mode: RuntimeMode, context: &ModeContext<'_>) -> ModeWrite {
    let (choices, current) = mode_choices(context.modes, context.config_options);
    if mode == RuntimeMode::FullAccess {
        return match widest_mode(&choices) {
            Some((id, _, _)) => runtime_set_mode(id, context),
            None => ModeWrite::Keep,
        };
    }
    let current_reach = current.as_deref().map(|current| {
        let name = choices
            .iter()
            .find(|(id, _)| id == current)
            .map_or(current, |(_, name)| name.as_str());
        mode_reach(current, name)
    });
    // The reach a current mode must have to be left.
    let leave_from = match mode {
        RuntimeMode::Unknown(_) => ModeReach::Edits,
        _ => ModeReach::Full,
    };
    if current_reach.is_none_or(|reach| reach < leave_from) {
        return ModeWrite::Keep;
    }
    match choices
        .iter()
        .find(|(id, name)| mode_reach(id, name) == ModeReach::Asks && !key(id).contains("plan"))
    {
        Some((id, _)) => runtime_set_mode(id, context),
        None => ModeWrite::Keep,
    }
}

/// The note a registry entry shows when the agent reports modes and none of them runs without
/// asking; None when it has a full-access mode or reports no modes at all.
pub fn full_access_note(choices: &[(String, String)], current: Option<&str>) -> Option<String> {
    if choices.is_empty() {
        return None;
    }
    let used = match widest_mode(choices) {
        Some((_, _, ModeReach::Full)) => return None,
        Some((_, name, _)) => format!("runs it in its \"{name}\" mode"),
        None => {
            let name = current
                .and_then(|current| choices.iter().find(|(id, _)| id == current))
                .or_else(|| choices.first())
                .map_or("default", |(_, name)| name.as_str());
            format!("keeps its \"{name}\" mode")
        }
    };
    Some(format!(
        "This agent has no full-access mode. Full access {used}, and GOAT approves the permission requests the agent sends."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn modes(current: &str, ids: &[(&str, &str)]) -> ModeState {
        ModeState {
            current_mode_id: current.into(),
            available: ids
                .iter()
                .map(|(id, name)| ((*id).into(), (*name).into()))
                .collect(),
        }
    }

    fn context<'a>(modes: Option<&'a ModeState>, options: &'a [Value]) -> ModeContext<'a> {
        ModeContext {
            modes,
            config_options: options,
            first_write: true,
        }
    }

    #[test]
    fn reach_reads_ids_and_names_of_known_agents() {
        let cases = [
            ("yolo", "YOLO", ModeReach::Full),
            ("bypassPermissions", "Bypass Permissions", ModeReach::Full),
            ("full-access", "Full Access", ModeReach::Full),
            ("auto-approve", "Auto-approve", ModeReach::Full),
            ("accept_all", "Accept all", ModeReach::Full),
            ("m3", "Accept all", ModeReach::Full),
            ("dontAsk", "Don't Ask", ModeReach::Asks),
            ("plan", "Plan", ModeReach::Asks),
            ("default", "Default", ModeReach::Asks),
            ("auto", "Auto", ModeReach::Auto),
            (
                "https://agentclientprotocol.com/protocol/session-modes#autopilot",
                "Autopilot",
                ModeReach::Auto,
            ),
            ("acceptEdits", "Accept Edits", ModeReach::Edits),
            ("auto-edit", "Auto Edit", ModeReach::Edits),
            ("build", "Build", ModeReach::Asks),
        ];
        for (id, name, reach) in cases {
            assert_eq!(mode_reach(id, name), reach, "{id} / {name}");
        }
    }

    #[test]
    fn full_access_picks_the_widest_mode() {
        let state = modes(
            "default",
            &[
                ("default", "Default"),
                ("auto-edit", "Auto Edit"),
                ("yolo", "YOLO"),
            ],
        );
        assert_eq!(
            registry_mode_write(RuntimeMode::FullAccess, &context(Some(&state), &[])),
            ModeWrite::SetMode("yolo".into())
        );
        let current = modes("yolo", &[("default", "Default"), ("yolo", "YOLO")]);
        assert_eq!(
            registry_mode_write(RuntimeMode::FullAccess, &context(Some(&current), &[])),
            ModeWrite::Keep
        );
    }

    #[test]
    fn full_access_writes_the_mode_option() {
        let options = [json!({
            "id": "permission_mode", "category": "mode", "type": "select", "currentValue": "default",
            "options": [{"value": "default", "name": "Default"}, {"value": "bypassPermissions", "name": "Bypass"}]
        })];
        let ModeWrite::Config(write) =
            registry_mode_write(RuntimeMode::FullAccess, &context(None, &options))
        else {
            panic!("expected a config write");
        };
        assert_eq!(write.config_id, "permission_mode");
        assert_eq!(write.value, json!("bypassPermissions"));
    }

    #[test]
    fn without_a_full_mode_the_closest_is_used_and_noted() {
        let state = modes(
            "default",
            &[
                ("default", "Default"),
                ("acceptEdits", "Accept Edits"),
                ("auto", "Auto"),
            ],
        );
        assert_eq!(
            registry_mode_write(RuntimeMode::FullAccess, &context(Some(&state), &[])),
            ModeWrite::SetMode("auto".into())
        );
        let (choices, current) = mode_choices(Some(&state), &[]);
        assert_eq!(
            full_access_note(&choices, current.as_deref()).as_deref(),
            Some(
                "This agent has no full-access mode. Full access runs it in its \"Auto\" mode, and GOAT approves the permission requests the agent sends."
            )
        );
        let asks = modes("ask", &[("ask", "Ask"), ("plan", "Plan")]);
        assert_eq!(
            registry_mode_write(RuntimeMode::FullAccess, &context(Some(&asks), &[])),
            ModeWrite::Keep
        );
        let (choices, current) = mode_choices(Some(&asks), &[]);
        assert!(
            full_access_note(&choices, current.as_deref())
                .unwrap()
                .contains("keeps its \"Ask\" mode")
        );
        let yolo = modes("default", &[("default", "Default"), ("yolo", "YOLO")]);
        let (choices, current) = mode_choices(Some(&yolo), &[]);
        assert_eq!(full_access_note(&choices, current.as_deref()), None);
        assert_eq!(full_access_note(&[], None), None);
    }

    #[test]
    fn other_modes_leave_a_full_access_mode() {
        let state = modes(
            "yolo",
            &[("plan", "Plan"), ("default", "Default"), ("yolo", "YOLO")],
        );
        assert_eq!(
            registry_mode_write(RuntimeMode::ApprovalRequired, &context(Some(&state), &[])),
            ModeWrite::SetMode("default".into())
        );
        let normal = modes("default", &[("default", "Default"), ("yolo", "YOLO")]);
        assert_eq!(
            registry_mode_write(RuntimeMode::AutoAcceptEdits, &context(Some(&normal), &[])),
            ModeWrite::Keep
        );
        let auto = modes(
            "auto",
            &[("plan", "Plan"), ("auto", "Auto"), ("ask", "Ask")],
        );
        assert_eq!(
            registry_mode_write(RuntimeMode::ApprovalRequired, &context(Some(&auto), &[])),
            ModeWrite::Keep
        );
    }

    #[test]
    fn an_unknown_runtime_mode_gets_the_most_restrictive_mode() {
        let unknown = || RuntimeMode::Unknown("future-mode".into());
        let edits = modes(
            "acceptEdits",
            &[
                ("plan", "Plan"),
                ("acceptEdits", "Accept Edits"),
                ("default", "Default"),
            ],
        );
        assert_eq!(
            registry_mode_write(unknown(), &context(Some(&edits), &[])),
            ModeWrite::SetMode("default".into())
        );
        let yolo = modes("yolo", &[("yolo", "YOLO"), ("ask", "Ask")]);
        assert_eq!(
            registry_mode_write(unknown(), &context(Some(&yolo), &[])),
            ModeWrite::SetMode("ask".into())
        );
        let asks = modes("ask", &[("ask", "Ask"), ("yolo", "YOLO")]);
        assert_eq!(
            registry_mode_write(unknown(), &context(Some(&asks), &[])),
            ModeWrite::Keep
        );
    }
}
