//! Indirect ways to a guarded value or to unchecked code, for the evaluate guard: enumerating a window's or
//! document's properties, wrapping a host in a Proxy the alias analysis cannot follow, and running script
//! text the page parses (a dynamic `<script>`, `document.write`, inline handlers). Mirrors
//! packages/secret-redaction/src/evaluateGuardSinks.ts rule for rule.

use super::aliases::{
    HostKind, SensitiveAliases, Toks, classify_spreadable_host, ends_value, find_expr_end,
    find_matching_brace_end, find_matching_bracket_end, find_matching_paren_end,
    find_opening_delim, is_dot, is_type_tested, match_simple_member_name, skip_opt_dot,
    split_top_level, split_top_level_args, walk_host_chain,
};
use super::ident_at;
use super::tokenizer::EvalTok;

/// Methods that hand back a value's own property names or values, so a store is reached without being named.
const OBJECT_ENUMERATORS: &[&str] = &["entries", "values", "getOwnPropertyNames", "assign"];
const REFLECT_ENUMERATORS: &[&str] = &["ownKeys"];
/// `({}).constructor` is `Object`.
const CONSTRUCTOR_ENUMERATORS: &[&str] = &["entries", "values", "getOwnPropertyNames"];
/// Its replacer sees every key and value.
const JSON_ENUMERATORS: &[&str] = &["stringify"];
/// Methods that call the function they are read from.
const FUNCTION_CALLERS: &[&str] = &["call", "apply", "bind"];
/// Document calls that parse their text as HTML and run the scripts in it.
const HTML_WRITERS: &[&str] = &["write", "writeln", "parseHTMLUnsafe"];
/// HTML setters: a `<script>` in them stays inert, an inline handler runs.
const HTML_SETTERS: &[&str] = &["innerHTML", "outerHTML", "srcdoc"];
const HTML_SETTER_CALLS: &[&str] = &["insertAdjacentHTML", "setHTMLUnsafe"];
/// Calls that name an attribute, and which argument holds the name.
const ATTRIBUTE_NAMERS: &[(&str, usize)] = &[
    ("setAttribute", 0),
    ("setAttributeNS", 1),
    ("createAttribute", 0),
    ("createAttributeNS", 1),
];
/// Decoders that can hide script text from the string checks.
const TEXT_DECODERS: &[&str] = &[
    "atob",
    "fromCharCode",
    "fromCodePoint",
    "decodeURIComponent",
    "decodeURI",
    "unescape",
    "TextDecoder",
];

/// How an `Object` or `Reflect` token is used.
#[derive(PartialEq)]
enum EnumeratorUse {
    /// Enumerates a window or a document.
    Host,
    /// An enumerator taken as a value, to be called later.
    Value,
    Neither,
}

fn is_host(kind: Option<HostKind>) -> bool {
    matches!(kind, Some(HostKind::Global | HostKind::Doc))
}

/// The `(` of a call whose callee ends just before `pos` (`f(` or `f?.(`).
fn call_paren_at(tokens: &Toks, pos: usize) -> Option<usize> {
    let p = skip_opt_dot(tokens, pos);
    (tokens.get(p) == Some(&EvalTok::LParen)).then_some(p)
}

/// The constant string that is the whole of `start..end`.
fn const_str(tokens: &Toks, (start, end): (usize, usize)) -> Option<&str> {
    match tokens.get(start) {
        Some(EvalTok::Str(text)) if end == start + 1 => Some(text),
        _ => None,
    }
}

/// The character reference at the start of `text` (after its `&`, lower case) and the bytes it takes.
fn char_reference(text: &str) -> Option<(char, usize)> {
    let (ch, len) = if let Some(number) = text.strip_prefix('#') {
        let (digits, radix, lead) = match number.strip_prefix('x') {
            Some(hex) => (hex, 16, 2),
            None => (number, 10, 1),
        };
        let count = digits.chars().take_while(|c| c.is_digit(radix)).count();
        if count == 0 {
            return None;
        }
        let code = digits[..count].chars().fold(0u32, |sum, c| {
            sum.saturating_mul(radix)
                .saturating_add(c.to_digit(radix).unwrap_or(0))
        });
        let ch = u8::try_from(code)
            .ok()
            .filter(u8::is_ascii)
            .map_or(' ', char::from);
        (ch.to_ascii_lowercase(), lead + count)
    } else {
        *[("tab", '\t'), ("newline", '\n'), ("colon", ':')]
            .iter()
            .find(|(name, _)| text.starts_with(name))
            .map(|(name, ch)| (*ch, name.len()))
            .as_ref()?
    };
    Some((ch, len + usize::from(text[len..].starts_with(';'))))
}

