//! The evaluate guard for `evaluate` and `waitForFunction`: an O(N) JS tokenizer + alias/dynamic
//! member analyzer that refuses expressions reading or modifying browser cookies, Web Storage,
//! IndexedDB, Cache Storage, `navigator.credentials`, or `performance.getEntries*` (including
//! object aliasing, container/function return flow, template-literal and dynamic bracket
//! obfuscation, reflection, and dynamic eval).

mod aliases;
#[cfg(test)]
mod tests;
mod tokenizer;

use self::aliases::{
    HostKind, Toks, build_sensitive_target_prefix, classify_host_expr, collect_sensitive_aliases,
    ends_value, find_expr_end, find_matching_brace_end, find_matching_bracket_end,
    find_matching_paren_end, is_dot, match_method_after, match_simple_member_name, skip_opt_dot,
    slice_mentions_sensitive_target, split_top_level_args, walk_host_chain,
};
use self::tokenizer::{EvalTok, tokenize_js_for_cookie_guard};
use std::collections::{HashMap, HashSet};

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
/// Code-running globals reached by name through a member or a constant key (`window['ev'+'al']`).
const CODE_SINK_KEYS: &[&str] = &[
    "eval",
    "Function",
    "setTimeout",
    "setInterval",
    "execScript",
];
/// String literals are read as code this many levels deep (`eval("eval('document.cookie')")`), every
/// string whatever it holds: text a tokenizer mistake swallowed into a string is judged too.
const MAX_STRING_DEPTH: u8 = 2;
/// How many levels of regular-expression bodies the guard reads as code (a body's own regular
/// expressions are the second level); an expression nested deeper is refused.
const MAX_REGEX_DEPTH: u8 = 2;

/// Prefix counts of string tokens in targets, so range checks cost O(1) however deeply calls nest.
fn build_str_prefix(tokens: &Toks, targets: &[&str]) -> Vec<u32> {
    let mut prefix = vec![0u32; tokens.len() + 1];
    for (i, tok) in tokens.iter().enumerate() {
        let hit = matches!(tok, EvalTok::Str(s) if targets.contains(&s.as_str()));
        prefix[i + 1] = prefix[i] + u32::from(hit);
    }
    prefix
}

fn slice_contains_any_str(prefix: &[u32], start: usize, end: usize) -> bool {
    let hi = end.min(prefix.len().saturating_sub(1));
    hi > start && prefix[hi] > prefix[start]
}

fn is_safe_const_string_slice(tokens: &Toks, start: usize, end: usize, blocked: &[&str]) -> bool {
    end == start + 1
        && matches!(tokens.get(start), Some(EvalTok::Str(s)) if !blocked.contains(&s.as_str()))
}

