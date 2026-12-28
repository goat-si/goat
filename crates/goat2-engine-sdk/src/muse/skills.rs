//! Muse's skills, from `muse skills list --json` for the probes and from the session's `skill/list`.
//! The CLI documents its fields without a versioned schema, so a row that cannot be read is left out.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_contracts::{
    ServerProviderSkill, ServerProviderSlashCommand, ServerProviderSlashCommandInput, SkillSource,
};
use serde_json::Value;
use tokio::time::Instant;

use super::launch::MuseLaunch;
use super::run::{RunError, run};
use crate::workspace_trust::WorkspaceTrust;

const LIST_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_OUTPUT: usize = 2 * 1024 * 1024;
const MAX_SKILLS: usize = 256;
const TRUST_WORKSPACE: &str = "--trust-workspace";

/// The commands a session runs itself (session/compact.rs, session/goal_command.rs).
pub(super) fn slash_commands() -> Vec<ServerProviderSlashCommand> {
    vec![
        ServerProviderSlashCommand {
            name: "compact".into(),
            description: Some("Summarize the conversation and reduce context usage".into()),
            input: None,
        },
        ServerProviderSlashCommand {
            name: "goal".into(),
            description: Some("Set a goal Muse keeps working toward until it is done".into()),
            input: Some(ServerProviderSlashCommandInput {
                hint: "Objective, or pause, resume, clear".into(),
            }),
        },
    ]
}

/// Whether the host trusts `folder`. No policy, or one that does not answer in time, is a no.
pub(super) async fn is_trusted(trust: Option<&WorkspaceTrust>, folder: &Path) -> bool {
    let Some(trust) = trust.cloned() else {
        return false;
    };
    let folder = folder.to_path_buf();
    let answer = tokio::task::spawn_blocking(move || trust.is_trusted(&folder));
    matches!(
        tokio::time::timeout(LIST_TIMEOUT, answer).await,
        Ok(Ok(true))
    )
}

/// The skills Muse finds in `folder`. In an untrusted one Muse never runs, and only the person's skills
/// are listed. None: they could not be read.
pub(super) async fn discover_in(
    launch: &MuseLaunch,
    folder: &Path,
    trust: Option<&WorkspaceTrust>,
) -> Option<Vec<ServerProviderSkill>> {
    let trusted = is_trusted(trust, folder).await;
    discover(launch, trusted.then(|| folder.to_path_buf())).await
}

/// The machine's skills, with those of the project in `trusted_folder`.
pub(super) async fn discover(
    launch: &MuseLaunch,
    trusted_folder: Option<PathBuf>,
) -> Option<Vec<ServerProviderSkill>> {
    let trusted = trusted_folder.is_some();
    let mut launch = launch.clone().with_cwd(trusted_folder);
    // The person's launch arguments may name it too: only the host's policy decides here.
    launch
        .args
        .retain(|arg| arg.split('=').next() != Some(TRUST_WORKSPACE));
    let mut args = vec!["skills", "list", "--source", "all", "--json"];
    if trusted {
        args.push(TRUST_WORKSPACE);
    }
    let mut command = launch.command(None, &args);
    goat2_engine_api::cli::scrub_probe_credentials(&mut command.env_set, &mut command.env_remove);
    let deadline = Instant::now() + LIST_TIMEOUT;
    for program in command.cli_candidates() {
        command.program = program;
        let left = deadline.saturating_duration_since(Instant::now());
        match run(&command, left, MAX_OUTPUT).await {
            Ok(done) if done.succeeded => {
                let answer: Value = serde_json::from_slice(&done.stdout).ok()?;
                return from_cli(&answer, trusted);
            }
            Err(RunError::TimedOut) => return None,
            Ok(_) | Err(RunError::NotFound | RunError::Spawn) => {}
        }
    }
    None
}

fn text(row: &Value, key: &str) -> Option<String> {
    let text = row.get(key)?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// A scope this build does not know counts as the project's.
fn is_listed(scope: Option<&str>, trusted: bool) -> bool {
    trusted || matches!(scope, Some("user" | "built-in" | "bundled" | "plugin"))
}

fn collect(
    rows: &Value,
    read: impl Fn(&Value) -> Option<ServerProviderSkill>,
) -> Option<Vec<ServerProviderSkill>> {
    let mut seen = HashSet::new();
    let rows = rows.get("skills")?.as_array()?.iter();
    Some(
        rows.filter_map(read)
            .filter(|skill| seen.insert(skill.name.clone()))
            .take(MAX_SKILLS)
            .collect(),
    )
}

fn skill(name: String, shown: Option<String>, plugin: Option<String>) -> ServerProviderSkill {
    ServerProviderSkill {
        display_name: shown.filter(|shown| *shown != name),
        path: format!("muse:skill:{name}"),
        name,
        enabled: true,
        source: Some(SkillSource::Agents),
        harness_id: Some("muse".into()),
        plugin_name: plugin,
        ..Default::default()
    }
}

fn from_cli(answer: &Value, trusted: bool) -> Option<Vec<ServerProviderSkill>> {
    collect(answer, |row| {
        let scope = text(row, "scope");
        if !is_listed(scope.as_deref(), trusted) {
            return None;
        }
        let id = text(row, "id").or_else(|| text(row, "name"))?;
        // A plugin's skill is `<plugin>:<skill>`.
        let plugin = (scope.as_deref() == Some("plugin"))
            .then(|| id.split_once(':').map(|(plugin, _)| plugin.to_owned()))
            .flatten();
        let mut skill = skill(id, text(row, "name"), plugin);
        if let Some(path) = text(row, "path") {
            skill.path = path;
        }
        skill.description = text(row, "description");
        skill.scope = scope;
        let activation = text(row, "activation");
        skill.enabled = activation.as_deref() != Some("off");
        skill.user_invocation_only = matches!(
            activation.as_deref(),
            Some("userInvocableOnly" | "user-invocable-only")
        )
        .then_some(true);
        Some(skill)
    })
}

/// The `skill/list` result: what the person can call in the session.
pub(super) fn from_session(answer: &Value, trusted: bool) -> Option<Vec<ServerProviderSkill>> {
    collect(answer, |row| {
        let scope = text(row, "source");
        if !is_listed(scope.as_deref(), trusted) {
            return None;
        }
        let shown = text(row, "displayName");
        let mut skill = skill(text(row, "selector")?, shown, text(row, "pluginId"));
        skill.description = text(row, "description");
        skill.scope = scope;
        Some(skill)
    })
}
