//! The commands a session advertises: `/proactive`, and the skills built into Aside. Aside runs a skill
//! when a message names it as `$name`, so those entries keep that spelling and the text passes through.

use std::collections::HashSet;
use std::io::Read;
use std::sync::{Arc, Weak};

use serde_json::{Map, Value, json};
use tokio::task::JoinHandle;

use crate::cli;
use crate::config::AsideAcpConfig;
use crate::local_models::{account_folder, open_below};
use crate::server::ServerContext;

const MAX_SKILLS: usize = 256;
const MAX_FOLDERS: usize = 1024;
const MAX_HEADER_BYTES: u64 = 64 * 1024;
const MAX_NAME_BYTES: usize = 128;
const MAX_DESCRIPTION_CHARS: usize = 1024;
/// The entry point of the CLI wrapper, which is how GOAT already reaches Aside.
const WRAPPER_SKILL: &str = "aside-browser";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AsideSkill {
    name: String,
    description: Option<String>,
    /// Where Aside says it comes from. Its own folder holds only built-in ones.
    scope: Option<String>,
}

/// Starts finding the skills. A found list is kept for the life of the bridge.
pub(crate) fn find_skills(ctx: &Arc<ServerContext>) -> JoinHandle<Vec<AsideSkill>> {
    let (config, found) = (ctx.config.clone(), Arc::clone(&ctx.skills));
    tokio::spawn(async move {
        found
            .get_or_try_init(|| discover(config))
            .await
            .cloned()
            .unwrap_or_default()
    })
}

/// Sends the session's commands once the skills are known. The answer that opened the session does not
/// wait for them, and neither does the end of the bridge.
pub(crate) fn advertise(
    ctx: &Arc<ServerContext>,
    session_id: String,
    skills: JoinHandle<Vec<AsideSkill>>,
) {
    let ctx: Weak<ServerContext> = Arc::downgrade(ctx);
    tokio::spawn(async move {
        let skills = skills.await.unwrap_or_default();
        let Some(ctx) = ctx.upgrade() else {
            return;
        };
        if ctx.sessions.lock().await.contains_key(&session_id) {
            ctx.send_session_update(
                &session_id,
                json!({
                    "sessionUpdate": "available_commands_update",
                    "availableCommands": command_list(&skills)
                }),
            );
        }
    });
}

fn command_list(skills: &[AsideSkill]) -> Vec<Value> {
    let proactive = json!({
        "name": "proactive",
        "description": "Switch Ultrabrowse on or off, or run one task with it on",
        "input": { "hint": "on, off or a task" }
    });
    let skills = skills.iter().map(|skill| {
        json!({
            "name": format!("${}", skill.name),
            "description": skill.description.as_deref().unwrap_or_default(),
            "_meta": { "scope": skill.scope.as_deref().unwrap_or("builtin") }
        })
    });
    std::iter::once(proactive).chain(skills).collect()
}

/// Merges what the CLI lists with visible built-in skill headers on disk (CLI metadata and
/// disablement flags win). Returns an error when neither yields any skill so a later session retries.
async fn discover(config: AsideAcpConfig) -> Result<Vec<AsideSkill>, ()> {
    let disk_config = config.clone();
    let (cli_reply, disk_entries) = tokio::join!(
        cli::list_skills(&config),
        tokio::task::spawn_blocking(move || builtin_headers(&disk_config)),
    );
    let cli_entries: Vec<Value> = cli_reply
        .ok()
        .and_then(|reply| reply.get("skills").unwrap_or(&reply).as_array().cloned())
        .unwrap_or_default();
    let disk_entries = disk_entries.unwrap_or_default();
    let merged = merge_discovered(cli_entries, disk_entries);
    (!merged.is_empty()).then_some(merged).ok_or(())
}

fn merge_discovered(cli_entries: Vec<Value>, disk_entries: Vec<Value>) -> Vec<AsideSkill> {
    // A skill the CLI explicitly reports as disabled/hidden/siteSpecific/internal must not be
    // resurrected from static built-in frontmatter on disk.
    let suppressed: HashSet<String> = cli_entries
        .iter()
        .filter(|entry| hidden(entry))
        .filter_map(|entry| {
            entry
                .get("name")?
                .as_str()
                .map(|name| name.trim().to_ascii_lowercase())
        })
        .filter(|name| !name.is_empty())
        .collect();
    let disk_entries = disk_entries.into_iter().filter(|entry| {
        entry
            .get("name")
            .and_then(Value::as_str)
            .map(|name| !suppressed.contains(&name.trim().to_ascii_lowercase()))
            .unwrap_or(true)
    });
    visible(cli_entries.into_iter().chain(disk_entries))
}

