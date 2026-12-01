//! Codex skills and slash commands for the provider probe (GOAT v1
//! `apps/server/src/provider/codexSkillsList.ts` `parseCodexSkillsListResponse` and the
//! `slashCommands` of `CodexProvider.ts:983-996`, `snapshotProbe.ts:63-66` @ 916b5ccc1b2).

use goat2_contracts::{
    ServerProviderSkill, ServerProviderSlashCommand, ServerProviderSlashCommandInput,
};
use serde_json::Value;

/// Contract bounds (goat2-contracts `provider_inventory_validation`): names and scopes 256
/// characters, descriptions 1,024, paths 4,096, at most 500 entries.
const NAME_MAX: usize = 256;
const DESCRIPTION_MAX: usize = 1024;
const PATH_MAX: usize = 4096;
const LIST_MAX: usize = 500;

/// v1 parseCodexSkillsListResponse: the entry for `cwd`, else every entry's skills. The contract
/// trims and refuses blank or over-limit strings (lane C, C5-42), so a skill whose name or path
/// cannot be carried is left out and an optional text that cannot be carried is dropped; at most
/// 500 are kept. None when the answer is not a skills/list response.
pub fn skills_from_list(response: &Value, cwd: &str) -> Option<Vec<ServerProviderSkill>> {
    let data = response.get("data")?.as_array()?;
    let entries: Vec<&Value> = match data
        .iter()
        .find(|e| e.get("cwd").and_then(Value::as_str) == Some(cwd))
    {
        Some(entry) => vec![entry],
        None => data.iter().collect(),
    };
    Some(
        entries
            .into_iter()
            .filter_map(|e| e.get("skills").and_then(Value::as_array))
            .flatten()
            .filter_map(skill)
            .take(LIST_MAX)
            .collect(),
    )
}

fn skill(value: &Value) -> Option<ServerProviderSkill> {
    let text = |v: Option<&Value>, max: usize| {
        v.and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.chars().count() <= max)
            .map(str::to_owned)
    };
    let interface = value.get("interface").filter(|i| i.is_object());
    Some(ServerProviderSkill {
        name: text(value.get("name"), NAME_MAX)?,
        path: text(value.get("path"), PATH_MAX)?,
        enabled: value.get("enabled")?.as_bool()?,
        description: text(value.get("description"), DESCRIPTION_MAX),
        scope: text(value.get("scope"), NAME_MAX),
        display_name: text(interface.and_then(|i| i.get("displayName")), NAME_MAX),
        // v1: skill.shortDescription ?? skill.interface?.shortDescription.
        short_description: text(value.get("shortDescription"), DESCRIPTION_MAX).or_else(|| {
            text(
                interface.and_then(|i| i.get("shortDescription")),
                DESCRIPTION_MAX,
            )
        }),
        user_invocation_only: None,
        user_invocable: None,
    })
}

/// v1's Codex slash commands (CodexProvider.ts:984-996): `compact` (snapshotProbe.ts:63-66),
/// `goal` and `feedback`.
pub fn slash_commands() -> Vec<ServerProviderSlashCommand> {
    let command = |name: &str, description: &str, hint: Option<&str>| ServerProviderSlashCommand {
        name: name.into(),
        description: Some(description.into()),
        input: hint.map(|hint| ServerProviderSlashCommandInput { hint: hint.into() }),
    };
    vec![
        command(
            "compact",
            "Summarize the conversation and reduce context usage",
            None,
        ),
        command(
            "goal",
            "Set a goal Codex keeps working toward until it is done",
            Some("Objective, or pause, resume, clear"),
        ),
        command(
            "feedback",
            "Send this thread and Codex logs to OpenAI",
            Some("Describe the issue (optional)"),
        ),
    ]
}
