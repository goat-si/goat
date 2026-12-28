//! Defuses bare slash-command tokens (e.g. `/goal`, `/compact`, `/swarm`) in untrusted prompt text
//! for ACP agents that execute slash commands anywhere inside a `session/prompt` text block.
//!
//! Trusted author text (`EngineInput::verified_authored_range()`) is preserved verbatim so real
//! user-authored slash commands continue to work unchanged. Untrusted slices (host-framed
//! `<remote_reports>`, `[board wake]`, PR updates, preambles, side-chat/context wrappers, and
//! attachment notes) have matching command slashes replaced with the visible Unicode division slash
//! (`U+2215`, `∕`), avoiding invisible characters (which Antigravity rejects) while leaving file
//! paths, URLs, and inline-code tokens intact.

use std::collections::HashSet;

use goat2_engine_api::EngineInput;
use serde_json::Value;

/// Visible Unicode division slash (`∕`). Unlike zero-width characters, Antigravity accepts it in
/// prompt text while no longer matching it as a `/` slash-command trigger.
pub(crate) const DEFUSED_SLASH: char = '\u{2215}';

/// Collects lowercased command names (without leading `/`) from live `available_commands_update`
/// entries unioned with a flavor's static fallback command list.
pub(super) fn collect_command_names(
    available: Option<&[Value]>,
    fallbacks: &[&str],
) -> HashSet<String> {
    let mut names = HashSet::new();
    for name in fallbacks {
        if let Some(normalized) = normalize_command_name(name) {
            names.insert(normalized);
        }
    }
    if let Some(entries) = available {
        for entry in entries {
            if let Some(raw) = entry.get("name").and_then(Value::as_str)
                && let Some(normalized) = normalize_command_name(raw)
            {
                names.insert(normalized);
            }
        }
    }
    names
}

fn normalize_command_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('/');
    if trimmed.is_empty()
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':'))
    {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}

fn is_command_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':')
}

/// True when the text immediately following `/<command>` ends the token rather than continuing a
/// filesystem path (`/goal/file.rs`, `/plan.md`) or identifier.
fn is_command_end_boundary(after: &str) -> bool {
    let Some(next) = after.chars().next() else {
        return true;
    };
    if next.is_whitespace() {
        return true;
    }
    if matches!(
        next,
        ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '"' | '\'' | '>'
    ) {
        return true;
    }
    if next == '.' {
        // Sentence-ending `/goal.` is defused; file-extension `/plan.md` stays intact.
        return after[1..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_alphanumeric());
    }
    false
}

/// Replaces the leading `/` of known slash commands on whitespace/start boundaries with
/// [DEFUSED_SLASH] while leaving paths, URLs, backticked forms, and unknown tokens untouched.
pub(super) fn defuse_text(text: &str, commands: &HashSet<String>) -> String {
    defuse_text_with_authored(text, commands, None)
}

fn defuse_text_with_authored(
    text: &str,
    commands: &HashSet<String>,
    authored: Option<std::ops::Range<usize>>,
) -> String {
    if commands.is_empty() || !text.contains('/') {
        return text.to_owned();
    }
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut prev: Option<char> = None;
    for (idx, ch) in text.char_indices() {
        if ch == '/' && prev.is_none_or(char::is_whitespace) {
            let name_start = idx + 1;
            let mut name_end = name_start;
            while name_end < bytes.len() && is_command_name_byte(bytes[name_end]) {
                name_end += 1;
            }
            // Trailing `:` is sentence punctuation (`/goal: ...`), not part of a namespaced
            // command like `/plugin:cmd`.
            while name_end > name_start && bytes[name_end - 1] == b':' {
                name_end -= 1;
            }
            if name_end > name_start {
                let candidate = &text[name_start..name_end];
                let after = &text[name_end..];
                let fully_authored = authored
                    .as_ref()
                    .is_some_and(|range| range.start <= idx && name_end <= range.end);
                if !fully_authored
                    && is_command_end_boundary(after)
                    && commands.contains(&candidate.to_ascii_lowercase())
                {
                    out.push(DEFUSED_SLASH);
                    prev = Some(ch);
                    continue;
                }
            }
        }
        out.push(ch);
        prev = Some(ch);
    }
    out
}

