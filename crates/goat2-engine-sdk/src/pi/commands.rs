//! What Pi's `get_commands` lists: slash commands and skills (v1 provider-pi commands.ts:1-100).

use goat2_contracts::{ServerProviderSkill, SkillSource};
use serde_json::Value;

use super::session::PiProfile;
use crate::catalog::{ProbeCatalog, ProviderSkill, ProviderSlashCommand, SlashCommandInput};

/// The skills as the provider status lists them, named after the CLI that found them.
pub(super) fn provider_skills(
    profile: PiProfile,
    skills: &[ProviderSkill],
) -> Vec<ServerProviderSkill> {
    skills
        .iter()
        .cloned()
        .map(|skill| ServerProviderSkill {
            name: skill.name,
            description: skill.description,
            path: skill.path,
            scope: skill.scope,
            enabled: skill.enabled,
            display_name: skill.display_name,
            short_description: skill.short_description,
            user_invocation_only: skill.user_invocation_only,
            user_invocable: skill.user_invocable,
            source: Some(SkillSource::Agents),
            harness_id: Some(profile.binary().into()),
            ..Default::default()
        })
        .collect()
}

/// commands.ts:4-9: get_commands omits TUI builtins, so GOAT offers /compact (mapped to RPC compact).
fn pi_compact() -> ProviderSlashCommand {
    ProviderSlashCommand {
        name: "compact".into(),
        description: Some("Summarize the conversation and reduce context usage".into()),
        input: Some(SlashCommandInput {
            hint: "Optional instructions".into(),
        }),
    }
}

/// commands.ts:97-100: a trimmed, non-empty string field.
fn record_string(value: Option<&Value>, key: &str) -> Option<String> {
    let text = value?.get(key)?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// commands.ts:37-43.
fn normalize_skill_scope(scope: Option<String>) -> Option<String> {
    let scope = scope?;
    Some(match scope.trim().to_lowercase().as_str() {
        "global" | "personal" => "user".into(),
        "workspace" | "local" => "project".into(),
        _ => scope,
    })
}

/// commands.ts:26-30,45-91: `source: "skill"` entries are skills (`skill:` prefix dropped); the
/// rest are slash commands after /compact, which replaces any engine `compact`.
pub(super) fn parse_commands(data: Option<&Value>) -> ProbeCatalog {
    let mut catalog = ProbeCatalog {
        skills: Vec::new(),
        slash_commands: vec![pi_compact()],
    };
    let Some(commands) = data
        .and_then(|data| data.get("commands"))
        .and_then(Value::as_array)
    else {
        return catalog;
    };
    for command in commands {
        let Some(command_name) = record_string(Some(command), "name") else {
            continue;
        };
        let description = record_string(Some(command), "description");
        if record_string(Some(command), "source").as_deref() == Some("skill") {
            let name = command_name
                .strip_prefix("skill:")
                .unwrap_or(&command_name)
                .to_owned();
            if name.is_empty() {
                continue;
            }
            let source_info = command.get("sourceInfo");
            let interface = command.get("interface");
            let first = |key: &str, sources: [Option<&Value>; 3]| {
                sources
                    .into_iter()
                    .find_map(|source| record_string(source, key))
            };
            catalog.skills.push(ProviderSkill {
                path: first("path", [source_info, Some(command), None])
                    .unwrap_or_else(|| format!("pi:skill:{name}")),
                scope: normalize_skill_scope(
                    record_string(source_info, "scope")
                        .or_else(|| record_string(Some(command), "location")),
                ),
                display_name: first("displayName", [Some(command), source_info, interface]),
                short_description: first(
                    "shortDescription",
                    [Some(command), source_info, interface],
                ),
                name,
                description,
                enabled: true,
                user_invocation_only: None,
                user_invocable: None,
            });
            continue;
        }
        if command_name != "compact" {
            catalog.slash_commands.push(ProviderSlashCommand {
                name: command_name,
                description,
                input: None,
            });
        }
    }
    catalog
}
