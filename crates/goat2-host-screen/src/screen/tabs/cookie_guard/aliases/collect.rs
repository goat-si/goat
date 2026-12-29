//! Fixpoint alias collection across assignments, destructuring, callbacks, and function returns.

use std::collections::HashSet;

use super::chain::{
    classify_array_literal_host, classify_expr_at, classify_host_expr, classify_spreadable_host,
    walk_host_chain,
};
use super::state::{AliasRules, HostKind, SensitiveAliases, global_member_host_kind};
use super::tokens::{
    Toks, ends_value, find_matching_brace_end, find_matching_bracket_end, find_matching_paren_end,
    function_param_open, is_dot, is_ident, is_spread, split_top_level_args,
};
use crate::screen::tabs::cookie_guard::tokenizer::EvalTok;

/// Identifiers of a parameter list (open, close): nested parens (default-value calls) are skipped.
fn param_list_idents(tokens: &Toks, open_paren: usize, close_end: usize, out: &mut Vec<String>) {
    let mut j = open_paren + 1;
    while j + 1 < close_end {
        match tokens.get(j) {
            Some(EvalTok::LParen) => match tokens.end_of(j) {
                Some(e) if e < close_end => {
                    j = e;
                    continue;
                }
                _ => return,
            },
            Some(EvalTok::Ident(id)) => out.push(id.clone()),
            _ => {}
        }
        j += 1;
    }
}

fn collect_param_idents(tokens: &Toks) -> Vec<String> {
    let mut params = Vec::new();
    let mut covered_until = 0usize;
    for i in 0..tokens.len() {
        match &tokens[i] {
            EvalTok::Arrow => {
                if i > 0
                    && let Some(EvalTok::Ident(id)) = tokens.get(i - 1)
                {
                    params.push(id.clone());
                } else if i > 0
                    && tokens.get(i - 1) == Some(&EvalTok::RParen)
                    && let Some(o) = tokens.open_of(i - 1)
                {
                    param_list_idents(tokens, o, i, &mut params);
                }
            }
            EvalTok::Ident(id) if id == "function" => {
                if let Some(ps) = function_param_open(tokens, i)
                    && let Some(pe) = find_matching_paren_end(tokens, ps)
                {
                    // Every identifier of the list, at any depth; a nested function's list lies inside.
                    let from = (ps + 1).max(covered_until);
                    for tok in tokens.get(from..pe.saturating_sub(1)).unwrap_or(&[]) {
                        if let EvalTok::Ident(param) = tok {
                            params.push(param.clone());
                        }
                    }
                    covered_until = covered_until.max(pe.saturating_sub(1));
                }
            }
            _ => {}
        }
    }
    let mut seen = HashSet::new();
    params.retain(|p| seen.insert(p.clone()));
    params
}

/// Returns of every function body: the first "return" in a body whose expression classifies as a
/// host. Kinds are cached per alias version and known-empty returns are skipped with compressed
/// jumps, so nested bodies never rescan the returns of the bodies inside them.
struct BodyReturns {
    kind: Vec<Option<HostKind>>,
    stamp: Vec<u64>,
    jump: Vec<usize>,
}

impl BodyReturns {
    fn new(n: usize) -> Self {
        Self {
            kind: vec![None; n],
            stamp: vec![u64::MAX; n],
            jump: vec![n; n],
        }
    }

    fn first_host(
        &mut self,
        tokens: &Toks,
        start: usize,
        end: usize,
        aliases: &SensitiveAliases,
    ) -> Option<HostKind> {
        let n = tokens.len();
        let mut r = if start < n {
            tokens.next_return[start]
        } else {
            n
        };
        let mut path = Vec::new();
        while r < end {
            if self.stamp[r] != aliases.version {
                self.kind[r] = classify_expr_at(tokens, r + 1, aliases);
                self.stamp[r] = aliases.version;
                self.jump[r] = tokens.next_return[r + 1];
            }
            if self.kind[r].is_some() {
                break;
            }
            path.push(r);
            r = self.jump[r];
        }
        for p in path {
            if self.stamp[p] == aliases.version {
                self.jump[p] = r;
            }
        }
        if r < end { self.kind[r] } else { None }
    }
}

/// Marks every collected function parameter with kind, once per kind.
fn taint_all_params(
    aliases: &mut SensitiveAliases,
    fn_params: &[String],
    tainted: &mut HashSet<HostKind>,
    kind: HostKind,
) {
    if tainted.insert(kind) {
        for p in fn_params {
            aliases.insert(kind, p, false);
        }
    }
}

