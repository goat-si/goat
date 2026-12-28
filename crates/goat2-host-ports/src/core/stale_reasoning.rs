//! Leaves out of a thread's history the reasoning a provider wrote into its reply text.
//!
//! Reasoning belongs to the turn that thought it. Items that hold only reasoning never enter a handoff or a
//! checkpoint, but some providers send it inside the reply: as a list of content parts, or between tags.
//! Only replies and plans go through here. What the person wrote stays as it is.

use serde_json::Value;

const TAGS: &[&str] = &[
    "thinking",
    "think",
    "reasoning",
    "redacted_thinking",
    "redacted-thinking",
    "redacted_reasoning",
    "redacted-reasoning",
];

fn is_reasoning(kind: &str) -> bool {
    kind != "think" && TAGS.contains(&kind)
}

/// `text` without the reasoning of its turn. A reply without any is returned as it was.
pub(super) fn without_reasoning(text: &str) -> String {
    match without_reasoning_parts(text) {
        Some(rest) => rest,
        None => without_reasoning_blocks(text),
    }
}

/// The text of a serialized list of content parts, when some of them are reasoning.
fn without_reasoning_parts(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if !trimmed.starts_with(['[', '{']) {
        return None;
    }
    let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
        // A list that was cut off cannot be read. One that begins with reasoning is left out whole.
        let start: String = trimmed
            .chars()
            .filter(|c| !c.is_whitespace())
            .take(64)
            .collect();
        let kind = start.strip_prefix("[{\"type\":\"")?.split('"').next()?;
        return is_reasoning(kind).then(String::new);
    };
    let parts = match &value {
        Value::Array(parts) => parts,
        Value::Object(message) => message.get("content")?.as_array()?,
        _ => return None,
    };
    let kinds: Vec<&str> = parts
        .iter()
        .map(|part| part.get("type")?.as_str())
        .collect::<Option<_>>()?;
    if !kinds.iter().any(|kind| is_reasoning(kind)) {
        return None;
    }
    let kept: Vec<String> = parts
        .iter()
        .zip(kinds)
        .filter(|(_, kind)| !is_reasoning(kind))
        .map(|(part, _)| match part.get("text").and_then(Value::as_str) {
            Some(text) => text.to_owned(),
            None => part.to_string(),
        })
        .collect();
    Some(kept.join("\n\n"))
}

/// The tag a line begins with, and what follows it.
fn opening(line: &str) -> Option<(&'static str, &str)> {
    let rest = line.trim_start().strip_prefix('<')?;
    TAGS.iter().find_map(|tag| {
        let after = rest.strip_prefix(tag)?;
        let end = after.find('>')?;
        // Attributes may follow the name. Another name that only begins like it may not.
        (end == 0 || after.starts_with(char::is_whitespace)).then(|| (*tag, &after[end + 1..]))
    })
}

/// Cuts blocks whose opening tag begins a line outside a code fence: a tag inside a sentence or an example is
/// something the reply talks about. A block that never ends is cut only at the start of the reply, where an
/// interrupted turn leaves it.
fn without_reasoning_blocks(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut fence: Option<&str> = None;
    let mut rest = text;
    let mut cut = false;
    while !rest.is_empty() {
        let line_end = rest.find('\n').map_or(rest.len(), |at| at + 1);
        let line = &rest[..line_end];
        let marker = line.trim_start();
        let mark = ["```", "~~~"]
            .into_iter()
            .find(|mark| marker.starts_with(mark));
        match (fence, mark) {
            (Some(open), Some(mark)) if open == mark => fence = None,
            (None, Some(mark)) => fence = Some(mark),
            _ => {}
        }
        if fence.is_none()
            && let Some((tag, inside)) = opening(line)
        {
            let start = line.len() - inside.len();
            let close = format!("</{tag}>");
            if let Some(at) = rest[start..].find(&close) {
                rest = &rest[start + at + close.len()..];
                cut = true;
                continue;
            }
            if kept.trim().is_empty() {
                return String::new();
            }
        }
        kept.push_str(line);
        rest = &rest[line_end..];
    }
    if cut { kept.trim().to_owned() } else { kept }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasoning_blocks_and_parts_are_cut() {
        for (reply, rest) in [
            ("<thinking>a</thinking>Done.", "Done."),
            ("<think id=\"1\">\na\n</think>\n\nDone.", "Done."),
            (
                "One.\n<redacted_thinking>x</redacted_thinking>\nTwo.",
                "One.\n\nTwo.",
            ),
            ("<reasoning>\nnever finished", ""),
            (
                r#"{"role":"assistant","content":[{"type":"redacted-reasoning","data":"x"},{"type":"text","text":"Done."}]}"#,
                "Done.",
            ),
            (r#"[ {"type": "thinking", "thinking": "cut o"#, ""),
        ] {
            assert_eq!(without_reasoning(reply), rest, "{reply}");
        }
    }

    #[test]
    fn a_reply_about_reasoning_stays() {
        for reply in [
            "Use `<thinking>` to open it and `</thinking>` to close it.",
            "Example:\n```xml\n<thinking>\nplan\n</thinking>\n```\n",
            "<thinker>x</thinker>",
            "Intro.\n<thinking>\nleft open",
            r#"[{"type":"text","text":"hi"}]"#,
            r#"{"type":"thinking"}"#,
            "  indented\n",
        ] {
            assert_eq!(without_reasoning(reply), reply);
        }
    }
}
