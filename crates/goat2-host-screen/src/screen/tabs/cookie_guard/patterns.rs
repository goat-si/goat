//! Destructuring rules of the evaluate guard: a pattern reads a window, document, navigator or performance object as
//! surely as a member does, so `(({[key]: value}) => value)(window)` is judged like `window[key]`. Mirrors
//! packages/secret-redaction/src/evaluateGuardPatterns.ts rule for rule.

use super::aliases::{
    HostKind, SensitiveAliases, Toks, classify_expr_at, find_matching_brace_end,
    find_matching_bracket_end, find_matching_paren_end, find_opening_delim, is_dot, is_spread,
    walk_host_chain,
};
use super::host_access::{HostValues, WINDOW_KEYS, at_key, operand_end, stands_alone};
use super::tokenizer::EvalTok;
use super::{BLOCKED_GLOBAL_PROPS, BLOCKED_PERF_METHODS, const_bracket_key, ident_at};
use std::cell::OnceCell;
use std::collections::HashSet;

/// Globals that run text or hide a host, refused when a pattern takes them off a window
/// (`const { eval: e } = window`).
const HIDDEN_GLOBALS: &[&str] = &["eval", "Function", "Proxy"];
/// Keys whose value runs text as code, whatever object the pattern reads.
const CODE_KEYS: &[&str] = &[
    "eval",
    "Function",
    "setTimeout",
    "setInterval",
    "execScript",
    "constructor",
];
/// Keys that hold a host object on whatever has them.
const HOST_KEYS: &[&str] = &[
    "ownerDocument",
    "contentDocument",
    "contentWindow",
    "defaultView",
    "opener",
];

/// Whether the pattern opening at `open` and followed by "=" takes a blocked name, a computed key or the rest off
/// a value the alias rules know. Only a pattern followed by "=" is scanned, so nested object literals are never
/// rescanned.
pub(super) fn destructures_known_host(
    tokens: &Toks,
    open: usize,
    aliases: &SensitiveAliases,
) -> bool {
    let Some(end) =
        find_matching_brace_end(tokens, open).filter(|&end| tokens.get(end) == Some(&EvalTok::Eq))
    else {
        return false;
    };
    let Some(kind) = classify_expr_at(tokens, end + 1, aliases) else {
        return false;
    };
    (open + 1..end - 1).any(|p| match &tokens[p] {
        EvalTok::LBracket => const_bracket_key(tokens, p).is_none(),
        EvalTok::Dot => is_spread(tokens, p + 3),
        EvalTok::Ident(name) | EvalTok::Str(name) => {
            let name = name.as_str();
            match kind {
                HostKind::Doc => name == "cookie",
                HostKind::Global => {
                    BLOCKED_GLOBAL_PROPS.contains(&name) || HIDDEN_GLOBALS.contains(&name)
                }
                HostKind::Nav => name == "credentials",
                HostKind::Perf => BLOCKED_PERF_METHODS.contains(&name),
            }
        }
        _ => false,
    })
}

/// The constant name of the pattern key at `at` and the position after it: `name`, `'name'` or `['name']`.
fn const_key(tokens: &Toks, at: usize) -> Option<(&str, usize)> {
    match tokens.get(at)? {
        EvalTok::Ident(name) | EvalTok::Str(name) => Some((name, at + 1)),
        EvalTok::LBracket => const_bracket_key(tokens, at).map(|name| (name, at + 3)),
        _ => None,
    }
}

/// Whether the key at `at` is computed from anything but one string or number.
fn is_computed_key(tokens: &Toks, at: usize) -> bool {
    find_matching_bracket_end(tokens, at)
        .filter(|&end| tokens.get(end) == Some(&EvalTok::Colon))
        .is_some_and(|end| {
            end != at + 3 || !matches!(tokens[at + 1], EvalTok::Str(_) | EvalTok::Num)
        })
}

/// Whether the code hands a host object on: uses one as a value anywhere but to the right of `in` or as the whole
/// value of a `const` or `let` name that is only read from, which the alias rules follow.
fn hands_on_host(tokens: &Toks, aliases: &SensitiveAliases, hosts: &HostValues) -> bool {
    if !hosts.within(0, tokens.len()) {
        return false;
    }
    let passed_on: HashSet<&str> = (0..tokens.len())
        .filter(|&i| stands_alone(tokens, i, i + 1))
        .filter_map(|i| ident_at(tokens, i))
        .collect();
    (0..tokens.len()).any(|i| {
        let word = |back: usize| i.checked_sub(back).and_then(|p| ident_at(tokens, p));
        let dotted = |back: usize| i.checked_sub(back).is_some_and(|p| is_dot(tokens.get(p)));
        if !hosts.within(i, i + 1) || (word(1) == Some("in") && !dotted(2)) {
            return false;
        }
        let declared = i > 0
            && tokens[i - 1] == EvalTok::Eq
            && word(2).is_some_and(|name| !passed_on.contains(name))
            && matches!(word(3), Some("const" | "let"))
            && !dotted(4);
        !declared
            || walk_host_chain(tokens, i, tokens.len(), aliases, None, None).cur
                != operand_end(tokens, i)
    })
}

