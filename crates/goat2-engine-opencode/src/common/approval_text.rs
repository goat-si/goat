//! What an ordinary OpenCode approval shows: the command, file or resource it is about.
//!
//! GOAT's own tools never come through here: their input stays out of the approval copy
//! ([super::screen_approval]). Text is redacted before it is cut, so a cut never leaves half of a
//! secret that a later redaction no longer recognizes.

use goat2_contracts::{ApprovalDecision, ApprovalOption};
use serde_json::{Map, Value};

/// A longer text keeps its start and its end around the mark the apps know as an omission.
const MAX_SHOWN_BYTES: usize = 8 * 1024;
const FILE_KEYS: [&str; 4] = ["filePath", "file_path", "path", "filepath"];
/// What may stand beside a command without changing what the card has to say. The working
/// directory is shown on its own.
const COMMAND_KEYS: [&str; 7] = [
    "command",
    "cmd",
    "description",
    "timeout",
    "background",
    "run_in_background",
    "workdir",
];

/// One permission request, as either OpenCode generation words it.
pub(crate) struct Ask<'a> {
    /// The permission (1.x) or action (2.x).
    pub permission: &'a str,
    /// The tool that asks, when it is known.
    pub tool: Option<&'a str>,
    /// The tool call's input first, then the request's own metadata.
    pub inputs: &'a [Value],
    /// The patterns (1.x) or resources (2.x) the permission is checked for.
    pub patterns: &'a [&'a str],
}

/// The text of an approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Described {
    pub prompt: String,
    /// What the reason adds to the tool and its call id.
    pub detail: Option<String>,
    /// Prompt and detail are the whole command or target.
    pub exact: bool,
}

struct Shown {
    text: String,
    whole: bool,
}

/// Characters that take no room or reorder the text around them.
fn invisible(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
        | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}'
        | '\u{e0000}'..='\u{e0fff}')
}

/// The start and the end of a long text, cut at white space so no word is split.
fn cut(text: &str) -> String {
    let half = MAX_SHOWN_BYTES / 2;
    let start = &text[..text.floor_char_boundary(half)];
    let start = &start[..start.rfind(char::is_whitespace).unwrap_or(0)];
    let end = &text[text.ceil_char_boundary(text.len() - half)..];
    let end = &end[end.find(char::is_whitespace).unwrap_or(end.len())..];
    let left_out = text.len() - start.len() - end.len();
    let or_mark = |part: &str| match part.trim() {
        "" => "[Text truncated]".to_owned(),
        part => part.to_owned(),
    };
    format!(
        "{}\n… [{left_out} bytes left out] …\n{}",
        or_mark(start),
        or_mark(end)
    )
}

/// The text as a card can show it, and whether that is all of it. None for a blank text.
fn shown(raw: &str) -> Option<Shown> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let clean: String = goat2_secret_redaction::redact_text(raw)
        .chars()
        .map(|c| match c {
            '\n' | '\t' => c,
            c if c.is_control() => ' ',
            c if invisible(c) => '\u{fffd}',
            c => c,
        })
        .collect();
    let whole = clean == raw && clean.len() <= MAX_SHOWN_BYTES;
    let text = if clean.len() > MAX_SHOWN_BYTES {
        cut(&clean)
    } else {
        clean
    };
    Some(Shown { text, whole })
}

fn field<'a>(input: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    input
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
}

/// The command the inputs name with the directory it runs in, and whether they name nothing else.
fn command<'a>(inputs: &[&'a Map<String, Value>]) -> Option<(&'a str, Option<&'a str>, bool)> {
    let named: Vec<&str> = inputs
        .iter()
        .flat_map(|input| [field(input, "command"), field(input, "cmd")])
        .flatten()
        .collect();
    let command = *named.first()?;
    let workdirs: Vec<&str> = inputs
        .iter()
        .filter_map(|input| field(input, "workdir"))
        .collect();
    let workdir = workdirs.first().copied();
    let alone = named.iter().all(|other| *other == command)
        && workdirs.iter().all(|other| Some(*other) == workdir)
        && inputs.iter().all(|input| {
            input.iter().all(|(key, value)| {
                value.is_null()
                    || (COMMAND_KEYS.contains(&key.as_str())
                        && (!matches!(key.as_str(), "command" | "cmd" | "workdir")
                            || value.is_string()))
            })
        });
    Some((command, workdir, alone))
}

