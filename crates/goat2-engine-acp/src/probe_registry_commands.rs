//! The commands and skills an agent lists in `available_commands_update`, as GOAT's inventories.

use std::collections::HashSet;

use goat2_contracts::SkillSource;

use super::*;

/// Agents that list a skill as a command of its own namespace (OMP) name it with this in front.
const SKILL_PREFIX: &str = "skill:";
const GROK: &str = "grok";

/// v1 `ServerProviderSlashCommand`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashCommand {
    pub name: String,
    pub description: Option<String>,
    pub input_hint: Option<String>,
}

/// v1 `ServerProviderSkill` for a `$name` command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentSkill {
    pub name: String,
    pub description: Option<String>,
    pub path: String,
    pub scope: Option<String>,
    pub source: Option<SkillSource>,
    pub harness_id: Option<String>,
    pub plugin_name: Option<String>,
    pub aliases: Vec<String>,
}

/// v1 `AcpRegistryAvailableCommands`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AvailableCommands {
    pub slash_commands: Vec<SlashCommand>,
    pub skills: Vec<AgentSkill>,
}

impl AvailableCommands {
    /// Convert normalized ACP advertisements into the provider wire inventories.
    pub fn to_wire(
        &self,
    ) -> (
        Vec<goat2_contracts::ServerProviderSlashCommand>,
        Vec<goat2_contracts::ServerProviderSkill>,
    ) {
        let commands = self
            .slash_commands
            .iter()
            .map(|command| goat2_contracts::ServerProviderSlashCommand {
                name: command.name.clone(),
                description: command.description.clone(),
                input: command
                    .input_hint
                    .clone()
                    .map(|hint| goat2_contracts::ServerProviderSlashCommandInput { hint }),
            })
            .collect();
        let skills = self
            .skills
            .iter()
            .map(|skill| goat2_contracts::ServerProviderSkill {
                name: skill.name.clone(),
                description: skill.description.clone(),
                path: skill.path.clone(),
                scope: skill.scope.clone(),
                enabled: true,
                source: skill.source,
                harness_id: skill.harness_id.clone(),
                plugin_name: skill.plugin_name.clone(),
                aliases: (!skill.aliases.is_empty()).then(|| skill.aliases.clone()),
                ..Default::default()
            })
            .collect();
        (commands, skills)
    }
}

/// JS `encodeURIComponent`.
fn encode_uri_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The description and scope of a command its agent tags as a skill: `<what it does> (project skill)`,
/// or another of these tags. None when the command is not tagged.
fn tagged_skill(description: &str) -> Option<(&str, &'static str)> {
    let description = description.trim();
    let (rest, scope) = [
        ("(project skill)", "project"),
        ("(user skill)", "user"),
        ("(builtin skill)", "builtin"),
        ("(plugin skill)", "plugin"),
        ("(custom skill)", "custom"),
    ]
    .iter()
    .find_map(|(tag, scope)| Some((description.strip_suffix(tag)?, *scope)))?;
    (rest.is_empty() || rest.ends_with(char::is_whitespace)).then(|| (rest.trim_end(), scope))
}

/// An agent's name for where a skill comes from, in the words GOAT groups by.
pub(crate) fn skill_scope(raw: &str) -> Option<String> {
    let scope = raw.trim().to_lowercase();
    let scope = match scope.as_str() {
        "workspace" | "local" | "repo" => "project",
        "global" => "user",
        "bundled" | "built-in" => "builtin",
        other => other,
    };
    bounded_opaque_value(scope, MAX_ID_LENGTH)
}

fn command_name(command: &Value) -> Option<&str> {
    let name = command.get("name")?.as_str()?;
    Some(name.strip_prefix('/').unwrap_or(name))
}

fn meta_text<'a>(command: &'a Value, key: &str) -> Option<&'a str> {
    let text = command.get("_meta")?.get(key)?.as_str()?.trim();
    (!text.is_empty()).then_some(text)
}

/// The SKILL.md behind a command of Grok's, which describes the skill in `_meta`.
fn grok_skill_path(command: &Value) -> Option<String> {
    meta_text(command, "bareName").or_else(|| meta_text(command, "qualifiedName"))?;
    bounded_opaque_value(meta_text(command, "path")?, MAX_COMMAND_LINE_LENGTH)
}

