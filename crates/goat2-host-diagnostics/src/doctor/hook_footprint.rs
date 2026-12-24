//! `goat2 doctor hook-footprint`: the hooks a person's agent CLIs run, and what they add to a start. This module reads
//! the config formats and judges. The CLI finds the files and times interpreters (goat2-host-cli
//! `cli/domains/doctor_audits.rs`). Nothing here or there runs a hook, and of a hook's command only the program's name
//! is kept: arguments and assignments can hold a credential.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Area, Check, Status};

/// Interpreter starts that add up to more than this are felt.
const SLOW_START_MS: u64 = 500;
/// Programs that fetch what they run, from the network on a first or changed run.
const PACKAGE_RUNNERS: &[&str] = &["npx", "bunx", "pnpx", "uvx"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Tool {
    Claude,
    Codex,
    Cursor,
    Gemini,
}

impl Tool {
    pub const ALL: [Self; 4] = [Self::Claude, Self::Codex, Self::Cursor, Self::Gemini];

    pub fn title(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::Cursor => "Cursor",
            Self::Gemini => "Gemini CLI",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Cursor => "cursor",
            Self::Gemini => "gemini",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Scope {
    /// The machine's administrator.
    Managed,
    User,
    Workspace,
    Plugin,
}

/// Whether a hook runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    On,
    Off,
    /// Codex asks the person before it runs this one.
    Untrusted,
}

/// When a hook runs, as far as its event's name says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum When {
    Start,
    Message,
    Tool,
    Other,
}

impl When {
    fn of(event: &str) -> Self {
        let event = event.replace('_', "").to_ascii_lowercase();
        match event.as_str() {
            "sessionstart" => Self::Start,
            "userpromptsubmit" | "beforesubmitprompt" | "beforeagent" => Self::Message,
            // At the end of an answer.
            "afteragent" | "afteragentresponse" | "afteragentthought" => Self::Other,
            "precompact" | "postcompact" => Self::Other,
            _ if ["pre", "post", "before", "after"]
                .iter()
                .any(|prefix| event.starts_with(prefix)) =>
            {
                Self::Tool
            }
            _ => Self::Other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hook {
    pub event: String,
    pub when: When,
    /// command, prompt, agent, http, mcp_tool, ...
    pub kind: String,
    /// The program a command starts, without its folder. None for other kinds and for shell expressions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    /// How long the CLI waits for it, when the config says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_ms: Option<u64>,
    pub state: State,
    /// The program as the command writes it. Stays in this process.
    #[serde(skip)]
    pub word: Option<String>,
}

/// One config file with hooks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub tool: Tool,
    pub scope: Scope,
    pub path: String,
    pub hooks: Vec<Hook>,
    /// Why the file could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// The hooks a config's `hooks` table names. All four CLIs map an event to a list. Claude Code, Codex and Gemini CLI
/// list matcher groups with their own `hooks`, Cursor lists the commands themselves. Codex keeps `state`, which is no
/// event, beside them.
///
/// `codex_state`: whether Codex would run the handler at (event, group, handler).
pub fn hooks_of(
    tool: Tool,
    config: &Value,
    codex_state: &dyn Fn(&str, usize, usize) -> State,
) -> Vec<Hook> {
    let events = config.get("hooks").and_then(Value::as_object);
    let mut hooks = Vec::new();
    for (event, groups) in events.into_iter().flatten() {
        let groups = groups.as_array().map(Vec::as_slice).unwrap_or_default();
        for (group_at, group) in groups.iter().enumerate() {
            let handlers = match group.get("hooks").and_then(Value::as_array) {
                Some(handlers) => handlers.as_slice(),
                None => std::slice::from_ref(group),
            };
            for (at, handler) in handlers.iter().enumerate() {
                let command = handler.get("command").and_then(Value::as_str);
                let kind = handler.get("type").and_then(Value::as_str);
                if kind.is_none() && command.is_none() {
                    continue;
                }
                let word = command.and_then(program_word);
                hooks.push(Hook {
                    event: event.clone(),
                    when: When::of(event),
                    kind: kind.unwrap_or("command").to_owned(),
                    program: word.as_deref().map(|word| {
                        let name = base_name(word);
                        name.strip_suffix(".exe").unwrap_or(name).to_owned()
                    }),
                    limit_ms: limit_ms(tool, handler),
                    state: if tool == Tool::Codex {
                        codex_state(event, group_at, at)
                    } else {
                        State::On
                    },
                    word,
                });
            }
        }
    }
    hooks
}

/// Gemini CLI counts in milliseconds, the others in seconds.
fn limit_ms(tool: Tool, handler: &Value) -> Option<u64> {
    let names = ["timeout", "timeoutSec", "timeout_sec"];
    let limit = names.iter().find_map(|name| handler.get(name)?.as_f64())?;
    let ms = if tool == Tool::Gemini {
        limit
    } else {
        limit * 1_000.0
    };
    (ms > 0.0).then_some(ms as u64)
}

/// The key Codex keeps a hook's trust under: file, event in snake case, group and handler. A plugin's file is
/// `<plugin>@<market>:<path in the plugin>`.
pub fn codex_key(file: &str, event: &str, group: usize, handler: usize) -> String {
    let mut snake = String::new();
    for c in event.chars() {
        if c.is_ascii_uppercase() && !snake.is_empty() {
            snake.push('_');
        }
        snake.push(c.to_ascii_lowercase());
    }
    format!("{file}:{snake}:{group}:{handler}")
}

/// The first program of a shell command, as written. None when only a shell could tell.
fn program_word(command: &str) -> Option<String> {
    let mut rest = after_space(command);
    loop {
        let (word, after) = first_word(rest)?;
        let assignment = word.split_once('=').is_some_and(|(name, _)| {
            // Quoted, it is the program's name.
            let bare = rest
                .strip_prefix(name)
                .is_some_and(|value| value.starts_with('='));
            bare && !name.is_empty()
                && !name.starts_with(|c: char| c.is_ascii_digit())
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        });
        if assignment {
            // Its value ends somewhere only a shell knows, and the next word could be a part of it.
            if word.contains(|c| "`(){}[];|&<>".contains(c)) {
                return None;
            }
            rest = after_space(after);
            continue;
        }
        // Only the system's own. A script of that name takes arguments.
        let system = ["/usr/bin/", "/bin/"];
        let tool = system.iter().find_map(|dir| word.strip_prefix(dir));
        let starts_another = match tool {
            Some(tool) => matches!(tool, "env" | "nohup"),
            None => matches!(word.as_str(), "env" | "exec" | "command" | "nohup"),
        };
        if starts_another {
            rest = after_space(after);
            continue;
        }
        let name = base_name(&word);
        let clear = !name.is_empty() && !name.starts_with('-') && !name.contains('$');
        return (clear && is_plain_path(&word)).then_some(word);
    }
}

/// Whether the whole word is a path: letters, digits and the few signs paths have, or a variable by its name. Anything
/// else can be shell syntax or an assignment, whose end behind a slash would look like a program.
fn is_plain_path(word: &str) -> bool {
    let named = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut rest = word;
    while let Some(c) = rest.chars().next() {
        rest = &rest[c.len_utf8()..];
        if c == '$' {
            let braced = rest.strip_prefix('{');
            let name = braced.unwrap_or(rest);
            let after = name.trim_start_matches(named);
            if after.len() == name.len() {
                return false;
            }
            rest = match braced {
                Some(_) => match after.strip_prefix('}') {
                    Some(after) => after,
                    None => return false,
                },
                None => after,
            };
        } else if !c.is_alphanumeric() && !"/\\._-+~@:, ".contains(c) {
            return false;
        }
    }
    true
}

fn after_space(text: &str) -> &str {
    text.trim_start_matches([' ', '\t', '\n'])
}

/// A shell word with its quotes removed, and what follows. None at the end or for an unclosed quote.
fn first_word(text: &str) -> Option<(String, &str)> {
    let mut word = String::new();
    let mut quote = None;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match (quote, c) {
            (Some(open), _) if c == open => quote = None,
            (Some('\''), _) => word.push(c),
            // On Windows a backslash separates folders.
            (_, '\\') if !cfg!(windows) => word.push(chars.next()?.1),
            // There a shell can still read it as an escape, and the word would end elsewhere.
            (_, '\\')
                if chars
                    .peek()
                    .is_some_and(|(_, next)| "\"' \t\n".contains(*next)) =>
            {
                return None;
            }
            // $'...' has escapes of its own.
            (None, '$') if chars.peek().is_some_and(|(_, next)| *next == '\'') => return None,
            (None, '"' | '\'') => quote = Some(c),
            // As in a shell: any other space is a part of the word.
            (None, ' ' | '\t' | '\n') => return Some((word, &text[at..])),
            _ => word.push(c),
        }
    }
    (quote.is_none() && !text.is_empty()).then_some((word, ""))
}

fn base_name(word: &str) -> &str {
    let is_separator = |c| c == '/' || (cfg!(windows) && c == '\\');
    word.rsplit(is_separator).next().unwrap_or(word)
}

/// How long one start of an interpreter took here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InterpreterStart {
    pub name: String,
    pub ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookFootprint {
    pub cwd: String,
    pub sources: Vec<Source>,
    /// The interpreters start hooks run in.
    pub interpreters: Vec<InterpreterStart>,
    /// Programs of start hooks that are not where the command says, as [Hook::word].
    #[serde(skip)]
    pub missing: Vec<String>,
}

impl HookFootprint {
    /// The hooks that run when a session of `tool` starts.
    fn at_start(&self, tool: Tool) -> impl Iterator<Item = &Hook> {
        let sources = self.sources.iter().filter(move |s| s.tool == tool);
        sources.flat_map(start_hooks)
    }

    /// The least the start hooks of `tool` add in processor time: one interpreter start each.
    fn start_ms(&self, tool: Tool) -> u64 {
        let cost = |hook: &Hook| {
            let named = |i: &&InterpreterStart| Some(&i.name) == hook.program.as_ref();
            self.interpreters.iter().find(named).map_or(0, |i| i.ms)
        };
        self.at_start(tool).map(cost).sum()
    }

    pub fn checks(&self) -> Vec<Check> {
        let check = |id: String, status, summary| Check::new(Area::Hooks, id, status, summary);
        let mut checks = Vec::new();
        let mut without = Vec::new();
        for tool in Tool::ALL {
            let sources: Vec<&Source> = self.sources.iter().filter(|s| s.tool == tool).collect();
            for source in sources.iter().filter(|s| s.problem.is_some()) {
                let problem = source.problem.as_deref().unwrap_or_default();
                checks.push(
                    check(
                        format!("hooks.{}.file", tool.id()),
                        Status::Warn,
                        format!("{} cannot be read: {problem}.", source.path),
                    )
                    .fix(format!(
                        "Correct the file. {} may ignore all of it.",
                        tool.title()
                    )),
                );
            }
            let hooks: Vec<&Hook> = sources.iter().flat_map(|s| &s.hooks).collect();
            if hooks.is_empty() {
                without.push(tool.title());
                continue;
            }
            let on = |when| {
                let runs = |hook: &&&Hook| hook.state == State::On && hook.when == when;
                hooks.iter().filter(runs).count()
            };
            let in_state = |state| hooks.iter().filter(|hook| hook.state == state).count();
            let mut summary = format!(
                "{} runs {} hooks: {} at the start, {} per message, {} around tools, {} at other times.",
                tool.title(),
                in_state(State::On),
                on(When::Start),
                on(When::Message),
                on(When::Tool),
                on(When::Other),
            );
            for (state, words) in [
                (State::Off, "turned off"),
                (State::Untrusted, "waiting for your trust"),
            ] {
                if in_state(state) > 0 {
                    summary.push_str(&format!(" {} {words}.", in_state(state)));
                }
            }
            checks.push(check(format!("hooks.{}", tool.id()), Status::Ok, summary));
            checks.extend(self.start_checks(tool));
        }
        if !without.is_empty() {
            checks.push(check(
                "hooks.none".to_owned(),
                Status::Skipped,
                format!("No hooks: {}.", without.join(", ")),
            ));
        }
        checks.push(check(
            "hooks.notSeen".to_owned(),
            Status::Skipped,
            "Not seen: hooks an organization sends from its servers, and those of accounts GOAT keeps in folders of their own.".to_owned(),
        ));
        checks
    }

    fn start_checks(&self, tool: Tool) -> Vec<Check> {
        let mut checks = Vec::new();
        let mut warn = |id: &str, summary: String, fix: &str| {
            let id = format!("hooks.{}.{id}", tool.id());
            checks.push(Check::new(Area::Hooks, id, Status::Warn, summary).fix(fix));
        };
        let words: Vec<&str> = self
            .at_start(tool)
            .filter_map(|h| h.word.as_deref())
            .collect();
        for word in self.missing.iter().filter(|m| words.contains(&m.as_str())) {
            warn(
                "missing",
                format!(
                    "A start hook of {} runs {}, which is not there.",
                    tool.title(),
                    base_name(word)
                ),
                "Install it, or remove the hook.",
            );
        }
        let mut runners: Vec<&str> = self
            .at_start(tool)
            .filter_map(|hook| hook.program.as_deref())
            .filter(|name| PACKAGE_RUNNERS.contains(name))
            .collect();
        runners.sort_unstable();
        runners.dedup();
        for runner in runners {
            warn(
                "packageRunner",
                format!(
                    "A start hook of {} runs through {runner}, which can download before it starts.",
                    tool.title()
                ),
                "Install the package and call its program.",
            );
        }
        let ms = self.start_ms(tool);
        let count = self.at_start(tool).count();
        if ms > SLOW_START_MS {
            warn(
                "slowStart",
                format!(
                    "The {count} start hooks of {} need at least {ms} ms of interpreter starts.",
                    tool.title()
                ),
                "Join hooks that run together, or write the small ones for sh.",
            );
        } else if ms > 0 {
            checks.push(Check::new(
                Area::Hooks,
                format!("hooks.{}.start", tool.id()),
                Status::Ok,
                format!(
                    "The {count} start hooks of {} need at least {ms} ms of interpreter starts.",
                    tool.title()
                ),
            ));
        }
        checks
    }

    /// Every hook by file for a person, below the report.
    pub fn details(&self) -> String {
        let mut lines = vec![format!("Hooks in {}", self.cwd)];
        for source in self.sources.iter().filter(|s| !s.hooks.is_empty()) {
            lines.push(format!("  {} ({})", source.path, source.tool.title()));
            let mut same: BTreeMap<String, usize> = BTreeMap::new();
            for hook in &source.hooks {
                let state = match hook.state {
                    State::On => "",
                    State::Off => ", off",
                    State::Untrusted => ", not trusted",
                };
                let what = hook.program.as_deref().unwrap_or(match hook.kind.as_str() {
                    "command" => "a shell expression",
                    kind => kind,
                });
                *same
                    .entry(format!("{}: {what}{state}", hook.event))
                    .or_default() += 1;
            }
            for (line, count) in same {
                let times = if count > 1 {
                    format!(" ({count} times)")
                } else {
                    String::new()
                };
                lines.push(format!("    {line}{times}"));
            }
        }
        if lines.len() == 1 {
            lines.push("  none".to_owned());
        }
        lines.join("\n")
    }
}

/// The hooks of `source` that run when a session starts.
pub fn start_hooks(source: &Source) -> impl Iterator<Item = &Hook> {
    let runs = |hook: &&Hook| hook.when == When::Start && hook.state == State::On;
    source.hooks.iter().filter(runs)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const ON: &dyn Fn(&str, usize, usize) -> State = &|_, _, _| State::On;

    type Brief<'a> = (&'a str, When, &'a str, Option<&'a str>, Option<u64>);

    fn brief(hooks: &[Hook]) -> Vec<Brief<'_>> {
        let mut rows = Vec::new();
        for hook in hooks {
            let program = hook.program.as_deref();
            rows.push((&*hook.event, hook.when, &*hook.kind, program, hook.limit_ms));
        }
        rows
    }

    #[test]
    fn claude_and_gemini_nest_handlers_in_matcher_groups() {
        let config = json!({"hooks": {
            "PreToolUse": [{"hooks": [{"type": "command", "command": "'/opt/my tools/check' x"}]}],
            "SessionStart": [{"matcher": "startup", "hooks": [
                {"type": "command", "command": "node ~/.claude/start.js --key hunter2", "timeout": 5},
                {"type": "prompt", "prompt": "hunter2"},
            ]}],
        }});
        let claude = hooks_of(Tool::Claude, &config, ON);
        assert_eq!(
            brief(&claude),
            [
                ("PreToolUse", When::Tool, "command", Some("check"), None),
                (
                    "SessionStart",
                    When::Start,
                    "command",
                    Some("node"),
                    Some(5_000)
                ),
                ("SessionStart", When::Start, "prompt", None, None),
            ]
        );
        assert!(!serde_json::to_string(&claude).unwrap().contains("hunter2"));
        let gemini = hooks_of(Tool::Gemini, &config, ON);
        assert_eq!(
            gemini[1].limit_ms,
            Some(5),
            "Gemini CLI counts in milliseconds"
        );
    }

    #[test]
    fn cursor_lists_commands_and_codex_keeps_trust_beside_events() {
        let cursor = json!({"version": 1, "hooks": {
            "beforeSubmitPrompt": [{"command": "python3 audit.py"}],
            "sessionStart": [{"command": "./hooks/start.sh", "timeout": 2}],
        }});
        assert_eq!(
            brief(&hooks_of(Tool::Cursor, &cursor, ON)),
            [
                (
                    "beforeSubmitPrompt",
                    When::Message,
                    "command",
                    Some("python3"),
                    None
                ),
                (
                    "sessionStart",
                    When::Start,
                    "command",
                    Some("start.sh"),
                    Some(2_000)
                ),
            ]
        );
        let codex = json!({"hooks": {
            "Stop": [{"hooks": [{"type": "command", "command": "a"}, {"type": "command", "command": "b"}]}],
            "state": {"/x/hooks.json:stop:0:1": {"enabled": false}},
        }});
        let state = |event: &str, group, handler| {
            let key = codex_key("/x/hooks.json", event, group, handler);
            match codex["hooks"]["state"].get(key) {
                Some(entry) if entry["enabled"] == false => State::Off,
                Some(_) => State::On,
                None => State::Untrusted,
            }
        };
        let states: Vec<State> = hooks_of(Tool::Codex, &codex, &state)
            .iter()
            .map(|h| h.state)
            .collect();
        assert_eq!(states, [State::Untrusted, State::Off]);
        assert_eq!(codex_key("f", "PreToolUse", 0, 2), "f:pre_tool_use:0:2");
        assert_eq!(codex_key("f", "session_start", 1, 0), "f:session_start:1:0");
    }

    #[test]
    fn odd_configs_give_no_hooks() {
        for config in [
            json!(null),
            json!([]),
            json!({"hooks": []}),
            json!({"hooks": {"Stop": "x"}}),
            json!({"hooks": {"Stop": [1, {}, {"hooks": [{}]}]}}),
        ] {
            assert_eq!(hooks_of(Tool::Claude, &config, ON), [], "{config}");
        }
    }

    #[test]
    fn a_command_shows_its_program_and_nothing_else() {
        for (command, program) in [
            ("node a.js", Some("node")),
            ("  /usr/bin/python3 -m x", Some("python3")),
            ("API_KEY=hunter2 TOKEN='a b' node x", Some("node")),
            ("env API_KEY=hunter2 bash -c 'echo hunter2'", Some("bash")),
            ("exec \"$HOME/bin/my hook\" x", Some("my hook")),
            ("~/bin/hook", Some("hook")),
            ("/usr/bin/env node x", Some("node")),
            ("~/hooks/env hunter2 x", Some("env")),
            ("./command hunter2", Some("command")),
            ("/opt/x/exec hunter2 --a", Some("exec")),
            ("'KEY=a' hunter2", None),
            ("1A=x hunter2", None),
            ("\u{a0}x hunter2", None),
            ("\r hunter2", None),
            ("API_KEY=hunter2", None),
            ("KEY=$(echo hunter2 | base64 -d) node x.js", None),
            ("KEY=\"$(echo hunter2)\" node x.js", None),
            ("X=`echo hunter2 | base64 -d` node x.js", None),
            ("A=1;notify hunter2", None),
            ("A=(x hunter2) node", None),
            ("A=${B:-x hunter2 y} node", None),
            ("A=$'x\\' hunter2 \\'y' node", None),
            ("A=$[ 7 ] node", None),
            ("A=x\u{a0}hunter2 node x", Some("node")),
            ("$(cat hunter2)", None),
            ("(API_KEY=ab/hunter2 node x.js)", None),
            ("true;API_KEY=ab/hunter2 node x.js", None),
            ("\"$(echo \"ab/hunter2 x\" | base64 -d)\"", None),
            ("KEY+=ab/hunter2 node x", None),
            ("KEY[0]=ab/hunter2 node x", None),
            ("env my-key=ab/hunter2 node x", None),
            ("${X:-ab/hunter2 c}/bin/x", None),
            ("x>ab/hunter2 node", None),
            ("if true; then x; fi", Some("if")),
            ("[ -f x ] && y", None),
            (
                "\"${CLAUDE_PLUGIN_ROOT}\"/run.sh --key hunter2",
                Some("run.sh"),
            ),
            ("'unclosed hunter2", None),
            ("", None),
        ] {
            let word = program_word(command);
            assert_eq!(word.as_deref().map(base_name), program, "{command}");
        }
    }

    fn source(tool: Tool, config: &Value) -> Source {
        Source {
            tool,
            scope: Scope::User,
            path: "~/config.json".into(),
            hooks: hooks_of(tool, config, ON),
            problem: None,
        }
    }

    fn started(name: &str, ms: u64) -> InterpreterStart {
        InterpreterStart {
            name: name.into(),
            ms,
        }
    }

    #[test]
    fn start_hooks_are_judged_by_what_they_run() {
        let start = |commands: &[&str]| {
            let handlers: Vec<Value> = commands
                .iter()
                .map(|c| json!({"type": "command", "command": c}))
                .collect();
            source(
                Tool::Claude,
                &json!({"hooks": {"SessionStart": [{"hooks": handlers}]}}),
            )
        };
        let footprint = |sources, ms, missing: &[&str]| HookFootprint {
            cwd: "~/work".into(),
            sources,
            interpreters: vec![started("node", ms)],
            missing: missing.iter().map(|&m| m.to_owned()).collect(),
        };
        let ids = |footprint: &HookFootprint, status| {
            let checks = footprint
                .checks()
                .into_iter()
                .filter(|c| c.status == status);
            checks.map(|c| c.id).collect::<Vec<_>>()
        };
        let fine = footprint(vec![start(&["node a", "node b"])], 250, &[]);
        assert_eq!(fine.start_ms(Tool::Claude), 500);
        assert_eq!(ids(&fine, Status::Warn), Vec::<String>::new());
        assert_eq!(
            ids(&fine, Status::Ok),
            ["hooks.claude", "hooks.claude.start"]
        );
        let slow = footprint(vec![start(&["node a", "node b"])], 251, &[]);
        assert_eq!(ids(&slow, Status::Warn), ["hooks.claude.slowStart"]);
        let odd = footprint(
            vec![start(&["npx tool", "npx other", "/gone/run"])],
            1,
            &["/gone/run"],
        );
        assert_eq!(
            ids(&odd, Status::Warn),
            ["hooks.claude.missing", "hooks.claude.packageRunner"]
        );

        let mut off = start(&["npx tool"]);
        off.hooks[0].state = State::Off;
        let off = footprint(vec![off], 900, &[]);
        assert_eq!(
            ids(&off, Status::Warn),
            Vec::<String>::new(),
            "a hook that is off costs nothing"
        );
        assert!(
            off.checks()[0].summary.ends_with("1 turned off."),
            "{:?}",
            off.checks()
        );

        let mut broken = start(&[]);
        broken.problem = Some("expected value at line 1 column 1".into());
        assert_eq!(
            ids(&footprint(vec![broken], 1, &[]), Status::Warn),
            ["hooks.claude.file"]
        );
    }
}