/// What a "{" or "[" is as a destructuring pattern.
#[derive(Clone, Copy, Default)]
struct Pattern {
    is_pattern: bool,
    /// The pattern reads a host object whatever else the code does.
    holds_host: bool,
    parameter: bool,
}

/// Judges the "{" or "[" at `open`. `groups` holds the answers for the groups around it.
fn pattern_at(
    tokens: &Toks,
    open: usize,
    groups: &[Pattern],
    aliases: &SensitiveAliases,
    hosts: &HostValues,
    hands_on: &dyn Fn() -> bool,
) -> Pattern {
    let mut found = Pattern::default();
    let Some(end) =
        find_matching_brace_end(tokens, open).or_else(|| find_matching_bracket_end(tokens, open))
    else {
        return found;
    };
    let next = tokens.get(end);
    if next == Some(&EvalTok::Eq) || ident_at(tokens, end) == Some("of") {
        found.is_pattern = true;
        let mut stop = operand_end(tokens, end + 1);
        // Text after a value may be a tag's template: the expression goes on.
        while matches!(tokens.get(stop), Some(EvalTok::Str(_))) {
            stop = operand_end(tokens, stop + 1);
        }
        found.holds_host = hosts.within(end + 1, stop);
    }
    let Some(parent) = find_opening_delim(tokens, open) else {
        return found;
    };
    let before = &tokens[open - 1];
    let around = groups[parent];
    if around.is_pattern {
        let under_host_key = *before == EvalTok::Colon && {
            let key_at = if tokens[open - 2] == EvalTok::RBracket {
                open.saturating_sub(4)
            } else {
                open - 2
            };
            const_key(tokens, key_at)
                .is_some_and(|(key, _)| WINDOW_KEYS.contains(&key) || aliases.is_host_prop(key))
        };
        if matches!(
            before,
            EvalTok::Colon | EvalTok::Comma | EvalTok::LBracket | EvalTok::Dot
        ) {
            found.is_pattern = true;
            found.holds_host |= around.holds_host || under_host_key;
            found.parameter |= around.parameter;
        }
        return found;
    }
    let after = find_matching_paren_end(tokens, parent).and_then(|close| tokens.get(close));
    if matches!(before, EvalTok::LParen | EvalTok::Comma | EvalTok::Dot)
        && matches!(next, Some(EvalTok::Comma | EvalTok::RParen | EvalTok::Eq))
        && matches!(after, Some(EvalTok::Arrow | EvalTok::LBrace))
    {
        found.is_pattern = true;
        found.parameter = true;
        let caught = parent.checked_sub(1).and_then(|p| ident_at(tokens, p)) == Some("catch");
        found.holds_host |= caught && hands_on();
    }
    found
}

/// Whether a destructuring pattern anywhere (a parameter, a `for..of` head, `catch`, an assignment, or one nested in
/// those) may take an unnamed property off a host object, or takes a key that runs text. Where a host object is
/// handed on, any pattern may receive it: calls, promises, getters and `arguments` are not followed.
pub(super) fn binds_host_key(
    tokens: &Toks,
    aliases: &SensitiveAliases,
    hosts: &HostValues,
) -> bool {
    let mut groups = vec![Pattern::default(); tokens.len()];
    let handed: OnceCell<bool> = OnceCell::new();
    let hands_on = || *handed.get_or_init(|| hands_on_host(tokens, aliases, hosts));
    let mut computed = false;
    let mut takes_host = false;
    for i in 0..tokens.len() {
        let around = find_opening_delim(tokens, i)
            .filter(|&parent| tokens[parent] == EvalTok::LBrace && at_key(tokens, i))
            .map_or(Pattern::default(), |parent| groups[parent]);
        if around.is_pattern {
            let computed_key = is_computed_key(tokens, i);
            let may_hold = || around.holds_host || (around.parameter && hands_on());
            if (around.holds_host && computed_key) || (is_spread(tokens, i + 3) && may_hold()) {
                return true;
            }
            computed |= computed_key;
            if let Some((key, next)) = const_key(tokens, i)
                && match tokens.get(next) {
                    Some(EvalTok::Colon) => tokens.get(next + 1) != Some(&EvalTok::LBrace),
                    Some(EvalTok::Comma | EvalTok::RBrace | EvalTok::Eq) => true,
                    _ => false,
                }
            {
                if CODE_KEYS.contains(&key) || (key == "credentials" && may_hold()) {
                    return true;
                }
                takes_host |= HOST_KEYS.contains(&key);
            }
        }
        if matches!(tokens[i], EvalTok::LBrace | EvalTok::LBracket) {
            groups[i] = pattern_at(tokens, i, &groups, aliases, hosts, &hands_on);
        }
    }
    computed && (takes_host || hands_on())
}