fn is_tagged(command: &Value) -> bool {
    command
        .get("description")
        .and_then(Value::as_str)
        .is_some_and(|description| tagged_skill(description).is_some())
}

/// The command that runs the skill a message picks as `$name`. None when the agent lists no such skill,
/// or spells it `$name` itself.
pub(crate) fn skill_command(commands: &[Value], name: &str) -> Option<String> {
    let own = format!("${name}");
    let prefixed = format!("{SKILL_PREFIX}{name}");
    let named = |wanted: &str| {
        commands
            .iter()
            .filter(|command| command_name(command) == Some(wanted))
            .collect::<Vec<_>>()
    };
    if !named(&own).is_empty() {
        return None;
    }
    if named(name)
        .iter()
        .any(|command| is_tagged(command) || grok_skill_path(command).is_some())
    {
        return Some(name.to_owned());
    }
    (!named(&prefixed).is_empty()).then_some(prefixed)
}

/// v1 `normalizeAcpRegistryCommands` (probe.ts:301-335), plus the other ways agents list a skill: tagged
/// in the description, named `skill:<name>`, or described in Grok's `_meta`. A skill listed twice is
/// listed once.
pub fn normalize_registry_commands(commands: &[Value]) -> AvailableCommands {
    let mut seen = HashSet::new();
    let mut skills = HashSet::new();
    let mut out = AvailableCommands::default();
    for command in commands {
        if seen.len() >= MAX_COMMANDS {
            break;
        }
        let Some(name) =
            command_name(command).and_then(|name| bounded_opaque_value(name, MAX_ID_LENGTH))
        else {
            continue;
        };
        if !seen.insert(name.to_lowercase()) {
            continue;
        }
        let description = command
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let tagged = tagged_skill(description);
        let description = tagged.map_or(description, |(rest, _)| rest);
        let description = bounded_text(description, MAX_DESCRIPTION_LENGTH);
        let description = (!description.is_empty()).then_some(description);
        let grok_path = grok_skill_path(command);
        let skill = name
            .strip_prefix('$')
            .or_else(|| name.strip_prefix(SKILL_PREFIX))
            .or((tagged.is_some() || grok_path.is_some()).then_some(name.as_str()));
        if let Some(skill) = skill {
            let Some(skill) = bounded_opaque_value(skill, MAX_ID_LENGTH) else {
                continue;
            };
            if !skills.insert(skill.to_lowercase()) {
                continue;
            }
            let mut entry = AgentSkill {
                path: format!("acp://skill/{}", encode_uri_component(&skill)),
                name: skill,
                description,
                scope: meta_text(command, "scope")
                    .and_then(skill_scope)
                    .or_else(|| tagged.map(|(_, scope)| scope.to_owned())),
                ..Default::default()
            };
            if let Some(path) = grok_path {
                describe_grok_skill(&mut entry, command, path);
            }
            out.skills.push(entry);
        } else {
            let input_hint = command
                .get("input")
                .and_then(|input| input.get("hint"))
                .and_then(Value::as_str)
                .map(|h| bounded_text(h, MAX_DESCRIPTION_LENGTH))
                .filter(|h| !h.is_empty());
            out.slash_commands.push(SlashCommand {
                name,
                description,
                input_hint,
            });
        }
    }
    out
}

fn describe_grok_skill(skill: &mut AgentSkill, command: &Value, path: String) {
    skill.path = path;
    skill.source = Some(SkillSource::Agents);
    skill.harness_id = Some(GROK.to_owned());
    skill.plugin_name =
        meta_text(command, "pluginName").map(|plugin| bounded_text(plugin, MAX_NAME_LENGTH));
    for key in ["bareName", "qualifiedName"] {
        let alias =
            meta_text(command, key).and_then(|alias| bounded_opaque_value(alias, MAX_ID_LENGTH));
        if let Some(alias) = alias
            && alias != skill.name
            && !skill.aliases.contains(&alias)
        {
            skill.aliases.push(alias);
        }
    }
}
