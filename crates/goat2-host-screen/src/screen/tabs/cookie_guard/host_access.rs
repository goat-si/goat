//! Evaluate guard rules for code that leaves the page or reads a host object wholesale: network APIs,
//! `Proxy`, script elements, objects made from a host prototype and the enumeration of a window, document,
//! navigator or performance object. They judge code only: text that mentions `fetch` stays readable.

use super::aliases::{
    SensitiveAliases, Toks, find_matching_brace_end, find_matching_bracket_end,
    find_matching_paren_end, is_dot, match_method_after, match_simple_member_name, skip_opt_dot,
    split_top_level_args, walk_host_chain,
};
use super::tokenizer::EvalTok;
use super::{const_bracket_key, ident_at};
use std::collections::HashSet;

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

/// Where the code uses a host object as a value of its own, as prefix counts over the tokens. A member read
/// from one (`window.__STATE__`, `document.querySelectorAll('a')`) is not such a use, and neither is `typeof`.
struct HostValues {
    prefix: Vec<u32>,
}

impl HostValues {
    /// Rounds of following names assigned from an expression that holds a host value
    /// (`const w = window ?? self`), which the alias analysis reads only when it is the whole expression.
    const NAME_ROUNDS: usize = 8;

    fn find(tokens: &Toks, aliases: &SensitiveAliases) -> Self {
        let mut held = vec![false; tokens.len()];
        for (i, slot) in held.iter_mut().enumerate() {
            *slot = is_host_value(tokens, i, aliases);
        }
        let mut found = Self::count(&held);
        let mut names: HashSet<&str> = HashSet::new();
        for _ in 0..Self::NAME_ROUNDS {
            let before = names.len();
            for i in 1..tokens.len() {
                if tokens.get(i) == Some(&EvalTok::Eq)
                    && let Some(name) = ident_at(tokens, i - 1)
                    && !(i > 1 && is_dot(tokens.get(i - 2)))
                    && !names.contains(name)
                    && found.within(i + 1, operand_end(tokens, i + 1))
                {
                    names.insert(name);
                }
            }
            if names.len() == before {
                break;
            }
            for (i, slot) in held.iter_mut().enumerate() {
                *slot |= ident_at(tokens, i).is_some_and(|name| names.contains(name))
                    && stands_alone(tokens, i, i + 1);
            }
            found = Self::count(&held);
        }
        found
    }

    fn count(held: &[bool]) -> Self {
        let mut prefix = vec![0u32; held.len() + 1];
        for (i, &hit) in held.iter().enumerate() {
            prefix[i + 1] = prefix[i] + u32::from(hit);
        }
        Self { prefix }
    }

    fn within(&self, start: usize, end: usize) -> bool {
        let end = end.min(self.prefix.len() - 1);
        start < end && self.prefix[end] > self.prefix[start]
    }
}

/// Whether the value in `[start, end)` is used itself: not a member name, key or arrow parameter, not under
/// `typeof`, and not read from or called.
fn stands_alone(tokens: &Toks, start: usize, end: usize) -> bool {
    let before = start.checked_sub(1);
    let next = tokens.get(end);
    !(before.is_some_and(|p| is_dot(tokens.get(p)) && !is_spread_end(tokens, p))
        || before.and_then(|p| ident_at(tokens, p)) == Some("typeof")
        || is_dot(next)
        || matches!(
            next,
            Some(EvalTok::LParen | EvalTok::LBracket | EvalTok::Arrow | EvalTok::Eq)
        )
        || (next == Some(&EvalTok::Colon) && at_key(tokens, start)))
}

/// Whether the dot at `pos` is the last of `...`.
fn is_spread_end(tokens: &Toks, pos: usize) -> bool {
    pos >= 2 && (pos - 2..=pos).all(|p| tokens.get(p) == Some(&EvalTok::Dot))
}

/// Whether the expression that starts at `i`, or the member named there, is a host object used itself.
fn is_host_value(tokens: &Toks, i: usize, aliases: &SensitiveAliases) -> bool {
    let member = i > 0 && is_dot(tokens.get(i - 1)) && !is_spread_end(tokens, i - 1);
    if member {
        // `frame.contentWindow`, whatever `frame` is.
        let next = tokens.get(i + 1);
        return ident_at(tokens, i).is_some_and(|name| aliases.is_host_prop(name))
            && !is_dot(next)
            && !matches!(
                next,
                Some(EvalTok::LParen | EvalTok::LBracket | EvalTok::Eq)
            );
    }
    let starts = match tokens.get(i) {
        Some(EvalTok::Ident(_)) => true,
        Some(EvalTok::LBracket | EvalTok::LParen) => !super::ends_value(tokens, i),
        _ => false,
    };
    if !starts {
        return false;
    }
    let walk = walk_host_chain(tokens, i, tokens.len(), aliases, None, None);
    walk.kind.is_some() && stands_alone(tokens, i, walk.cur)
}

