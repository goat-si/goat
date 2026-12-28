//! Slash commands that people and projects write as Markdown files for their harness.
//!
//! Only the name and the frontmatter are read. The file's text stays with the harness, which runs the
//! command itself: nothing here expands arguments, runs a shell line or loads an extension.

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::{Component, Path, PathBuf};

use goat2_contracts::{ServerProviderSlashCommand, ServerProviderSlashCommandInput, SkillSource};

use crate::skills::frontmatter::{SkillFrontmatter, frontmatter_field, parse_skill_frontmatter};
use crate::skills::harness::{Places, source_of};
use crate::skills::safe_fs::{is_external_skill_name, read_bounded_regular_file, real_within};
use crate::skills::{
    MAX_HEAD_SCAN, effective_workspace_cwd, harness_id_for_driver, read_entries_lenient, workspace,
};

#[cfg(test)]
mod tests;

/// Folders below a command folder, the command's own included.
const MAX_DEPTH: usize = 4;
/// Commands listed for one harness.
const MAX_COMMANDS: usize = 200;

/// A command one harness reads from a Markdown file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaticCommand {
    /// As typed after the slash.
    pub name: String,
    pub description: Option<String>,
    pub argument_hint: Option<String>,
    pub path: PathBuf,
    /// [SkillSource::Workspace] for a project's command, else the harness' source.
    pub source: SkillSource,
    pub harness_id: &'static str,
}

impl From<StaticCommand> for ServerProviderSlashCommand {
    fn from(command: StaticCommand) -> Self {
        Self {
            name: command.name,
            description: command.description,
            input: command
                .argument_hint
                .map(|hint| ServerProviderSlashCommandInput { hint }),
        }
    }
}

/// How a harness names the command in a folder of its command folder.
#[derive(Clone, Copy)]
enum Names {
    /// Only files at the top count.
    Top,
    /// The folders' names come before the file's, joined by this.
    Joined(char),
}

struct Folder {
    path: PathBuf,
    /// The workspace folder it must stay in.
    workspace: Option<PathBuf>,
}

/// The commands the harness of driver reads: the workspace's, nearest folder first, then the
/// person's. The first of a name wins. A harness without Markdown commands has none, and an untrusted
/// workspace gives none. Codex has none either: its app-server, which GOAT runs, sends /prompts:name to
/// the model as it is typed.
pub fn list_static_commands(
    driver: &str,
    cwd: Option<&Path>,
    home_dir: Option<&Path>,
) -> Vec<StaticCommand> {
    let Some(harness_id) = harness_id_for_driver(driver) else {
        return Vec::new();
    };
    let places = home_dir.map(Places::of);
    list_in(harness_id, cwd, places.as_ref())
}

/// The command folders of a harness in a project, and how it names what is in them.
fn in_projects(harness_id: &str) -> Option<(&'static [&'static str], Names)> {
    Some(match harness_id {
        "claude" => (&[".claude/commands"], Names::Joined(':')),
        "opencode" => (
            &[".opencode/command", ".opencode/commands"],
            Names::Joined('/'),
        ),
        "grok" => (&[".grok/commands"], Names::Top),
        "pi" => (&[".pi/prompts"], Names::Top),
        "omo" => (&[".omo/prompts"], Names::Top),
        _ => return None,
    })
}

/// The command folders of a harness for all projects.
fn of_person(harness_id: &str, places: &Places) -> Vec<PathBuf> {
    match harness_id {
        "claude" => vec![places.claude().join("commands")],
        "opencode" => {
            let dirs = places.opencode().into_iter();
            dirs.flat_map(|d| [d.join("command"), d.join("commands")])
                .collect()
        }
        "grok" => vec![places.grok().join("commands")],
        "pi" => vec![places.pi().join("prompts")],
        "omo" => vec![places.omo().join("prompts")],
        _ => Vec::new(),
    }
}

