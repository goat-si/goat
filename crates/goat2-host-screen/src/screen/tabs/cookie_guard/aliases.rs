//! Fixpoint sensitive-host alias & container flow analyzer for `cookie_guard`.

use std::collections::HashSet;

use super::tokenizer::EvalTok;

pub(super) const GLOBAL_HOSTS: &[&str] =
    &["window", "self", "globalThis", "top", "parent", "frames"];
pub(super) const DOC_PROTOTYPE_TARGETS: &[&str] = &["document", "Document", "HTMLDocument"];
pub(super) const SENSITIVE_PROTO_TARGETS: &[&str] = &[
    "document",
    "Document",
    "HTMLDocument",
    "Storage",
    "Navigator",
    "Performance",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HostKind {
    Doc,
    Global,
    Nav,
    Perf,
}

pub(super) struct SensitiveAliases {
    pub(super) doc: HashSet<String>,
    pub(super) global: HashSet<String>,
    pub(super) nav: HashSet<String>,
    pub(super) perf: HashSet<String>,
    pub(super) doc_props: HashSet<String>,
    pub(super) global_props: HashSet<String>,
    pub(super) nav_props: HashSet<String>,
    pub(super) perf_props: HashSet<String>,
    pub(super) doc_fns: HashSet<String>,
    pub(super) global_fns: HashSet<String>,
    pub(super) nav_fns: HashSet<String>,
    pub(super) perf_fns: HashSet<String>,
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
            doc_fns: HashSet::new(),
            global_fns: HashSet::new(),
            nav_fns: HashSet::new(),
            perf_fns: HashSet::new(),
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

    fn insert_fn(&mut self, kind: HostKind, name: &str) -> bool {
        let target = match kind {
            HostKind::Doc => &mut self.doc_fns,
            HostKind::Global => &mut self.global_fns,
            HostKind::Nav => &mut self.nav_fns,
            HostKind::Perf => &mut self.perf_fns,
        };
        target.insert(name.to_string())
    }

    pub(super) fn fn_kind(&self, name: &str) -> Option<HostKind> {
        if self.doc_fns.contains(name) {
            Some(HostKind::Doc)
        } else if self.global_fns.contains(name) {
            Some(HostKind::Global)
        } else if self.nav_fns.contains(name) {
            Some(HostKind::Nav)
        } else if self.perf_fns.contains(name) {
            Some(HostKind::Perf)
        } else {
            None
        }
    }

    pub(super) fn var_kind(&self, name: &str) -> Option<HostKind> {
        if self.doc.contains(name) {
            Some(HostKind::Doc)
        } else if self.global.contains(name) {
            Some(HostKind::Global)
        } else if self.nav.contains(name) {
            Some(HostKind::Nav)
        } else if self.perf.contains(name) {
            Some(HostKind::Perf)
        } else {
            None
        }
    }
}

pub(super) fn is_dot(tok: Option<&EvalTok>) -> bool {
    matches!(tok, Some(EvalTok::Dot | EvalTok::OptDot))
}

pub(super) fn skip_opt_dot(tokens: &[EvalTok], pos: usize) -> usize {
    if tokens.get(pos) == Some(&EvalTok::OptDot) {
        pos + 1
    } else {
        pos
    }
}

pub(super) fn find_matching_delim_end(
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

pub(super) fn find_matching_paren_end(tokens: &[EvalTok], open_paren: usize) -> Option<usize> {
    find_matching_delim_end(tokens, open_paren, &EvalTok::LParen, &EvalTok::RParen)
}

pub(super) fn find_matching_bracket_end(tokens: &[EvalTok], open_bracket: usize) -> Option<usize> {
    find_matching_delim_end(tokens, open_bracket, &EvalTok::LBracket, &EvalTok::RBracket)
}

pub(super) fn find_matching_brace_end(tokens: &[EvalTok], open_brace: usize) -> Option<usize> {
    find_matching_delim_end(tokens, open_brace, &EvalTok::LBrace, &EvalTok::RBrace)
}

pub(super) fn split_top_level_args(
    tokens: &[EvalTok],
    open_paren: usize,
) -> Option<Vec<(usize, usize)>> {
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

pub(super) fn match_simple_member_name(tokens: &[EvalTok], pos: usize) -> Option<(&str, usize)> {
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

pub(super) fn match_method_after(tokens: &[EvalTok], pos: usize, names: &[&str]) -> Option<usize> {
    let (name, next) = match_simple_member_name(tokens, pos)?;
    names.contains(&name).then_some(next)
}

pub(super) fn slice_mentions_any_ident(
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

pub(super) fn slice_mentions_sensitive_target(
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
            || aliases.perf_props.contains(id.as_str())
            || aliases.doc_fns.contains(id.as_str())
            || aliases.global_fns.contains(id.as_str())
            || aliases.nav_fns.contains(id.as_str())
            || aliases.perf_fns.contains(id.as_str()))
    })
}

pub(super) fn find_expr_end(tokens: &[EvalTok], start: usize) -> usize {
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

pub(super) fn classify_host_expr(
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
        if let Some(vk) = aliases.var_kind(first.as_str()) {
            kind = Some(vk);
            cur = pos + 1;
        } else if tokens.get(pos + 1) == Some(&EvalTok::LParen)
            && let Some(fk) = aliases.fn_kind(first.as_str())
            && let Some(close) = find_matching_paren_end(tokens, pos + 1)
            && close <= end
        {
            kind = Some(fk);
            cur = close;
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

fn classify_array_literal_host(
    tokens: &[EvalTok],
    open_bracket: usize,
    aliases: &SensitiveAliases,
) -> Option<HostKind> {
    let close = find_matching_bracket_end(tokens, open_bracket)?;
    let mut depth = 0usize;
    let mut seg_start = open_bracket + 1;
    for (i, tok) in tokens
        .iter()
        .enumerate()
        .take(close.saturating_sub(1))
        .skip(open_bracket + 1)
    {
        match tok {
            EvalTok::LParen | EvalTok::LBracket | EvalTok::LBrace => depth += 1,
            EvalTok::RParen | EvalTok::RBracket | EvalTok::RBrace => {
                depth = depth.saturating_sub(1);
            }
            EvalTok::Comma if depth == 0 => {
                if let Some(kind) = classify_host_expr(tokens, seg_start, i, aliases) {
                    return Some(kind);
                }
                seg_start = i + 1;
            }
            _ => {}
        }
    }
    if seg_start < close.saturating_sub(1) {
        classify_host_expr(tokens, seg_start, close - 1, aliases)
    } else {
        None
    }
}

fn classify_body_return_host(
    tokens: &[EvalTok],
    start: usize,
    end: usize,
    aliases: &SensitiveAliases,
) -> Option<HostKind> {
    for i in start..end {
        if matches!(tokens.get(i), Some(EvalTok::Ident(id)) if id == "return") {
            let r_end = find_expr_end(tokens, i + 1).min(end);
            if let Some(kind) = classify_host_expr(tokens, i + 1, r_end, aliases) {
                return Some(kind);
            }
        }
    }
    None
}

pub(super) fn collect_sensitive_aliases(tokens: &[EvalTok]) -> SensitiveAliases {
    let mut aliases = SensitiveAliases::new();
    let fn_params = collect_param_idents(tokens);
    let max_passes = tokens.len().clamp(6, 128);

    for _ in 0..max_passes {
        let mut changed = false;
        for i in 0..tokens.len() {
            match &tokens[i] {
                EvalTok::Eq if i > 0 => {
                    if let Some(EvalTok::Ident(lhs)) = tokens.get(i - 1) {
                        let as_prop = i >= 2 && is_dot(tokens.get(i - 2));
                        let rhs_end = find_expr_end(tokens, i + 1);
                        let kind =
                            classify_host_expr(tokens, i + 1, rhs_end, &aliases).or_else(|| {
                                (tokens.get(i + 1) == Some(&EvalTok::LBracket))
                                    .then(|| classify_array_literal_host(tokens, i + 1, &aliases))
                                    .flatten()
                            });
                        if let Some(k) = kind
                            && aliases.insert(k, lhs, as_prop)
                        {
                            changed = true;
                        }
                        if !as_prop {
                            let arrow_pos = if matches!(tokens.get(i + 1), Some(EvalTok::Ident(_)))
                                && tokens.get(i + 2) == Some(&EvalTok::Arrow)
                            {
                                Some(i + 2)
                            } else if tokens.get(i + 1) == Some(&EvalTok::LParen)
                                && let Some(p_end) = find_matching_paren_end(tokens, i + 1)
                                && tokens.get(p_end) == Some(&EvalTok::Arrow)
                            {
                                Some(p_end)
                            } else {
                                None
                            };
                            if let Some(ap) = arrow_pos {
                                let ret_kind = if tokens.get(ap + 1) == Some(&EvalTok::LBrace) {
                                    find_matching_brace_end(tokens, ap + 1).and_then(|b_end| {
                                        classify_body_return_host(
                                            tokens,
                                            ap + 2,
                                            b_end - 1,
                                            &aliases,
                                        )
                                    })
                                } else {
                                    let body_end = find_expr_end(tokens, ap + 1);
                                    classify_host_expr(tokens, ap + 1, body_end, &aliases)
                                };
                                if let Some(rk) = ret_kind
                                    && aliases.insert_fn(rk, lhs)
                                {
                                    changed = true;
                                }
                            } else if matches!(tokens.get(i + 1), Some(EvalTok::Ident(f)) if f == "function")
                            {
                                let p_start = if tokens.get(i + 2) == Some(&EvalTok::LParen) {
                                    Some(i + 2)
                                } else if tokens.get(i + 3) == Some(&EvalTok::LParen) {
                                    Some(i + 3)
                                } else {
                                    None
                                };
                                if let Some(ps) = p_start
                                    && let Some(p_end) = find_matching_paren_end(tokens, ps)
                                    && tokens.get(p_end) == Some(&EvalTok::LBrace)
                                    && let Some(b_end) = find_matching_brace_end(tokens, p_end)
                                    && let Some(rk) = classify_body_return_host(
                                        tokens,
                                        p_end + 1,
                                        b_end - 1,
                                        &aliases,
                                    )
                                    && aliases.insert_fn(rk, lhs)
                                {
                                    changed = true;
                                }
                            }
                        }
                    }
                }
                EvalTok::Ident(id)
                    if id == "function"
                        && matches!(tokens.get(i + 1), Some(EvalTok::Ident(_)))
                        && tokens.get(i + 2) == Some(&EvalTok::LParen) =>
                {
                    if let Some(EvalTok::Ident(fn_name)) = tokens.get(i + 1)
                        && let Some(p_end) = find_matching_paren_end(tokens, i + 2)
                        && tokens.get(p_end) == Some(&EvalTok::LBrace)
                        && let Some(b_end) = find_matching_brace_end(tokens, p_end)
                        && let Some(rk) =
                            classify_body_return_host(tokens, p_end + 1, b_end - 1, &aliases)
                        && aliases.insert_fn(rk, fn_name)
                    {
                        changed = true;
                    }
                }
                EvalTok::Ident(id)
                    if id != "Reflect"
                        && id != "Object"
                        && is_dot(tokens.get(i + 1))
                        && matches!(tokens.get(i + 2), Some(EvalTok::Ident(m)) if m == "push" || m == "set" || m == "unshift")
                        && tokens.get(i + 3) == Some(&EvalTok::LParen) =>
                {
                    if let Some(args) = split_top_level_args(tokens, i + 3) {
                        for (start, end) in args {
                            if let Some(kind) = classify_host_expr(tokens, start, end, &aliases)
                                && aliases.insert(kind, id, false)
                            {
                                changed = true;
                            }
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
                        && let Some(rhs_kind) =
                            classify_array_literal_host(tokens, b_end + 1, &aliases)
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
