//! Host-chain walking and expression classification for `cookie_guard::aliases`.

use super::state::{HostKind, SensitiveAliases, global_member_host_kind};
use super::tokens::{
    Toks, find_expr_end, find_matching_bracket_end, find_matching_paren_end, is_dot, is_ident,
    is_opener, match_simple_member_name, skip_opt_dot, slice_mentions_doc_proto_target,
    split_top_level, split_top_level_args, starts_statement,
};
use super::{
    ARRAY_FACTORY_METHODS, CONTAINER_CONSTRUCTORS, CONTAINER_KEEP_METHODS,
    ITERATION_CALLBACK_METHODS, MAX_HOST_NESTING,
};
use crate::screen::tabs::cookie_guard::tokenizer::EvalTok;

pub(in super::super) struct ChainWalk {
    pub(in super::super) kind: Option<HostKind>,
    pub(in super::super) cur: usize,
    pub(in super::super) blocked: bool,
    pub(in super::super) atom_kind: Option<HostKind>,
}

/// The member read at `pos`, for a host's chain; `?.['name']` counts only under the `names` rule.
fn read_member<'a>(
    tokens: &'a Toks,
    pos: usize,
    aliases: &SensitiveAliases,
) -> Option<(&'a str, usize)> {
    let optional_key = tokens.get(pos) == Some(&EvalTok::OptDot)
        && tokens.get(pos + 1) == Some(&EvalTok::LBracket);
    let member = match_simple_member_name(tokens, pos)?;
    if optional_key {
        aliases.named.set(true);
    }
    (!optional_key || aliases.rules.names).then_some(member)
}

fn read_method(
    tokens: &Toks,
    pos: usize,
    names: &[&str],
    aliases: &SensitiveAliases,
) -> Option<usize> {
    let (name, next) = read_member(tokens, pos, aliases)?;
    names.contains(&name).then_some(next)
}

/// What the expression at `start` holds. Values side by side may be one expression (a tag and its template,
/// `new function () {}`) or two statements, so the first statement alone counts only where the whole names no
/// host.
pub(in super::super) fn classify_expr_at(
    tokens: &Toks,
    start: usize,
    aliases: &SensitiveAliases,
) -> Option<HostKind> {
    let end = find_expr_end(tokens, start);
    classify_host_expr(tokens, start, end, aliases).or_else(|| {
        if !aliases.rules.wide {
            return None;
        }
        let mut i = start;
        let (mut definition, mut saw_text) = (false, false);
        while i < end {
            let tok = tokens.get(i);
            definition |= is_ident(tok, "function") || is_ident(tok, "class");
            let boundary = i > start
                && starts_statement(tokens, i)
                && !(definition && tok == Some(&EvalTok::LBrace));
            // A template after a value is a tag's, so the statement may go on.
            let is_text = matches!(tok, Some(EvalTok::Str(_)));
            if boundary && !(is_text && saw_text) {
                let kind = classify_host_expr(tokens, start, i, aliases);
                if kind.is_some() && aliases.widens() {
                    return kind;
                }
                if !is_text {
                    return None;
                }
                saw_text = true;
            }
            i = match tokens.get(i) {
                tok if is_opener(tok) => tokens.end_of(i).unwrap_or(i + 1),
                _ => i + 1,
            };
        }
        None
    })
}

