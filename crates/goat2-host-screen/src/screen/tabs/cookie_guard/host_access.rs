//! Evaluate guard rules for code that leaves the page or reads a host object wholesale: network APIs,
//! `Proxy`, script elements, objects made from a host prototype and the enumeration of a window, document,
//! navigator or performance object. They judge code only: text that mentions `fetch` stays readable.

use super::aliases::{
    GLOBAL_HOSTS, SensitiveAliases, Toks, find_matching_brace_end, find_matching_bracket_end,
    find_matching_paren_end, is_dot, match_method_after, match_simple_member_name, skip_opt_dot,
    split_top_level_args, walk_host_chain,
};
use super::tokenizer::EvalTok;
use super::{const_bracket_key, ident_at};
use std::collections::HashSet;

#[cfg(test)]
thread_local! {
    static RANGE_STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Counts one step of a scan over a range of tokens (tests only).
fn step() {
    #[cfg(test)]
    RANGE_STEPS.with(|steps| steps.set(steps.get() + 1));
}

#[cfg(test)]
pub(super) fn reset_range_steps() {
    RANGE_STEPS.with(|steps| steps.set(0));
}

#[cfg(test)]
pub(super) fn range_steps() -> usize {
    RANGE_STEPS.with(std::cell::Cell::get)
}

/// APIs that open a connection or run code outside the guarded page (no rule here reads a worker's text), and
/// `Proxy`, whose traps hand out whatever they wrap under another name.
pub(super) const NETWORK_APIS: &[&str] = &[
    "fetch",
    "XMLHttpRequest",
    "sendBeacon",
    "WebSocket",
    "EventSource",
    "Proxy",
    "Worker",
    "SharedWorker",
    "serviceWorker",
    "RTCPeerConnection",
    "webkitRTCPeerConnection",
    "WebTransport",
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
pub(super) fn at_key(tokens: &Toks, pos: usize) -> bool {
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

/// Window names that are everyday local names too (`const { top, left } = el.getBoundingClientRect()`).
const EVERYDAY_NAMES: &[&str] = &["top", "parent", "self", "frames", "opener"];

/// One of [EVERYDAY_NAMES] the code declares, and where in the code that declaration holds.
struct Local<'a> {
    name: &'a str,
    from: usize,
    to: usize,
    /// The expression it takes its value from. A parameter has none: its value is the caller's.
    source: Option<(usize, usize)>,
    param: bool,
}

/// A declared name, pattern or parameter list in `[from, end)`, holding up to `to`.
struct Declaration {
    from: usize,
    end: usize,
    to: usize,
    source: Option<(usize, usize)>,
    param: bool,
}

/// The everyday names declared by `const`, `let`, `var` and parameter lists. Past a fixed amount of work it
/// answers none, which only refuses more.
fn collect_locals(tokens: &Toks) -> Vec<Local<'_>> {
    const MAX_LOCALS: usize = 256;
    let mut locals: Vec<Local<'_>> = Vec::new();
    let mut budget = tokens.len().saturating_mul(4);
    // The end of each open brace, and per open group whether a declaration list runs in it.
    let mut scopes: Vec<usize> = Vec::new();
    let mut declaring: Vec<bool> = vec![false];
    for i in 0..tokens.len() {
        let mut declare_at = None;
        match &tokens[i] {
            EvalTok::LBrace => {
                scopes.push(find_matching_brace_end(tokens, i).unwrap_or(tokens.len()));
                declaring.push(false);
            }
            EvalTok::LParen | EvalTok::LBracket => declaring.push(false),
            EvalTok::RBrace => {
                scopes.pop();
                declaring.pop();
            }
            EvalTok::RParen | EvalTok::RBracket => {
                declaring.pop();
            }
            EvalTok::Semi => {
                if let Some(list) = declaring.last_mut() {
                    *list = false;
                }
            }
            EvalTok::Comma if declaring.last() == Some(&true) => declare_at = Some(i + 1),
            EvalTok::Ident(word)
                if matches!(word.as_str(), "const" | "let" | "var")
                    && !(i > 0 && is_dot(tokens.get(i - 1))) =>
            {
                if let Some(list) = declaring.last_mut() {
                    *list = true;
                }
                declare_at = Some(i + 1);
            }
            _ => {}
        }
        let mut lists: Vec<Declaration> = Vec::new();
        if let Some(at) = declare_at {
            let end = match tokens.get(at) {
                Some(EvalTok::LBrace) => find_matching_brace_end(tokens, at),
                Some(EvalTok::LBracket) => find_matching_bracket_end(tokens, at),
                Some(EvalTok::Ident(_)) => Some(at + 1),
                _ => None,
            };
            if let Some(end) = end {
                let takes = tokens.get(end) == Some(&EvalTok::Eq)
                    || matches!(ident_at(tokens, end), Some("of" | "in"));
                let source = takes.then(|| (end + 1, operand_end(tokens, end + 1)));
                let scope = scopes.last().copied().unwrap_or(tokens.len());
                lists.push(Declaration {
                    from: at,
                    end,
                    to: scope,
                    source,
                    param: false,
                });
            }
        }
        if tokens.get(i) == Some(&EvalTok::Arrow) && i > 0 {
            let open = match tokens.get(i - 1) {
                Some(EvalTok::RParen) => tokens.open_of(i - 1),
                _ => Some(i - 1),
            };
            if let Some(open) = open {
                let body = match tokens.get(i + 1) {
                    Some(EvalTok::LBrace) => find_matching_brace_end(tokens, i + 1),
                    _ => Some(operand_end(tokens, i + 1)),
                };
                lists.push(Declaration {
                    from: open,
                    end: i,
                    to: body.unwrap_or(tokens.len()),
                    source: None,
                    param: true,
                });
            }
        }
        if ident_at(tokens, i) == Some("function")
            && let Some(open) = (i + 1..=i + 2).find(|&p| tokens.get(p) == Some(&EvalTok::LParen))
            && let Some(close) = find_matching_paren_end(tokens, open)
            && let Some(body) = find_matching_brace_end(tokens, close)
        {
            lists.push(Declaration {
                from: open,
                end: close,
                to: body,
                source: None,
                param: true,
            });
        }
        for Declaration {
            from,
            end,
            to,
            source,
            param,
        } in lists
        {
            let work = (end - from) + source.map_or(0, |(s, e)| e - s);
            if work > budget {
                return Vec::new();
            }
            budget -= work;
            for p in from..end {
                step();
                let Some(name) = ident_at(tokens, p).filter(|n| EVERYDAY_NAMES.contains(n)) else {
                    continue;
                };
                // A key that renames (`{ top: t }`) or a default value (`a = top`) declares nothing.
                let binds = tokens.get(p + 1) != Some(&EvalTok::Colon)
                    && !(p > from
                        && (is_dot(tokens.get(p - 1)) && !is_spread_end(tokens, p - 1)
                            || tokens.get(p - 1) == Some(&EvalTok::Eq)));
                if binds {
                    if locals.len() == MAX_LOCALS {
                        return Vec::new();
                    }
                    locals.push(Local {
                        name,
                        from,
                        to,
                        source,
                        param,
                    });
                }
            }
        }
    }
    locals
}

/// Where the code uses a host object as a value of its own, as prefix counts over the tokens. A member read
/// from one (`window.__STATE__`, `document.querySelectorAll('a')`) is not such a use, and neither is `typeof`, a
/// comparison, or an everyday name the code declares itself from something else.
pub(super) struct HostValues {
    prefix: Vec<u32>,
}

impl HostValues {
    /// Rounds of following names assigned from an expression that holds a host value
    /// (`const w = window ?? self`), which the alias analysis reads only when it is the whole expression.
    const NAME_ROUNDS: usize = 8;

    pub(super) fn find(tokens: &Toks, aliases: &SensitiveAliases) -> Self {
        let base: Vec<bool> = (0..tokens.len())
            .map(|i| is_host_value(tokens, i, aliases))
            .collect();
        let mut locals = collect_locals(tokens);
        let mut names: HashSet<&str> = HashSet::new();
        let mut verdicts: HashSet<&str> = HashSet::new();
        for round in 0.. {
            let found = Self::count(tokens, &base, &locals, &names, &verdicts);
            if round > Self::NAME_ROUNDS {
                return found;
            }
            // A declared name whose value holds a host object is one. A parameter may be handed any host
            // object the code uses.
            let known = (locals.len(), names.len(), verdicts.len());
            verdicts = found.comparison_results(tokens);
            let any = found.within(0, tokens.len());
            locals.retain(|local| {
                let holds_host = local.param && any
                    || local
                        .source
                        .is_some_and(|(s, e)| found.carried(tokens, s, e));
                !holds_host
            });
            for i in 1..tokens.len() {
                let source = match &tokens[i] {
                    EvalTok::Eq => true,
                    EvalTok::Ident(word) => word == "of" && in_for_head(tokens, i),
                    _ => false,
                };
                if !source {
                    continue;
                }
                // `w = x`, `w ??= x`, `for (const w of x)`
                let mut at = i - 1;
                while at > 0
                    && i - at < 3
                    && matches!(tokens.get(at), Some(EvalTok::Other | EvalTok::Plus))
                {
                    at -= 1;
                }
                if let Some(name) = ident_at(tokens, at)
                    && !(at > 0 && is_dot(tokens.get(at - 1)))
                    && !names.contains(name)
                    && found.carried(tokens, i + 1, operand_end(tokens, i + 1))
                {
                    names.insert(name);
                }
            }
            if known == (locals.len(), names.len(), verdicts.len()) {
                return found;
            }
            if round == Self::NAME_ROUNDS {
                locals.clear();
                verdicts.clear();
            }
        }
        Self { prefix: vec![0] }
    }

    /// The names only ever assigned the answer of a comparison (`const inFrame = window !== top`). The alias
    /// analysis reads such an assignment up to the operator and takes the name for the window.
    fn comparison_results<'a>(&self, tokens: &'a Toks) -> HashSet<&'a str> {
        let mut results: HashSet<&str> = HashSet::new();
        let mut others: HashSet<&str> = HashSet::new();
        let compared: Vec<bool> = tokens.iter().map(|t| t == &EvalTok::Compare).collect();
        let compared = Self::over(&compared);
        for i in 1..tokens.len() {
            if tokens.get(i) != Some(&EvalTok::Eq) {
                continue;
            }
            let Some(name) = ident_at(tokens, i - 1) else {
                continue;
            };
            let end = operand_end(tokens, i + 1);
            let compares = compared.within(i + 1, end);
            if compares && !self.carried(tokens, i + 1, end) {
                results.insert(name);
            } else {
                others.insert(name);
            }
        }
        results.retain(|name| !others.contains(name));
        results
    }

    fn count(
        tokens: &Toks,
        base: &[bool],
        locals: &[Local<'_>],
        names: &HashSet<&str>,
        verdicts: &HashSet<&str>,
    ) -> Self {
        let mut hits = vec![false; base.len()];
        for (i, &host) in base.iter().enumerate() {
            let name = ident_at(tokens, i);
            let local = host
                && name.is_some_and(|name| {
                    verdicts.contains(name)
                        || locals
                            .iter()
                            .any(|l| l.name == name && (l.from..l.to).contains(&i))
                });
            hits[i] = (host && !local)
                || (name.is_some_and(|name| names.contains(name))
                    && stands_alone(tokens, i, i + 1));
        }
        Self::over(&hits)
    }

    fn over(hits: &[bool]) -> Self {
        let mut prefix = vec![0u32; hits.len() + 1];
        for (i, &hit) in hits.iter().enumerate() {
            prefix[i + 1] = prefix[i] + u32::from(hit);
        }
        Self { prefix }
    }

    pub(super) fn within(&self, start: usize, end: usize) -> bool {
        let end = end.min(self.prefix.len() - 1);
        start < end && self.prefix[end] > self.prefix[start]
    }

    /// [Self::within] without the arguments of calls: what a call answers is not what it was given.
    fn carried(&self, tokens: &Toks, start: usize, end: usize) -> bool {
        let mut i = start;
        while i < end {
            step();
            if tokens.get(i) == Some(&EvalTok::LParen)
                && super::ends_value(tokens, i)
                && let Some(after) = find_matching_paren_end(tokens, i)
            {
                i = after;
                continue;
            }
            // A group left open runs to the end of the range.
            let after = match tokens.get(i) {
                Some(EvalTok::LParen) => find_matching_paren_end(tokens, i).unwrap_or(end),
                Some(EvalTok::LBracket) => find_matching_bracket_end(tokens, i).unwrap_or(end),
                Some(EvalTok::LBrace) => find_matching_brace_end(tokens, i).unwrap_or(end),
                _ => i + 1,
            };
            if self.within(i, after) {
                return true;
            }
            i = after;
        }
        false
    }
}

