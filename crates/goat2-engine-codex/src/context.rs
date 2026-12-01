//! GOAT's instructions to Codex as `turn/start.additionalContext` (GOAT v1
//! `apps/server/src/provider/CodexDeveloperInstructions.ts` and `CodexTurnStartParams.ts:142-181`
//! @ 916b5ccc1b2). v1 never used `developerInstructions`: model-catalog mode text overrides it
//! (CodexDeveloperInstructions.ts:61), so GOAT's text goes with every turn as `application`
//! context entries instead.

use serde_json::{Map, Value, json};

/// Codex silently truncates an additionalContext value over 1,000 tokens, counted as UTF-8 bytes / 4
/// (v1 `CODEX_ADDITIONAL_CONTEXT_VALUE_MAX_BYTES`).
pub const VALUE_MAX_BYTES: usize = 4_000;

/// The entries for GOAT's instruction text: split into values of at most [VALUE_MAX_BYTES] at its
/// authored boundaries (a `## ` section, then a paragraph, then a line, then a character), in
/// order, keyed `goat_instructions_01`, `_02`, ... (number keys, because Codex emits entries in
/// key order, as v1's `goat_code_orchestration_01..`). None when there is no text.
pub fn additional_context(text: &str) -> Option<Map<String, Value>> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let chunks = split(text);
    let width = chunks.len().to_string().len().max(2);
    Some(
        chunks
            .into_iter()
            .enumerate()
            .map(|(i, value)| {
                (
                    format!("goat_instructions_{:0width$}", i + 1),
                    json!({ "kind": "application", "value": value }),
                )
            })
            .collect(),
    )
}

/// Pieces of `text` of at most [VALUE_MAX_BYTES] each, joined back they read as the text.
fn split(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for piece in pieces(text, "\n\n## ", 3) {
        pack(piece.trim(), &mut out);
    }
    out
}

/// `text` cut before each occurrence of `separator`, keeping the separator's last `keep` bytes
/// with the piece that follows (a heading keeps its `## `).
fn pieces<'a>(text: &'a str, separator: &str, keep: usize) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut start = 0;
    let cut = separator.len() - keep;
    while let Some(at) = text[start..].find(separator) {
        let end = start + at;
        if end > start {
            out.push(&text[start..end]);
        }
        start = end + cut;
    }
    out.push(&text[start..]);
    out
}

/// Add `piece` to `out` as its own value (one section per entry, as v1), splitting a piece too
/// large for one value at paragraphs, lines, then characters, packing the parts up to the cap.
fn pack(piece: &str, out: &mut Vec<String>) {
    if piece.is_empty() {
        return;
    }
    if piece.len() > VALUE_MAX_BYTES {
        for (separator, keep) in [("\n\n", 0), ("\n", 0)] {
            let parts = pieces(piece, separator, keep);
            if parts.len() > 1 {
                let mut buffer = String::new();
                for part in parts {
                    let joined = if buffer.is_empty() {
                        part.len()
                    } else {
                        buffer.len() + separator.len() + part.len()
                    };
                    if joined > VALUE_MAX_BYTES && !buffer.is_empty() {
                        pack(&std::mem::take(&mut buffer), out);
                    }
                    if !buffer.is_empty() {
                        buffer.push_str(separator);
                    }
                    buffer.push_str(part);
                }
                pack(&buffer, out);
                return;
            }
        }
        // One line longer than a value: cut at character boundaries.
        let mut rest = piece;
        while rest.len() > VALUE_MAX_BYTES {
            let mut end = VALUE_MAX_BYTES;
            while !rest.is_char_boundary(end) {
                end -= 1;
            }
            out.push(rest[..end].to_owned());
            rest = &rest[end..];
        }
        if !rest.is_empty() {
            out.push(rest.to_owned());
        }
        return;
    }
    // A new value for each section: v1 keeps one section per entry.
    out.push(piece.to_owned());
}
