//! One provider instance's inventories in one working directory (moved out of the goat2-host
//! facade's `providers` module; it needs no `Host`).

use goat2_contracts::{ProviderProbeResult, ServerProviderWorkspaceSnapshot};
use goat2_engine_api::WorkspaceProbeResult;

use super::host_skills::HostLists;

/// A cwd's snapshot as the driver reported it, which of its lists follow the machine ones, and
/// what the host reads from files for that cwd (added to the snapshot when the row is published).
#[derive(Clone)]
pub struct WorkspaceInventory {
    pub snapshot: ServerProviderWorkspaceSnapshot,
    pub commands_inherited: bool,
    pub skills_inherited: bool,
    /// The skills are what a session reported, so a later report of the folder replaces them.
    pub skills_from_session: bool,
    pub host_lists: HostLists,
}

/// A cwd's new driver result over its previous inventory: an unreported list keeps the previous
/// one (or follows the machine's), and pending commands keep the last complete ones.
pub fn merge_workspace(
    cwd: String,
    result: WorkspaceProbeResult,
    previous: Option<WorkspaceInventory>,
    machine: &ProviderProbeResult,
) -> WorkspaceInventory {
    let fallback_commands = || {
        previous
            .as_ref()
            .map(|p| (p.snapshot.slash_commands.clone(), p.commands_inherited))
            .unwrap_or_else(|| (machine.slash_commands.clone().unwrap_or_default(), true))
    };
    let (slash_commands, commands_inherited) = if result.slash_commands_pending {
        previous
            .as_ref()
            .map(|p| (p.snapshot.slash_commands.clone(), p.commands_inherited))
            .or_else(|| result.slash_commands.map(|commands| (commands, false)))
            .unwrap_or_else(fallback_commands)
    } else {
        result
            .slash_commands
            .map(|commands| (commands, false))
            .unwrap_or_else(fallback_commands)
    };
    let skills_from_session =
        result.skills.is_none() && previous.as_ref().is_some_and(|p| p.skills_from_session);
    let (skills, skills_inherited) =
        result
            .skills
            .map(|skills| (skills, false))
            .unwrap_or_else(|| {
                previous
                    .as_ref()
                    .map(|p| (p.snapshot.skills.clone(), p.skills_inherited))
                    .unwrap_or_else(|| (machine.skills.clone().unwrap_or_default(), true))
            });
    WorkspaceInventory {
        snapshot: ServerProviderWorkspaceSnapshot {
            cwd,
            checked_at: result.checked_at,
            slash_commands,
            skills,
            slash_commands_pending: result.slash_commands_pending.then_some(true),
        },
        commands_inherited,
        skills_inherited,
        skills_from_session,
        host_lists: HostLists::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{ServerProviderSkill, ServerProviderSlashCommand};

    fn command(name: &str) -> ServerProviderSlashCommand {
        ServerProviderSlashCommand {
            name: name.into(),
            description: None,
            input: None,
        }
    }
    fn skill(name: &str) -> ServerProviderSkill {
        ServerProviderSkill {
            name: name.into(),
            description: None,
            path: format!("/{name}"),
            scope: None,
            enabled: true,
            display_name: None,
            short_description: None,
            user_invocation_only: None,
            user_invocable: None,
            ..Default::default()
        }
    }
    fn result(
        commands: Option<Vec<ServerProviderSlashCommand>>,
        pending: bool,
        skills: Option<Vec<ServerProviderSkill>>,
    ) -> WorkspaceProbeResult {
        WorkspaceProbeResult {
            slash_commands: commands,
            slash_commands_pending: pending,
            skills,
            checked_at: "2026-12-02T00:00:00Z".into(),
        }
    }
    #[test]
    fn pending_keeps_previous_commands_while_skills_replace_and_empty_clears() {
        let mut machine: ProviderProbeResult = serde_json::from_value(serde_json::json!({
            "installed": true,
            "version": null,
            "status": "ready",
            "auth": { "status": "unknown" },
            "checkedAt": "2026-12-02T00:00:00Z",
            "models": []
        }))
        .unwrap();
        machine.slash_commands = Some(vec![command("machine")]);
        machine.skills = Some(vec![skill("machine")]);
        let first = merge_workspace(
            "/one".into(),
            result(Some(vec![command("local")]), false, None),
            None,
            &machine,
        );
        assert!(!first.commands_inherited && first.skills_inherited);
        let pending = merge_workspace(
            "/one".into(),
            result(
                Some(vec![command("partial")]),
                true,
                Some(vec![skill("local")]),
            ),
            Some(first),
            &machine,
        );
        assert_eq!(pending.snapshot.slash_commands, vec![command("local")]);
        assert_eq!(pending.snapshot.skills, vec![skill("local")]);
        assert!(!pending.skills_inherited);
        let cleared = merge_workspace(
            "/one".into(),
            result(Some(vec![]), false, None),
            Some(pending),
            &machine,
        );
        assert!(cleared.snapshot.slash_commands.is_empty());
        assert_eq!(cleared.snapshot.skills, vec![skill("local")]);
    }
}