/// Resolves the atom at pos (alias, host prototype, array literal, container factory, group).
fn resolve_chain_atom(
    tokens: &Toks,
    pos: usize,
    end: usize,
    aliases: &SensitiveAliases,
) -> (Option<HostKind>, usize) {
    let none = (None, pos);
    match tokens.get(pos) {
        Some(EvalTok::LBracket) => {
            return match find_matching_bracket_end(tokens, pos) {
                Some(close) if close <= end => {
                    (classify_array_literal_host(tokens, pos, aliases), close)
                }
                _ => none,
            };
        }
        Some(EvalTok::LParen) => {
            return match find_matching_paren_end(tokens, pos) {
                Some(close) if close <= end => (
                    classify_host_expr(tokens, pos + 1, close - 1, aliases),
                    close,
                ),
                _ => none,
            };
        }
        _ => {}
    }
    let Some(EvalTok::Ident(first)) = tokens.get(pos) else {
        return none;
    };
    if let Some(vk) = aliases.var_kind(first) {
        return (Some(vk), pos + 1);
    }
    if tokens.get(pos + 1) == Some(&EvalTok::LParen) {
        if let Some(fk) = aliases.fn_kind(first)
            && let Some(close) = find_matching_paren_end(tokens, pos + 1)
            && close <= end
        {
            return (Some(fk), close);
        }
        return none;
    }
    let prototype_of = |kind: HostKind| match read_member(tokens, pos + 1, aliases) {
        Some(("prototype", next)) => (Some(kind), next),
        _ => none,
    };
    match first.as_str() {
        "Document" | "HTMLDocument" => prototype_of(HostKind::Doc),
        "Navigator" => prototype_of(HostKind::Nav),
        "Performance" => prototype_of(HostKind::Perf),
        "Object"
            if read_method(tokens, pos + 1, &["create"], aliases).is_some() && aliases.widens() =>
        {
            // What `Object.create(proto)` returns reads through to proto, so it is judged as proto.
            let Some(paren) = read_method(tokens, pos + 1, &["create"], aliases) else {
                return none;
            };
            let Some(close) = find_matching_paren_end(tokens, paren).filter(|&c| c <= end) else {
                return none;
            };
            match split_top_level_args(tokens, paren).and_then(|args| args.first().copied()) {
                Some((s, e)) => (classify_spreadable_host(tokens, s, e, aliases), close),
                None => none,
            }
        }
        "Object" | "Reflect" => {
            let Some(proto_paren) = read_method(tokens, pos + 1, &["getPrototypeOf"], aliases)
            else {
                return none;
            };
            let Some(close) = find_matching_paren_end(tokens, proto_paren).filter(|&c| c <= end)
            else {
                return none;
            };
            if let Some(inner) = classify_host_expr(tokens, proto_paren + 1, close - 1, aliases) {
                (Some(inner), close)
            } else if slice_mentions_doc_proto_target(tokens, proto_paren + 1, close - 1) {
                (Some(HostKind::Doc), close)
            } else {
                none
            }
        }
        "Array" => match read_method(tokens, pos + 1, ARRAY_FACTORY_METHODS, aliases) {
            Some(paren) if tokens.get(paren) == Some(&EvalTok::LParen) => {
                resolve_args_host(tokens, paren, end, aliases)
            }
            _ => none,
        },
        "new" => match (tokens.get(pos + 1), tokens.get(pos + 2)) {
            (Some(EvalTok::Ident(ctor)), Some(EvalTok::LParen))
                if CONTAINER_CONSTRUCTORS.contains(&ctor.as_str())
                    && (ctor != "Proxy" || aliases.widens()) =>
            {
                resolve_args_host(tokens, pos + 2, end, aliases)
            }
            _ => none,
        },
        _ => none,
    }
}

/// A call whose result holds its arguments (Array.from/of, new Set/Map/WeakRef): the first host
/// argument.
fn resolve_args_host(
    tokens: &Toks,
    open_paren: usize,
    end: usize,
    aliases: &SensitiveAliases,
) -> (Option<HostKind>, usize) {
    let Some(close) = find_matching_paren_end(tokens, open_paren).filter(|&c| c <= end) else {
        return (None, open_paren);
    };
    for (s, e) in split_top_level(tokens, open_paren + 1, close - 1) {
        if let Some(kind) = classify_spreadable_host(tokens, s, e, aliases) {
            return (Some(kind), close);
        }
    }
    (None, close)
}

/// Walks the postfix chain from the atom at pos (member names, container methods, index steps),
/// keeping the host kind a container of document/window/navigator/performance carries. Stops at the
/// first step that leaves the host (or at end); with `is_blocked_at` it also checks every step for a
/// sensitive read, and with `iterations` it records iteration callbacks called on a host container.
pub(in super::super) fn walk_host_chain(
    tokens: &Toks,
    pos: usize,
    end: usize,
    aliases: &SensitiveAliases,
    is_blocked_at: Option<&dyn Fn(usize, HostKind) -> bool>,
    mut iterations: Option<&mut Vec<(usize, HostKind)>>,
) -> ChainWalk {
    let (atom_kind, atom_cur) = resolve_chain_atom(tokens, pos, end, aliases);
    let stop = |kind: Option<HostKind>, cur: usize, blocked: bool| ChainWalk {
        kind,
        cur,
        blocked,
        atom_kind,
    };
    let mut kind = atom_kind;
    let mut cur = atom_cur;
    let mut after_next = false;
    while let Some(k) = kind
        && cur < end
    {
        if is_blocked_at.is_some_and(|check| check(cur, k)) {
            return stop(kind, cur, true);
        }
        if let Some((name, next)) = read_member(tokens, cur, aliases) {
            let mapped = if name == "__proto__" {
                Some(k)
            } else if k == HostKind::Global
                && let Some(gm) = global_member_host_kind(name)
            {
                Some(gm)
            } else if let Some(pk) = aliases.prop_kind(name) {
                Some(pk)
            } else if name == "value" && after_next {
                Some(k)
            } else {
                None
            };
            if let Some(m) = mapped {
                kind = Some(m);
                cur = next;
                after_next = false;
                continue;
            }
            let keeps = CONTAINER_KEEP_METHODS.contains(&name);
            let iterates = ITERATION_CALLBACK_METHODS.contains(&name);
            if (keeps || iterates) && tokens.get(next) == Some(&EvalTok::LParen) {
                let Some(close) = find_matching_paren_end(tokens, next).filter(|&c| c <= end)
                else {
                    return stop(None, cur, false);
                };
                if iterates && let Some(out) = iterations.as_deref_mut() {
                    out.push((next, k));
                }
                if !keeps {
                    return stop(None, close, false);
                }
                after_next = name == "next";
                cur = close;
                continue;
            }
            return stop(None, cur, false);
        }
        let p = skip_opt_dot(tokens, cur);
        if tokens.get(p) == Some(&EvalTok::LBracket) {
            let Some(close) = find_matching_bracket_end(tokens, p).filter(|&c| c <= end) else {
                return stop(None, cur, false);
            };
            cur = close;
            after_next = false;
            continue;
        }
        break;
    }
    stop(kind, cur, false)
}

