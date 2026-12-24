//! `goat2 doctor prompt-audit` and `goat2 doctor hook-footprint`: finds the instruction files, skills and hook configs
//! that sessions in a folder load, and hands their sizes to goat2-host-diagnostics (`doctor::{prompt_audit,
//! hook_footprint}`). Both work without a running host, change nothing and never run a hook.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Instant;

use goat2_contracts::{GlobalSkillEntry, SkillSource};
use goat2_host_diagnostics::doctor::hook_footprint::{
    self as hooks, HookFootprint, InterpreterStart, Scope, Source, State, Tool,
};
use goat2_host_diagnostics::doctor::prompt_audit::{
    GoatPrompt, InstructionFile, PromptFootprint, Provider, Skill,
};
use goat2_host_diagnostics::doctor::{Check, Report};
use goat2_host_skills::{GlobalSkills, SkillListOptions, plugins};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{machine, outcome_of, shown};
use crate::cli::CliOutcome;
use crate::cli::args::DoctorAudit;

/// GOAT's own prompt per kind of session. The tests of goat2-host-core hold it to the composed text.
const GOAT_PROMPT: &str = include_str!("../../../../goat2-host-core/src/core/prompt_budget.json");
/// A config file larger than this is not one a person wrote.
const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;
/// The interpreters whose start is timed. Any other program could be the hook itself.
const INTERPRETERS: &[&str] = &[
    "node", "bun", "deno", "python3", "python", "ruby", "perl", "bash", "zsh", "sh", "pwsh",
];

/// The doctor's report with the audit's own numbers beside it.
#[derive(Serialize, Deserialize)]
struct Audit {
    #[serde(flatten)]
    report: Report,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    prompt: Option<PromptFootprint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hooks: Option<HookFootprint>,
}

/// The folders a session in `cwd` reads from.
struct Places {
    data_dir: PathBuf,
    /// Absolute, links resolved.
    cwd: PathBuf,
    home: PathBuf,
    codex: PathBuf,
    claude: PathBuf,
}

impl Places {
    fn new(
        data_dir: &Path,
        cwd: Option<&Path>,
        home: PathBuf,
        var: &dyn Fn(&str) -> Option<OsString>,
    ) -> Result<Self, String> {
        let cwd = cwd.map_or_else(std::env::current_dir, |path| Ok(path.to_path_buf()));
        let cwd = cwd.and_then(|path| path.canonicalize());
        let cwd = cwd.ok().filter(|path| path.is_dir());
        let moved = |name, usual: &str| {
            let set = var(name).filter(|value| !value.is_empty());
            set.map_or_else(|| home.join(usual), PathBuf::from)
        };
        Ok(Self {
            data_dir: data_dir.to_path_buf(),
            cwd: cwd.ok_or("--cwd is not a folder that can be read")?,
            codex: moved("CODEX_HOME", ".codex"),
            claude: moved("CLAUDE_CONFIG_DIR", ".claude"),
            home,
        })
    }

    /// The folders from the project's root (the closest one with `.git`) down to `cwd`, or `cwd` alone.
    fn project(&self) -> Vec<&Path> {
        let up: Vec<&Path> = self.cwd.ancestors().collect();
        let root = up.iter().position(|dir| dir.join(".git").exists());
        up[..=root.unwrap_or(0)].iter().rev().copied().collect()
    }

    /// `cwd` when it is a project of its own and not the home folder, whose `.claude` and the like are the person's.
    fn workspace(&self) -> Option<&Path> {
        let home = self.home.canonicalize();
        (home.ok().as_deref() != Some(&*self.cwd)).then_some(&*self.cwd)
    }
}