/// Marks a callback's parameters (arrow, parenthesized arrow, or function expression) with kind.
fn alias_callback_params(
    tokens: &Toks,
    open_paren: usize,
    kind: HostKind,
    aliases: &mut SensitiveAliases,
    fn_params: &[String],
    tainted: &mut HashSet<HostKind>,
) {
    let Some(&(first_start, _)) = split_top_level_args(tokens, open_paren)
        .as_ref()
        .and_then(|args| args.first())
    else {
        return;
    };
    let mut s = first_start;
    if is_ident(tokens.get(s), "async") {
        s += 1;
    }
    let mut names = Vec::new();
    match tokens.get(s) {
        Some(EvalTok::Ident(id)) if tokens.get(s + 1) == Some(&EvalTok::Arrow) => {
            names.push(id.clone());
        }
        Some(EvalTok::LParen) => {
            if let Some(p_end) = find_matching_paren_end(tokens, s)
                && tokens.get(p_end) == Some(&EvalTok::Arrow)
            {
                param_list_idents(tokens, s, p_end, &mut names);
            }
        }
        Some(EvalTok::Ident(id)) if id == "function" => {
            if let Some(ps) = function_param_open(tokens, s)
                && let Some(p_end) = find_matching_paren_end(tokens, ps)
            {
                param_list_idents(tokens, ps, p_end, &mut names);
            }
        }
        // A named callback (`arr.map(read)`): every function parameter may receive the element.
        Some(EvalTok::Ident(_)) => {
            taint_all_params(aliases, fn_params, tainted, kind);
            return;
        }
        _ => {}
    }
    for name in names {
        aliases.insert(kind, &name, false);
    }
}

fn collect_assignment_alias(
    tokens: &Toks,
    i: usize,
    aliases: &mut SensitiveAliases,
    bodies: &mut BodyReturns,
) {
    let Some(EvalTok::Ident(lhs)) = tokens.get(i - 1) else {
        return;
    };
    let as_prop = i >= 2 && is_dot(tokens.get(i - 2));
    let kind = classify_expr_at(tokens, i + 1, aliases).or_else(|| {
        (tokens.get(i + 1) == Some(&EvalTok::LBracket))
            .then(|| classify_array_literal_host(tokens, i + 1, aliases))
            .flatten()
    });
    if let Some(k) = kind {
        aliases.insert(k, lhs, as_prop);
    }
    if as_prop {
        return;
    }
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
            find_matching_brace_end(tokens, ap + 1)
                .and_then(|b_end| bodies.first_host(tokens, ap + 2, b_end - 1, aliases))
        } else {
            classify_expr_at(tokens, ap + 1, aliases)
        };
        if let Some(rk) = ret_kind {
            aliases.insert_fn(rk, lhs);
        }
    } else if is_ident(tokens.get(i + 1), "function")
        && let Some(ps) = function_param_open(tokens, i + 1)
        && let Some(p_end) = find_matching_paren_end(tokens, ps)
        && tokens.get(p_end) == Some(&EvalTok::LBrace)
        && let Some(b_end) = find_matching_brace_end(tokens, p_end)
        && let Some(rk) = bodies.first_host(tokens, p_end + 1, b_end - 1, aliases)
    {
        aliases.insert_fn(rk, lhs);
    }
}

fn collect_object_destructure_alias(tokens: &Toks, i: usize, aliases: &mut SensitiveAliases) {
    let Some(brace_end) = find_matching_brace_end(tokens, i) else {
        return;
    };
    if tokens.get(brace_end) != Some(&EvalTok::Eq) {
        return;
    }
    let Some(rhs_kind) = classify_expr_at(tokens, brace_end + 1, aliases) else {
        return;
    };
    for j in (i + 1)..brace_end.saturating_sub(1) {
        if tokens.get(j + 1) != Some(&EvalTok::Colon) {
            continue;
        }
        let Some(EvalTok::Ident(alias_name)) = tokens.get(j + 2) else {
            continue;
        };
        // Numeric keys read container elements: const { 0: d } = [document].
        if tokens.get(j) == Some(&EvalTok::Num) {
            aliases.insert(rhs_kind, alias_name, false);
            continue;
        }
        if rhs_kind != HostKind::Global {
            continue;
        }
        let key = match tokens.get(j) {
            Some(EvalTok::Ident(s) | EvalTok::Str(s)) => s.as_str(),
            _ => continue,
        };
        if let Some(kind) = global_member_host_kind(key) {
            aliases.insert(kind, alias_name, false);
        }
    }
}