/// Whether the `of` at `at` follows a name at the start of a `for (` head.
fn in_for_head(tokens: &Toks, at: usize) -> bool {
    let word = |back: usize| at.checked_sub(back).and_then(|p| ident_at(tokens, p));
    let open = if matches!(word(2), Some("const" | "let" | "var")) {
        3
    } else {
        2
    };
    word(1).is_some()
        && at.checked_sub(open).and_then(|p| tokens.get(p)) == Some(&EvalTok::LParen)
        && matches!(word(open + 1), Some("for" | "await"))
}

/// Whether the value in `[start, end)` is used itself: not a member name, key or arrow parameter, not under
/// `typeof`, not compared, and not read from or called.
pub(super) fn stands_alone(tokens: &Toks, start: usize, end: usize) -> bool {
    let before = start.checked_sub(1);
    let next = tokens.get(end);
    !(before.is_some_and(|p| is_dot(tokens.get(p)) && !is_spread_end(tokens, p))
        || before.and_then(|p| ident_at(tokens, p)) == Some("typeof")
        || before.and_then(|p| tokens.get(p)) == Some(&EvalTok::Compare)
        || next == Some(&EvalTok::Compare)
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

/// The member named at `i` (`.name` or `['name']`): its name, the position after it and the last token of what it is read
/// from. A number indexes the frames of a window, which are windows.
fn member_at(tokens: &Toks, i: usize) -> Option<(&str, usize, usize)> {
    let before = i.checked_sub(1)?;
    match &tokens[i] {
        EvalTok::Ident(name)
            if is_dot(tokens.get(before)) && !is_spread_end(tokens, before) && before > 0 =>
        {
            Some((name, i + 1, before - 1))
        }
        tok @ (EvalTok::Str(_) | EvalTok::Num)
            if tokens[before] == EvalTok::LBracket
                && tokens.get(i + 1) == Some(&EvalTok::RBracket) =>
        {
            let name = match tok {
                EvalTok::Str(name) => name.as_str(),
                _ => "frames",
            };
            let optional = before > 0 && tokens[before - 1] == EvalTok::OptDot;
            let access = before - usize::from(optional);
            (access > 0 && reads_member(tokens, access)).then(|| (name, i + 2, access - 1))
        }
        _ => None,
    }
}

/// What a window's own members hold.
pub(super) const WINDOW_KEYS: &[&str] = &["document", "navigator", "performance"];

/// Whether the member at `i` is a host object whatever it is read from: `f.contentWindow`,
/// `f.contentWindow.self.document`.
fn is_host_member(tokens: &Toks, i: usize, aliases: &SensitiveAliases) -> bool {
    const MAX_WINDOW_HOPS: usize = 32;
    let mut at = i;
    for _ in 0..MAX_WINDOW_HOPS {
        let Some((name, _, base)) = member_at(tokens, at) else {
            return false;
        };
        let holds_host = if at == i {
            aliases.is_host_prop(name)
        } else {
            aliases.global_props.contains(name)
        };
        if holds_host {
            return true;
        }
        let window_member = at == i && WINDOW_KEYS.contains(&name);
        if !window_member && !GLOBAL_HOSTS.contains(&name) {
            return false;
        }
        at = if tokens[base] == EvalTok::RBracket {
            base.saturating_sub(1)
        } else {
            base
        };
    }
    true
}

/// Whether the expression that starts at `i`, or the member named there, is a host object used itself.
fn is_host_value(tokens: &Toks, i: usize, aliases: &SensitiveAliases) -> bool {
    if let Some((_, after, _)) = member_at(tokens, i) {
        let next = tokens.get(after);
        return !is_dot(next)
            && !matches!(
                next,
                Some(EvalTok::LParen | EvalTok::LBracket | EvalTok::Eq)
            )
            && is_host_member(tokens, i, aliases);
    }
    // A group or array that holds a host object holds the name of one too.
    if ident_at(tokens, i).is_none() {
        return false;
    }
    let walk = walk_host_chain(tokens, i, tokens.len(), aliases, None, None);
    walk.kind.is_some() && stands_alone(tokens, i, walk.cur)
}

/// The end of the expression at `start` with all its operators (`a ?? b`, `c ? a : b`): the first `,`, `;`, `=`,
/// `=>` or closer, or the first value that follows another one, which starts the next statement.
pub(super) fn operand_end(tokens: &Toks, start: usize) -> usize {
    let mut i = start;
    let mut after_value = false;
    while let Some(tok) = tokens.get(i) {
        step();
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
pub(super) fn reads_host_wholesale(tokens: &Toks, hosts: &HostValues, names_host: bool) -> bool {
    // The `__proto__` values already checked end here.
    let mut proto_end = 0;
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
            // `{ __proto__: x }`, `o.__proto__ = x`, `o['__proto__'] = x`
            EvalTok::Ident(name) | EvalTok::Str(name) if name == "__proto__" => {
                let after = i + 1 + usize::from(tokens.get(i + 1) == Some(&EvalTok::RBracket));
                if after >= proto_end
                    && matches!(tokens.get(after), Some(EvalTok::Colon | EvalTok::Eq))
                {
                    proto_end = operand_end(tokens, after + 1);
                    if hosts.within(after + 1, proto_end) {
                        return true;
                    }
                }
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