/// `goat2 doctor prompt-audit` and `goat2 doctor hook-footprint`.
pub async fn execute(data_dir: &Path, audit: DoctorAudit, cwd: Option<&Path>) -> CliOutcome {
    let Some(home) = goat2_engine_api::home::home_dir() else {
        return CliOutcome::error("doctor_failed", "this account has no home folder");
    };
    let places = match Places::new(data_dir, cwd, home, &|name| std::env::var_os(name)) {
        Ok(places) => places,
        Err(problem) => return CliOutcome::error("invalid_arguments", problem),
    };
    let ran = tokio::task::spawn_blocking(move || match audit {
        DoctorAudit::Prompt => prompt(&places),
        DoctorAudit::Hooks => Ok(hook(&places, &machine_paths())),
    });
    match ran.await {
        Ok(Ok(audit)) => outcome_of(audit.report.health, &audit),
        Ok(Err(e)) => CliOutcome::error("doctor_failed", e),
        Err(e) => CliOutcome::error("doctor_failed", format!("the audit stopped: {e}")),
    }
}

/// Human output of [execute]'s payload.
pub(crate) fn render_human(value: &Value) -> Option<String> {
    let audit: Audit = serde_json::from_value(value.clone()).ok()?;
    let details = match (&audit.prompt, &audit.hooks) {
        (Some(prompt), _) => prompt.details(),
        (_, Some(hooks)) => hooks.details(),
        _ => return None,
    };
    Some(format!("{}\n\n{details}", audit.report.render()))
}

fn report(places: &Places, checks: Vec<Check>) -> Report {
    let version = goat2_host_kit::build_info::version();
    Report::new(version, shown(&places.data_dir), checks)
}

fn prompt(places: &Places) -> Result<Audit, String> {
    let goat: GoatPrompt = serde_json::from_str(GOAT_PROMPT).map_err(|e| e.to_string())?;
    let settings = goat2_host_kit::settings::SettingsStore::open(&places.data_dir).get();
    let listed = GlobalSkills::for_data_dir(&places.data_dir).list_unified(&SkillListOptions {
        disabled_global_skills: &settings.disabled_global_skills,
        disabled_built_in_skills: &settings.disabled_built_in_skills,
        cwd: Some(&places.cwd),
        home_dir: Some(&places.home),
        // Listed on demand only (the $ menu), so they cost a session nothing.
        include_built_in: false,
    });
    // A skill only a person can call is not listed to the model.
    let (on, off): (Vec<_>, Vec<_>) = listed
        .skills
        .iter()
        .partition(|skill| skill.enabled && skill.user_invocation_only != Some(true));
    let prompt = PromptFootprint::new(
        shown(&places.cwd),
        &goat,
        instruction_files(places),
        on.into_iter().map(skill).collect(),
        off.len(),
    );
    Ok(Audit {
        report: report(places, prompt.checks()),
        prompt: Some(prompt),
        hooks: None,
    })
}

fn skill(entry: &GlobalSkillEntry) -> Skill {
    let name = entry.slug.as_ref().unwrap_or(&entry.name);
    let description = entry.description.as_deref().unwrap_or_default();
    let sources = entry.source.iter().chain(entry.also_in.iter().flatten());
    Skill {
        name: name.clone(),
        sources: sources
            .map(|s| SkillSource::as_str(*s).to_owned())
            .collect(),
        bytes: (name.len() + description.len()) as u64,
    }
}

/// The instruction files each provider reads by itself, broadest first. Where a folder can hold two forms, a provider
/// reads the first that is there.
fn instruction_files(places: &Places) -> Vec<InstructionFile> {
    const CODEX: &[&[&str]] = &[&["AGENTS.override.md", "AGENTS.md"]];
    const CLAUDE: &[&[&str]] = &[&["CLAUDE.md"], &[".claude/CLAUDE.md"], &["CLAUDE.local.md"]];
    const ANTIGRAVITY: &[&[&str]] = &[&["GEMINI.md"], &["AGENTS.md"]];
    let gemini = places.home.join(".gemini");
    let mut files = Vec::new();
    for (provider, user, in_user, in_project) in [
        (Provider::Codex, &places.codex, CODEX, CODEX),
        (Provider::Claude, &places.claude, &CLAUDE[..1], CLAUDE),
        (Provider::Antigravity, &gemini, ANTIGRAVITY, ANTIGRAVITY),
    ] {
        let mut add = |dir: &Path, forms: &[&[&str]], workspace| {
            for names in forms {
                let found = names.iter().find_map(|name| {
                    let path = dir.join(name);
                    let meta = std::fs::metadata(&path).ok().filter(|m| m.is_file())?;
                    Some((path, meta.len()))
                });
                files.extend(found.map(|(path, bytes)| InstructionFile {
                    provider,
                    workspace,
                    path: shown(&path),
                    bytes,
                }));
            }
        };
        add(user, in_user, false);
        for dir in places.project() {
            add(dir, in_project, true);
        }
    }
    files
}