/// The skills a person can call, each name once.
fn visible(entries: impl IntoIterator<Item = Value>) -> Vec<AsideSkill> {
    let mut seen = HashSet::new();
    entries
        .into_iter()
        .filter(|entry| !hidden(entry))
        .filter_map(|entry| {
            let name = entry.get("name")?.as_str()?.trim().to_owned();
            let description = entry
                .get("description")
                .and_then(Value::as_str)
                .map(one_line)
                .filter(|text| !text.is_empty());
            let scope = entry.get("scope").or_else(|| entry.get("source"));
            let scope = scope.and_then(Value::as_str).map(one_line);
            (callable(&name) && seen.insert(name.to_ascii_lowercase())).then_some(AsideSkill {
                name,
                description,
                scope: scope.filter(|scope| !scope.is_empty()),
            })
        })
        .take(MAX_SKILLS)
        .collect()
}

fn hidden(entry: &Value) -> bool {
    let set = |value: Option<&Value>| match value {
        Some(Value::Bool(set)) => *set,
        Some(Value::String(text)) => is_true(text),
        _ => false,
    };
    let explicit_false = |value: Option<&Value>| match value {
        Some(Value::Bool(set)) => !*set,
        Some(Value::String(text)) => is_false(text),
        _ => false,
    };
    set(entry.get("disabled"))
        || explicit_false(entry.get("enabled"))
        || set(entry.get("siteSpecific"))
        || set(entry.get("hidden"))
        || set(entry.get("internal"))
        || set(entry.pointer("/metadata/internal"))
        || set(entry.pointer("/metadata/hidden"))
        || set(entry.pointer("/metadata/disabled"))
        || set(entry.pointer("/metadata/siteSpecific"))
        || entry
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|name| name.trim().eq_ignore_ascii_case(WRAPPER_SKILL))
}

fn is_true(text: &str) -> bool {
    ["true", "yes", "on"]
        .iter()
        .any(|word| text.trim().eq_ignore_ascii_case(word))
}

fn is_false(text: &str) -> bool {
    ["false", "no", "off"]
        .iter()
        .any(|word| text.trim().eq_ignore_ascii_case(word))
}

/// Whether `$name` is one word of a message.
fn callable(name: &str) -> bool {
    name.len() <= MAX_NAME_BYTES
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.bytes().any(|b| b.is_ascii_alphabetic())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-'))
}

fn one_line(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words
        .join(" ")
        .chars()
        .take(MAX_DESCRIPTION_CHARS)
        .collect()
}

/// Verifies every directory component under `home` is a real non-symlink directory confined to
/// `canonicalize(home)` before enumerating it.
fn confined_dir(home: &std::path::Path, below: &[&str]) -> Option<std::path::PathBuf> {
    let real_home = std::fs::canonicalize(home).ok()?;
    let mut path = home.to_path_buf();
    let mut expected = real_home;
    for component in below {
        path.push(component);
        expected.push(component);
        let meta = std::fs::symlink_metadata(&path).ok()?;
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return None;
        }
    }
    let real = std::fs::canonicalize(&path).ok()?;
    (real == expected).then_some(path)
}

