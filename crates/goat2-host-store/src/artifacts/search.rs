//! Content search over the latest versions (`artifact_fts`, prefix words, SQLite's `unicode61`).

/// Most words one search uses.
const MAX_WORDS: usize = 16;

/// The artifacts whose latest version holds every word of a [match_expression].
pub(super) const MATCHES: &str = "artifact_id IN (SELECT d.artifact_id FROM artifact_fts JOIN artifact_search_docs d ON d.doc_id = artifact_fts.rowid WHERE artifact_fts MATCH ?)";

/// The FTS5 expression for `words` (already in the form of `title_key`): each one quoted, matched
/// as a prefix, all required. `None` when nothing in them can be searched, such as punctuation.
pub(super) fn match_expression(words: &[String]) -> Option<String> {
    let mut parts: Vec<String> = words
        .iter()
        .flat_map(|word| word.split(|c: char| !c.is_alphanumeric()))
        .filter(|part| !part.is_empty())
        .map(|part| format!("\"{part}\"*"))
        .collect();
    parts.sort_unstable();
    parts.dedup();
    parts.truncate(MAX_WORDS);
    (!parts.is_empty()).then(|| parts.join(" AND "))
}