/// Where administrators put hook configs on this system.
fn machine_paths() -> Vec<(Tool, PathBuf)> {
    let (claude, cursor, gemini) = if cfg!(target_os = "macos") {
        (
            "/Library/Application Support/ClaudeCode/managed-settings.json",
            "/Library/Application Support/Cursor/hooks.json",
            "/Library/Application Support/GeminiCli/settings.json",
        )
    } else if cfg!(windows) {
        (
            r"C:\Program Files\ClaudeCode\managed-settings.json",
            r"C:\ProgramData\Cursor\hooks.json",
            r"C:\ProgramData\gemini-cli\settings.json",
        )
    } else {
        (
            "/etc/claude-code/managed-settings.json",
            "/etc/cursor/hooks.json",
            "/etc/gemini-cli/settings.json",
        )
    };
    let mut paths = vec![
        (Tool::Claude, claude.into()),
        (Tool::Cursor, cursor.into()),
        (Tool::Gemini, gemini.into()),
    ];
    if cfg!(unix) {
        paths.push((Tool::Codex, "/etc/codex/hooks.json".into()));
    }
    paths
}

/// A config file as read: absent, unreadable (why) or its value. TOML by its name, else JSON.
fn config(path: &Path) -> Option<Result<Value, String>> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_CONFIG_BYTES {
        return Some(Err("it is not a config file".to_owned()));
    }
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) => return Some(Err(e.kind().to_string())),
    };
    // A parser's message can quote the file, so only the place is kept.
    Some(if path.extension().is_some_and(|ext| ext == "toml") {
        toml::from_str(&text).map_err(|_| "it is not valid TOML".to_owned())
    } else {
        serde_json::from_str(&text).map_err(|e| {
            format!(
                "it is not valid JSON (line {}, column {})",
                e.line(),
                e.column()
            )
        })
    })
}

fn hook(places: &Places, managed: &[(Tool, PathBuf)]) -> Audit {
    let sources = hook_sources(places, managed);
    let started: Vec<_> = sources.iter().flat_map(hooks::start_hooks).collect();
    let mut names: Vec<&str> = started
        .iter()
        .filter_map(|h| h.program.as_deref())
        .collect();
    names.sort_unstable();
    names.dedup();
    let interpreters = names
        .into_iter()
        .filter(|name| INTERPRETERS.contains(name))
        .filter_map(|name| time_interpreter(name, &places.cwd))
        .collect();
    let mut missing: Vec<String> = started
        .iter()
        .filter_map(|hook| hook.word.clone())
        .filter(|word| in_home(word, &places.home).is_some_and(|path| !path.exists()))
        .collect();
    missing.sort_unstable();
    missing.dedup();
    let footprint = HookFootprint {
        cwd: shown(&places.cwd),
        sources,
        interpreters,
        missing,
    };
    Audit {
        report: report(places, footprint.checks()),
        prompt: None,
        hooks: Some(footprint),
    }
}

/// The path a command's program names, when no shell is needed to tell: an absolute one, or one under the home folder.
fn in_home(word: &str, home: &Path) -> Option<PathBuf> {
    let under_home = ["~/", "$HOME/", "${HOME}/"]
        .iter()
        .find_map(|start| word.strip_prefix(start));
    let path = under_home.map_or_else(|| PathBuf::from(word), |rest| home.join(rest));
    (path.is_absolute() && !path.to_string_lossy().contains('$')).then_some(path)
}

