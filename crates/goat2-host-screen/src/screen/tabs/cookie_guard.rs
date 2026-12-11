//! The evaluate guard for `evaluate` and `waitForFunction`: an O(N) JS tokenizer + alias/dynamic
//! member analyzer that refuses expressions reading or modifying browser cookies, Web Storage,
//! IndexedDB, Cache Storage, `navigator.credentials`, or `performance.getEntries*` (including
//! object aliasing, template-literal and dynamic bracket obfuscation, reflection, and dynamic eval).

mod tokenizer;

use std::collections::HashSet;

use self::tokenizer::{EvalTok, tokenize_js_for_cookie_guard};

const GLOBAL_HOSTS: &[&str] = &["window", "self", "globalThis", "top", "parent", "frames"];
const BLOCKED_GLOBALS: &[&str] = &[
    "cookieStore",
    "localStorage",
    "sessionStorage",
    "indexedDB",
    "caches",
];
const BLOCKED_GLOBAL_PROPS: &[&str] = &[
    "cookieStore",
    "localStorage",
    "sessionStorage",
    "indexedDB",
    "caches",
];
const BLOCKED_PERF_METHODS: &[&str] = &["getEntries", "getEntriesByType", "getEntriesByName"];
const BLOCKED_REFLECT_PROPS: &[&str] = &[
    "cookie",
    "cookieStore",
    "localStorage",
    "sessionStorage",
    "indexedDB",
    "caches",
    "credentials",
    "getEntries",
    "getEntriesByType",
    "getEntriesByName",
];
const DOC_PROTOTYPE_TARGETS: &[&str] = &["document", "Document", "HTMLDocument"];
const SENSITIVE_PROTO_TARGETS: &[&str] = &[
    "document",
    "Document",
    "HTMLDocument",
    "Storage",
    "Navigator",
    "Performance",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HostKind {
    Doc,
    Global,
    Nav,
    Perf,
}

struct SensitiveAliases {
    doc: HashSet<String>,
    global: HashSet<String>,
    nav: HashSet<String>,
    perf: HashSet<String>,
    doc_props: HashSet<String>,
    global_props: HashSet<String>,
    nav_props: HashSet<String>,
    perf_props: HashSet<String>,
}

impl SensitiveAliases {
    fn new() -> Self {
        Self {
            doc: HashSet::from(["document".to_string()]),
            global: GLOBAL_HOSTS.iter().map(|s| (*s).to_string()).collect(),
            nav: HashSet::from(["navigator".to_string()]),
            perf: HashSet::from(["performance".to_string()]),
            doc_props: HashSet::from(["ownerDocument".to_string(), "contentDocument".to_string()]),
            global_props: HashSet::from([
                "contentWindow".to_string(),
                "defaultView".to_string(),
                "opener".to_string(),
            ]),
            nav_props: HashSet::new(),
            perf_props: HashSet::new(),
        }
    }

    fn insert(&mut self, kind: HostKind, name: &str, as_prop: bool) -> bool {
        let target = match (kind, as_prop) {
            (HostKind::Doc, false) => &mut self.doc,
            (HostKind::Global, false) => &mut self.global,
            (HostKind::Nav, false) => &mut self.nav,
            (HostKind::Perf, false) => &mut self.perf,
            (HostKind::Doc, true) => &mut self.doc_props,
            (HostKind::Global, true) => &mut self.global_props,
            (HostKind::Nav, true) => &mut self.nav_props,
            (HostKind::Perf, true) => &mut self.perf_props,
        };
        target.insert(name.to_string())
    }
}

fn is_dot(tok: Option<&EvalTok>) -> bool {
    matches!(tok, Some(EvalTok::Dot | EvalTok::OptDot))
}

fn skip_opt_dot(tokens: &[EvalTok], pos: usize) -> usize {
    if tokens.get(pos) == Some(&EvalTok::OptDot) {
        pos + 1
    } else {
        pos
    }
}

fn find_matching_delim_end(
    tokens: &[EvalTok],
    open_pos: usize,
    open: &EvalTok,
    close: &EvalTok,
) -> Option<usize> {
    if tokens.get(open_pos) != Some(open) {
        return None;
    }
    let mut depth = 0usize;
    for (idx, tok) in tokens.iter().enumerate().skip(open_pos) {
        if tok == open {
            depth += 1;
        } else if tok == close {
            depth -= 1;
            if depth == 0 {
                return Some(idx + 1);
            }
        }
    }
    None
}

fn find_matching_paren_end(tokens: &[EvalTok], open_paren: usize) -> Option<usize> {
    find_matching_delim_end(tokens, open_paren, &EvalTok::LParen, &EvalTok::RParen)
}

fn find_matching_bracket_end(tokens: &[EvalTok], open_bracket: usize) -> Option<usize> {
    find_matching_delim_end(tokens, open_bracket, &EvalTok::LBracket, &EvalTok::RBracket)
}

fn find_matching_brace_end(tokens: &[EvalTok], open_brace: usize) -> Option<usize> {
    find_matching_delim_end(tokens, open_brace, &EvalTok::LBrace, &EvalTok::RBrace)
}

fn split_top_level_args(tokens: &[EvalTok], open_paren: usize) -> Option<Vec<(usize, usize)>> {
    let close = find_matching_paren_end(tokens, open_paren)?;
    let mut args = Vec::new();
    let mut depth = 0usize;
    let mut seg_start = open_paren + 1;
    for (i, tok) in tokens
        .iter()
        .enumerate()
        .take(close.saturating_sub(1))
        .skip(open_paren + 1)
    {
        match tok {
            EvalTok::LParen | EvalTok::LBracket | EvalTok::LBrace => depth += 1,
            EvalTok::RParen | EvalTok::RBracket | EvalTok::RBrace => {
                depth = depth.saturating_sub(1);
            }
            EvalTok::Comma if depth == 0 => {
                args.push((seg_start, i));
                seg_start = i + 1;
            }
            _ => {}
        }
    }
    if seg_start < close.saturating_sub(1) {
        args.push((seg_start, close - 1));
    }
    Some(args)
}

fn match_simple_member_name(tokens: &[EvalTok], pos: usize) -> Option<(&str, usize)> {
    if is_dot(tokens.get(pos))
        && let Some(EvalTok::Ident(name)) = tokens.get(pos + 1)
    {
        return Some((name.as_str(), pos + 2));
    }
    let p = skip_opt_dot(tokens, pos);
    if tokens.get(p) == Some(&EvalTok::LBracket)
        && let Some(EvalTok::Str(name)) = tokens.get(p + 1)
        && tokens.get(p + 2) == Some(&EvalTok::RBracket)
    {
        return Some((name.as_str(), p + 3));
    }
    None
}

fn match_method_after(tokens: &[EvalTok], pos: usize, names: &[&str]) -> Option<usize> {
    let (name, next) = match_simple_member_name(tokens, pos)?;
    names.contains(&name).then_some(next)
}

fn slice_mentions_any_ident(
    tokens: &[EvalTok],
    start: usize,
    end: usize,
    targets: &[&str],
) -> bool {
    tokens
        .get(start..end)
        .unwrap_or(&[])
        .iter()
        .any(|tok| matches!(tok, EvalTok::Ident(id) if targets.contains(&id.as_str())))
}

fn slice_mentions_sensitive_target(
    tokens: &[EvalTok],
    start: usize,
    end: usize,
    aliases: &SensitiveAliases,
) -> bool {
    tokens.get(start..end).unwrap_or(&[]).iter().any(|tok| {
        matches!(tok, EvalTok::Ident(id) if
            SENSITIVE_PROTO_TARGETS.contains(&id.as_str())
            || aliases.doc.contains(id.as_str())
            || aliases.global.contains(id.as_str())
            || aliases.nav.contains(id.as_str())
            || aliases.perf.contains(id.as_str())
            || aliases.doc_props.contains(id.as_str())
            || aliases.global_props.contains(id.as_str())
            || aliases.nav_props.contains(id.as_str())
            || aliases.perf_props.contains(id.as_str()))
    })
}

fn slice_contains_any_str(tokens: &[EvalTok], start: usize, end: usize, targets: &[&str]) -> bool {
    tokens
        .get(start..end)
        .unwrap_or(&[])
        .iter()
        .any(|tok| matches!(tok, EvalTok::Str(s) if targets.contains(&s.as_str())))
}

fn is_safe_const_string_slice(
    tokens: &[EvalTok],
    start: usize,
    end: usize,
    blocked: &[&str],
) -> bool {
    end == start + 1
        && matches!(tokens.get(start), Some(EvalTok::Str(s)) if !blocked.contains(&s.as_str()))
}

fn classify_host_expr(
    tokens: &[EvalTok],
    start: usize,
    mut end: usize,
    aliases: &SensitiveAliases,
) -> Option<HostKind> {
    let mut pos = start;
    while pos < end && tokens.get(pos) == Some(&EvalTok::LParen) {
        if find_matching_paren_end(tokens, pos) == Some(end) {
            pos += 1;
            end -= 1;
            continue;
        }
        break;
    }
    if pos >= end {
        return None;
    }
    let mut depth = 0usize;
    let mut last_comma = None;
    for (i, tok) in tokens.iter().enumerate().take(end).skip(pos) {
        match tok {
            EvalTok::LParen | EvalTok::LBracket | EvalTok::LBrace => depth += 1,
            EvalTok::RParen | EvalTok::RBracket | EvalTok::RBrace => {
                depth = depth.saturating_sub(1);
            }
            EvalTok::Comma if depth == 0 => last_comma = Some(i),
            _ => {}
        }
    }
    if let Some(comma) = last_comma {
        return classify_host_expr(tokens, comma + 1, end, aliases);
    }

    let mut kind: Option<HostKind> = None;
    let mut cur = pos;
    if let Some(EvalTok::Ident(first)) = tokens.get(pos) {
        if aliases.doc.contains(first.as_str()) {
            kind = Some(HostKind::Doc);
            cur = pos + 1;
        } else if aliases.global.contains(first.as_str()) {
            kind = Some(HostKind::Global);
            cur = pos + 1;
        } else if aliases.nav.contains(first.as_str()) {
            kind = Some(HostKind::Nav);
            cur = pos + 1;
        } else if aliases.perf.contains(first.as_str()) {
            kind = Some(HostKind::Perf);
            cur = pos + 1;
        } else if first == "Document" || first == "HTMLDocument" {
            if let Some(("prototype", next)) = match_simple_member_name(tokens, pos + 1) {
                kind = Some(HostKind::Doc);
                cur = next;
            }
        } else if first == "Navigator" {
            if let Some(("prototype", next)) = match_simple_member_name(tokens, pos + 1) {
                kind = Some(HostKind::Nav);
                cur = next;
            }
        } else if first == "Performance" {
            if let Some(("prototype", next)) = match_simple_member_name(tokens, pos + 1) {
                kind = Some(HostKind::Perf);
                cur = next;
            }
        } else if (first == "Object" || first == "Reflect")
            && let Some(proto_paren) = match_method_after(tokens, pos + 1, &["getPrototypeOf"])
            && let Some(close) = find_matching_paren_end(tokens, proto_paren)
            && close <= end
        {
            if let Some(inner) = classify_host_expr(tokens, proto_paren + 1, close - 1, aliases) {
                kind = Some(inner);
                cur = close;
            } else if slice_mentions_any_ident(
                tokens,
                proto_paren + 1,
                close - 1,
                DOC_PROTOTYPE_TARGETS,
            ) {
                kind = Some(HostKind::Doc);
                cur = close;
            }
        }
    }

    if let Some(mut resolved) = kind {
        while cur < end {
            let (name, next) = match_simple_member_name(tokens, cur)?;
            if name == "__proto__" {
                cur = next;
            } else if resolved == HostKind::Global && name == "document" {
                resolved = HostKind::Doc;
                cur = next;
            } else if resolved == HostKind::Global && name == "navigator" {
                resolved = HostKind::Nav;
                cur = next;
            } else if resolved == HostKind::Global && name == "performance" {
                resolved = HostKind::Perf;
                cur = next;
            } else if resolved == HostKind::Global && GLOBAL_HOSTS.contains(&name) {
                cur = next;
            } else if aliases.doc_props.contains(name) {
                resolved = HostKind::Doc;
                cur = next;
            } else if aliases.global_props.contains(name) {
                resolved = HostKind::Global;
                cur = next;
            } else if aliases.nav_props.contains(name) {
                resolved = HostKind::Nav;
                cur = next;
            } else if aliases.perf_props.contains(name) {
                resolved = HostKind::Perf;
                cur = next;
            } else {
                return None;
            }
        }
        return Some(resolved);
    }

    if end >= pos + 2
        && is_dot(tokens.get(end - 2))
        && let Some(EvalTok::Ident(tail)) = tokens.get(end - 1)
    {
        if aliases.doc_props.contains(tail.as_str()) {
            return Some(HostKind::Doc);
        }
        if aliases.global_props.contains(tail.as_str()) {
            return Some(HostKind::Global);
        }
        if aliases.nav_props.contains(tail.as_str()) {
            return Some(HostKind::Nav);
        }
        if aliases.perf_props.contains(tail.as_str()) {
            return Some(HostKind::Perf);
        }
    }
    None
}

fn find_expr_end(tokens: &[EvalTok], start: usize) -> usize {
    let mut depth = 0usize;
    let mut i = start;
    while i < tokens.len() {
        match tokens[i] {
            EvalTok::LParen | EvalTok::LBracket | EvalTok::LBrace => depth += 1,
            EvalTok::RParen | EvalTok::RBracket | EvalTok::RBrace => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            EvalTok::Comma | EvalTok::Other | EvalTok::Colon | EvalTok::Eq | EvalTok::Arrow
                if depth == 0 =>
            {
                break;
            }
            _ => {}
        }
        i += 1;
    }
    i
}

fn collect_param_idents(tokens: &[EvalTok]) -> Vec<String> {
    let mut params = Vec::new();
    for i in 0..tokens.len() {
        match &tokens[i] {
            EvalTok::Arrow => {
                if i > 0
                    && let Some(EvalTok::Ident(id)) = tokens.get(i - 1)
                {
                    params.push(id.clone());
                } else if i > 0 && tokens.get(i - 1) == Some(&EvalTok::RParen) {
                    let mut depth = 1usize;
                    let mut j = i - 1;
                    while j > 0 && depth > 0 {
                        j -= 1;
                        match &tokens[j] {
                            EvalTok::RParen => depth += 1,
                            EvalTok::LParen => depth -= 1,
                            EvalTok::Ident(id) if depth == 1 => params.push(id.clone()),
                            _ => {}
                        }
                    }
                }
            }
            EvalTok::Ident(id) if id == "function" => {
                let p_start = if tokens.get(i + 1) == Some(&EvalTok::LParen) {
                    Some(i + 1)
                } else if tokens.get(i + 2) == Some(&EvalTok::LParen) {
                    Some(i + 2)
                } else {
                    None
                };
                if let Some(ps) = p_start
                    && let Some(pe) = find_matching_paren_end(tokens, ps)
                {
                    for tok in tokens.get(ps + 1..pe.saturating_sub(1)).unwrap_or(&[]) {
                        if let EvalTok::Ident(param) = tok {
                            params.push(param.clone());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    params
}

fn collect_sensitive_aliases(tokens: &[EvalTok]) -> SensitiveAliases {
    let mut aliases = SensitiveAliases::new();
    let fn_params = collect_param_idents(tokens);

    for _ in 0..6 {
        let mut changed = false;
        for i in 0..tokens.len() {
            match &tokens[i] {
                EvalTok::Eq if i > 0 => {
                    if let Some(EvalTok::Ident(lhs)) = tokens.get(i - 1) {
                        let as_prop = i >= 2 && is_dot(tokens.get(i - 2));
                        let rhs_end = find_expr_end(tokens, i + 1);
                        if let Some(kind) = classify_host_expr(tokens, i + 1, rhs_end, &aliases)
                            && aliases.insert(kind, lhs, as_prop)
                        {
                            changed = true;
                        }
                    }
                }
                EvalTok::Colon if i > 0 => {
                    if let Some(EvalTok::Ident(prop) | EvalTok::Str(prop)) = tokens.get(i - 1) {
                        let rhs_end = find_expr_end(tokens, i + 1);
                        if let Some(kind) = classify_host_expr(tokens, i + 1, rhs_end, &aliases)
                            && aliases.insert(kind, prop, true)
                        {
                            changed = true;
                        }
                    }
                }
                EvalTok::LBracket => {
                    if let Some(b_end) = find_matching_bracket_end(tokens, i)
                        && tokens.get(b_end) == Some(&EvalTok::Eq)
                        && tokens.get(b_end + 1) == Some(&EvalTok::LBracket)
                        && let Some(rhs_end) = find_matching_bracket_end(tokens, b_end + 1)
                        && let Some(rhs_kind) =
                            classify_host_expr(tokens, b_end + 2, rhs_end - 1, &aliases)
                    {
                        for tok in tokens.get(i + 1..b_end.saturating_sub(1)).unwrap_or(&[]) {
                            if let EvalTok::Ident(id) = tok
                                && aliases.insert(rhs_kind, id, false)
                            {
                                changed = true;
                            }
                        }
                    }
                }
                EvalTok::LBrace => {
                    if let Some(brace_end) = find_matching_brace_end(tokens, i)
                        && tokens.get(brace_end) == Some(&EvalTok::Eq)
                    {
                        let rhs_end = find_expr_end(tokens, brace_end + 1);
                        if classify_host_expr(tokens, brace_end + 1, rhs_end, &aliases)
                            == Some(HostKind::Global)
                        {
                            for j in (i + 1)..brace_end.saturating_sub(1) {
                                let key = match tokens.get(j) {
                                    Some(EvalTok::Ident(s) | EvalTok::Str(s)) => s.as_str(),
                                    _ => continue,
                                };
                                let target_kind = match key {
                                    "document" => Some(HostKind::Doc),
                                    "navigator" => Some(HostKind::Nav),
                                    "performance" => Some(HostKind::Perf),
                                    k if GLOBAL_HOSTS.contains(&k) => Some(HostKind::Global),
                                    _ => None,
                                };
                                if let Some(kind) = target_kind
                                    && tokens.get(j + 1) == Some(&EvalTok::Colon)
                                    && let Some(EvalTok::Ident(alias_name)) = tokens.get(j + 2)
                                    && aliases.insert(kind, alias_name, false)
                                {
                                    changed = true;
                                }
                            }
                        }
                    }
                }
                EvalTok::LParen if !fn_params.is_empty() => {
                    if let Some(args) = split_top_level_args(tokens, i) {
                        for (start, end) in args {
                            if let Some(kind) = classify_host_expr(tokens, start, end, &aliases) {
                                for p in &fn_params {
                                    if aliases.insert(kind, p, false) {
                                        changed = true;
                                    }
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if !changed {
            break;
        }
    }
    aliases
}

fn matches_cookie_member_access(tokens: &[EvalTok], pos: usize) -> bool {
    if is_dot(tokens.get(pos))
        && matches!(tokens.get(pos + 1), Some(EvalTok::Ident(id)) if id == "cookie")
    {
        return true;
    }
    let p = skip_opt_dot(tokens, pos);
    if tokens.get(p) != Some(&EvalTok::LBracket) {
        return false;
    }
    let Some(end) = find_matching_bracket_end(tokens, p) else {
        return true;
    };
    if end == p + 3
        && let Some(EvalTok::Str(s)) = tokens.get(p + 1)
        && s != "cookie"
    {
        return false;
    }
    true
}

fn matches_member_in_set(
    tokens: &[EvalTok],
    pos: usize,
    names: &[&str],
    block_dynamic: bool,
    allow_numeric_index: bool,
) -> bool {
    if is_dot(tokens.get(pos)) {
        return matches!(tokens.get(pos + 1), Some(EvalTok::Ident(m)) if names.contains(&m.as_str()));
    }
    let p = skip_opt_dot(tokens, pos);
    if tokens.get(p) != Some(&EvalTok::LBracket) {
        return false;
    }
    let Some(end) = find_matching_bracket_end(tokens, p) else {
        return block_dynamic;
    };
    if end == p + 3
        && let Some(EvalTok::Str(s)) = tokens.get(p + 1)
    {
        return names.contains(&s.as_str());
    }
    if allow_numeric_index && end == p + 3 && tokens.get(p + 1) == Some(&EvalTok::Num) {
        return false;
    }
    block_dynamic
}

fn matches_global_sensitive_chain(tokens: &[EvalTok], pos: usize) -> bool {
    if matches_member_in_set(tokens, pos, BLOCKED_GLOBAL_PROPS, true, true) {
        return true;
    }
    let Some((name, next)) = match_simple_member_name(tokens, pos) else {
        return false;
    };
    match name {
        "document" => matches_cookie_member_access(tokens, next),
        "navigator" => matches_member_in_set(tokens, next, &["credentials"], true, false),
        "performance" => matches_member_in_set(tokens, next, BLOCKED_PERF_METHODS, true, false),
        _ => false,
    }
}

fn is_sensitive_host_member_blocked(tokens: &[EvalTok], pos: usize, kind: HostKind) -> bool {
    match kind {
        HostKind::Doc => matches_cookie_member_access(tokens, pos),
        HostKind::Global => matches_global_sensitive_chain(tokens, pos),
        HostKind::Nav => matches_member_in_set(tokens, pos, &["credentials"], true, false),
        HostKind::Perf => matches_member_in_set(tokens, pos, BLOCKED_PERF_METHODS, true, false),
    }
}

pub(crate) fn is_blocked_cookie_evaluate_expression(expression: &str) -> bool {
    if expression.is_empty() {
        return false;
    }
    let tokens = tokenize_js_for_cookie_guard(expression);
    let aliases = collect_sensitive_aliases(&tokens);

    for i in 0..tokens.len() {
        let preceded_by_dot = i > 0 && is_dot(tokens.get(i - 1));
        match &tokens[i] {
            EvalTok::Ident(id)
                if BLOCKED_GLOBALS.contains(&id.as_str())
                    && !preceded_by_dot
                    && tokens.get(i + 1) != Some(&EvalTok::Colon) =>
            {
                return true;
            }
            EvalTok::Ident(id)
                if (id == "eval" || id == "Function")
                    && !preceded_by_dot
                    && tokens.get(i + 1) == Some(&EvalTok::LParen) =>
            {
                return true;
            }
            EvalTok::Ident(id)
                if id == "constructor"
                    && preceded_by_dot
                    && tokens.get(i + 1) == Some(&EvalTok::LParen) =>
            {
                return true;
            }
            EvalTok::Ident(id)
                if id == "with"
                    && !preceded_by_dot
                    && tokens.get(i + 1) == Some(&EvalTok::LParen) =>
            {
                match find_matching_paren_end(&tokens, i + 1) {
                    None => return true,
                    Some(w_end)
                        if slice_mentions_sensitive_target(&tokens, i + 2, w_end - 1, &aliases) =>
                    {
                        return true;
                    }
                    _ => {}
                }
            }
            EvalTok::Ident(id)
                if (!preceded_by_dot && aliases.global.contains(id.as_str()))
                    || (preceded_by_dot && aliases.global_props.contains(id.as_str())) =>
            {
                if matches_global_sensitive_chain(&tokens, i + 1) {
                    return true;
                }
                if is_dot(tokens.get(i + 1))
                    && matches!(tokens.get(i + 2), Some(EvalTok::Ident(m)) if m == "eval")
                    && tokens.get(i + 3) == Some(&EvalTok::LParen)
                {
                    return true;
                }
            }
            EvalTok::Ident(id)
                if id == "Storage"
                    && !preceded_by_dot
                    && matches_member_in_set(&tokens, i + 1, &["prototype"], true, false) =>
            {
                return true;
            }
            EvalTok::Ident(id)
                if ((!preceded_by_dot && aliases.nav.contains(id.as_str()))
                    || (preceded_by_dot && aliases.nav_props.contains(id.as_str())))
                    && matches_member_in_set(&tokens, i + 1, &["credentials"], true, false) =>
            {
                return true;
            }
            EvalTok::Ident(id)
                if id == "Navigator"
                    && is_dot(tokens.get(i + 1))
                    && matches!(tokens.get(i + 2), Some(EvalTok::Ident(p)) if p == "prototype")
                    && matches_member_in_set(&tokens, i + 3, &["credentials"], true, false) =>
            {
                return true;
            }
            EvalTok::Ident(id)
                if ((!preceded_by_dot && aliases.perf.contains(id.as_str()))
                    || (preceded_by_dot && aliases.perf_props.contains(id.as_str())))
                    && matches_member_in_set(&tokens, i + 1, BLOCKED_PERF_METHODS, true, false) =>
            {
                return true;
            }
            EvalTok::Ident(id)
                if id == "Performance"
                    && is_dot(tokens.get(i + 1))
                    && matches!(tokens.get(i + 2), Some(EvalTok::Ident(p)) if p == "prototype")
                    && matches_member_in_set(&tokens, i + 3, BLOCKED_PERF_METHODS, true, false) =>
            {
                return true;
            }
            EvalTok::Ident(id)
                if (!preceded_by_dot && aliases.doc.contains(id.as_str()))
                    || (preceded_by_dot && aliases.doc_props.contains(id.as_str())) =>
            {
                if matches_cookie_member_access(&tokens, i + 1) {
                    return true;
                }
                if is_dot(tokens.get(i + 1))
                    && matches!(tokens.get(i + 2), Some(EvalTok::Ident(p)) if p == "__proto__")
                    && matches_cookie_member_access(&tokens, i + 3)
                {
                    return true;
                }
            }
            EvalTok::Ident(id)
                if (id == "Document" || id == "HTMLDocument")
                    && is_dot(tokens.get(i + 1))
                    && matches!(tokens.get(i + 2), Some(EvalTok::Ident(p)) if p == "prototype")
                    && matches_cookie_member_access(&tokens, i + 3) =>
            {
                return true;
            }
            EvalTok::LBracket => {
                if matches!(tokens.get(i + 1), Some(EvalTok::Str(s)) if s == "document")
                    && tokens.get(i + 2) == Some(&EvalTok::RBracket)
                    && matches_cookie_member_access(&tokens, i + 3)
                {
                    return true;
                }
                if let Some(close) = find_matching_bracket_end(&tokens, i)
                    && tokens.get(close) == Some(&EvalTok::LBracket)
                    && let Some(idx_end) = find_matching_bracket_end(&tokens, close)
                    && let Some(inner_kind) =
                        classify_host_expr(&tokens, i + 1, close - 1, &aliases)
                    && is_sensitive_host_member_blocked(&tokens, idx_end, inner_kind)
                {
                    return true;
                }
            }
            EvalTok::LParen => {
                if let Some(close) = find_matching_paren_end(&tokens, i) {
                    if let Some(inner_kind) =
                        classify_host_expr(&tokens, i + 1, close - 1, &aliases)
                        && is_sensitive_host_member_blocked(&tokens, close, inner_kind)
                    {
                        return true;
                    }
                    if tokens.get(close) == Some(&EvalTok::LParen)
                        && let Some(call_end) = find_matching_paren_end(&tokens, close)
                        && slice_mentions_sensitive_target(&tokens, i + 1, close - 1, &aliases)
                        && (matches_cookie_member_access(&tokens, call_end)
                            || matches_member_in_set(
                                &tokens,
                                call_end,
                                BLOCKED_REFLECT_PROPS,
                                true,
                                false,
                            ))
                    {
                        return true;
                    }
                }
            }
            EvalTok::Ident(id) if id == "Reflect" => {
                if let Some(proto_paren) = match_method_after(&tokens, i + 1, &["getPrototypeOf"])
                    && let Some(after_paren) = find_matching_paren_end(&tokens, proto_paren)
                    && slice_mentions_sensitive_target(
                        &tokens,
                        proto_paren + 1,
                        after_paren - 1,
                        &aliases,
                    )
                    && (matches_cookie_member_access(&tokens, after_paren)
                        || matches_member_in_set(
                            &tokens,
                            after_paren,
                            BLOCKED_REFLECT_PROPS,
                            true,
                            false,
                        ))
                {
                    return true;
                }
                if let Some(open_paren) =
                    match_method_after(&tokens, i + 1, &["get", "set", "getOwnPropertyDescriptor"])
                {
                    let Some(args) = split_top_level_args(&tokens, open_paren) else {
                        return true;
                    };
                    if let Some(&(k_s, k_e)) = args.get(1)
                        && slice_contains_any_str(&tokens, k_s, k_e, BLOCKED_REFLECT_PROPS)
                    {
                        return true;
                    }
                    if let Some(&(t_s, t_e)) = args.first()
                        && slice_mentions_sensitive_target(&tokens, t_s, t_e, &aliases)
                    {
                        let safe_key = args.get(1).is_some_and(|&(k_s, k_e)| {
                            is_safe_const_string_slice(&tokens, k_s, k_e, BLOCKED_REFLECT_PROPS)
                        });
                        if !safe_key {
                            return true;
                        }
                    }
                }
            }
            EvalTok::Ident(id) if id == "Object" => {
                if let Some(proto_paren) = match_method_after(&tokens, i + 1, &["getPrototypeOf"])
                    && let Some(after_paren) = find_matching_paren_end(&tokens, proto_paren)
                    && slice_mentions_sensitive_target(
                        &tokens,
                        proto_paren + 1,
                        after_paren - 1,
                        &aliases,
                    )
                    && (matches_cookie_member_access(&tokens, after_paren)
                        || matches_member_in_set(
                            &tokens,
                            after_paren,
                            BLOCKED_REFLECT_PROPS,
                            true,
                            false,
                        ))
                {
                    return true;
                }
                if let Some(open_paren) =
                    match_method_after(&tokens, i + 1, &["getOwnPropertyDescriptor"])
                {
                    let Some(args) = split_top_level_args(&tokens, open_paren) else {
                        return true;
                    };
                    if let Some(&(k_s, k_e)) = args.get(1)
                        && slice_contains_any_str(&tokens, k_s, k_e, BLOCKED_REFLECT_PROPS)
                    {
                        return true;
                    }
                    if let Some(&(t_s, t_e)) = args.first()
                        && slice_mentions_sensitive_target(&tokens, t_s, t_e, &aliases)
                    {
                        let safe_key = args.get(1).is_some_and(|&(k_s, k_e)| {
                            is_safe_const_string_slice(&tokens, k_s, k_e, BLOCKED_REFLECT_PROPS)
                        });
                        if !safe_key {
                            return true;
                        }
                    }
                }
                if let Some(open_paren) =
                    match_method_after(&tokens, i + 1, &["getOwnPropertyDescriptors"])
                {
                    match find_matching_paren_end(&tokens, open_paren) {
                        None => return true,
                        Some(after)
                            if slice_mentions_sensitive_target(
                                &tokens,
                                open_paren + 1,
                                after - 1,
                                &aliases,
                            ) =>
                        {
                            return true;
                        }
                        _ => {}
                    }
                }
            }
            EvalTok::Ident(id)
                if (id == "__lookupGetter__" || id == "__lookupSetter__")
                    && tokens.get(i + 1) == Some(&EvalTok::LParen) =>
            {
                let Some(args) = split_top_level_args(&tokens, i + 1) else {
                    return true;
                };
                let safe_key = args.first().is_some_and(|&(k_s, k_e)| {
                    is_safe_const_string_slice(&tokens, k_s, k_e, BLOCKED_REFLECT_PROPS)
                });
                if !safe_key {
                    return true;
                }
            }
            EvalTok::LBrace => {
                let mut depth = 1usize;
                let mut saw_cookie = false;
                let mut saw_global_blocked = false;
                let mut saw_credentials = false;
                let mut saw_perf = false;
                let mut saw_dynamic_or_rest = false;
                let mut j = i + 1;
                while j < tokens.len() && depth > 0 {
                    match &tokens[j] {
                        EvalTok::LBrace => depth += 1,
                        EvalTok::RBrace => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        EvalTok::LBracket => {
                            let is_const_str =
                                find_matching_bracket_end(&tokens, j).is_some_and(|b_end| {
                                    b_end == j + 3
                                        && matches!(tokens.get(j + 1), Some(EvalTok::Str(_)))
                                });
                            if !is_const_str {
                                saw_dynamic_or_rest = true;
                            }
                        }
                        EvalTok::Dot
                            if tokens.get(j + 1) == Some(&EvalTok::Dot)
                                && tokens.get(j + 2) == Some(&EvalTok::Dot) =>
                        {
                            saw_dynamic_or_rest = true;
                        }
                        EvalTok::Ident(id) | EvalTok::Str(id) => {
                            if id == "cookie" {
                                saw_cookie = true;
                            }
                            if BLOCKED_GLOBAL_PROPS.contains(&id.as_str()) {
                                saw_global_blocked = true;
                            }
                            if id == "credentials" {
                                saw_credentials = true;
                            }
                            if BLOCKED_PERF_METHODS.contains(&id.as_str()) {
                                saw_perf = true;
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                if tokens.get(j) == Some(&EvalTok::RBrace)
                    && tokens.get(j + 1) == Some(&EvalTok::Eq)
                {
                    let rhs_end = find_expr_end(&tokens, j + 2);
                    let rhs_kind = classify_host_expr(&tokens, j + 2, rhs_end, &aliases);
                    match rhs_kind {
                        Some(HostKind::Doc) if saw_cookie || saw_dynamic_or_rest => return true,
                        Some(HostKind::Global) if saw_global_blocked || saw_dynamic_or_rest => {
                            return true;
                        }
                        Some(HostKind::Nav) if saw_credentials || saw_dynamic_or_rest => {
                            return true;
                        }
                        Some(HostKind::Perf) if saw_perf || saw_dynamic_or_rest => return true,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    false
}