/// The end of the expression at `start` with all its operators (`a ?? b`, `c ? a : b`): the first `,`, `;`, `=`,
/// `=>` or closer, or the first value that follows another one, which starts the next statement.
fn operand_end(tokens: &Toks, start: usize) -> usize {
    let mut i = start;
    let mut after_value = false;
    while let Some(tok) = tokens.get(i) {
        let end = match tok {
            EvalTok::LParen => find_matching_paren_end(tokens, i),
            EvalTok::LBracket => find_matching_bracket_end(tokens, i),
            EvalTok::LBrace if after_value => return i,
            EvalTok::LBrace => find_matching_brace_end(tokens, i),
            EvalTok::Comma
            | EvalTok::Semi
            | EvalTok::Eq
            | EvalTok::Arrow
            | EvalTok::RParen
            | EvalTok::RBracket
            | EvalTok::RBrace => return i,
            EvalTok::Ident(word) => {
                let member = i > start && is_dot(tokens.get(i - 1));
                if !member && matches!(word.as_str(), "in" | "instanceof") {
                    after_value = false;
                    i += 1;
                    continue;
                }
                if !member && matches!(word.as_str(), "new" | "await" | "typeof" | "void") {
                    i += 1;
                    continue;
                }
                if after_value && !member {
                    return i;
                }
                Some(i + 1)
            }
            EvalTok::Str(_) | EvalTok::Num if after_value => return i,
            EvalTok::Str(_) | EvalTok::Num => Some(i + 1),
            _ => {
                after_value = false;
                i += 1;
                continue;
            }
        };
        let Some(end) = end else {
            return tokens.len();
        };
        after_value = true;
        i = end;
    }
    i
}

/// Whether the code hands a host object to a method that copies, lists or inherits its properties
/// (`Object.entries(window)`, `Reflect.ownKeys(document)`), alone or as one operand (`window ?? {}`), to a method
/// whose name is computed (`Object[m](window)`), spreads one into an object literal or makes one a prototype.
/// `names_host` says whether a host object is named anywhere: then such a method used as a value, or
/// `Object` / `Reflect` under another name or read by a computed key, counts too.
pub(super) fn reads_host_wholesale(
    tokens: &Toks,
    aliases: &SensitiveAliases,
    names_host: bool,
) -> bool {
    let hosts = HostValues::find(tokens, aliases);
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
                    && is_spread_end(tokens, i + 2)
                    && hosts.within(i + 3, operand_end(tokens, i + 3)) =>
            {
                return true;
            }
            EvalTok::Ident(name) | EvalTok::Str(name)
                if name == "__proto__"
                    && matches!(tokens.get(i + 1), Some(EvalTok::Colon | EvalTok::Eq))
                    && hosts.within(i + 2, operand_end(tokens, i + 2)) =>
            {
                return true;
            }
            _ => {}
        }
        let called = match &tokens[i] {
            EvalTok::Ident(name) if HOST_READERS.contains(&name.as_str()) => Some(i + 1),
            EvalTok::LBracket if reads_member(tokens, i) => match const_bracket_key(tokens, i) {
                Some(key) if !HOST_READERS.contains(&key) => None,
                _ => find_matching_bracket_end(tokens, i),
            },
            _ => None,
        };
        if let Some(after) = called {
            let open = skip_opt_dot(tokens, after);
            if tokens.get(open) == Some(&EvalTok::LParen) {
                let Some(close) = find_matching_paren_end(tokens, open) else {
                    return true;
                };
                if hosts.within(open + 1, close - 1) {
                    return true;
                }
            }
        }
        if !names_host || !matches!(ident_at(tokens, i), Some("Object" | "Reflect")) {
            continue;
        }
        let key_at = skip_opt_dot(tokens, i + 1);
        let computed = tokens.get(key_at) == Some(&EvalTok::LBracket)
            && const_bracket_key(tokens, key_at).is_none();
        let read_as_value = match_method_after(tokens, i + 1, HOST_READERS)
            .is_some_and(|after| tokens.get(skip_opt_dot(tokens, after)) != Some(&EvalTok::LParen));
        if computed || read_as_value || passed_on(tokens, i) {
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
