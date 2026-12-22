//! Evaluate guard rules for code that leaves the page or reads a host object wholesale: network APIs,
//! `Proxy`, script elements, objects made from a host prototype and the enumeration of a window, document,
//! navigator or performance object. They judge code only: text that mentions `fetch` stays readable.

use super::aliases::{
    SensitiveAliases, Toks, classify_host_expr, find_expr_end, is_dot, match_method_after,
    match_simple_member_name, skip_opt_dot, split_top_level_args,
};
use super::tokenizer::EvalTok;
use super::{const_bracket_key, ident_at};

/// APIs that open a connection, and `Proxy`, whose traps hand out whatever they wrap under another name.
pub(super) const NETWORK_APIS: &[&str] = &[
    "fetch",
    "XMLHttpRequest",
    "sendBeacon",
    "WebSocket",
    "EventSource",
    "Proxy",
];
const ELEMENT_FACTORIES: &[&str] = &["createElement", "createElementNS"];
/// Methods that copy, list or inherit the properties of the object they are given.
const HOST_READERS: &[&str] = &[
    "entries",
    "values",
    "getOwnPropertyNames",
    "getOwnPropertySymbols",
    "ownKeys",
    "assign",
    "create",
    "setPrototypeOf",
];

fn is_api(name: &str) -> bool {
    NETWORK_APIS.contains(&name) || ELEMENT_FACTORIES.contains(&name)
}

/// Whether the token at `pos` starts something a pattern key can bind to or an object can carry on: not a
/// plain string, number, `true`, `false`, `null` or `undefined`.
fn binds_or_carries(tokens: &Toks, pos: usize) -> bool {
    match tokens.get(pos) {
        Some(EvalTok::Str(_) | EvalTok::Num) => false,
        Some(EvalTok::Ident(word)) => {
            !matches!(word.as_str(), "true" | "false" | "null" | "undefined")
        }
        _ => true,
    }
}

/// Whether the token before `pos` puts it at the start of an object key.
fn at_key(tokens: &Toks, pos: usize) -> bool {
    pos > 0 && matches!(tokens.get(pos - 1), Some(EvalTok::LBrace | EvalTok::Comma))
}

/// Whether the `createElement` / `createElementNS` whose name ends before `after` may make a script: called
/// with a constant other tag it may not; a computed tag, or the method used as a value, may.
fn may_create_script(tokens: &Toks, name: &str, after: usize) -> bool {
    let open = skip_opt_dot(tokens, after);
    if tokens.get(open) != Some(&EvalTok::LParen) {
        return true;
    }
    let Some(args) = split_top_level_args(tokens, open) else {
        return true;
    };
    let tag = usize::from(name == "createElementNS");
    match args.get(tag) {
        None => args.iter().any(|&(s, _)| is_dot(tokens.get(s))),
        Some(&(s, e)) => match tokens.get(s) {
            Some(EvalTok::Str(text)) if e == s + 1 => {
                let local = text.rsplit(':').next().unwrap_or(text);
                local.trim().eq_ignore_ascii_case("script")
            }
            _ => true,
        },
    }
}

