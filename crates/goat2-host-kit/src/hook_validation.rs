//! Unified validation for configured Claude Code and Codex hook entries.
//! Shared by host startup and `goat2 doctor` so mistyped hook events, missing or
//! non-executable binaries, invalid regex matchers, out-of-range timeouts, and
//! unreadable/FIFO hook files surface deterministically via one warning callback.
//! Command arguments and environment assignments are never included in warnings.

mod command;

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::regular_file::{SymlinkPolicy, read_regular_to_string};

pub use self::command::extract_program_word;

/// Maximum size accepted for a hook configuration file (4 MiB).
pub const MAX_HOOK_CONFIG_BYTES: usize = 4 * 1024 * 1024;
/// Minimum valid hook timeout in seconds (1 ms).
pub const MIN_HOOK_TIMEOUT_SECS: f64 = 0.001;
/// Maximum valid hook timeout in seconds (1 hour).
pub const MAX_HOOK_TIMEOUT_SECS: f64 = 3600.0;
/// Maximum valid hook timeout in milliseconds (1 hour).
pub const MAX_HOOK_TIMEOUT_MS: f64 = 3_600_000.0;

/// Known Claude Code hook event names.
pub const CLAUDE_HOOK_EVENTS: &[&str] = &[
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "PostToolBatch",
    "PermissionRequest",
    "PermissionDenied",
    "UserPromptSubmit",
    "UserPromptExpansion",
    "PreSkillShellCommand",
    "MessageDisplay",
    "Notification",
    "Stop",
    "StopFailure",
    "Interrupt",
    "SubagentStart",
    "SubagentStop",
    "PreCompact",
    "PostCompact",
    "SessionStart",
    "SessionEnd",
    "Setup",
    "TeammateIdle",
    "TaskCreated",
    "TaskCompleted",
    "WorktreeCreate",
    "WorktreeRemove",
    "CwdChanged",
    "DirectoryAdded",
    "FileChanged",
    "ConfigChange",
    "InstructionsLoaded",
    "PreModelSwitch",
    "PostModelSwitch",
    "Elicitation",
    "ElicitationResult",
];

