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

fn is_plan_token(text: &str) -> bool {
    let last = text.rsplit(['#', '/']).next().unwrap_or_default();
    let lower = last.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "plan" | "planmode" | "plan-mode" | "plan_mode" | "architect"
    ) {
        return true;
    }
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|part| matches!(part, "plan" | "architect"))
}

/// The first offered mode that represents read-only planning (`plan`, `plan-mode`, `architect`).
pub fn plan_mode(choices: &[(String, String)]) -> Option<&str> {
    choices
        .iter()
        .find_map(|(id, name)| (is_plan_token(id) || is_plan_token(name)).then_some(id.as_str()))
}

/// Restore the session mode when exiting Plan mode back to `mode`, clamping against the runtime
/// mode's allowed reach (and failing closed for `RuntimeMode::Unknown`) so leaving Plan mode can
/// never escalate back into `FullAccess` under a more restrictive runtime mode.
pub fn restore_after_plan(prior: &str, mode: RuntimeMode, context: &ModeContext<'_>) -> ModeWrite {
    let (choices, _) = mode_choices(context.modes, context.config_options);
    if mode == RuntimeMode::FullAccess {
        return match widest_mode(&choices) {
            Some((id, _, _)) => runtime_set_mode(id, context),
            None => runtime_set_mode(prior, context),
        };
    }
    let reach_of = |mode_id: &str| {
        let name = choices
            .iter()
            .find(|(id, _)| id == mode_id)
            .map_or(mode_id, |(_, name)| name.as_str());
        mode_reach(mode_id, name)
    };
    let allowed = match mode {
        RuntimeMode::Auto => ModeReach::Auto,
        RuntimeMode::AutoAcceptEdits => ModeReach::Edits,
        _ => ModeReach::Asks,
    };
    if reach_of(prior) <= allowed {
        runtime_set_mode(prior, context)
    } else if let Some(id) = widest_mode_within(&choices, allowed) {
        runtime_set_mode(id, context)
    } else if let RuntimeMode::Unknown(name) = &mode {
        ModeWrite::Unavailable(format!(
            "GOAT does not know the runtime mode \"{name}\", and this agent's \"{prior}\" mode acts without asking while it offers no mode that asks other than planning; the turn does not run."
        ))
    } else {
        ModeWrite::Keep
    }
}

/// The widest offered mode within `allowed` that is not a plan mode (a plan mode never carries out
/// the turn), the first one on a tie.
fn widest_mode_within(choices: &[(String, String)], allowed: ModeReach) -> Option<&str> {
    let mut best: Option<(&str, ModeReach)> = None;
    for (id, name) in choices {
        let reach = mode_reach(id, name);
        let plan = key(id).contains("plan") || key(name).contains("plan");
        if reach <= allowed && !plan && best.is_none_or(|(_, b)| reach > b) {
            best = Some((id, reach));
        }
    }
    best.map(|(id, _)| id)
}

