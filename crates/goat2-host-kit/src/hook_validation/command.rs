//! Shell-safe program extraction and binary existence/executability verification for hook commands.

use std::collections::BTreeSet;
use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{
    HookContext, HookValidationCode, HookValidationEnv, HookValidationWarning, HookWarningCallback,
    emit,
};

const SHELL_BUILTINS: &[&str] = &[
    "if", "then", "case", "for", "while", "until", "true", "false", ":", ".", "source", "eval",
    "exec", "cd", "export", "unset", "set", "exit", "return", "echo", "printf", "test", "[",
    "read", "shift", "trap", "builtin", "type", "ulimit", "umask",
];

pub(super) fn validate_handler_binary(
    ctx: HookContext<'_>,
    handler: &serde_json::Map<String, Value>,
    env: &HookValidationEnv<'_>,
    warnings: &mut Vec<HookValidationWarning>,
    on_warning: HookWarningCallback<'_>,
) {
    let kind = handler.get("type").and_then(Value::as_str);
    let command_val = handler.get("command");
    let is_command = matches!((kind, command_val), (Some("command"), _) | (None, Some(_)));
    if !is_command {
        return;
    }
    let Some(command) = command_val.and_then(Value::as_str) else {
        emit(
            warnings,
            on_warning,
            ctx.warning(
                HookValidationCode::MissingBinary,
                format!(
                    "{} command hook under `{}` in {} has no command string.",
                    ctx.tool.title(),
                    ctx.event,
                    ctx.source_path
                ),
                "Set `command` to an executable binary or remove the hook entry.".to_owned(),
            ),
        );
        return;
    };
    if command.trim().is_empty() {
        emit(
            warnings,
            on_warning,
            ctx.warning(
                HookValidationCode::MissingBinary,
                format!(
                    "{} command hook under `{}` in {} has an empty command.",
                    ctx.tool.title(),
                    ctx.event,
                    ctx.source_path
                ),
                "Set `command` to an executable binary or remove the hook entry.".to_owned(),
            ),
        );
        return;
    }

    let Some(word) = extract_program_word(command) else {
        return;
    };
    let name = base_name(&word);
    if !has_path_separator(&word) && SHELL_BUILTINS.contains(&name) {
        return;
    }

    match check_program(&word, env) {
        BinaryStatus::Ok | BinaryStatus::Indeterminate => {}
        BinaryStatus::Missing => {
            emit(
                warnings,
                on_warning,
                ctx.warning(
                    HookValidationCode::MissingBinary,
                    format!(
                        "{} hook under `{}` in {} references missing binary `{name}`.",
                        ctx.tool.title(),
                        ctx.event,
                        ctx.source_path
                    ),
                    format!("Install `{name}`, fix its path, or remove the hook entry."),
                ),
            );
        }
        BinaryStatus::NotExecutable => {
            emit(
                warnings,
                on_warning,
                ctx.warning(
                    HookValidationCode::NonExecutableBinary,
                    format!(
                        "{} hook under `{}` in {} references non-executable binary `{name}`.",
                        ctx.tool.title(),
                        ctx.event,
                        ctx.source_path
                    ),
                    if cfg!(unix) {
                        format!("Make `{name}` executable (`chmod +x`) or fix the hook path.")
                    } else {
                        format!("Point the hook to a valid executable file for `{name}`.")
                    },
                ),
            );
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BinaryStatus {
    Ok,
    Missing,
    NotExecutable,
    Indeterminate,
}

fn check_program(word: &str, env: &HookValidationEnv<'_>) -> BinaryStatus {
    let expanded = expand_known_prefixes(word, env);
    if expanded.contains('$') {
        return BinaryStatus::Indeterminate;
    }
    if has_path_separator(&expanded) {
        let candidate = PathBuf::from(&expanded);
        let resolved = if candidate.is_absolute() {
            candidate
        } else if let Some(base) = env.cwd {
            base.join(candidate)
        } else {
            return BinaryStatus::Indeterminate;
        };
        return check_path_executable(&resolved);
    }

    let path_owned;
    let path_env = match env.path_env {
        Some(p) => Some(p),
        None => {
            path_owned = std::env::var_os("PATH");
            path_owned.as_deref()
        }
    };
    let Some(path_env) = path_env else {
        return BinaryStatus::Missing;
    };

    let mut saw_non_exec = false;
    let mut visited = BTreeSet::new();
    for dir in goat2_engine_api::path_env::executable_folders(path_env) {
        if !visited.insert(dir.clone()) {
            continue;
        }
        for candidate in path_candidates(&dir, &expanded) {
            match check_path_executable(&candidate) {
                BinaryStatus::Ok => return BinaryStatus::Ok,
                BinaryStatus::NotExecutable => saw_non_exec = true,
                BinaryStatus::Missing | BinaryStatus::Indeterminate => {}
            }
        }
    }
    if saw_non_exec {
        BinaryStatus::NotExecutable
    } else {
        BinaryStatus::Missing
    }
}

fn expand_known_prefixes(word: &str, env: &HookValidationEnv<'_>) -> String {
    if let Some(root) = env.plugin_root {
        for prefix in ["${CLAUDE_PLUGIN_ROOT}/", "$CLAUDE_PLUGIN_ROOT/"] {
            if let Some(rest) = word.strip_prefix(prefix) {
                return root.join(rest).to_string_lossy().into_owned();
            }
        }
    }
    if let Some(cwd) = env.cwd {
        for prefix in ["${CLAUDE_PROJECT_DIR}/", "$CLAUDE_PROJECT_DIR/"] {
            if let Some(rest) = word.strip_prefix(prefix) {
                return cwd.join(rest).to_string_lossy().into_owned();
            }
        }
    }
    if let Some(home) = env.home {
        for prefix in ["~/", "$HOME/", "${HOME}/"] {
            if let Some(rest) = word.strip_prefix(prefix) {
                return home.join(rest).to_string_lossy().into_owned();
            }
        }
    }
    word.to_owned()
}

fn path_candidates(dir: &Path, name: &str) -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        let mut out = vec![dir.join(name)];
        if Path::new(name).extension().is_none() {
            for ext in [".exe", ".cmd", ".bat", ".com", ".ps1"] {
                out.push(dir.join(format!("{name}{ext}")));
            }
        }
        out
    }
    #[cfg(not(windows))]
    {
        vec![dir.join(name)]
    }
}

fn check_path_executable(path: &Path) -> BinaryStatus {
    match fs::metadata(path) {
        Ok(meta) => {
            if !meta.is_file() {
                return BinaryStatus::NotExecutable;
            }
            if is_executable_file(path, &meta) {
                BinaryStatus::Ok
            } else {
                BinaryStatus::NotExecutable
            }
        }
        Err(_) => BinaryStatus::Missing,
    }
}

#[cfg(unix)]
fn is_executable_file(_path: &Path, meta: &Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.is_file() && (meta.permissions().mode() & 0o111 != 0)
}

#[cfg(windows)]
fn is_executable_file(path: &Path, meta: &Metadata) -> bool {
    if !meta.is_file() {
        return false;
    }
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) => matches!(
            ext.to_ascii_lowercase().as_str(),
            "exe" | "cmd" | "bat" | "com" | "ps1"
        ),
        None => true,
    }
}

