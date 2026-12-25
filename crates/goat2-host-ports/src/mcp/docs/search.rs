//! `docs.search` over the bundled guides and the caller's workspace docs.

use super::*;

/// Executes `docs.search` with an explicit optional workspace root and host data directory.
pub fn search_docs(
    args: DocsSearchArgs,
    workspace_root: Option<&Path>,
    data_dir: Option<&Path>,
) -> SurfaceResult {
    search_docs_for(args, workspace_root, data_dir, None)
}

/// [search_docs] for a caller that can run behind the Vault fence.
pub fn search_docs_for(
    args: DocsSearchArgs,
    workspace_root: Option<&Path>,
    data_dir: Option<&Path>,
    fenced: Option<&FencedCaller>,
) -> SurfaceResult {
    let query_trimmed = args.query.trim();
    if query_trimmed.is_empty() {
        return invalid_params("query must not be empty.");
    }
    if query_trimmed.encode_utf16().count() > MAX_QUERY_UTF16 {
        return invalid_params(format!(
            "query must be at most {MAX_QUERY_UTF16} UTF-16 code units."
        ));
    }
    if query_trimmed
        .chars()
        .any(|c| c.is_control() && c != ' ' && c != '\t')
    {
        return invalid_params("query must not contain control characters.");
    }

    let limit = args.limit.unwrap_or(DEFAULT_SEARCH_LIMIT);
    if !(1..=MAX_SEARCH_LIMIT).contains(&limit) {
        return invalid_params(format!("limit must be between 1 and {MAX_SEARCH_LIMIT}."));
    }

    let offset = match args.cursor.as_deref() {
        Some(raw) => match parse_offset_cursor(raw) {
            Ok(v) => v,
            Err(msg) => return invalid_params(msg),
        },
        None => 0,
    };

    let scope = args.scope.unwrap_or_default();
    let query_lower = query_trimmed.to_ascii_lowercase();
    let tokens = tokenize_query(query_trimmed);
    if tokens.is_empty() {
        return invalid_params("query must contain searchable text.");
    }

    let mut matches: Vec<SearchCandidate> = Vec::new();

    if matches!(scope, DocsScope::All | DocsScope::Bundled) {
        for doc in BUNDLED_DOCS {
            if let Some(candidate) = score_document(
                doc.path,
                doc.title,
                "bundled",
                doc.content,
                &query_lower,
                &tokens,
            ) {
                matches.push(candidate);
            }
        }
    }

    if matches!(scope, DocsScope::All | DocsScope::Workspace)
        && let Some(ws) = workspace_root
    {
        match docs_folder(ws, data_dir, fenced) {
            Ok(Some(docs)) => {
                collect_workspace_doc_matches(&docs, &query_lower, &tokens, &mut matches);
            }
            Ok(None) => {}
            Err(rule) => return fence_refusal(rule),
        }
    }

    matches.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| match (a.source, b.source) {
                ("bundled", "workspace") => Ordering::Less,
                ("workspace", "bundled") => Ordering::Greater,
                _ => Ordering::Equal,
            })
            .then_with(|| a.path.cmp(&b.path))
    });

    let total = matches.len();
    let page_matches: Vec<SearchCandidate> = matches
        .into_iter()
        .skip(offset)
        .take(limit as usize)
        .collect();
    let next_offset = offset.saturating_add(page_matches.len());
    let truncated = next_offset < total;
    let next_cursor: Option<String> = truncated.then(|| format_offset_cursor(next_offset));

    let items: Vec<Value> = page_matches
        .into_iter()
        .map(|m| {
            json!({
                "path": m.path,
                "title": m.title,
                "source": m.source,
                "snippet": m.snippet,
                "line": m.line,
            })
        })
        .collect();

    SurfaceResult::ok(json!({
        "query": query_trimmed,
        "scope": scope.as_str(),
        "matches": items,
        "total": total,
        "truncated": truncated,
        "nextCursor": next_cursor,
    }))
}