/// Whether lower-case HTML spells a `javascript:` URL as the parser reads it: character references decoded,
/// tabs and line breaks dropped.
fn names_script_url(lower: &str) -> bool {
    let mut decoded = String::with_capacity(lower.len());
    let mut rest = lower;
    while let Some(ch) = rest.chars().next() {
        rest = &rest[ch.len_utf8()..];
        let (ch, taken) = Some(ch)
            .filter(|&c| c == '&')
            .and_then(|_| char_reference(rest))
            .unwrap_or((ch, 0));
        rest = &rest[taken..];
        if !matches!(ch, '\t' | '\n' | '\r') {
            decoded.push(ch);
        }
    }
    decoded.contains("javascript:")
}

/// Whether the function ending before `next` is called: `f(...)`, `f?.(...)`, or through `call`, `apply` or `bind`.
pub(super) fn calls_function(tokens: &Toks, next: usize) -> bool {
    call_paren_at(tokens, next).is_some()
        || match_simple_member_name(tokens, next)
            .is_some_and(|(name, _)| FUNCTION_CALLERS.contains(&name))
}

/// Whether `x.constructor` ending before `next` runs text as `Function` does; a computed key may name a caller.
pub(super) fn calls_constructor(tokens: &Toks, next: usize) -> bool {
    calls_function(tokens, next)
        || (tokens.get(skip_opt_dot(tokens, next)) == Some(&EvalTok::LBracket)
            && match_simple_member_name(tokens, next).is_none())
}

