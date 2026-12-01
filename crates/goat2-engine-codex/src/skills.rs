//! Codex skills and slash commands for the provider probe (GOAT v1
//! `apps/server/src/provider/codexSkillsList.ts` `parseCodexSkillsListResponse` and the
//! `slashCommands` of `CodexProvider.ts:983-996`, `snapshotProbe.ts:63-66` @ 916b5ccc1b2).

use goat2_contracts::{
    ServerProviderSkill, ServerProviderSlashCommand, ServerProviderSlashCommandInput,
};
use serde_json::Value;

/// Contract bounds (goat2-contracts `provider_inventory_validation`): names and scopes 256
/// UTF-16 units, descriptions 1,024, paths 4,096, at most 500 entries.
const NAME_MAX: usize = 256;
const DESCRIPTION_MAX: usize = 1024;
const PATH_MAX: usize = 4096;
const LIST_MAX: usize = 500;

/// ECMAScript `\s`, the whitespace the contract trims (a copy of goat2-contracts
/// `serde_util::is_ecmascript_whitespace`, which is crate-private): it includes U+FEFF and
/// excludes U+0085, unlike Rust's `str::trim`.
fn is_ecmascript_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{9}' | '\u{a}' | '\u{b}' | '\u{c}' | '\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// `text` as the contract carries it: trimmed of ECMAScript whitespace, nonblank and at most
/// `max` UTF-16 units (the contract checks all three on serialization, so a string that fails
/// would make the whole provider frame unsendable). None when it cannot be carried.
fn carry(text: &str, max: usize) -> Option<String> {
    let text = text.trim_matches(is_ecmascript_whitespace);
    (!text.is_empty() && text.encode_utf16().count() <= max).then(|| text.to_owned())
}

/// A description as the contract's producer policy carries it (C5-42 PROVENANCE): trimmed,
/// cut at a character boundary to `max` UTF-16 units (trimmed again after the cut), None when
/// blank.
fn cut(text: &str, max: usize) -> Option<String> {
    let text = text.trim_matches(is_ecmascript_whitespace);
    let mut units = 0;
    let end = text
        .char_indices()
        .find(|(_, c)| {
            units += c.len_utf16();
            units > max
        })
        .map_or(text.len(), |(i, _)| i);
    let text = text[..end].trim_end_matches(is_ecmascript_whitespace);
    (!text.is_empty()).then(|| text.to_owned())
}

/// A skill rebuilt so the contract can carry it (C5-42 producer policy): a blank or over-limit
/// name or path leaves the skill out, a blank or over-limit scope or display name is omitted,
/// descriptions are cut to their limit, and the result must serialize (the contract is the last
/// word, so a rule this copy misses still never reaches the wire).
fn carried(skill: ServerProviderSkill) -> Option<ServerProviderSkill> {
    let opt = |text: Option<String>, max: usize| text.and_then(|t| carry(&t, max));
    let cut_opt = |text: Option<String>| text.and_then(|t| cut(&t, DESCRIPTION_MAX));
    let skill = ServerProviderSkill {
        name: carry(&skill.name, NAME_MAX)?,
        path: carry(&skill.path, PATH_MAX)?,
        enabled: skill.enabled,
        description: cut_opt(skill.description),
        scope: opt(skill.scope, NAME_MAX),
        display_name: opt(skill.display_name, NAME_MAX),
        short_description: cut_opt(skill.short_description),
        user_invocation_only: skill.user_invocation_only,
        user_invocable: skill.user_invocable,
    };
    serde_json::to_value(&skill).is_ok().then_some(skill)
}

/// `skills` with `redact` applied to every text, each skill carried again afterwards: a
/// replacement can change a text's length, and a result that no longer fits the contract must
/// be cut or dropped, never fall back to the unredacted text.
pub fn redacted(
    skills: Vec<ServerProviderSkill>,
    redact: impl Fn(&str) -> String,
) -> Vec<ServerProviderSkill> {
    let opt = |text: Option<String>| text.map(|t| redact(&t));
    skills
        .into_iter()
        .filter_map(|s| {
            carried(ServerProviderSkill {
                name: redact(&s.name),
                path: redact(&s.path),
                description: opt(s.description),
                scope: opt(s.scope),
                display_name: opt(s.display_name),
                short_description: opt(s.short_description),
                ..s
            })
        })
        .collect()
}

/// v1 parseCodexSkillsListResponse: the entry for `cwd`, else every entry's skills, mapped by the
/// contract's producer policy (lane C, C5-42; see `carried`); the first 500 are kept. None when
/// the answer is not a skills/list response.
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
    let text = |v: Option<&Value>| v.and_then(Value::as_str).map(str::to_owned);
    let interface = value.get("interface").filter(|i| i.is_object());
    carried(ServerProviderSkill {
        name: text(value.get("name"))?,
        path: text(value.get("path"))?,
        enabled: value.get("enabled")?.as_bool()?,
        description: text(value.get("description")),
        scope: text(value.get("scope")),
        display_name: text(interface.and_then(|i| i.get("displayName"))),
        // v1: skill.shortDescription ?? skill.interface?.shortDescription (a blank top-level one,
        // which the contract omits, falls back too).
        short_description: text(value.get("shortDescription"))
            .filter(|s| cut(s, DESCRIPTION_MAX).is_some())
            .or_else(|| text(interface.and_then(|i| i.get("shortDescription")))),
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