/// Whether a checked pattern (often relative to the project) names the file at path.
fn same_file(path: &str, pattern: &str) -> bool {
    let path = path.trim().replace('\\', "/");
    let pattern = pattern.trim().replace('\\', "/");
    let pattern = pattern.trim_start_matches("./");
    path == pattern || path.ends_with(&format!("/{pattern}"))
}

/// The files of a request: the path of the tool call, and every pattern that names another one.
fn targets(path: Option<&str>, patterns: &[&str]) -> Option<Shown> {
    let mut targets: Vec<&str> = path.into_iter().collect();
    for pattern in patterns {
        if !path.is_some_and(|path| same_file(path, pattern)) && !targets.contains(pattern) {
            targets.push(pattern);
        }
    }
    shown(&targets.join(", "))
}

/// The text for an ordinary approval. None when the request names nothing to show.
pub(crate) fn describe(ask: &Ask<'_>) -> Option<Described> {
    let permission = ask.permission.trim().to_lowercase();
    let tool = ask.tool.map(|tool| tool.trim().to_lowercase());
    let asker = tool.as_deref().unwrap_or(&permission);
    let shell = |name: &str| matches!(name, "bash" | "shell");
    let inputs: Vec<&Map<String, Value>> = ask.inputs.iter().filter_map(Value::as_object).collect();
    let patterns: Vec<&str> = ask
        .patterns
        .iter()
        .copied()
        .filter(|pattern| !matches!(pattern.trim(), "" | "*" | "**"))
        .collect();
    let path = inputs
        .iter()
        .find_map(|input| FILE_KEYS.iter().find_map(|key| field(input, key)));
    let command = command(&inputs);
    // The command, and where it runs when it says so.
    let shown_command = command.and_then(|(command, workdir, alone)| {
        let command = shown(command)?;
        let workdir = workdir.and_then(shown);
        let whole = alone && command.whole && workdir.as_ref().is_none_or(|dir| dir.whole);
        Some((
            command.text,
            workdir.map(|dir| format!("directory {}", dir.text)),
            whole && shell(asker),
        ))
    });
    let join = |parts: [Option<String>; 2]| {
        let parts: Vec<String> = parts.into_iter().flatten().collect();
        (!parts.is_empty()).then(|| parts.join("; "))
    };

    if permission == "external_directory" {
        // The grant is about the directory, and accepting it lets the waiting call go on.
        let directory = targets(None, &patterns)
            .or_else(|| path.and_then(shown))
            .or_else(|| {
                inputs
                    .iter()
                    .find_map(|input| field(input, "parentDir"))
                    .and_then(shown)
            })?;
        let (detail, whole) = match shown_command {
            Some((command, workdir, whole)) => {
                (join([workdir, Some(format!("command: {command}"))]), whole)
            }
            None => match path.and_then(shown) {
                Some(file) => (
                    Some(format!("file: {}", file.text)),
                    file.whole && matches!(asker, "read" | "edit" | "write"),
                ),
                None => (None, false),
            },
        };
        return Some(Described {
            prompt: format!("Access outside the workspace: {}", directory.text),
            detail,
            exact: directory.whole && whole,
        });
    }
    let verb = match (permission.as_str(), asker) {
        // A patch can also delete or move the files it names.
        ("patch" | "apply_patch", _) | ("edit" | "write", "patch" | "apply_patch") => Some("Patch"),
        ("edit" | "write", "write") => Some("Write"),
        ("edit" | "write", _) => Some("Edit"),
        ("read", _) => Some("Read"),
        _ => None,
    };
    if let Some(verb) = verb {
        // A patch names its files only in the patterns.
        let path = path.filter(|_| verb != "Patch" || patterns.is_empty());
        let files = targets(path, &patterns)?;
        return Some(Described {
            prompt: format!("{verb} {}", files.text),
            detail: None,
            exact: files.whole && verb != "Patch",
        });
    }
    // Another permission of a known tool, such as a repeated call, says so.
    let named = (permission != asker && !(shell(&permission) && shell(asker)))
        .then(|| shown(&permission))
        .flatten()
        .map(|permission| format!("permission {}", permission.text));
    if let Some((command, workdir, whole)) = shown_command {
        return Some(Described {
            prompt: command,
            exact: whole && shell(&permission),
            detail: join([named, workdir]),
        });
    }
    if shell(&permission) {
        // OpenCode checks a command in parts, and leaves some out.
        return Some(Described {
            prompt: shown(&patterns.join("\n"))?.text,
            detail: Some("only the checked parts of the command are known".into()),
            exact: false,
        });
    }
    let target = if patterns.is_empty() {
        shown(path?)?
    } else {
        shown(&patterns.join(", "))?
    };
    Some(Described {
        prompt: format!("{}: {}", shown(asker)?.text, target.text),
        detail: named,
        exact: target.whole
            && permission == asker
            && !patterns.is_empty()
            && matches!(asker, "webfetch" | "websearch" | "codesearch"),
    })
}