#[cfg(not(any(unix, windows)))]
fn is_executable_file(_path: &Path, meta: &Metadata) -> bool {
    meta.is_file()
}

fn has_path_separator(word: &str) -> bool {
    word.contains('/') || (cfg!(windows) && word.contains('\\'))
}

fn base_name(word: &str) -> &str {
    let is_sep = |c| c == '/' || (cfg!(windows) && c == '\\');
    word.rsplit(is_sep).next().unwrap_or(word)
}

/// Extracts the leading executable word of a shell command without keeping arguments or secrets.
pub fn extract_program_word(command: &str) -> Option<String> {
    let mut rest = command.trim_start_matches([' ', '\t', '\n']);
    loop {
        let (word, after) = first_shell_word(rest)?;
        let is_assignment = word.split_once('=').is_some_and(|(name, _)| {
            let bare = rest
                .strip_prefix(name)
                .is_some_and(|value| value.starts_with('='));
            bare && !name.is_empty()
                && !name.starts_with(|c: char| c.is_ascii_digit())
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        });
        if is_assignment {
            if word.contains(|c| "`(){}[];|&<>".contains(c)) {
                return None;
            }
            rest = after.trim_start_matches([' ', '\t', '\n']);
            continue;
        }
        let system = ["/usr/bin/", "/bin/"];
        let tool = system.iter().find_map(|dir| word.strip_prefix(dir));
        let wrapper = match tool {
            Some(tool) => matches!(tool, "env" | "nohup"),
            None => matches!(word.as_str(), "env" | "exec" | "command" | "nohup"),
        };
        if wrapper {
            rest = after.trim_start_matches([' ', '\t', '\n']);
            continue;
        }
        let name = base_name(&word);
        let clear = !name.is_empty() && !name.starts_with('-') && !name.contains('$');
        return (clear && is_plain_program_path(&word)).then_some(word);
    }
}

fn is_plain_program_path(word: &str) -> bool {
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

fn first_shell_word(text: &str) -> Option<(String, &str)> {
    let mut word = String::new();
    let mut quote = None;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match (quote, c) {
            (Some(open), _) if c == open => quote = None,
            (Some('\''), _) => word.push(c),
            (_, '\\') if !cfg!(windows) => word.push(chars.next()?.1),
            (_, '\\')
                if chars
                    .peek()
                    .is_some_and(|(_, next)| "\"' \t\n".contains(*next)) =>
            {
                return None;
            }
            (None, '$') if chars.peek().is_some_and(|(_, next)| *next == '\'') => return None,
            (None, '"' | '\'') => quote = Some(c),
            (None, ' ' | '\t' | '\n') => return Some((word, &text[at..])),
            _ => word.push(c),
        }
    }
    (quote.is_none() && !text.is_empty()).then_some((word, ""))
}