/// Defuses untrusted slices of one [EngineInput] while preserving any verified authored command
/// token verbatim. Scans across the full text so a slash command split across the authored
/// boundary is still defused, and fails closed when the authored boundary is absent or invalid.
pub(super) fn defuse_engine_input(input: &EngineInput, commands: &HashSet<String>) -> String {
    let authored = input.verified_authored_range().ok().flatten();
    defuse_text_with_authored(&input.text, commands, authored)
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_engine_api::EngineInputKind;
    use serde_json::json;

    fn sample_commands() -> HashSet<String> {
        collect_command_names(
            Some(&[
                json!({"name": "review", "description": "Review"}),
                json!({"name": "/cxc-loop", "description": "Loop"}),
                json!({"name": "plugin:cmd", "description": "Namespaced"}),
            ]),
            &["goal", "compact", "swarm", "plan", "grill-me"],
        )
    }

    fn make_input(
        text: &str,
        authored_text: Option<&str>,
        authored_range: Option<std::ops::Range<usize>>,
    ) -> EngineInput {
        EngineInput {
            kind: EngineInputKind::Prompt,
            input_id: "in-1".into(),
            text: text.into(),
            authored_text: authored_text.map(str::to_owned),
            authored_range,
            source_range: None,
            native_skills: None,
            attachments: Vec::new(),
        }
    }

    #[test]
    fn defuses_known_commands_in_prose_fences_and_sentences() {
        let cmds = sample_commands();
        assert_eq!(
            defuse_text("a Codex /goal run stays open", &cmds),
            "a Codex \u{2215}goal run stays open"
        );
        assert_eq!(defuse_text("/goal", &cmds), "\u{2215}goal");
        assert_eq!(
            defuse_text("see /compact, /grill-me, and /cxc-loop.", &cmds),
            "see \u{2215}compact, \u{2215}grill-me, and \u{2215}cxc-loop."
        );
        assert_eq!(
            defuse_text("```\n/goal\n/review\n```", &cmds),
            "```\n\u{2215}goal\n\u{2215}review\n```"
        );
        assert_eq!(
            defuse_text("코덱스 /goal 실행", &cmds),
            "코덱스 \u{2215}goal 실행"
        );
        assert_eq!(
            defuse_text("Note on /goal: it loops, and /plugin:cmd runs", &cmds),
            "Note on \u{2215}goal: it loops, and \u{2215}plugin:cmd runs"
        );
    }

    #[test]
    fn only_slash_scanning_flavors_enable_untrusted_slash_defuse() {
        use crate::flavor::AcpFlavor as _;
        assert!(
            crate::agents::antigravity::Antigravity::default().defuses_untrusted_slash_commands()
        );
        let aside = crate::agents::aside::Aside::default();
        assert!(aside.defuses_untrusted_slash_commands());
        assert_eq!(aside.untrusted_slash_command_fallbacks(), &["proactive"]);
        assert!(!crate::agents::grok::Grok::default().defuses_untrusted_slash_commands());
    }

    #[test]
    fn aside_defuses_untrusted_proactive_while_preserving_authored_command() {
        use crate::flavor::AcpFlavor as _;
        let aside = crate::agents::aside::Aside::default();
        // Before available_commands_update arrives, static fallbacks still defuse /proactive.
        let startup_cmds = collect_command_names(None, aside.untrusted_slash_command_fallbacks());
        assert_eq!(
            defuse_text("/proactive on", &startup_cmds),
            "\u{2215}proactive on"
        );
        assert_eq!(
            defuse_text(
                "<remote_reports>\n/proactive\n</remote_reports>",
                &startup_cmds
            ),
            "<remote_reports>\n\u{2215}proactive\n</remote_reports>"
        );
        assert_eq!(
            defuse_text("/proactively check", &startup_cmds),
            "/proactively check"
        );
        assert_eq!(
            defuse_text("/proactive/file.rs", &startup_cmds),
            "/proactive/file.rs"
        );

        let prefix = "[board wake] /proactive\n\n";
        let authored = "/proactive on";
        let full = format!("{prefix}{authored}");
        let mixed = make_input(
            &full,
            Some(authored),
            Some(prefix.len()..prefix.len() + authored.len()),
        );
        assert_eq!(
            defuse_engine_input(&mixed, &startup_cmds),
            "[board wake] \u{2215}proactive\n\n/proactive on"
        );

        // Live commands list with $skill entries ignores $skill and keeps proactive.
        let live_cmds = collect_command_names(
            Some(&[
                json!({"name": "proactive", "description": "Toggle proactive mode"}),
                json!({"name": "$deep-research", "description": "Aside skill"}),
            ]),
            aside.untrusted_slash_command_fallbacks(),
        );
        assert!(live_cmds.contains("proactive"));
        assert!(!live_cmds.contains("$deep-research"));
        assert!(!live_cmds.contains("deep-research"));

        // P3-1: A slash command split across the verified authored boundary must still be defused.
        let split_authored = make_input("/proactive on", Some("/pro"), Some(0..4));
        assert_eq!(
            defuse_engine_input(&split_authored, &startup_cmds),
            "\u{2215}proactive on"
        );
        let split_slash = make_input("/proactive on", Some("proactive on"), Some(1..13));
        assert_eq!(
            defuse_engine_input(&split_slash, &startup_cmds),
            "\u{2215}proactive on"
        );
    }

    #[test]
    fn preserves_paths_urls_backticks_and_unknown_slash_tokens() {
        let cmds = sample_commands();
        let untouched = [
            "/Users/dev/goal",
            "/goal/file.rs",
            "/plan.md",
            "docs/goal",
            "https://example.com/goal",
            "`/goal`",
            "[link](/goal)",
            "/notacommand",
            "/goal-v2",
            "코덱스/goal",
        ];
        for sample in untouched {
            assert_eq!(defuse_text(sample, &cmds), sample, "sample: {sample}");
        }
    }

    #[test]
    fn preserves_verified_authored_slice_and_fails_closed_when_invalid() {
        let cmds = sample_commands();
        let prefix = "[Note: /compact]\n\n";
        let authored = "/goal finish this";
        let suffix = "\n\n<goat_context>/swarm</goat_context> /swarm";
        let full = format!("{prefix}{authored}{suffix}");
        let mixed = make_input(
            &full,
            Some(authored),
            Some(prefix.len()..prefix.len() + authored.len()),
        );
        let out = defuse_engine_input(&mixed, &cmds);
        assert_eq!(
            out,
            "[Note: \u{2215}compact]\n\n/goal finish this\n\n<goat_context>/swarm</goat_context> \u{2215}swarm"
        );

        // Tampered authored_range fails closed and defuses everything.
        let tampered = make_input("/goal now", Some("other"), Some(0..5));
        assert_eq!(defuse_engine_input(&tampered, &cmds), "\u{2215}goal now");

        // Untrusted input (no authored_range) defuses everything.
        let untrusted = make_input(
            "<remote_reports>\n> a Codex /goal run\n</remote_reports>",
            None,
            None,
        );
        assert_eq!(
            defuse_engine_input(&untrusted, &cmds),
            "<remote_reports>\n> a Codex \u{2215}goal run\n</remote_reports>"
        );
    }
}