/// Tells of a name whether one of the project's own files gives it to the harness of driver, as a command
/// or as a skill it lists like one. No file is read and no folder listed, so it also serves a workspace
/// the person does not trust.
pub fn project_commands(driver: &str, cwd: &Path) -> impl Fn(&str) -> bool + use<> {
    let harness_id = harness_id_for_driver(driver);
    let (below, names) = harness_id
        .and_then(in_projects)
        .unwrap_or((&[], Names::Top));
    let levels = workspace::levels_of_any_trust(cwd, None);
    move |name| {
        let parts: Vec<&str> = match names {
            Names::Top => vec![name],
            Names::Joined(join) => name.split(join).collect(),
        };
        let plain = |part: &&str| {
            let mut found = Path::new(part).components();
            matches!(found.next(), Some(Component::Normal(only)) if only == *part)
                && found.next().is_none()
        };
        if !parts.iter().all(plain) {
            return false;
        }
        let exists = |path: PathBuf| path.symlink_metadata().is_ok();
        let command = format!("{}.md", parts.join("/"));
        levels.iter().any(|level| {
            let mut skills = workspace::folders_of(harness_id);
            below
                .iter()
                .any(|dir| exists(level.join(dir).join(&command)))
                || parts.len() == 1 && skills.any(|dir| exists(level.join(dir).join(name)))
        })
    }
}

fn list_in(
    harness_id: &'static str,
    cwd: Option<&Path>,
    places: Option<&Places>,
) -> Vec<StaticCommand> {
    let Some((below, names)) = in_projects(harness_id) else {
        return Vec::new();
    };
    let person = places.map(|p| of_person(harness_id, p)).unwrap_or_default();
    let home = places.map(|p| p.home.as_path());
    let levels = effective_workspace_cwd(cwd.filter(|c| c.is_absolute()), home)
        .map(|cwd| workspace::levels(cwd, home))
        .unwrap_or_default();
    let of_project = levels.iter().flat_map(|level| {
        below.iter().map(|folder| Folder {
            path: level.join(folder),
            workspace: Some(level.clone()),
        })
    });
    let of_person = person.into_iter().map(|path| Folder {
        path,
        workspace: None,
    });

    let mut taken = HashSet::new();
    let mut commands = Vec::new();
    for folder in of_project.chain(of_person) {
        for (name, path) in files(&folder, names) {
            if commands.len() >= MAX_COMMANDS {
                return commands;
            }
            if taken.contains(&name.to_lowercase()) {
                continue;
            }
            let Some((description, argument_hint)) = describe(&path, &folder) else {
                continue;
            };
            taken.insert(name.to_lowercase());
            commands.push(StaticCommand {
                name,
                description,
                argument_hint,
                path,
                source: match folder.workspace {
                    Some(_) => SkillSource::Workspace,
                    None => source_of(harness_id),
                },
                harness_id,
            });
        }
    }
    commands
}

/// The Markdown files of a command folder with the names they are typed by, shallow ones first.
fn files(folder: &Folder, names: Names) -> Vec<(String, PathBuf)> {
    let inside = |path: &Path| match &folder.workspace {
        Some(workspace) => real_within(path, workspace),
        None => fs::canonicalize(path).ok(),
    };
    let Some(real) = inside(&folder.path) else {
        return Vec::new();
    };
    let mut entered = HashSet::from([real]);
    let mut waiting = VecDeque::from([(folder.path.clone(), String::new(), 1)]);
    let mut found = Vec::new();
    while let Some((dir, before, depth)) = waiting.pop_front() {
        let mut entries = read_entries_lenient(&dir);
        entries.sort();
        for entry in entries {
            let path = dir.join(&entry);
            if let Some(stem) = entry.strip_suffix(".md") {
                if is_external_skill_name(stem) && found.len() < MAX_COMMANDS {
                    found.push((format!("{before}{stem}"), path));
                }
            } else if let Names::Joined(join) = names
                && depth < MAX_DEPTH
                && is_external_skill_name(&entry)
                && path.is_dir()
                && let Some(real) = inside(&path)
                && entered.insert(real)
            {
                waiting.push_back((path, format!("{before}{entry}{join}"), depth + 1));
            }
        }
    }
    found
}

/// A command's description and argument hint. None when the file may not be read.
fn describe(path: &Path, folder: &Folder) -> Option<(Option<String>, Option<String>)> {
    if goat2_host_kit::workspace_policy::for_path(path).untrusted_project {
        return None;
    }
    if let Some(workspace) = &folder.workspace {
        real_within(path, workspace)?;
    }
    let read = read_bounded_regular_file(path, MAX_HEAD_SCAN).ok()?;
    let head = String::from_utf8_lossy(&read.bytes);
    let description = match parse_skill_frontmatter(&head) {
        SkillFrontmatter::Parsed { description, .. } => description,
        _ => None,
    };
    Some((description, frontmatter_field(&head, "argument-hint")))
}