/// Whether HTML text runs code once parsed: a script element, a nested document, a `javascript:` URL or
/// an inline handler.
pub(super) fn has_active_html(text: &str) -> bool {
    if !text.contains('<') {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    if lower.contains("<script") || lower.contains("srcdoc") || names_script_url(&lower) {
        return true;
    }
    let bytes = lower.as_bytes();
    let is_space = |b: u8| matches!(b, b' ' | b'\t' | b'\n' | 0x0c | b'\r');
    lower.match_indices("on").any(|(at, _)| {
        let led =
            at > 0 && (is_space(bytes[at - 1]) || matches!(bytes[at - 1], b'/' | b'"' | b'\''));
        if !led {
            return false;
        }
        let name = bytes[at + 2..]
            .iter()
            .take_while(|b| b.is_ascii_lowercase())
            .count();
        let rest = &bytes[at + 2 + name..];
        name > 0 && rest.iter().find(|&&b| !is_space(b)) == Some(&b'=')
    })
}

/// Whether every argument of the call at `paren` is a constant string of inert HTML.
fn writes_inert_html(tokens: &Toks, paren: usize) -> bool {
    split_top_level_args(tokens, paren).is_some_and(|args| {
        args.iter()
            .all(|&arg| const_str(tokens, arg).is_some_and(|text| !has_active_html(text)))
    })
}

/// Whether `createElement` / `createElementNS` ending before `next` is called with a constant tag other
/// than `script`. A tag the analysis cannot read, and the method taken as a value, count as a script.
fn creates_inert_element(tokens: &Toks, next: usize, tag_index: usize) -> bool {
    let Some(args) = call_paren_at(tokens, next).and_then(|p| split_top_level_args(tokens, p))
    else {
        return false;
    };
    let Some(&arg) = args.get(tag_index) else {
        return true;
    };
    const_str(tokens, arg).is_some_and(|tag| {
        let local = tag.rsplit(':').next().unwrap_or(tag);
        !local.eq_ignore_ascii_case("script")
    })
}

/// Whether any operand of `start..end` (`a ? b : c`, `x = y`, `a || b`) is a window or a document.
fn holds_host(tokens: &Toks, start: usize, end: usize, aliases: &SensitiveAliases) -> bool {
    let mut at = start;
    while at < end {
        let stop = find_expr_end(tokens, at).min(end);
        if is_host(classify_spreadable_host(tokens, at, stop, aliases)) {
            return true;
        }
        // `document.querySelector('iframe').contentWindow`: a window or document reached through an unknown value.
        if stop - at > 2
            && is_dot(tokens.get(stop - 2))
            && ident_at(tokens, stop - 1).is_some_and(|name| {
                aliases.global_props.contains(name) || aliases.doc_props.contains(name)
            })
        {
            return true;
        }
        at = stop + 1;
    }
    false
}

/// Whether an argument of the call at `paren` (from index `first` on) is a window or a document; a call
/// left open counts.
fn takes_host(tokens: &Toks, paren: usize, first: usize, aliases: &SensitiveAliases) -> bool {
    split_top_level_args(tokens, paren).is_none_or(|args| {
        args.iter()
            .skip(first)
            .any(|&(s, e)| holds_host(tokens, s, e, aliases))
    })
}

/// Prefix counts of the places where a window or a document stands as a value that is not just compared.
fn count_hosts(tokens: &Toks, aliases: &SensitiveAliases) -> Vec<u32> {
    let reads_on = |pos: usize| {
        is_dot(tokens.get(pos))
            || matches!(tokens.get(pos), Some(EvalTok::LBracket | EvalTok::LParen))
    };
    let mut prefix = vec![0u32; tokens.len() + 1];
    for i in 0..tokens.len() {
        let before = i.checked_sub(1).map(|p| &tokens[p]);
        let is_key = tokens.get(i + 1) == Some(&EvalTok::Colon)
            && matches!(before, Some(EvalTok::LBrace | EvalTok::Comma));
        let host = match ident_at(tokens, i) {
            Some(name) if is_dot(before) => {
                (aliases.doc_props.contains(name) || aliases.global_props.contains(name))
                    && !reads_on(i + 1)
                    && tokens.get(i + 1) != Some(&EvalTok::Compare)
            }
            Some(_) if !is_key => {
                let walk = walk_host_chain(tokens, i, tokens.len(), aliases, None, None);
                is_host(walk.kind)
                    && !reads_on(walk.cur)
                    && tokens.get(walk.cur) != Some(&EvalTok::Compare)
                    && before != Some(&EvalTok::Compare)
            }
            _ => false,
        };
        prefix[i + 1] = prefix[i] + u32::from(host);
    }
    prefix
}

/// Whether `JSON.stringify` at `paren` hands a window or a document to a replacer, which sees every key and value in
/// it.
fn stringifies_host(tokens: &Toks, paren: usize, hosts: &dyn Fn(usize, usize) -> bool) -> bool {
    let Some(args) = split_top_level_args(tokens, paren) else {
        return true;
    };
    let (Some(&value), Some(&last)) = (args.first(), args.last()) else {
        return false;
    };
    let spread = args
        .iter()
        .any(|&(s, _)| tokens.get(s) == Some(&EvalTok::Dot));
    let inert = args.get(1).is_none_or(|&(s, e)| {
        e == s + 1 && matches!(ident_at(tokens, s), Some("null" | "undefined"))
    });
    if inert && !spread {
        return false;
    }
    hosts(value.0, if spread { last.1 } else { value.1 })
}

/// How the `Object` or `Reflect` at `i`, ending before `next`, is used.
fn enumerator_use(
    tokens: &Toks,
    i: usize,
    next: usize,
    enumerators: &[&str],
    aliases: &SensitiveAliases,
    hosts: &dyn Fn(usize, usize) -> bool,
) -> EnumeratorUse {
    let Some((name, next)) = match_simple_member_name(tokens, next) else {
        // `Object[name]`, whatever stands before it.
        if tokens.get(skip_opt_dot(tokens, next)) == Some(&EvalTok::LBracket) {
            return EnumeratorUse::Value;
        }
        if enumerators == CONSTRUCTOR_ENUMERATORS {
            return EnumeratorUse::Neither;
        }
        // `const { entries } = Object`, `const O = Object`; a call, a type test and a comparison read nothing.
        let before = i.checked_sub(1).map(|p| &tokens[p]);
        let inert = if tokens.get(next) == Some(&EvalTok::Colon) {
            matches!(before, Some(EvalTok::LBrace | EvalTok::Comma))
        } else {
            call_paren_at(tokens, next).is_some()
                || is_type_tested(tokens, i, next)
                || before == Some(&EvalTok::Compare)
        };
        return if inert {
            EnumeratorUse::Neither
        } else {
            EnumeratorUse::Value
        };
    };
    if !enumerators.contains(&name) {
        return EnumeratorUse::Neither;
    }
    if let Some(paren) = call_paren_at(tokens, next) {
        // `Object.assign(window, {...})` writes to the window; only its sources are read.
        let reads_host = if enumerators == JSON_ENUMERATORS {
            stringifies_host(tokens, paren, hosts)
        } else {
            takes_host(tokens, paren, usize::from(name == "assign"), aliases)
        };
        return if reads_host {
            EnumeratorUse::Host
        } else {
            EnumeratorUse::Neither
        };
    }
    let caller_takes_host = match_simple_member_name(tokens, next)
        .filter(|(caller, _)| FUNCTION_CALLERS.contains(caller))
        .and_then(|(_, after)| call_paren_at(tokens, after))
        .is_some_and(|paren| takes_host(tokens, paren, 0, aliases));
    if caller_takes_host {
        EnumeratorUse::Host
    } else {
        EnumeratorUse::Value
    }
}

/// Whether a window or a document stands anywhere in an argument, a group or an array: `e(window)`,
/// `e(c ? window : 0)`.
fn hands_over_host(tokens: &Toks, hosts: &dyn Fn(usize, usize) -> bool) -> bool {
    (0..tokens.len()).any(|i| {
        hosts(i, i + 1)
            && find_opening_delim(tokens, i)
                .is_some_and(|o| matches!(tokens[o], EvalTok::LParen | EvalTok::LBracket))
            && i.checked_sub(1).and_then(|p| ident_at(tokens, p)) != Some("typeof")
    })
}

/// Whether the object literal at `open` copies a window's own properties: `{ ...window }`.
fn spreads_window(tokens: &Toks, open: usize, aliases: &SensitiveAliases) -> bool {
    find_matching_brace_end(tokens, open).is_some_and(|end| {
        split_top_level(tokens, open + 1, end - 1)
            .iter()
            .any(|&(s, e)| {
                tokens.get(s) == Some(&EvalTok::Dot)
                    && classify_spreadable_host(tokens, s, e, aliases) == Some(HostKind::Global)
            })
    })
}

/// Whether what ends before `next` is a loop's target: `for (x.y of list)`.
fn is_loop_target(tokens: &Toks, next: usize) -> bool {
    matches!(ident_at(tokens, next), Some("of" | "in"))
}

/// Per token: whether it opens a group that is assigned to, `[a.b] = list` or `({ c: a.b } = o)`, or one nested in
/// it.
fn find_patterns(tokens: &Toks) -> Vec<bool> {
    let mut patterns = vec![false; tokens.len()];
    for i in 0..tokens.len() {
        let end = match tokens[i] {
            EvalTok::LBracket => find_matching_bracket_end(tokens, i),
            EvalTok::LBrace => find_matching_brace_end(tokens, i),
            EvalTok::LParen => {
                // `[(a.b)] = list`; after a value or `=` the parenthesis is a call or a default.
                let target = i.checked_sub(1).is_some_and(|p| {
                    matches!(
                        tokens[p],
                        EvalTok::LBracket
                            | EvalTok::Comma
                            | EvalTok::Colon
                            | EvalTok::Dot
                            | EvalTok::LParen
                    )
                });
                patterns[i] = target && find_opening_delim(tokens, i).is_some_and(|o| patterns[o]);
                continue;
            }
            _ => continue,
        };
        patterns[i] = end
            .is_some_and(|e| tokens.get(e) == Some(&EvalTok::Eq) || is_loop_target(tokens, e))
            || find_opening_delim(tokens, i).is_some_and(|o| patterns[o]);
    }
    patterns
}

/// Whether the member name ending before `name_end` is assigned to (`=`, `+=`, `||=`).
fn is_assigned(tokens: &Toks, name_end: usize) -> bool {
    // `(a.b) = x`.
    let parens = tokens[name_end.min(tokens.len())..]
        .iter()
        .take_while(|tok| **tok == EvalTok::RParen)
        .count();
    let next = name_end + parens;
    if is_loop_target(tokens, next) {
        return true;
    }
    let at = |step: usize| tokens.get(next + step);
    match at(0) {
        Some(EvalTok::Eq) => true,
        Some(EvalTok::Plus) => at(1) == Some(&EvalTok::Eq),
        Some(EvalTok::Other) => at(1) == Some(&EvalTok::Other) && at(2) == Some(&EvalTok::Eq),
        _ => false,
    }
}

/// Whether the `Proxy` at `i` is anything but `new Proxy(...)` (which the alias analysis follows) or a
/// type test.
fn hides_proxy(tokens: &Toks, i: usize, aliases: &SensitiveAliases) -> bool {
    let before = i.checked_sub(1).and_then(|p| tokens.get(p));
    if is_dot(before) || before == Some(&EvalTok::LBracket) {
        return i
            .checked_sub(2)
            .and_then(|p| ident_at(tokens, p))
            .is_some_and(|host| {
                aliases.global.contains(host) || aliases.global_props.contains(host)
            });
    }
    if !matches!(tokens[i], EvalTok::Ident(_)) || tokens.get(i + 1) == Some(&EvalTok::Colon) {
        return false;
    }
    match before {
        _ if is_type_tested(tokens, i, i + 1) => false,
        Some(EvalTok::Ident(word)) if word == "new" => tokens.get(i + 1) != Some(&EvalTok::LParen),
        _ => true,
    }
}

/// Whether `eval` at `i` names a method being defined in an object literal, so no code runs. A class body
/// is not told from a block.
pub(super) fn defines_eval_method(tokens: &Toks, i: usize) -> bool {
    if tokens.get(i + 1) != Some(&EvalTok::LParen)
        || !find_matching_paren_end(tokens, i + 1)
            .is_some_and(|close| tokens.get(close) == Some(&EvalTok::LBrace))
    {
        return false;
    }
    let Some(open) = find_opening_delim(tokens, i).filter(|&o| tokens[o] == EvalTok::LBrace) else {
        return false;
    };
    // A block's `{ eval(x)` + line break + `{} }` reads the same; only a literal in value position is certain.
    let in_value_position = open
        .checked_sub(1)
        .is_some_and(|p| matches!(tokens[p], EvalTok::Eq | EvalTok::LParen | EvalTok::LBracket));
    in_value_position
        && i.checked_sub(1)
            .is_some_and(|p| matches!(tokens[p], EvalTok::LBrace | EvalTok::Comma))
}

/// Whether the callee ending before `next` is called with nothing but numbers and strings of plain arithmetic.
pub(super) fn takes_only_arithmetic(tokens: &Toks, next: usize) -> bool {
    let arithmetic = |b: u8| b.is_ascii_digit() || b" .+-*/%()".contains(&b);
    call_paren_at(tokens, next)
        .and_then(|paren| split_top_level_args(tokens, paren))
        .is_some_and(|args| {
            args.iter().all(|&(start, end)| {
                end == start + 1
                    && match tokens.get(start) {
                        Some(EvalTok::Num) => true,
                        Some(EvalTok::Str(text)) => text.bytes().all(arithmetic),
                        _ => false,
                    }
            })
        })
}

/// Whether code reaches a guarded value by enumeration or an untracked Proxy, or has the page run script text.
pub(super) fn reaches_guarded_sink(tokens: &Toks, aliases: &SensitiveAliases) -> bool {
    let mut enumerator_value = false;
    let (mut sets_html, mut hides_text) = (false, false);
    let (mut names_html_key, mut assigns_keys) = (false, false);
    let patterns = find_patterns(tokens);
    let host_counts = std::cell::LazyCell::new(|| count_hosts(tokens, aliases));
    let hosts = |start: usize, end: usize| host_counts[end] > host_counts[start];
    let html_writer_at = |pos: usize, kind: HostKind| {
        kind == HostKind::Doc
            && match_simple_member_name(tokens, pos).is_some_and(|(name, next)| {
                HTML_WRITERS.contains(&name)
                    && !call_paren_at(tokens, next).is_some_and(|p| writes_inert_html(tokens, p))
            })
    };
    for i in 0..tokens.len() {
        let tok = &tokens[i];
        let dotted = i > 0 && is_dot(tokens.get(i - 1));
        if *tok == EvalTok::LBrace && spreads_window(tokens, i, aliases) {
            return true;
        }
        if !dotted && matches!(tok, EvalTok::Ident(_) | EvalTok::LBracket | EvalTok::LParen) {
            let walk = walk_host_chain(
                tokens,
                i,
                tokens.len(),
                aliases,
                Some(&html_writer_at),
                None,
            );
            if walk.blocked {
                return true;
            }
        }
        let (word, is_ident) = match tok {
            EvalTok::Ident(word) => (word.as_str(), true),
            EvalTok::Str(word) => (word.as_str(), false),
            _ => continue,
        };
        // The position after the name: past the `]` of `x['name']`.
        let bracketed = !is_ident
            && i > 0
            && tokens[i - 1] == EvalTok::LBracket
            && tokens.get(i + 1) == Some(&EvalTok::RBracket);
        let next = if bracketed { i + 2 } else { i + 1 };
        if TEXT_DECODERS.contains(&word) || (!is_ident && has_active_html(word)) {
            hides_text = true;
        }
        assigns_keys |= word == "assign";
        let enumerators = match word {
            "Object" if is_ident || bracketed => Some(OBJECT_ENUMERATORS),
            "Reflect" if is_ident || bracketed => Some(REFLECT_ENUMERATORS),
            "JSON" if is_ident || bracketed => Some(JSON_ENUMERATORS),
            "constructor" if is_ident || bracketed => Some(CONSTRUCTOR_ENUMERATORS),
            _ => None,
        };
        if let Some(enumerators) = enumerators {
            match enumerator_use(tokens, i, next, enumerators, aliases, &hosts) {
                EnumeratorUse::Host => return true,
                // `map(JSON.stringify)` is common beside a call that takes the document, so only a direct call counts.
                EnumeratorUse::Value => enumerator_value |= word != "JSON",
                EnumeratorUse::Neither => {}
            }
            continue;
        }
        let blocked = match word {
            "Proxy" => hides_proxy(tokens, i, aliases),
            "createElement" => !creates_inert_element(tokens, next, 0),
            "createElementNS" => !creates_inert_element(tokens, next, 1),
            "createContextualFragment" => {
                !call_paren_at(tokens, next).is_some_and(|p| writes_inert_html(tokens, p))
            }
            // A write on a value that is not known to be a document (`document.open().write(...)`) counts
            // only with hidden text.
            _ if HTML_SETTER_CALLS.contains(&word)
                || (HTML_WRITERS.contains(&word) && (dotted || bracketed)) =>
            {
                sets_html = true;
                false
            }
            _ if HTML_SETTERS.contains(&word) => {
                let is_key = tokens.get(next) == Some(&EvalTok::Colon);
                // `[a.innerHTML] = list` writes it, `const { innerHTML } = a` reads it.
                let is_member = dotted || (bracketed && ends_value(tokens, i - 1));
                sets_html |= is_assigned(tokens, next)
                    || (is_member && find_opening_delim(tokens, i).is_some_and(|o| patterns[o]))
                    || (!is_ident && !bracketed && !is_key);
                // `{ innerHTML: ... }` is usually output; `Object.assign` can write it to an element.
                names_html_key |= is_key;
                false
            }
            "execCommand" => {
                let command = call_paren_at(tokens, next)
                    .filter(|p| tokens.get(p + 2) != Some(&EvalTok::Plus))
                    .and_then(|p| const_str(tokens, (p + 1, p + 2)));
                sets_html |= command.is_none_or(|name| name.eq_ignore_ascii_case("insertHTML"));
                false
            }
            _ if let Some(&(_, at)) = ATTRIBUTE_NAMERS.iter().find(|(name, _)| *name == word) => {
                let name_arg = call_paren_at(tokens, next)
                    .and_then(|p| split_top_level_args(tokens, p))
                    .and_then(|args| args.get(at).copied());
                let spread = name_arg.is_some_and(|(s, _)| tokens.get(s) == Some(&EvalTok::Dot));
                let name = name_arg.and_then(|arg| const_str(tokens, arg));
                sets_html |= name.is_none();
                spread
                    || name.is_some_and(|name| {
                        let lower = name.to_ascii_lowercase();
                        lower.starts_with("on") || lower == "srcdoc"
                    })
            }
            _ => false,
        };
        // `frame.contentDocument.write(...)`: a document reached through a property of an unknown value.
        if blocked
            || (is_ident
                && dotted
                && aliases.doc_props.contains(word)
                && html_writer_at(next, HostKind::Doc))
        {
            return true;
        }
    }
    let writes_html = sets_html || (names_html_key && assigns_keys);
    (enumerator_value && hands_over_host(tokens, &hosts)) || (writes_html && hides_text)
}