/// Known Codex hook event names (PascalCase and snake_case forms).
pub const CODEX_HOOK_EVENTS: &[&str] = &[
    "SessionStart",
    "session_start",
    "UserPromptSubmit",
    "user_prompt_submit",
    "PreToolUse",
    "pre_tool_use",
    "PostToolUse",
    "post_tool_use",
    "PostToolUseFailure",
    "post_tool_use_failure",
    "PermissionRequest",
    "permission_request",
    "Notification",
    "notification",
    "Stop",
    "stop",
    "Interrupt",
    "interrupt",
    "PreModelRequest",
    "preModelRequest",
    "pre_model_request",
    "PostModelRequest",
    "postModelRequest",
    "post_model_request",
    "SubagentStart",
    "subagent_start",
    "SubagentStop",
    "subagent_stop",
    "PreCompact",
    "pre_compact",
    "PostCompact",
    "post_compact",
    "SessionEnd",
    "session_end",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HookTool {
    Claude,
    Codex,
}

impl HookTool {
    pub fn title(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }

    fn known_events(self) -> &'static [&'static str] {
        match self {
            Self::Claude => CLAUDE_HOOK_EVENTS,
            Self::Codex => CODEX_HOOK_EVENTS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HookScope {
    Managed,
    User,
    Workspace,
    Plugin,
}

impl HookScope {
    pub fn symlink_policy(self) -> SymlinkPolicy {
        match self {
            Self::Workspace => SymlinkPolicy::Refuse,
            Self::Managed | Self::User | Self::Plugin => SymlinkPolicy::Follow,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HookValidationCode {
    UnreadableConfig,
    UnknownEvent,
    InvalidMatcher,
    InvalidTimeout,
    MissingBinary,
    NonExecutableBinary,
    MalformedEntry,
}

impl HookValidationCode {
    pub fn check_suffix(self) -> &'static str {
        match self {
            Self::UnreadableConfig => "unreadableConfig",
            Self::UnknownEvent => "unknownEvent",
            Self::InvalidMatcher => "invalidMatcher",
            Self::InvalidTimeout => "invalidTimeout",
            Self::MissingBinary => "missingBinary",
            Self::NonExecutableBinary => "nonExecutableBinary",
            Self::MalformedEntry => "malformedEntry",
        }
    }
}

/// One deterministic validation warning produced by the hook validator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookValidationWarning {
    pub code: HookValidationCode,
    pub tool: HookTool,
    pub scope: HookScope,
    pub source_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    pub summary: String,
    pub fix: String,
}

/// Environment inputs for resolving hook command binaries without executing them.
#[derive(Debug, Clone, Copy, Default)]
pub struct HookValidationEnv<'a> {
    pub home: Option<&'a Path>,
    pub path_env: Option<&'a OsStr>,
    pub cwd: Option<&'a Path>,
    pub plugin_root: Option<&'a Path>,
}

/// Unified callback invoked for every hook validation warning as it is discovered.
pub type HookWarningCallback<'a> = &'a mut dyn FnMut(&HookValidationWarning);

/// Optional TOML-to-JSON parser supplied by callers that support Codex `config.toml` hooks.
pub type TomlParser<'a> = &'a dyn Fn(&str) -> Result<Value, String>;

#[derive(Clone, Copy)]
pub(super) struct HookContext<'a> {
    pub(super) tool: HookTool,
    pub(super) scope: HookScope,
    pub(super) source_path: &'a str,
    pub(super) event: &'a str,
}

impl HookContext<'_> {
    pub(super) fn warning(
        self,
        code: HookValidationCode,
        summary: String,
        fix: String,
    ) -> HookValidationWarning {
        HookValidationWarning {
            code,
            tool: self.tool,
            scope: self.scope,
            source_path: self.source_path.to_owned(),
            event: Some(self.event.to_owned()),
            summary,
            fix,
        }
    }
}

/// Reads a hook config file safely with `O_NONBLOCK` + regular-file verification.
/// Returns `None` when the file is absent; `Some(Err(...))` when unreadable, non-regular
/// (such as a FIFO or workspace symlink), oversized, or syntactically invalid.
pub fn read_hook_config_file(
    path: &Path,
    scope: HookScope,
    parse_toml: Option<TomlParser<'_>>,
) -> Option<Result<Value, String>> {
    match fs::symlink_metadata(path) {
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return None;
        }
        Err(err) => return Some(Err(err.kind().to_string())),
        Ok(_) => {}
    }
    let text = match read_regular_to_string(path, MAX_HOOK_CONFIG_BYTES, scope.symlink_policy()) {
        Ok(text) => text,
        Err(err) => {
            let reason = if err.kind() == io::ErrorKind::InvalidInput {
                "it is not a regular config file".to_owned()
            } else if err.kind() == io::ErrorKind::InvalidData {
                "it is oversized or not valid UTF-8".to_owned()
            } else {
                err.kind().to_string()
            };
            return Some(Err(reason));
        }
    };
    let is_toml = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"));
    Some(if is_toml {
        match parse_toml {
            Some(parser) => parser(&text),
            None => Err("TOML parser unavailable for hook config".to_owned()),
        }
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

/// Reads and validates one hook config file, invoking `on_warning` for every finding.
pub fn validate_hook_file_with_callback(
    tool: HookTool,
    scope: HookScope,
    path: &Path,
    display_path: &str,
    env: &HookValidationEnv<'_>,
    parse_toml: Option<TomlParser<'_>>,
    on_warning: HookWarningCallback<'_>,
) -> Vec<HookValidationWarning> {
    let Some(read) = read_hook_config_file(path, scope, parse_toml) else {
        return Vec::new();
    };
    match read {
        Ok(value) => {
            validate_hook_config_with_callback(tool, scope, display_path, &value, env, on_warning)
        }
        Err(problem) => {
            let warning = HookValidationWarning {
                code: HookValidationCode::UnreadableConfig,
                tool,
                scope,
                source_path: display_path.to_owned(),
                event: None,
                summary: format!("{display_path} cannot be read: {problem}."),
                fix: format!("Correct the file. {} may ignore all of it.", tool.title()),
            };
            on_warning(&warning);
            vec![warning]
        }
    }
}

/// Validates every hook entry in a parsed JSON/TOML config object, invoking `on_warning`
/// deterministically (sorted by event name) for each finding.
pub fn validate_hook_config_with_callback(
    tool: HookTool,
    scope: HookScope,
    source_path: &str,
    config: &Value,
    env: &HookValidationEnv<'_>,
    on_warning: HookWarningCallback<'_>,
) -> Vec<HookValidationWarning> {
    let mut warnings = Vec::new();
    let Some(hooks_val) = config.get("hooks") else {
        return warnings;
    };
    let Some(events_obj) = hooks_val.as_object() else {
        if !hooks_val.is_null() {
            emit(
                &mut warnings,
                on_warning,
                HookValidationWarning {
                    code: HookValidationCode::MalformedEntry,
                    tool,
                    scope,
                    source_path: source_path.to_owned(),
                    event: None,
                    summary: format!(
                        "{source_path} has a malformed `hooks` section (expected an object mapping event names to hook groups)."
                    ),
                    fix: "Replace `hooks` with an object mapping valid event names to arrays of matcher groups.".to_owned(),
                },
            );
        }
        return warnings;
    };

    let mut event_names: Vec<&String> = events_obj.keys().collect();
    event_names.sort();

    for event in event_names {
        if tool == HookTool::Codex && event == "state" {
            continue;
        }
        let ctx = HookContext {
            tool,
            scope,
            source_path,
            event,
        };
        let groups_val = &events_obj[event];
        if !is_known_event(tool, event) {
            let shown_event = truncate_label(event, 48);
            let suggestion = closest_event(tool, event);
            let hint = suggestion
                .map(|wanted| format!(" Did you mean `{wanted}`?"))
                .unwrap_or_default();
            let fix = match suggestion {
                Some(wanted) => format!("Rename `{shown_event}` to `{wanted}` in {source_path}."),
                None => format!(
                    "Use a supported {} hook event name in {source_path}.",
                    tool.title()
                ),
            };
            emit(
                &mut warnings,
                on_warning,
                ctx.warning(
                    HookValidationCode::UnknownEvent,
                    format!(
                        "Unknown {} hook event `{shown_event}` in {source_path}.{hint}",
                        tool.title()
                    ),
                    fix,
                ),
            );
        }

        let Some(groups) = groups_val.as_array() else {
            emit(
                &mut warnings,
                on_warning,
                ctx.warning(
                    HookValidationCode::MalformedEntry,
                    format!(
                        "{} hook event `{event}` in {source_path} must map to an array of matcher groups.",
                        tool.title()
                    ),
                    format!("Wrap `{event}` entries in an array of hook group objects."),
                ),
            );
            continue;
        };

        for group in groups {
            let Some(group_obj) = group.as_object() else {
                emit(
                    &mut warnings,
                    on_warning,
                    ctx.warning(
                        HookValidationCode::MalformedEntry,
                        format!(
                            "{} hook group under `{event}` in {source_path} must be an object.",
                            tool.title()
                        ),
                        "Use objects with a `hooks` array inside each event group.".to_owned(),
                    ),
                );
                continue;
            };
            if let Some(matcher_val) = group_obj.get("matcher") {
                validate_matcher(ctx, matcher_val, &mut warnings, on_warning);
            }
            let Some(handlers) = group_obj.get("hooks").and_then(Value::as_array) else {
                emit(
                    &mut warnings,
                    on_warning,
                    ctx.warning(
                        HookValidationCode::MalformedEntry,
                        format!(
                            "{} hook group under `{event}` in {source_path} is missing a `hooks` array.",
                            tool.title()
                        ),
                        "Add a `hooks` array of handler objects to each matcher group.".to_owned(),
                    ),
                );
                continue;
            };
            for handler in handlers {
                let Some(handler_obj) = handler.as_object() else {
                    emit(
                        &mut warnings,
                        on_warning,
                        ctx.warning(
                            HookValidationCode::MalformedEntry,
                            format!(
                                "{} hook handler under `{event}` in {source_path} must be an object.",
                                tool.title()
                            ),
                            "Define each hook handler as an object with `type` and `command` (or handler fields).".to_owned(),
                        ),
                    );
                    continue;
                };
                if let Some(matcher_val) = handler_obj.get("matcher") {
                    validate_matcher(ctx, matcher_val, &mut warnings, on_warning);
                }
                validate_timeout(ctx, handler_obj, &mut warnings, on_warning);
                command::validate_handler_binary(ctx, handler_obj, env, &mut warnings, on_warning);
            }
        }
    }

    warnings
}

pub(super) fn emit(
    warnings: &mut Vec<HookValidationWarning>,
    on_warning: HookWarningCallback<'_>,
    warning: HookValidationWarning,
) {
    on_warning(&warning);
    warnings.push(warning);
}

fn is_known_event(tool: HookTool, event: &str) -> bool {
    tool.known_events().contains(&event)
}

fn closest_event(tool: HookTool, event: &str) -> Option<&'static str> {
    let needle = event.to_ascii_lowercase();
    let mut best: Option<(usize, &'static str)> = None;
    for &known in tool.known_events() {
        let dist = levenshtein(&needle, &known.to_ascii_lowercase());
        if dist <= 3 && best.is_none_or(|(best_dist, _)| dist < best_dist) {
            best = Some((dist, known));
        }
    }
    best.map(|(_, known)| known)
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0usize; b.len() + 1];
    for (i, &ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}

fn validate_matcher(
    ctx: HookContext<'_>,
    matcher: &Value,
    warnings: &mut Vec<HookValidationWarning>,
    on_warning: HookWarningCallback<'_>,
) {
    if matcher.is_null() {
        return;
    }
    let Some(pattern) = matcher.as_str() else {
        emit(
            warnings,
            on_warning,
            ctx.warning(
                HookValidationCode::InvalidMatcher,
                format!(
                    "{} hook under `{}` in {} has a non-string matcher.",
                    ctx.tool.title(),
                    ctx.event,
                    ctx.source_path
                ),
                "Set `matcher` to a valid regex string, `*`, or omit it to match all events."
                    .to_owned(),
            ),
        );
        return;
    };
    if pattern.is_empty() || pattern == "*" {
        return;
    }
    if let Err(err) = regex::Regex::new(pattern) {
        let first_line = err.to_string();
        // Claude Code uses JS RegExp, which supports look-around assertions rejected by Rust's regex crate.
        if first_line.contains("look-around") {
            return;
        }
        let shown_pat = truncate_label(pattern, 48);
        let reason = first_line
            .lines()
            .last()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("invalid regular expression");
        emit(
            warnings,
            on_warning,
            ctx.warning(
                HookValidationCode::InvalidMatcher,
                format!(
                    "{} hook under `{}` in {} has an invalid regex matcher `{shown_pat}` ({reason}).",
                    ctx.tool.title(),
                    ctx.event,
                    ctx.source_path
                ),
                "Fix the regular expression syntax in `matcher` so the hook can fire.".to_owned(),
            ),
        );
    }
}

fn validate_timeout(
    ctx: HookContext<'_>,
    handler: &serde_json::Map<String, Value>,
    warnings: &mut Vec<HookValidationWarning>,
    on_warning: HookWarningCallback<'_>,
) {
    for field in ["timeout", "timeoutSec", "timeout_sec"] {
        let Some(val) = handler.get(field) else {
            continue;
        };
        if val.is_null() {
            continue;
        }
        let valid = val.as_f64().is_some_and(|secs| {
            secs.is_finite() && (MIN_HOOK_TIMEOUT_SECS..=MAX_HOOK_TIMEOUT_SECS).contains(&secs)
        });
        if !valid {
            emit(
                warnings,
                on_warning,
                ctx.warning(
                    HookValidationCode::InvalidTimeout,
                    format!(
                        "{} hook under `{}` in {} has an out-of-range `{field}` value (must be between {MIN_HOOK_TIMEOUT_SECS} and {MAX_HOOK_TIMEOUT_SECS} seconds).",
                        ctx.tool.title(),
                        ctx.event,
                        ctx.source_path
                    ),
                    format!(
                        "Set `{field}` to a positive number of seconds up to {} (e.g. 30).",
                        MAX_HOOK_TIMEOUT_SECS as u64
                    ),
                ),
            );
        }
    }

    for field in ["timeoutMs", "timeout_ms"] {
        let Some(val) = handler.get(field) else {
            continue;
        };
        if val.is_null() {
            continue;
        }
        let valid = val
            .as_f64()
            .is_some_and(|ms| ms.is_finite() && (1.0..=MAX_HOOK_TIMEOUT_MS).contains(&ms));
        if !valid {
            emit(
                warnings,
                on_warning,
                ctx.warning(
                    HookValidationCode::InvalidTimeout,
                    format!(
                        "{} hook under `{}` in {} has an out-of-range `{field}` value (must be between 1 and {} ms).",
                        ctx.tool.title(),
                        ctx.event,
                        ctx.source_path,
                        MAX_HOOK_TIMEOUT_MS as u64
                    ),
                    format!(
                        "Set `{field}` to a positive millisecond value up to {}.",
                        MAX_HOOK_TIMEOUT_MS as u64
                    ),
                ),
            );
        }
    }
}

fn truncate_label(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if out.chars().count() >= max_chars {
            out.push_str("...");
            break;
        }
        out.push(if ch.is_control() { ' ' } else { ch });
    }
    out
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::fs;

    use serde_json::json;

    use super::*;

    #[test]
    fn validates_unknown_events_invalid_matchers_out_of_range_timeouts_and_missing_binaries() {
        let dir = tempfile::tempdir().unwrap();
        let non_exec = dir.path().join("not-exec.sh");
        fs::write(&non_exec, "#!/bin/sh\necho hi\n").unwrap();
        let ok_exec = dir.path().join("ok.sh");
        fs::write(&ok_exec, "#!/bin/sh\necho ok\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&non_exec, fs::Permissions::from_mode(0o644)).unwrap();
            fs::set_permissions(&ok_exec, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let config = json!({
            "hooks": {
                "PreTolUse": [{
                    "matcher": "[unclosed",
                    "hooks": [
                        { "type": "command", "command": format!("{} --token hunter2", dir.path().join("missing-bin").display()), "timeout": 0 },
                        { "type": "command", "command": non_exec.display().to_string(), "timeout": 9999 },
                        { "type": "command", "command": ok_exec.display().to_string(), "timeout": 30 }
                    ]
                }],
                "SessionStart": [{
                    "matcher": "*",
                    "hooks": [{ "type": "command", "command": ok_exec.display().to_string(), "timeout": 10 }]
                }]
            }
        });
        let env = HookValidationEnv {
            home: Some(dir.path()),
            path_env: Some(OsStr::new("")),
            cwd: Some(dir.path()),
            plugin_root: None,
        };
        let mut seen = Vec::new();
        let warnings = validate_hook_config_with_callback(
            HookTool::Claude,
            HookScope::Workspace,
            "~/.claude/settings.json",
            &config,
            &env,
            &mut |w| seen.push(w.clone()),
        );
        assert_eq!(warnings, seen);
        let codes: Vec<HookValidationCode> = warnings.iter().map(|w| w.code).collect();
        assert!(
            codes.contains(&HookValidationCode::UnknownEvent),
            "{warnings:?}"
        );
        assert!(
            codes.contains(&HookValidationCode::InvalidMatcher),
            "{warnings:?}"
        );
        assert!(
            codes.contains(&HookValidationCode::MissingBinary),
            "{warnings:?}"
        );
        assert_eq!(
            codes
                .iter()
                .filter(|c| **c == HookValidationCode::InvalidTimeout)
                .count(),
            2,
            "{warnings:?}"
        );
        #[cfg(unix)]
        assert!(
            codes.contains(&HookValidationCode::NonExecutableBinary),
            "{warnings:?}"
        );
        let unknown = warnings
            .iter()
            .find(|w| w.code == HookValidationCode::UnknownEvent)
            .unwrap();
        assert!(unknown.summary.contains("PreToolUse"), "{unknown:?}");
        assert!(
            !serde_json::to_string(&warnings)
                .unwrap()
                .contains("hunter2")
        );
    }

    #[test]
    fn codex_state_key_is_not_flagged_as_unknown_event() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("ok.sh");
        fs::write(&bin, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let config = json!({
            "hooks": {
                "Stop": [{"hooks": [{"type": "command", "command": bin.display().to_string(), "timeout": 15}]}],
                "state": {"/x/hooks.json:stop:0:0": {"enabled": true}}
            }
        });
        let env = HookValidationEnv {
            home: Some(dir.path()),
            path_env: Some(OsStr::new("")),
            cwd: Some(dir.path()),
            plugin_root: None,
        };
        let warnings = validate_hook_config_with_callback(
            HookTool::Codex,
            HookScope::User,
            "~/.codex/hooks.json",
            &config,
            &env,
            &mut |_| {},
        );
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[cfg(unix)]
    #[test]
    fn fifo_hook_config_fails_fast_with_unreadable_warning() {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("hooks.json");
        let c_fifo = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: `c_fifo` is a valid NUL-terminated path for `mkfifo`.
        assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);

        let (tx, rx) = std::sync::mpsc::channel();
        let fifo_clone = fifo.clone();
        std::thread::spawn(move || {
            let env = HookValidationEnv::default();
            let warnings = validate_hook_file_with_callback(
                HookTool::Codex,
                HookScope::Workspace,
                &fifo_clone,
                "hooks.json",
                &env,
                None,
                &mut |_| {},
            );
            let _ = tx.send(warnings);
        });
        let warnings = rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("FIFO hook config must fail fast without blocking");
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].code, HookValidationCode::UnreadableConfig);
    }
}