fn matches_cookie_member_access(tokens: &Toks, pos: usize) -> bool {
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
    tokens: &Toks,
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

fn matches_global_sensitive_chain(tokens: &Toks, pos: usize) -> bool {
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

fn is_sensitive_host_member_blocked(tokens: &Toks, pos: usize, kind: HostKind) -> bool {
    match kind {
        HostKind::Doc => matches_cookie_member_access(tokens, pos),
        HostKind::Global => matches_global_sensitive_chain(tokens, pos),
        HostKind::Nav => matches_member_in_set(tokens, pos, &["credentials"], true, false),
        HostKind::Perf => matches_member_in_set(tokens, pos, BLOCKED_PERF_METHODS, true, false),
    }
}

/// The constant string a `[` at `open` indexes with (the tokenizer folds `'ev' + 'al'`).
fn const_bracket_key(tokens: &Toks, open: usize) -> Option<&str> {
    let end = find_matching_bracket_end(tokens, open)?;
    match (end == open + 3, tokens.get(open + 1)) {
        (true, Some(EvalTok::Str(key))) => Some(key.as_str()),
        _ => None,
    }
}

/// Stores read through a member or a constant key on any value the analysis cannot prove is a plain
/// local object.
const STORE_MEMBERS: &[&str] = &[
    "cookie",
    "cookieStore",
    "localStorage",
    "sessionStorage",
    "indexedDB",
    "caches",
];
/// Timers that run a string as code when they are given one.
const TEXT_TIMERS: &[&str] = &["setTimeout", "setInterval", "execScript"];

fn ident_at(tokens: &Toks, pos: usize) -> Option<&str> {
    match tokens.get(pos) {
        Some(EvalTok::Ident(name)) => Some(name.as_str()),
        _ => None,
    }
}

/// Whether the object literal opening at `open` holds data only: keys, strings, numbers, `true`,
/// `false`, `null`, `undefined` and nested arrays or objects of those (no spread, no value
/// that could be a window).
fn is_data_literal(tokens: &Toks, open: usize) -> bool {
    let Some(end) = find_matching_brace_end(tokens, open) else {
        return false;
    };
    (open + 1..end.saturating_sub(1)).all(|p| match &tokens[p] {
        EvalTok::Str(_)
        | EvalTok::Num
        | EvalTok::Colon
        | EvalTok::Comma
        | EvalTok::LBracket
        | EvalTok::RBracket
        | EvalTok::LBrace
        | EvalTok::RBrace => true,
        EvalTok::Ident(word) => {
            tokens.get(p + 1) == Some(&EvalTok::Colon)
                || matches!(word.as_str(), "true" | "false" | "null" | "undefined")
        }
        _ => false,
    })
}

/// Whether the `{...}` group opening at `open` names a blocked store (or `getEntries*`) as a key,
/// shorthand or `key:` or a constant computed key, at its own level (an object pattern or literal).
fn names_store_key(tokens: &Toks, open: usize) -> bool {
    let Some(end) = find_matching_brace_end(tokens, open) else {
        return true;
    };
    let blocked = |key: &str| STORE_MEMBERS.contains(&key) || BLOCKED_PERF_METHODS.contains(&key);
    let mut depth = 0usize;
    for p in open + 1..end.saturating_sub(1) {
        match &tokens[p] {
            EvalTok::LBrace | EvalTok::LBracket | EvalTok::LParen | EvalTok::TmplStart => {
                if depth == 0
                    && tokens[p] == EvalTok::LBracket
                    && const_bracket_key(tokens, p).is_some_and(blocked)
                    && find_matching_bracket_end(tokens, p)
                        .is_some_and(|after| tokens.get(after) == Some(&EvalTok::Colon))
                {
                    return true;
                }
                depth += 1;
            }
            EvalTok::RBrace | EvalTok::RBracket | EvalTok::RParen | EvalTok::TmplEnd => {
                depth = depth.saturating_sub(1);
            }
            EvalTok::Ident(key) | EvalTok::Str(key) if depth == 0 && blocked(key) => {
                let next = tokens.get(p + 1);
                let prev = tokens.get(p - 1);
                let as_key = next == Some(&EvalTok::Colon);
                let shorthand = matches!(prev, Some(EvalTok::LBrace | EvalTok::Comma))
                    && matches!(next, Some(EvalTok::Comma | EvalTok::RBrace | EvalTok::Eq));
                if as_key || shorthand {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// Whether the `{` at `open` opens a block: after a `)` (a function, `if` or `catch` body), `=>`,
/// `else`, `do`, `try` or `finally`. A pattern or object literal never follows those, and each
/// `{` inside the block is judged on its own, so `if (x) { cookie = 'present' }` assigns a local.
fn opens_block(tokens: &Toks, open: usize) -> bool {
    let Some(before) = open.checked_sub(1) else {
        return false;
    };
    match tokens.get(before) {
        Some(EvalTok::RParen | EvalTok::Arrow) => true,
        Some(EvalTok::Ident(word)) => {
            matches!(word.as_str(), "else" | "do" | "try" | "finally")
                && !(before > 0 && is_dot(tokens.get(before - 1)))
        }
        _ => false,
    }
}

/// Whether a string is a `javascript:` URL as a URL parser reads it: leading C0 controls and
/// spaces dropped, tabs and line breaks anywhere removed, the scheme in any case.
fn is_javascript_url(text: &str) -> bool {
    let scheme: String = text
        .trim_start_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .take(11)
        .collect();
    scheme.eq_ignore_ascii_case("javascript:")
}

/// Identifiers bound once by `const NAME = {...}` to a data-only literal ([is_data_literal]) and
/// never re-bound, assigned, passed, destructured or taken as a parameter: plain local objects, whose
/// `cfg.localStorage` field reads nothing (R1 P2-1). An expression that touches a prototype
/// (`__proto__`, `setPrototypeOf`) has none: a window as prototype makes any object one.
fn plain_const_objects(tokens: &Toks) -> HashSet<&str> {
    let touches_prototype = tokens.iter().any(|tok| {
        matches!(tok, EvalTok::Ident(word) | EvalTok::Str(word)
            if word == "__proto__" || word == "setPrototypeOf")
    });
    if touches_prototype {
        return HashSet::new();
    }
    let mut declared: HashMap<&str, usize> = HashMap::new();
    let mut tainted: HashSet<&str> = HashSet::new();
    for i in 0..tokens.len() {
        let Some(name) = ident_at(tokens, i) else {
            continue;
        };
        let prev = i.checked_sub(1).and_then(|p| tokens.get(p));
        if is_dot(prev) {
            continue;
        }
        let prev_word = i.checked_sub(1).and_then(|p| ident_at(tokens, p));
        if prev_word == Some("const")
            && tokens.get(i + 1) == Some(&EvalTok::Eq)
            && tokens.get(i + 2) == Some(&EvalTok::LBrace)
            && is_data_literal(tokens, i + 2)
        {
            *declared.entry(name).or_default() += 1;
            continue;
        }
        let rebinds = matches!(
            prev,
            Some(EvalTok::LParen | EvalTok::Comma | EvalTok::LBracket | EvalTok::LBrace)
        ) || matches!(
            prev_word,
            Some("let" | "var" | "const" | "function" | "class" | "catch" | "of" | "in")
        ) || matches!(
            tokens.get(i + 1),
            Some(EvalTok::Eq | EvalTok::Arrow | EvalTok::Colon)
        );
        if rebinds {
            tainted.insert(name);
        }
    }
    declared
        .into_iter()
        .filter(|(name, count)| *count == 1 && !tainted.contains(name))
        .map(|(name, _)| name)
        .collect()
}

/// Whether a function literal starts at `s`: `function`, `async`, `x =>` or `(...) =>`.
fn is_function_literal_at(tokens: &Toks, s: usize) -> bool {
    match tokens.get(s) {
        Some(EvalTok::Ident(word)) if word == "function" || word == "async" => true,
        Some(EvalTok::Ident(_)) => tokens.get(s + 1) == Some(&EvalTok::Arrow),
        Some(EvalTok::LParen) => find_matching_paren_end(tokens, s)
            .is_some_and(|after| tokens.get(after) == Some(&EvalTok::Arrow)),
        _ => false,
    }
}

/// How often each name is bound: parameter lists (of arrows, `function`s and `catch`), single arrow
/// parameters, `function NAME`, `const` / `let` / `var` / `class` names and the names inside a
/// declared pattern. Identifiers in a default value count too, which only fails closed.
fn binding_counts(tokens: &Toks) -> HashMap<&str, usize> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for i in 0..tokens.len() {
        let prev_word = i.checked_sub(1).and_then(|p| ident_at(tokens, p));
        let dotted = i > 0 && is_dot(tokens.get(i - 1));
        let group_end = match &tokens[i] {
            EvalTok::Ident(name) => {
                if !dotted
                    && (tokens.get(i + 1) == Some(&EvalTok::Arrow)
                        || matches!(
                            prev_word,
                            Some("function" | "const" | "let" | "var" | "class")
                        ))
                {
                    *counts.entry(name.as_str()).or_default() += 1;
                }
                None
            }
            EvalTok::LParen => find_matching_paren_end(tokens, i).filter(|&end| {
                let named_function = i >= 2
                    && ident_at(tokens, i - 1).is_some()
                    && ident_at(tokens, i - 2) == Some("function");
                tokens.get(end) == Some(&EvalTok::Arrow)
                    || matches!(prev_word, Some("function" | "catch"))
                    || named_function
            }),
            EvalTok::LBrace if matches!(prev_word, Some("const" | "let" | "var")) => {
                find_matching_brace_end(tokens, i)
            }
            EvalTok::LBracket if matches!(prev_word, Some("const" | "let" | "var")) => {
                find_matching_bracket_end(tokens, i)
            }
            _ => None,
        };
        if let Some(end) = group_end {
            for p in i + 1..end.saturating_sub(1) {
                if let Some(name) = ident_at(tokens, p)
                    && !is_dot(tokens.get(p - 1))
                    && tokens.get(p + 1) != Some(&EvalTok::Colon)
                {
                    *counts.entry(name).or_default() += 1;
                }
            }
        }
    }
    counts
}

/// Identifiers a timer may take as its callback: the parameters of a `new Promise(...)` executor,
/// names declared by `function NAME(`, and a `const NAME = <function literal>`, each bound exactly
/// once in the expression ([binding_counts]: a parameter that shadows one, as in
/// `(function (f) { setTimeout(f) })(text)`, disqualifies it) and never assigned again.
fn timer_callbacks(tokens: &Toks) -> HashSet<&str> {
    let mut names: HashSet<&str> = HashSet::new();
    for i in 0..tokens.len() {
        if ident_at(tokens, i) == Some("const")
            && let Some(name) = ident_at(tokens, i + 1)
            && tokens.get(i + 2) == Some(&EvalTok::Eq)
            && is_function_literal_at(tokens, i + 3)
        {
            names.insert(name);
        }
        if ident_at(tokens, i) == Some("function")
            && let Some(name) = ident_at(tokens, i + 1)
            && tokens.get(i + 2) == Some(&EvalTok::LParen)
        {
            names.insert(name);
        }
        if ident_at(tokens, i) != Some("new")
            || ident_at(tokens, i + 1) != Some("Promise")
            || tokens.get(i + 2) != Some(&EvalTok::LParen)
        {
            continue;
        }
        let start = i + 3;
        let params_open = match tokens.get(start) {
            Some(EvalTok::Ident(name)) if tokens.get(start + 1) == Some(&EvalTok::Arrow) => {
                names.insert(name.as_str());
                continue;
            }
            Some(EvalTok::LParen) => start,
            Some(EvalTok::Ident(word))
                if (word == "function" || word == "async")
                    && tokens.get(start + 1) == Some(&EvalTok::LParen) =>
            {
                start + 1
            }
            _ => continue,
        };
        if let Some(args) = split_top_level_args(tokens, params_open) {
            for (s, e) in args {
                if e == s + 1
                    && let Some(name) = ident_at(tokens, s)
                {
                    names.insert(name);
                }
            }
        }
    }
    let counts = binding_counts(tokens);
    names.retain(|name| counts.get(name) == Some(&1));
    for i in 0..tokens.len() {
        let prev_word = i.checked_sub(1).and_then(|p| ident_at(tokens, p));
        if let Some(name) = ident_at(tokens, i)
            && tokens.get(i + 1) == Some(&EvalTok::Eq)
            && !matches!(prev_word, Some("const" | "let" | "var"))
        {
            names.remove(name);
        }
    }
    names
}

/// Whether a timer named at `at` may run text: used as a value (`(0, setTimeout)`, `const t =
/// setTimeout`), or called with a first argument other than a function literal or a known callback.
fn timer_runs_text(tokens: &Toks, at: usize, callbacks: &HashSet<&str>, in_string: bool) -> bool {
    if tokens.get(at + 1) != Some(&EvalTok::LParen) {
        let prev_word = at.checked_sub(1).and_then(|p| ident_at(tokens, p));
        return !in_string
            && tokens.get(at + 1) != Some(&EvalTok::Colon)
            && prev_word != Some("typeof");
    }
    let Some(args) = split_top_level_args(tokens, at + 1) else {
        return true;
    };
    let Some(&(s, e)) = args.first() else {
        return false;
    };
    let function_literal = is_function_literal_at(tokens, s);
    let known_callback = e == s + 1 && ident_at(tokens, s).is_some_and(|n| callbacks.contains(n));
    !(function_literal || known_callback)
}

/// Rules that need no alias analysis (P15-1 probe and review round 1, 2026-12-12). In code
/// (`depth` 0):
/// - a blocked store (`cookie`, `cookieStore`, `localStorage`, `sessionStorage`, `indexedDB`, `caches`)
///   read through a member or a constant key on any value but a plain local object
///   ([plain_const_objects]): `arguments[0].localStorage`, `o['d']['cookie']`, `getW().caches`; and
///   `.navigator.credentials` / `.performance.getEntries*` on any value (`this` and `opener` are
///   windows for the alias analysis, [aliases::GLOBAL_HOSTS]);
/// - code run from a value the analysis cannot read: a bare `eval`, `Function` as a value or member,
///   a code-running global by constant key (`window['ev'+'al']`), `import(...)`, a `javascript:` URL,
///   and timers used as values or given anything but a function ([timer_runs_text]).
///
/// Everywhere: `__lookupGetter__` / `__lookupSetter__` with a blocked name, a timer called with
/// text, and every string literal that names a blocked API is read as code itself
/// ([MAX_STRING_DEPTH] levels).
fn blocks_without_aliases(tokens: &Toks, depth: u8, regex_depth: u8) -> bool {
    let in_string = depth > 0;
    let plain = plain_const_objects(tokens);
    let callbacks = timer_callbacks(tokens);
    // The value a member access starting at `access` (a dot or a bracket) reads from is a plain local
    // object named directly (not a member of something else).
    let base_is_plain = |access: usize| {
        access.checked_sub(1).is_some_and(|base| {
            ident_at(tokens, base).is_some_and(|n| plain.contains(n))
                && !(base > 0 && is_dot(tokens.get(base - 1)))
        })
    };
    let member_of = |access: usize, host: &str| {
        access >= 2 && ident_at(tokens, access - 1) == Some(host) && is_dot(tokens.get(access - 2))
    };
    let (mut lookup, mut reflect_name) = (false, false);
    for i in 0..tokens.len() {
        let preceded_by_dot = i > 0 && is_dot(tokens.get(i - 1));
        match &tokens[i] {
            EvalTok::Ident(id)
                if !in_string
                    && preceded_by_dot
                    && ends_value(tokens, i - 1)
                    && ((STORE_MEMBERS.contains(&id.as_str()) && !base_is_plain(i - 1))
                        || (id == "credentials" && member_of(i - 1, "navigator"))
                        || (BLOCKED_PERF_METHODS.contains(&id.as_str())
                            && member_of(i - 1, "performance"))) =>
            {
                return true;
            }
            EvalTok::LBracket if !in_string => {
                let access = if tokens.get(i.wrapping_sub(1)) == Some(&EvalTok::OptDot) {
                    i - 1
                } else {
                    i
                };
                if !ends_value(tokens, access) {
                    continue;
                }
                let blocked = const_bracket_key(tokens, i).is_some_and(|key| {
                    CODE_SINK_KEYS.contains(&key)
                        || (STORE_MEMBERS.contains(&key) && !base_is_plain(access))
                        || (key == "credentials" && member_of(access, "navigator"))
                        || (BLOCKED_PERF_METHODS.contains(&key) && member_of(access, "performance"))
                });
                if blocked {
                    return true;
                }
            }
            EvalTok::Ident(id)
                if !in_string && id == "eval" && tokens.get(i + 1) != Some(&EvalTok::Colon) =>
            {
                return true;
            }
            EvalTok::Ident(id)
                if !in_string
                    && id == "Function"
                    && tokens.get(i + 1) != Some(&EvalTok::Colon)
                    && (preceded_by_dot
                        || (!is_dot(tokens.get(i + 1))
                            && i.checked_sub(1).and_then(|p| ident_at(tokens, p))
                                != Some("instanceof"))) =>
            {
                return true;
            }
            EvalTok::Ident(id)
                if !in_string
                    && id == "import"
                    && !preceded_by_dot
                    && tokens.get(i + 1) == Some(&EvalTok::LParen) =>
            {
                return true;
            }
            // A PerformanceObserver hands back the entries `performance.getEntries*` is refused for.
            EvalTok::Ident(id) if !in_string && id == "PerformanceObserver" => return true,
            // Destructuring reads a store as surely as a member: `(({cookie}) => cookie)(document)`,
            // `const [{cookie}] = [document]`, `catch ({cookie})`. A data-only object literal
            // (`{ cookie: 'accepted' }`) holds no value to read from.
            EvalTok::LBrace
                if !in_string
                    && !opens_block(tokens, i)
                    && names_store_key(tokens, i)
                    && !is_data_literal(tokens, i) =>
            {
                return true;
            }
            EvalTok::Ident(id)
                if TEXT_TIMERS.contains(&id.as_str())
                    && timer_runs_text(tokens, i, &callbacks, in_string) =>
            {
                return true;
            }
            EvalTok::Ident(id) if id == "__lookupGetter__" || id == "__lookupSetter__" => {
                lookup = true;
            }
            EvalTok::Str(text) => {
                if BLOCKED_REFLECT_PROPS.contains(&text.as_str()) {
                    reflect_name = true;
                }
                if !in_string && is_javascript_url(text) {
                    return true;
                }
                if depth < MAX_STRING_DEPTH && is_blocked_at_depth(text, depth + 1, regex_depth) {
                    return true;
                }
            }
            _ => {}
        }
    }
    lookup && reflect_name
}

pub(crate) fn is_blocked_cookie_evaluate_expression(expression: &str) -> bool {
    is_blocked_at_depth(expression, 0, 0)
}

/// [is_blocked_cookie_evaluate_expression] for code (`depth` 0) or a string literal's text read as
/// code (`depth` 1 or more). In a string a bare blocked global counts only when it is used as a
/// value (`localStorage.getItem`), so prose such as "No caches found" stays allowed.
///
/// `regex_depth` counts the regular-expression bodies the text sits in: each body the tokenizer
/// reads is judged as code at the same `depth` too, because should V8 read a division where the
/// tokenizer read a regular expression (a token it misreads), that body runs
/// (`x++ /(c = document.cookie)/ 1`).
fn is_blocked_at_depth(expression: &str, depth: u8, regex_depth: u8) -> bool {
    if expression.is_empty() {
        return false;
    }
    let tokenized = tokenize_js_for_cookie_guard(expression);
    // A `/` V8 may read as a regular expression that would hide text from this tokenizer.
    if tokenized.ambiguous_regex {
        return true;
    }
    for body in &tokenized.regex_bodies {
        if regex_depth >= MAX_REGEX_DEPTH || is_blocked_at_depth(body, depth, regex_depth + 1) {
            return true;
        }
    }
    let tokens = Toks::new(tokenized.tokens);
    if blocks_without_aliases(&tokens, depth, regex_depth) {
        return true;
    }
    let in_string = depth > 0;
    let aliases = collect_sensitive_aliases(&tokens);
    let sensitive = build_sensitive_target_prefix(&tokens, &aliases);
    let reflect_strs = build_str_prefix(&tokens, BLOCKED_REFLECT_PROPS);
    let is_blocked_at =
        |pos: usize, kind: HostKind| is_sensitive_host_member_blocked(&tokens, pos, kind);

    for i in 0..tokens.len() {
        let preceded_by_dot = i > 0 && is_dot(tokens.get(i - 1));
        // Container flow: walk the member/call/index chain from every expression start and check
        // each step (`[document].at(0).cookie`, `arr.slice(0, 1)[0].cookie`, `[window].pop().localStorage`).
        let chain_start = match tokens.get(i) {
            Some(EvalTok::Ident(_)) => true,
            Some(EvalTok::LBracket | EvalTok::LParen) => !ends_value(&tokens, i),
            _ => false,
        };
        if !preceded_by_dot
            && chain_start
            && walk_host_chain(
                &tokens,
                i,
                tokens.len(),
                &aliases,
                Some(&is_blocked_at),
                None,
            )
            .blocked
        {
            return true;
        }
        match &tokens[i] {
            EvalTok::Ident(id)
                if BLOCKED_GLOBALS.contains(&id.as_str())
                    && !preceded_by_dot
                    && tokens.get(i + 1) != Some(&EvalTok::Colon)
                    && (!in_string
                        || matches!(
                            tokens.get(i + 1),
                            Some(
                                EvalTok::Dot
                                    | EvalTok::OptDot
                                    | EvalTok::LBracket
                                    | EvalTok::LParen
                            )
                        )) =>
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
                        if slice_mentions_sensitive_target(&sensitive, i + 2, w_end - 1) =>
                    {
                        return true;
                    }
                    _ => {}
                }
            }
            EvalTok::Ident(id)
                if !preceded_by_dot
                    && tokens.get(i + 1) == Some(&EvalTok::LParen)
                    && let Some(fn_kind) = aliases.fn_kind(id.as_str())
                    && let Some(close) = find_matching_paren_end(&tokens, i + 1)
                    && is_sensitive_host_member_blocked(&tokens, close, fn_kind) =>
            {
                return true;
            }
            EvalTok::Ident(id)
                if !preceded_by_dot
                    && is_dot(tokens.get(i + 1))
                    && matches!(tokens.get(i + 2), Some(EvalTok::Ident(m)) if m == "get" || m == "at" || m == "pop" || m == "shift")
                    && tokens.get(i + 3) == Some(&EvalTok::LParen)
                    && let Some(ck) = aliases.var_kind(id.as_str())
                    && let Some(close) = find_matching_paren_end(&tokens, i + 3)
                    && is_sensitive_host_member_blocked(&tokens, close, ck) =>
            {
                return true;
            }
            EvalTok::Ident(id)
                if !preceded_by_dot
                    && tokens.get(i + 1) == Some(&EvalTok::LBracket)
                    && let Some(ck) = aliases.var_kind(id.as_str())
                    && ck != HostKind::Doc
                    && let Some(b_end) = find_matching_bracket_end(&tokens, i + 1)
                    && is_sensitive_host_member_blocked(&tokens, b_end, ck) =>
            {
                return true;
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
                        && slice_mentions_sensitive_target(&sensitive, i + 1, close - 1)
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
                    && slice_mentions_sensitive_target(&sensitive, proto_paren + 1, after_paren - 1)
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
                        && slice_contains_any_str(&reflect_strs, k_s, k_e)
                    {
                        return true;
                    }
                    if let Some(&(t_s, t_e)) = args.first()
                        && slice_mentions_sensitive_target(&sensitive, t_s, t_e)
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
                    && slice_mentions_sensitive_target(&sensitive, proto_paren + 1, after_paren - 1)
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
                        && slice_contains_any_str(&reflect_strs, k_s, k_e)
                    {
                        return true;
                    }
                    if let Some(&(t_s, t_e)) = args.first()
                        && slice_mentions_sensitive_target(&sensitive, t_s, t_e)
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
                                &sensitive,
                                open_paren + 1,
                                after - 1,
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
            // Object destructuring: only a pattern followed by "=" is scanned, so nested object
            // literals are never rescanned.
            EvalTok::LBrace
                if let Some(pattern_end) = find_matching_brace_end(&tokens, i)
                    && tokens.get(pattern_end) == Some(&EvalTok::Eq) =>
            {
                let mut saw_cookie = false;
                let mut saw_global_blocked = false;
                let mut saw_credentials = false;
                let mut saw_perf = false;
                let mut saw_dynamic_or_rest = false;
                let j = pattern_end - 1;
                for p in (i + 1)..j {
                    match &tokens[p] {
                        EvalTok::LBracket => {
                            let is_const_str =
                                find_matching_bracket_end(&tokens, p).is_some_and(|b_end| {
                                    b_end == p + 3
                                        && matches!(tokens.get(p + 1), Some(EvalTok::Str(_)))
                                });
                            if !is_const_str {
                                saw_dynamic_or_rest = true;
                            }
                        }
                        EvalTok::Dot
                            if tokens.get(p + 1) == Some(&EvalTok::Dot)
                                && tokens.get(p + 2) == Some(&EvalTok::Dot) =>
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
                }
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
            _ => {}
        }
    }
    // Nesting deeper than MAX_HOST_NESTING classified groups was not fully analyzed: refuse it.
    aliases.too_deep()
}