/// Starts `name` from PATH once. Never a program from the workspace, which could be anything.
fn time_interpreter(name: &str, workspace: &Path) -> Option<InterpreterStart> {
    let program = machine::on_path(name)?.canonicalize().ok()?;
    if program.starts_with(workspace) {
        return None;
    }
    // dash has no --version.
    let args: &[&str] = if name == "sh" {
        &["-c", "echo ok"]
    } else {
        &["--version"]
    };
    let began = Instant::now();
    machine::answer_from(&program, args, Some(&std::env::temp_dir()))?;
    Some(InterpreterStart {
        name: name.to_owned(),
        ms: began.elapsed().as_millis() as u64,
    })
}

/// The config files of the four CLIs that are there, broadest first.
fn hook_sources(places: &Places, managed: &[(Tool, PathBuf)]) -> Vec<Source> {
    let codex_config = config(&places.codex.join("config.toml"));
    let codex_state = CodexState(match &codex_config {
        Some(Ok(value)) => value["hooks"]["state"].clone(),
        _ => Value::Null,
    });
    let mut files: Vec<(Tool, Scope, PathBuf)> = Vec::new();
    for (tool, path) in managed {
        files.push((*tool, Scope::Managed, path.clone()));
    }
    let user = |tool, dir: &Path, name: &str| (tool, Scope::User, dir.join(name));
    files.extend([
        user(Tool::Claude, &places.claude, "settings.json"),
        user(Tool::Codex, &places.codex, "hooks.json"),
        user(Tool::Codex, &places.codex, "config.toml"),
        user(Tool::Cursor, &places.home, ".cursor/hooks.json"),
        user(Tool::Gemini, &places.home, ".gemini/settings.json"),
    ]);
    if let Some(workspace) = places.workspace() {
        for (tool, name) in [
            (Tool::Claude, ".claude/settings.json"),
            (Tool::Claude, ".claude/settings.local.json"),
            (Tool::Cursor, ".cursor/hooks.json"),
            (Tool::Gemini, ".gemini/settings.json"),
        ] {
            files.push((tool, Scope::Workspace, workspace.join(name)));
        }
        // Codex reads every folder from the project's root down.
        for dir in places.project() {
            for name in ["hooks.json", "config.toml"] {
                let path = dir.join(".codex").join(name);
                if !files.iter().any(|(.., known)| *known == path) {
                    files.push((Tool::Codex, Scope::Workspace, path));
                }
            }
        }
    }
    files.extend(claude_plugins(places).map(|path| (Tool::Claude, Scope::Plugin, path)));
    if let Some(Ok(value)) = &codex_config {
        let plugins = codex_plugins(places, value);
        files.extend(plugins.map(|path| (Tool::Codex, Scope::Plugin, path)));
    }

    let mut switches = Switches::default();
    let mut sources = Vec::new();
    // A plugin installed for the person and for this project is one plugin.
    let mut seen = HashSet::new();
    files.retain(|(_, _, path)| seen.insert(path.clone()));
    for (tool, scope, path) in files {
        let Some(read) = config(&path) else { continue };
        let (hooks, problem) = match read {
            Ok(value) => {
                switches.note(tool, scope, &value);
                let state = |event: &str, group, handler| {
                    codex_state.of(scope, &path, event, group, handler)
                };
                (hooks::hooks_of(tool, &value, &state), None)
            }
            Err(problem) => (Vec::new(), Some(problem)),
        };
        if !hooks.is_empty() || problem.is_some() {
            sources.push(Source {
                tool,
                scope,
                path: shown(&path),
                hooks,
                problem,
            });
        }
    }
    for source in &mut sources {
        if switches.off(source) {
            source.hooks.iter_mut().for_each(|h| h.state = State::Off);
        }
    }
    sources
}

/// The settings that turn all hooks of a CLI off.
#[derive(Default)]
struct Switches {
    claude_all: bool,
    claude_unmanaged: bool,
    gemini_all: bool,
}