/// The rules that need no alias analysis. `base_is_plain` answers whether the member access starting at a
/// token reads from a plain local object, whose `cfg.fetch` field is only data.
pub(super) fn uses_blocked_api(tokens: &Toks, base_is_plain: &dyn Fn(usize) -> bool) -> bool {
    for i in 0..tokens.len() {
        let dotted = i > 0 && is_dot(tokens.get(i - 1));
        match &tokens[i] {
            EvalTok::Ident(name) if is_api(name) => {
                if dotted && base_is_plain(i - 1) {
                    continue;
                }
                if !dotted && at_key(tokens, i) && tokens.get(i + 1) == Some(&EvalTok::Colon) {
                    if binds_or_carries(tokens, i + 2) {
                        return true;
                    }
                    continue;
                }
                if NETWORK_APIS.contains(&name.as_str()) || may_create_script(tokens, name, i + 1) {
                    return true;
                }
            }
            // `{'fetch': f}`
            EvalTok::Str(name)
                if is_api(name)
                    && at_key(tokens, i)
                    && tokens.get(i + 1) == Some(&EvalTok::Colon)
                    && binds_or_carries(tokens, i + 2) =>
            {
                return true;
            }
            EvalTok::LBracket => {
                let Some(name) = const_bracket_key(tokens, i).filter(|name| is_api(name)) else {
                    continue;
                };
                let access = if i > 0 && tokens.get(i - 1) == Some(&EvalTok::OptDot) {
                    i - 1
                } else {
                    i
                };
                if at_key(tokens, i) && tokens.get(i + 3) == Some(&EvalTok::Colon) {
                    // `{['fetch']: f}`
                    if binds_or_carries(tokens, i + 4) {
                        return true;
                    }
                } else if reads_member(tokens, access)
                    && !base_is_plain(access)
                    && (NETWORK_APIS.contains(&name) || may_create_script(tokens, name, i + 3))
                {
                    return true;
                }
            }
            EvalTok::Ident(name) if name == "Object" => {
                // `Object.create(null)` is a plain dictionary; any other prototype may be a host object.
                let Some((method, open)) = match_simple_member_name(tokens, i + 1) else {
                    continue;
                };
                if method != "create" {
                    continue;
                }
                let from_null = tokens.get(open) == Some(&EvalTok::LParen)
                    && ident_at(tokens, open + 1) == Some("null")
                    && matches!(tokens.get(open + 2), Some(EvalTok::RParen | EvalTok::Comma));
                if !from_null {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// Whether the bracket or `?.` at `access` follows a value, so it reads a member rather than opening an array.
fn reads_member(tokens: &Toks, access: usize) -> bool {
    super::ends_value(tokens, access)
        || (access > 0 && tokens.get(access - 1) == Some(&EvalTok::RBrace))
}

/// Whether the argument (or spread argument) in `[start, end)` is itself a host object. A value read from
/// one (`window.__STATE__`, `document.querySelectorAll('a')`) is not.
fn is_host(tokens: &Toks, start: usize, end: usize, aliases: &SensitiveAliases) -> bool {
    let mut from = start;
    while from < end && is_dot(tokens.get(from)) {
        from += 1;
    }
    classify_host_expr(tokens, from, end, aliases).is_some()
}

/// Whether the code hands a host object to a method that copies, lists or inherits its properties
/// (`Object.entries(window)`, `Reflect.ownKeys(document)`), or spreads one into an object literal.
/// `names_host` says whether a host object is named anywhere: then such a method used as a value, or
/// `Object` / `Reflect` under another name, counts too, because its argument is out of sight.
pub(super) fn reads_host_wholesale(
    tokens: &Toks,
    aliases: &SensitiveAliases,
    names_host: bool,
) -> bool {
    // Whether each group open at this point is a brace.
    let mut groups: Vec<bool> = Vec::new();
    for i in 0..tokens.len() {
        match &tokens[i] {
            EvalTok::LBrace => groups.push(true),
            EvalTok::LParen | EvalTok::LBracket => groups.push(false),
            EvalTok::RBrace | EvalTok::RParen | EvalTok::RBracket => {
                groups.pop();
            }
            EvalTok::Dot
                if groups.last() == Some(&true)
                    && at_key(tokens, i)
                    && tokens.get(i + 1) == Some(&EvalTok::Dot)
                    && tokens.get(i + 2) == Some(&EvalTok::Dot)
                    && is_host(tokens, i + 3, find_expr_end(tokens, i + 3), aliases) =>
            {
                return true;
            }
            _ => {}
        }
        let called = match &tokens[i] {
            EvalTok::Ident(name) if HOST_READERS.contains(&name.as_str()) => Some(i + 1),
            EvalTok::LBracket
                if const_bracket_key(tokens, i).is_some_and(|key| HOST_READERS.contains(&key)) =>
            {
                Some(i + 3)
            }
            _ => None,
        };
        if let Some(after) = called {
            let open = skip_opt_dot(tokens, after);
            if tokens.get(open) == Some(&EvalTok::LParen) {
                let Some(args) = split_top_level_args(tokens, open) else {
                    return true;
                };
                if args.iter().any(|&(s, e)| is_host(tokens, s, e, aliases)) {
                    return true;
                }
            }
        }
        if !names_host || !matches!(ident_at(tokens, i), Some("Object" | "Reflect")) {
            continue;
        }
        if let Some(after) = match_method_after(tokens, i + 1, HOST_READERS) {
            if tokens.get(skip_opt_dot(tokens, after)) != Some(&EvalTok::LParen) {
                return true;
            }
        } else if passed_on(tokens, i) {
            return true;
        }
    }
    false
}

/// Whether the identifier at `i` is assigned, passed or returned as a value (`const O = Object`,
/// `(o => o.entries(window))(Object)`) rather than called, read from or compared.
fn passed_on(tokens: &Toks, i: usize) -> bool {
    let used = is_dot(tokens.get(i + 1))
        || matches!(tokens.get(i + 1), Some(EvalTok::LParen | EvalTok::LBracket));
    !used
        && i > 0
        && matches!(
            tokens.get(i - 1),
            Some(
                EvalTok::Eq
                    | EvalTok::LParen
                    | EvalTok::Comma
                    | EvalTok::LBracket
                    | EvalTok::Colon
                    | EvalTok::Arrow
            )
        )
}