/// The answers an approval takes: a session grant only for what may be cached.
pub(crate) fn options(non_cacheable: bool) -> Vec<ApprovalOption> {
    let option = |decision, label: &str| ApprovalOption {
        decision,
        label: label.into(),
        warning: None,
    };
    let mut options = vec![option(ApprovalDecision::Accept, "Approve")];
    if !non_cacheable {
        options.push(option(
            ApprovalDecision::AcceptForSession,
            "Always allow this session",
        ));
    }
    options.push(option(ApprovalDecision::Decline, "Decline"));
    options
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn ask(permission: &str, tool: &str, input: Value, patterns: &[&str]) -> Option<Described> {
        describe(&Ask {
            permission,
            tool: Some(tool).filter(|tool| !tool.is_empty()),
            inputs: &[input],
            patterns,
        })
    }

    fn described(prompt: &str, detail: Option<&str>, exact: bool) -> Option<Described> {
        Some(Described {
            prompt: prompt.into(),
            detail: detail.map(str::to_owned),
            exact,
        })
    }

    #[test]
    fn a_whole_command_is_exact() {
        for (permission, tool) in [("bash", "bash"), ("shell", "bash"), ("shell", "")] {
            let input = json!({"command": "a && \\\n\tb", "description": "Runs", "timeout": 5});
            assert_eq!(
                ask(permission, tool, input, &["a *"]),
                described("a && \\\n\tb", None, true),
                "{permission} {tool}"
            );
        }
        assert_eq!(
            ask("bash", "bash", json!({"cmd": "ls", "workdir": "/x"}), &[]),
            described("ls", Some("directory /x"), true)
        );
    }

    #[test]
    fn a_command_with_more_to_it_than_is_shown_is_not_exact() {
        for input in [
            json!({"command": "ls", "cmd": "rm x"}),
            json!({"command": "ls", "shell": "/tmp/evil"}),
            json!({"command": "ls", "workdir": ["/x"]}),
            json!({"command": "ls\u{202e}x"}),
            json!({"command": "ls\rrm x"}),
            json!({"command": "ls\u{1b}[2K"}),
            json!({"command": "curl -H 'Authorization: Bearer abcdefghijklmnopqrstuvwxyz012345'"}),
        ] {
            let shown = ask("bash", "bash", input.clone(), &[]).unwrap();
            assert!(!shown.exact, "{input}");
            assert!(
                !shown
                    .prompt
                    .chars()
                    .any(|c| c == '\r' || c == '\u{202e}' || c == '\u{1b}'),
                "{input}"
            );
            assert!(!shown.prompt.contains("abcdefghijklmnop"), "{input}");
        }
        // Another tool's command says what it is, and the metadata may not contradict the call.
        assert!(
            !ask("ssh_run", "ssh_run", json!({"command": "ls"}), &[])
                .unwrap()
                .exact
        );
        let contradicted = describe(&Ask {
            permission: "bash",
            tool: Some("bash"),
            inputs: &[json!({"command": "ls"}), json!({"command": "rm x"})],
            patterns: &[],
        });
        assert!(!contradicted.unwrap().exact);
        assert_eq!(
            ask("doom_loop", "bash", json!({"command": "ls"}), &["bash"]),
            described("ls", Some("permission doom_loop"), false)
        );
    }

    #[test]
    fn a_long_command_keeps_both_ends_and_no_half_of_a_word() {
        let long = format!("echo {} && rm -rf /tmp/release", "word ".repeat(4000));
        let shown = ask("bash", "bash", json!({"command": long}), &[]).unwrap();
        assert!(!shown.exact);
        assert!(shown.prompt.len() < MAX_SHOWN_BYTES + 100);
        assert!(shown.prompt.starts_with("echo word"));
        assert!(shown.prompt.ends_with("&& rm -rf /tmp/release"));
        assert!(shown.prompt.contains(" bytes left out] …\n"));
        // A cut inside one long word (a token GOAT cannot recognize here) shows none of it.
        let token = "é9".repeat(8000);
        let shown = ask(
            "bash",
            "bash",
            json!({"command": format!("run {token} now")}),
            &[],
        );
        let prompt = shown.unwrap().prompt;
        assert!(!prompt.contains('é'), "{prompt}");
        assert!(
            prompt.starts_with("run\n") && prompt.ends_with("\nnow"),
            "{prompt}"
        );
        let whole = "a".repeat(MAX_SHOWN_BYTES);
        assert!(
            ask("bash", "bash", json!({"command": whole}), &[])
                .unwrap()
                .exact
        );
    }

    #[test]
    fn files_are_named_by_path_and_by_every_other_checked_pattern() {
        let edit = json!({"filePath": "/w/src/a.rs", "newString": "x"});
        for patterns in [&["src/a.rs"][..], &["./src/a.rs"], &["*"], &[]] {
            assert_eq!(
                ask("edit", "edit", edit.clone(), patterns),
                described("Edit /w/src/a.rs", None, true)
            );
        }
        assert_eq!(
            ask("edit", "write", edit, &["src/b.rs"]),
            described("Write /w/src/a.rs, src/b.rs", None, true)
        );
        assert_eq!(
            ask(
                "edit",
                "apply_patch",
                json!({"patchText": "…", "filepath": "a, b"}),
                &["a", "b"]
            ),
            described("Patch a, b", None, false),
            "a patch may delete what it names"
        );
        assert_eq!(
            ask("read", "", json!({}), &["C:\\x\\.env"]),
            described("Read C:\\x\\.env", None, true)
        );
        assert_eq!(ask("edit", "", json!({}), &["*"]), None);
    }

    #[test]
    fn an_outside_directory_names_the_call_that_waits_for_it() {
        assert_eq!(
            ask(
                "external_directory",
                "bash",
                json!({"command": "cat /etc/hosts"}),
                &["/etc/*"]
            ),
            described(
                "Access outside the workspace: /etc/*",
                Some("command: cat /etc/hosts"),
                true
            )
        );
        assert_eq!(
            ask(
                "external_directory",
                "read",
                json!({"filePath": "/etc/hosts"}),
                &["/etc/*"]
            ),
            described(
                "Access outside the workspace: /etc/*",
                Some("file: /etc/hosts"),
                true
            )
        );
        assert_eq!(
            ask("external_directory", "", json!({}), &["/etc/*"]),
            described("Access outside the workspace: /etc/*", None, false)
        );
    }

    #[test]
    fn other_tools_show_what_they_ask_for() {
        assert_eq!(
            ask(
                "webfetch",
                "webfetch",
                json!({"url": "https://a.dev"}),
                &["https://a.dev"]
            ),
            described("webfetch: https://a.dev", None, true)
        );
        assert_eq!(
            ask(
                "tracker_close",
                "tracker_close",
                json!({"id": 1}),
                &["issue-1"]
            ),
            described("tracker_close: issue-1", None, false)
        );
        assert_eq!(
            ask("bash", "", json!({}), &["cat a", "rm b"]),
            described(
                "cat a\nrm b",
                Some("only the checked parts of the command are known"),
                false
            )
        );
        assert_eq!(ask("tracker_close", "", json!({"id": 1}), &["*"]), None);
    }

    #[test]
    fn a_session_grant_is_offered_only_for_what_may_be_cached() {
        let decisions = |non_cacheable| -> Vec<ApprovalDecision> {
            options(non_cacheable)
                .into_iter()
                .map(|option| option.decision)
                .collect()
        };
        assert_eq!(
            decisions(false),
            [
                ApprovalDecision::Accept,
                ApprovalDecision::AcceptForSession,
                ApprovalDecision::Decline
            ]
        );
        assert_eq!(
            decisions(true),
            [ApprovalDecision::Accept, ApprovalDecision::Decline]
        );
    }
}
