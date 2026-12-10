//! OpenCode 1 skills and slash-command inventory.

use crate::{
    common::catalog::{compact_slash_command, trim_optional},
    runtime::http::{Http, Request},
};
use goat2_engine_sdk::catalog::{
    ProbeCatalog, ProbeCatalogUpdate, ProviderSkill, ProviderSlashCommand, SlashCommandInput,
};
use serde_json::Value;
use std::{collections::HashSet, path::Path, time::Duration};

/// Port of `apps/engine-helper/src/engines/opencode/catalog.ts:12-45,79-105`.
pub(crate) async fn read(http: &Http, cwd: Option<&Path>) -> ProbeCatalogUpdate {
    let skills = http.call(Request::get("/skill"));
    let mut request = Request::get("/command");
    if cwd.is_some() {
        request = request.timeout(Duration::from_secs(10));
    }
    let (skills, commands) = tokio::join!(skills, http.call(request));
    if skills.is_err() && cwd.is_some() {
        return ProbeCatalogUpdate::Failed(format!(
            "Failed to probe OpenCode commands and skills for '{}'",
            cwd.map(|p| p.display().to_string()).unwrap_or_default()
        ));
    }
    let skills = skills.unwrap_or(Value::Null);
    let commands = commands.unwrap_or(Value::Null);
    ProbeCatalogUpdate::Listed(ProbeCatalog {
        skills: map_skills(&skills),
        slash_commands: map_commands(&commands),
    })
}

fn field<'a>(entry: &'a Value, key: &str) -> Option<&'a str> {
    trim_optional(entry.get(key).and_then(Value::as_str))
}

fn map_skills(value: &Value) -> Vec<ProviderSkill> {
    let mut out = Vec::new();
    for entry in value.as_array().into_iter().flatten() {
        let (Some(name), Some(path)) = (field(entry, "name"), field(entry, "location")) else {
            continue;
        };
        let description = field(entry, "description").map(str::to_owned);
        out.push(ProviderSkill {
            name: name.into(),
            path: path.into(),
            enabled: true,
            description: description.clone(),
            short_description: description,
            scope: None,
            display_name: None,
            user_invocation_only: None,
            user_invocable: None,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn map_commands(value: &Value) -> Vec<ProviderSlashCommand> {
    let mut out = vec![compact_slash_command()];
    let mut names = HashSet::from(["compact".to_owned()]);
    for entry in value.as_array().into_iter().flatten() {
        let Some(name) = field(entry, "name") else {
            continue;
        };
        if entry.get("source").and_then(Value::as_str) == Some("skill")
            || !names.insert(name.into())
        {
            continue;
        }
        let hint = entry
            .get("hints")
            .and_then(Value::as_array)
            .map(|hints| {
                hints
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        out.push(ProviderSlashCommand {
            name: name.into(),
            description: field(entry, "description").map(str::to_owned),
            input: trim_optional(Some(&hint)).map(|hint| SlashCommandInput { hint: hint.into() }),
        });
    }
    out
}

#[cfg(test)]
#[path = "catalog_tests.rs"]
mod tests;