pub(in super::super) fn collect_sensitive_aliases(
    tokens: &Toks,
    rules: AliasRules,
) -> SensitiveAliases {
    let mut aliases = SensitiveAliases::new(rules);
    let fn_params = collect_param_idents(tokens);
    let mut tainted: HashSet<HostKind> = HashSet::new();
    let mut bodies = BodyReturns::new(tokens.len());
    let max_passes = tokens.len().clamp(6, 128);

    for _ in 0..max_passes {
        let start_version = aliases.version;
        for i in 0..tokens.len() {
            let preceded_by_dot = i > 0 && is_dot(tokens.get(i - 1));
            match &tokens[i] {
                EvalTok::Eq if i > 0 => {
                    collect_assignment_alias(tokens, i, &mut aliases, &mut bodies);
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
                        && let Some(rk) = bodies.first_host(tokens, p_end + 1, b_end - 1, &aliases)
                    {
                        aliases.insert_fn(rk, fn_name);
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
                            if let Some(kind) =
                                classify_spreadable_host(tokens, start, end, &aliases)
                            {
                                aliases.insert(kind, id, false);
                            }
                        }
                    }
                }
                EvalTok::Colon if i > 0 => {
                    if let Some(EvalTok::Ident(prop) | EvalTok::Str(prop)) = tokens.get(i - 1)
                        && let Some(kind) = classify_expr_at(tokens, i + 1, &aliases)
                    {
                        aliases.insert(kind, prop, true);
                    }
                }
                // Array destructuring from any container expression: const [x] = arr / [document].
                EvalTok::LBracket => {
                    if let Some(b_end) = find_matching_bracket_end(tokens, i)
                        && tokens.get(b_end) == Some(&EvalTok::Eq)
                        && let Some(rhs_kind) = classify_expr_at(tokens, b_end + 1, &aliases)
                    {
                        for tok in tokens.get(i + 1..b_end.saturating_sub(1)).unwrap_or(&[]) {
                            if let EvalTok::Ident(id) = tok {
                                aliases.insert(rhs_kind, id, false);
                            }
                        }
                    }
                }
                EvalTok::LBrace => {
                    collect_object_destructure_alias(tokens, i, &mut aliases);
                }
                _ => {}
            }
            // for (const x of <container>) / for (const [x] of <container>)
            if is_ident(tokens.get(i), "of") && !preceded_by_dot && i > 0 {
                let mut names: Vec<String> = Vec::new();
                match tokens.get(i - 1) {
                    Some(EvalTok::Ident(prev)) => names.push(prev.clone()),
                    Some(EvalTok::RBracket | EvalTok::RBrace) => {
                        if let Some(o) = tokens.open_of(i - 1) {
                            for tok in tokens.get(o + 1..i - 1).unwrap_or(&[]) {
                                if let EvalTok::Ident(id) = tok {
                                    names.push(id.clone());
                                }
                            }
                        }
                    }
                    _ => {}
                }
                if !names.is_empty()
                    && let Some(rhs_kind) = classify_expr_at(tokens, i + 1, &aliases)
                {
                    for name in names {
                        aliases.insert(rhs_kind, &name, false);
                    }
                }
            }
            // Iteration callbacks on containers: [document].map((d) => ...), arr.forEach(function (d) {}).
            let chain_start = match tokens.get(i) {
                Some(EvalTok::Ident(_)) => true,
                Some(EvalTok::LBracket | EvalTok::LParen) => !ends_value(tokens, i),
                _ => false,
            };
            if chain_start && (!preceded_by_dot || (is_spread(tokens, i) && aliases.widens())) {
                let mut callbacks = Vec::new();
                walk_host_chain(
                    tokens,
                    i,
                    tokens.len(),
                    &aliases,
                    None,
                    Some(&mut callbacks),
                );
                for (open_paren, kind) in callbacks {
                    alias_callback_params(
                        tokens,
                        open_paren,
                        kind,
                        &mut aliases,
                        &fn_params,
                        &mut tainted,
                    );
                }
            }
            if tokens.get(i) == Some(&EvalTok::LParen)
                && !fn_params.is_empty()
                && let Some(args) = split_top_level_args(tokens, i)
            {
                for (start, end) in args {
                    if let Some(kind) = classify_host_expr(tokens, start, end, &aliases) {
                        taint_all_params(&mut aliases, &fn_params, &mut tainted, kind);
                    }
                }
            }
        }
        if aliases.version == start_version {
            break;
        }
    }
    aliases
}