impl Switches {
    fn note(&mut self, tool: Tool, scope: Scope, config: &Value) {
        let is = |value: &Value, wanted: bool| value.as_bool() == Some(wanted);
        match tool {
            Tool::Claude => {
                let all = is(&config["disableAllHooks"], true);
                self.claude_all |= all && scope == Scope::Managed;
                self.claude_unmanaged |=
                    all || (scope == Scope::Managed && is(&config["allowManagedHooksOnly"], true));
            }
            Tool::Gemini => self.gemini_all |= is(&config["hooksConfig"]["enabled"], false),
            Tool::Codex | Tool::Cursor => {}
        }
    }

    fn off(&self, source: &Source) -> bool {
        match source.tool {
            Tool::Claude => {
                self.claude_all || (self.claude_unmanaged && source.scope != Scope::Managed)
            }
            Tool::Gemini => self.gemini_all,
            Tool::Codex | Tool::Cursor => false,
        }
    }
}

/// `hooks.state` of the person's Codex config: which hooks they trusted or turned off. A hook that changed since then
/// is asked about again, which only Codex can tell.
struct CodexState(Value);

impl CodexState {
    fn of(&self, scope: Scope, file: &Path, event: &str, group: usize, handler: usize) -> State {
        // An administrator's hooks need no trust. Plugin hooks have keys of their own.
        if matches!(scope, Scope::Managed | Scope::Plugin) {
            return State::On;
        }
        let key = hooks::codex_key(&file.to_string_lossy(), event, group, handler);
        match self.0.get(&key) {
            None => State::Untrusted,
            Some(entry) if entry["enabled"] == false => State::Off,
            Some(entry) if entry["trusted_hash"].is_string() => State::On,
            Some(_) => State::Untrusted,
        }
    }
}

/// `hooks/hooks.json` of the Claude Code plugins that are on.
fn claude_plugins(places: &Places) -> impl Iterator<Item = PathBuf> + use<> {
    let read = |name: &str| match config(&places.claude.join(name)) {
        Some(Ok(value)) => value,
        _ => Value::Null,
    };
    let enabled = read("settings.json")["enabledPlugins"].clone();
    let installed = read("plugins/installed_plugins.json");
    // Version 1 of the file has the plugins at its top.
    let installed = installed["plugins"]
        .as_object()
        .or(installed.as_object())
        .cloned()
        .unwrap_or_default();
    let cwd = places.cwd.clone();
    let on = move |key: &str| enabled.is_null() || enabled[key] == true;
    installed
        .into_iter()
        .filter(move |(key, _)| on(key))
        .flat_map(|(_, installs)| match installs {
            Value::Array(installs) => installs,
            one => vec![one],
        })
        .filter(move |install| {
            // One installed for a project is on in that project only.
            let project = install["projectPath"].as_str();
            project.is_none_or(|p| Path::new(p).canonicalize().is_ok_and(|p| p == cwd))
        })
        .filter_map(|install| {
            let folder = Path::new(install["installPath"].as_str()?);
            folder
                .is_absolute()
                .then(|| folder.join("hooks/hooks.json"))
        })
}

/// `hooks/hooks.json` of the Codex plugins that are on, from the newest version Codex keeps of each.
fn codex_plugins(places: &Places, config: &Value) -> impl Iterator<Item = PathBuf> + use<> {
    let cache = places.codex.join("plugins/cache");
    let plugins = config["plugins"].as_object().cloned().unwrap_or_default();
    plugins.into_iter().filter_map(move |(key, plugin)| {
        let (name, market) = key.split_once('@').filter(|_| plugin["enabled"] == true)?;
        let fine = plugins::is_valid_plugin_component;
        let versions = cache.join(market).join(name);
        let mut found: Vec<String> = std::fs::read_dir(versions.as_path())
            .ok()
            .filter(|_| fine(name) && fine(market))?
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .collect();
        found.sort_by(|a, b| plugins::compare_versions(a, b));
        Some(versions.join(found.pop()?).join("hooks/hooks.json"))
    })
}

#[cfg(test)]
#[path = "doctor_audits_tests.rs"]
mod tests;