/// The headers of the account's built-in skills. Only these files are opened, through no symbolic link,
/// and never a pipe or a device. Skipped when targeting a remote host or using an API token (which
/// binds its own remote/account scope).
fn builtin_headers(config: &AsideAcpConfig) -> Vec<Value> {
    let Some((home, account)) = config
        .aside_home
        .as_deref()
        .filter(|_| config.on_this_machine() && config.active_token().is_none())
        .and_then(|home| Some((home, account_folder(home, config.account_selector())?)))
    else {
        return Vec::new();
    };
    let Some(folder) = confined_dir(home, &["u", &account, "skills", "builtin"]) else {
        return Vec::new();
    };
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .take(MAX_FOLDERS)
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| {
            !matches!(name.as_str(), "" | "." | "..") && !name.contains(['/', '\\', '\0'])
        })
        .collect();
    names.sort();
    names
        .iter()
        .filter_map(|name| {
            let below = ["u", &account, "skills", "builtin", name, "SKILL.md"];
            let file = open_below(home, &below)?;
            if !file.metadata().is_ok_and(|meta| meta.is_file()) {
                return None;
            }
            let mut head = Vec::new();
            file.take(MAX_HEADER_BYTES).read_to_end(&mut head).ok()?;
            let mut header = header(&String::from_utf8_lossy(&head))?;
            if header
                .get("name")
                .and_then(Value::as_str)
                .is_none_or(|n| n.trim().is_empty())
            {
                header.insert("name".to_owned(), json!(name));
            }
            header.insert("scope".to_owned(), json!("builtin"));
            Some(Value::Object(header))
        })
        .collect()
}

/// The fields [hidden] and [visible] read from the YAML between the `---` lines of a SKILL.md: text and
/// flags of the top level, and the flags of `metadata`. None without a closed header.
fn header(text: &str) -> Option<Map<String, Value>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines();
    if lines.next()?.trim_end() != "---" {
        return None;
    }
    let mut fields = Map::new();
    let mut meta_flags = MetadataFlags::default();
    let mut open: Option<(String, Vec<String>)> = None;
    let mut closed = false;
    for line in lines {
        if line.trim_end() == "---" {
            closed = true;
            break;
        }
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        if line.starts_with([' ', '\t']) {
            if let Some((key, parts)) = open.as_mut() {
                if key == "metadata" {
                    meta_flags.record(line);
                } else {
                    parts.push(line.trim().to_owned());
                }
            }
            continue;
        }
        close(&mut fields, open.take());
        let Some((raw_key, value)) = line.split_once(':') else {
            continue;
        };
        let key = raw_key.trim().trim_matches(['"', '\'']);
        let value = value.trim();
        if key == "metadata" {
            let without_comment = value.split_once(" #").map_or(value, |(v, _)| v).trim();
            let inline = without_comment
                .trim_start_matches('{')
                .trim_end_matches('}');
            for pair in inline.split(',') {
                meta_flags.record(pair);
            }
        }
        let block = value.starts_with(['>', '|']);
        let first = (!block && !value.is_empty()).then(|| value.to_owned());
        open = Some((key.to_owned(), first.into_iter().collect()));
    }
    close(&mut fields, open);
    fields.insert(
        "metadata".to_owned(),
        json!({
            "internal": meta_flags.internal,
            "hidden": meta_flags.hidden,
            "disabled": meta_flags.disabled,
            "siteSpecific": meta_flags.site_specific,
        }),
    );
    closed.then_some(fields)
}

#[derive(Default)]
struct MetadataFlags {
    internal: bool,
    hidden: bool,
    disabled: bool,
    site_specific: bool,
}

impl MetadataFlags {
    fn record(&mut self, field: &str) {
        let Some((key, value)) = field.split_once(':') else {
            return;
        };
        let cleaned = scalar(value);
        let cleaned = cleaned.trim().trim_end_matches('}').trim();
        if !is_true(cleaned) {
            return;
        }
        match key.trim().trim_matches(['"', '\'']) {
            "internal" => self.internal = true,
            "hidden" => self.hidden = true,
            "disabled" => self.disabled = true,
            "siteSpecific" => self.site_specific = true,
            _ => {}
        }
    }
}

fn close(fields: &mut Map<String, Value>, open: Option<(String, Vec<String>)>) {
    if let Some((key, parts)) = open
        && !parts.is_empty()
    {
        fields.insert(key, json!(scalar(&parts.join(" "))));
    }
}

/// A YAML scalar without its quotes or a comment after it.
fn scalar(raw: &str) -> String {
    let raw = raw.trim();
    for quote in ['"', '\''] {
        if let Some(rest) = raw.strip_prefix(quote)
            && let Some(end) = rest.rfind(quote)
        {
            return rest[..end].to_owned();
        }
    }
    let text = raw.split_once(" #").map_or(raw, |(text, _)| text);
    text.trim_end().to_owned()
}