pub(in super::super) fn classify_spreadable_host(
    tokens: &Toks,
    start: usize,
    end: usize,
    aliases: &SensitiveAliases,
) -> Option<HostKind> {
    let mut s = start;
    if tokens.get(s) == Some(&EvalTok::Dot)
        && tokens.get(s + 1) == Some(&EvalTok::Dot)
        && tokens.get(s + 2) == Some(&EvalTok::Dot)
    {
        s += 3;
    }
    classify_host_expr(tokens, s, end, aliases)
}

pub(in super::super) fn classify_host_expr(
    tokens: &Toks,
    start: usize,
    end: usize,
    aliases: &SensitiveAliases,
) -> Option<HostKind> {
    #[cfg(test)]
    super::super::tokenizer::record_classify_call();
    if let Some(&(version, kind)) = aliases.classify_memo.borrow().get(&(start, end))
        && version == aliases.version
    {
        return kind;
    }
    if aliases.depth.get() >= MAX_HOST_NESTING {
        aliases.too_deep.set(true);
        return None;
    }
    aliases.depth.set(aliases.depth.get() + 1);
    let kind = classify_host_expr_uncached(tokens, start, end, aliases);
    aliases.depth.set(aliases.depth.get() - 1);
    aliases
        .classify_memo
        .borrow_mut()
        .insert((start, end), (aliases.version, kind));
    kind
}

fn classify_host_expr_uncached(
    tokens: &Toks,
    start: usize,
    mut end: usize,
    aliases: &SensitiveAliases,
) -> Option<HostKind> {
    let mut pos = start;
    if pos < end && tokens.get(pos) == Some(&EvalTok::LParen) && tokens.end_of(pos) == Some(end) {
        let inner = tokens.unwrap[pos];
        pos = inner + 1;
        end = tokens.end_of(inner).unwrap_or(pos + 1) - 1;
    }
    if pos >= end {
        return None;
    }
    let segs = split_top_level(tokens, pos, end);
    if segs.len() > 1
        && let Some(&(last_start, _)) = segs.last()
    {
        return classify_host_expr(tokens, last_start, end, aliases);
    }

    let walk = walk_host_chain(tokens, pos, end, aliases, None, None);
    if walk.atom_kind.is_some() {
        if walk.kind.is_some() && walk.cur == end {
            return walk.kind;
        }
        // `document.querySelector('iframe').contentWindow`.
        let dotted = end >= 2 && is_dot(tokens.get(end - 2));
        let kind = match tokens.get(end - 1) {
            Some(EvalTok::Ident(tail)) if dotted => match tail.as_str() {
                "contentWindow" => Some(HostKind::Global),
                "contentDocument" => Some(HostKind::Doc),
                _ => None,
            },
            _ => None,
        };
        return kind.filter(|_| aliases.widens());
    }
    if end >= pos + 2
        && is_dot(tokens.get(end - 2))
        && let Some(EvalTok::Ident(tail)) = tokens.get(end - 1)
    {
        return aliases.prop_kind(tail.as_str());
    }
    None
}

pub(super) fn classify_array_literal_host(
    tokens: &Toks,
    open_bracket: usize,
    aliases: &SensitiveAliases,
) -> Option<HostKind> {
    let close = find_matching_bracket_end(tokens, open_bracket)?;
    split_top_level(tokens, open_bracket + 1, close - 1)
        .into_iter()
        .filter(|&(s, e)| s < e)
        .find_map(|(s, e)| classify_spreadable_host(tokens, s, e, aliases))
}