/// The mode write for a registry agent. Full access writes the widest mode.
///
/// Leaving full access while the session is still in the mode GOAT wrote for it
/// ([ModeContext::before_full_access]) goes back to the mode the session was in before, or, when
/// that mode reaches past what the runtime mode allows, to the widest offered mode it allows
/// (asking for approval-required, at most edits for auto-accept-edits, at most auto for auto);
/// with no such mode the earlier mode is restored, as if full access never ran.
///
/// A runtime mode this build does not know (`RuntimeMode::Unknown`) gets the most restrictive
/// mode that still works: any session mode that acts without asking is left for the first offered
/// mode that asks and is not a plan mode; with none, the turn fails ([ModeWrite::Unavailable]),
/// since an unknown mode must never grant or approve on its own. Any other runtime mode leaves only
/// a full-access mode the session is in (a resumed or loaded session can report one) for the widest
/// mode it allows; otherwise the agent's mode stays.
pub fn registry_mode_write(mode: RuntimeMode, context: &ModeContext<'_>) -> ModeWrite {
    let (choices, current) = mode_choices(context.modes, context.config_options);
    if mode == RuntimeMode::FullAccess {
        return match widest_mode(&choices) {
            Some((id, _, _)) => runtime_set_mode(id, context),
            None => ModeWrite::Keep,
        };
    }
    let reach_of = |mode_id: &str| {
        let name = choices
            .iter()
            .find(|(id, _)| id == mode_id)
            .map_or(mode_id, |(_, name)| name.as_str());
        mode_reach(mode_id, name)
    };
    // The widest reach the runtime mode allows.
    let allowed = match mode {
        RuntimeMode::Auto => ModeReach::Auto,
        RuntimeMode::AutoAcceptEdits => ModeReach::Edits,
        _ => ModeReach::Asks,
    };
    if let Some(before) = context.before_full_access {
        let target = if reach_of(before) <= allowed {
            before
        } else if let Some(id) = widest_mode_within(&choices, allowed) {
            id
        } else if let RuntimeMode::Unknown(name) = &mode {
            // An unknown mode never brings back a mode that acts without asking, whatever ran
            // before full access (final review 2 of a00977c73f, finding 1).
            return ModeWrite::Unavailable(format!(
                "GOAT does not know the runtime mode \"{name}\", and this agent's \"{before}\" mode acts without asking while it offers no mode that asks other than planning; the turn does not run."
            ));
        } else {
            before
        };
        return runtime_set_mode(target, context);
    }
    let current_reach = current.as_deref().map(reach_of);
    // The reach a current mode must have to be left.
    let leave_from = match mode {
        RuntimeMode::Unknown(_) => ModeReach::Edits,
        _ => ModeReach::Full,
    };
    if current_reach.is_none_or(|reach| reach < leave_from) {
        return ModeWrite::Keep;
    }
    match (widest_mode_within(&choices, allowed), &mode) {
        (Some(id), _) => runtime_set_mode(id, context),
        (None, RuntimeMode::Unknown(name)) => ModeWrite::Unavailable(format!(
            "GOAT does not know the runtime mode \"{name}\", and this agent's \"{}\" mode acts without asking while it offers no mode that asks other than planning; the turn does not run.",
            current.unwrap_or_default()
        )),
        (None, _) => ModeWrite::Keep,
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
            before_full_access: None,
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

    #[test]
    fn an_unknown_runtime_mode_never_keeps_acting_without_asking() {
        let unknown = || RuntimeMode::Unknown("future-mode".into());
        for (current, name) in [("yolo", "YOLO"), ("auto", "Auto")] {
            let state = modes(current, &[(current, name), ("plan", "Plan")]);
            let ModeWrite::Unavailable(message) =
                registry_mode_write(unknown(), &context(Some(&state), &[]))
            else {
                panic!("{current} with plan must fail the turn");
            };
            assert!(message.contains("future-mode"), "{message}");
        }
        // The same after full access: GOAT wrote yolo over the agent's own auto, and an unknown
        // mode must not restore auto when no mode that asks (other than plan) exists.
        let state = modes(
            "yolo",
            &[("auto", "Auto"), ("plan", "Plan"), ("yolo", "YOLO")],
        );
        let after_full_access = registry_mode_write(
            unknown(),
            &ModeContext {
                before_full_access: Some("auto"),
                ..context(Some(&state), &[])
            },
        );
        assert!(
            matches!(&after_full_access, ModeWrite::Unavailable(m) if m.contains("future-mode")),
            "after full access an unknown mode must fail the turn, got {after_full_access:?}"
        );
    }

    #[test]
    fn leaving_full_access_goes_back_or_to_the_widest_allowed_mode() {
        let state = modes(
            "yolo",
            &[
                ("auto", "Auto"),
                ("plan", "Plan"),
                ("default", "Default"),
                ("acceptEdits", "Accept Edits"),
                ("yolo", "YOLO"),
            ],
        );
        let write = |mode: RuntimeMode, before: &str| {
            registry_mode_write(
                mode,
                &ModeContext {
                    before_full_access: Some(before),
                    ..context(Some(&state), &[])
                },
            )
        };
        let set = |id: &str| ModeWrite::SetMode(id.into());
        assert_eq!(write(RuntimeMode::ApprovalRequired, "plan"), set("plan"));
        assert_eq!(write(RuntimeMode::ApprovalRequired, "auto"), set("default"));
        assert_eq!(
            write(RuntimeMode::AutoAcceptEdits, "auto"),
            set("acceptEdits")
        );
        assert_eq!(write(RuntimeMode::Auto, "auto"), set("auto"));
        assert_eq!(write(RuntimeMode::Auto, "default"), set("default"));
        // Nothing the runtime mode allows besides plan: back to the agent's own mode.
        let only = modes(
            "yolo",
            &[("auto", "Auto"), ("plan", "Plan"), ("yolo", "YOLO")],
        );
        assert_eq!(
            registry_mode_write(
                RuntimeMode::ApprovalRequired,
                &ModeContext {
                    before_full_access: Some("auto"),
                    ..context(Some(&only), &[])
                },
            ),
            set("auto")
        );
    }

    #[test]
    fn default_flavor_plan_selection_does_not_treat_ask_as_plan() {
        use crate::AcpFlavor;
        let flavor = crate::agents::fx::Fx::default();
        let choices = vec![
            ("agent".into(), "Agent".into()),
            ("ask".into(), "Ask".into()),
        ];
        assert_eq!(flavor.plan_session_mode(&choices), None);
    }

    #[test]
    fn plan_mode_finds_plan_or_architect_and_returns_none_when_absent() {
        let with_plan = vec![
            ("default".into(), "Default".into()),
            ("plan".into(), "Plan".into()),
        ];
        assert_eq!(plan_mode(&with_plan), Some("plan"));

        let with_architect = vec![
            ("code".into(), "Code".into()),
            ("architect".into(), "Architect".into()),
        ];
        assert_eq!(plan_mode(&with_architect), Some("architect"));

        let without_plan = vec![
            ("default".into(), "Default".into()),
            ("explanation".into(), "Explanation".into()),
            ("yolo".into(), "YOLO".into()),
        ];
        assert_eq!(plan_mode(&without_plan), None);

        // Exiting Plan mode when runtime_mode dropped to ApprovalRequired must not restore yolo.
        let state = modes(
            "plan",
            &[("default", "Default"), ("plan", "Plan"), ("yolo", "YOLO")],
        );
        assert_eq!(
            restore_after_plan(
                "yolo",
                RuntimeMode::ApprovalRequired,
                &context(Some(&state), &[])
            ),
            ModeWrite::SetMode("default".into())
        );
        let only_yolo = modes("plan", &[("plan", "Plan"), ("yolo", "YOLO")]);
        assert!(matches!(
            restore_after_plan(
                "yolo",
                RuntimeMode::Unknown("strict".into()),
                &context(Some(&only_yolo), &[])
            ),
            ModeWrite::Unavailable(_)
        ));
    }
}
