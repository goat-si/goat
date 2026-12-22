//! Indirect ways to a guarded value or to unchecked code, for the evaluate guard: enumerating a window's or
//! document's properties, wrapping a host in a Proxy the alias analysis cannot follow, and running script
//! text the page parses (a dynamic `<script>`, `document.write`, inline handlers). Mirrors
//! packages/secret-redaction/src/evaluateGuardSinks.ts rule for rule.

use super::aliases::{
    HostKind, SensitiveAliases, Toks, classify_spreadable_host, find_matching_brace_end,
    find_matching_paren_end, find_opening_delim, is_dot, match_simple_member_name, skip_opt_dot,
    split_top_level, split_top_level_args, walk_host_chain,
};
use super::ident_at;
use super::tokenizer::EvalTok;

/// Methods that hand back a value's own property names or values, so a store is reached without being named.
const OBJECT_ENUMERATORS: &[&str] = &["entries", "values", "getOwnPropertyNames", "assign"];
const REFLECT_ENUMERATORS: &[&str] = &["ownKeys"];
const FUNCTION_CALLERS: &[&str] = &["call", "apply", "bind"];
/// Document calls that parse their text as HTML and run the scripts in it.
const HTML_WRITERS: &[&str] = &["write", "writeln", "parseHTMLUnsafe"];
/// HTML setters: a `<script>` in them stays inert, an inline handler runs.
const HTML_SETTERS: &[&str] = &["innerHTML", "outerHTML", "srcdoc"];
const HTML_SETTER_CALLS: &[&str] = &["insertAdjacentHTML", "setHTMLUnsafe"];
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

/// Whether HTML text runs code once parsed: a script element, a nested document, a `javascript:` URL or
/// an inline handler.
pub(super) fn has_active_html(text: &str) -> bool {
    if !text.contains('<') {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    if lower.contains("<script") || lower.contains("srcdoc") || lower.contains("javascript:") {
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

/// Whether an argument of the call at `paren` (from index `first` on) is a window or a document; a call
/// left open counts.
fn takes_host(tokens: &Toks, paren: usize, first: usize, aliases: &SensitiveAliases) -> bool {
    split_top_level_args(tokens, paren).is_none_or(|args| {
        args.iter()
            .skip(first)
            .any(|&(s, e)| is_host(classify_spreadable_host(tokens, s, e, aliases)))
    })
}

fn enumerator_use(
    tokens: &Toks,
    i: usize,
    enumerators: &[&str],
    aliases: &SensitiveAliases,
) -> EnumeratorUse {
    let Some((name, next)) = match_simple_member_name(tokens, i + 1) else {
        // `const { entries } = Object`, `const O = Object`, `Object[name]`; `Object(x)` and
        // `x instanceof Object` read nothing.
        let inert = tokens.get(i + 1) == Some(&EvalTok::Colon)
            || call_paren_at(tokens, i + 1).is_some()
            || i.checked_sub(1).and_then(|p| ident_at(tokens, p)) == Some("instanceof");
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
        return if takes_host(tokens, paren, usize::from(name == "assign"), aliases) {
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

/// Whether a window or document stands alone as an argument or an array element: `e(window)`, `[window]`.
fn hands_over_host(tokens: &Toks, i: usize, aliases: &SensitiveAliases) -> bool {
    let led = i.checked_sub(1).is_some_and(|p| {
        matches!(
            tokens[p],
            EvalTok::LParen | EvalTok::LBracket | EvalTok::Comma
        )
    });
    if !led {
        return false;
    }
    let walk = walk_host_chain(tokens, i, tokens.len(), aliases, None, None);
    is_host(walk.kind)
        && matches!(
            tokens.get(walk.cur),
            Some(EvalTok::RParen | EvalTok::RBracket | EvalTok::Comma)
        )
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

/// Whether the member name ending before `next` is assigned to (`=`, `+=`, `||=`) or set as an object key.
fn is_assigned(tokens: &Toks, next: usize) -> bool {
    let at = |step: usize| tokens.get(next + step);
    match at(0) {
        Some(EvalTok::Colon) => true,
        Some(EvalTok::Eq) => at(1) != Some(&EvalTok::Eq),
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
        Some(EvalTok::Ident(word)) if word == "typeof" || word == "instanceof" => false,
        Some(EvalTok::Ident(word)) if word == "new" => tokens.get(i + 1) != Some(&EvalTok::LParen),
        _ => true,
    }
}

/// Whether `eval` at `i` names a method being defined in an object literal or a class body, so no code runs.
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
    let word_before = |back: usize| open.checked_sub(back).and_then(|p| ident_at(tokens, p));
    if word_before(1) == Some("class") || word_before(2) == Some("class") {
        return true;
    }
    // A block's `{ eval(x)` + line break + `{} }` reads the same; only a literal in value position is certain.
    let in_value_position = open
        .checked_sub(1)
        .is_some_and(|p| matches!(tokens[p], EvalTok::Eq | EvalTok::LParen | EvalTok::LBracket));
    in_value_position
        && i.checked_sub(1)
            .is_some_and(|p| matches!(tokens[p], EvalTok::LBrace | EvalTok::Comma))
}

/// The constant strings a member call `x.eval(...)` passes when every argument is a constant.
pub(super) fn constant_call_texts(tokens: &Toks, next: usize) -> Option<Vec<&str>> {
    let args = split_top_level_args(tokens, call_paren_at(tokens, next)?)?;
    let mut texts = Vec::new();
    for (start, end) in args {
        if end != start + 1 {
            return None;
        }
        match tokens.get(start) {
            Some(EvalTok::Str(text)) => texts.push(text.as_str()),
            Some(EvalTok::Num) => {}
            Some(EvalTok::Ident(word)) if matches!(word.as_str(), "true" | "false" | "null") => {}
            _ => return None,
        }
    }
    Some(texts)
}

/// Whether code reaches a guarded value by enumeration or an untracked Proxy, or has the page run script text.
pub(super) fn reaches_guarded_sink(tokens: &Toks, aliases: &SensitiveAliases) -> bool {
    let (mut enumerator_value, mut host_handed_over) = (false, false);
    let (mut sets_html, mut hides_text) = (false, false);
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
            host_handed_over = host_handed_over || hands_over_host(tokens, i, aliases);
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
        let enumerators = match word {
            "Object" if is_ident => Some(OBJECT_ENUMERATORS),
            "Reflect" if is_ident => Some(REFLECT_ENUMERATORS),
            _ => None,
        };
        if let Some(enumerators) = enumerators {
            match enumerator_use(tokens, i, enumerators, aliases) {
                EnumeratorUse::Host => return true,
                EnumeratorUse::Value => enumerator_value = true,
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
                sets_html |= is_assigned(tokens, next) || (!is_ident && !bracketed);
                false
            }
            "setAttribute" | "setAttributeNS" => {
                let name = call_paren_at(tokens, next)
                    .and_then(|p| split_top_level_args(tokens, p))
                    .and_then(|args| args.get(usize::from(word == "setAttributeNS")).copied())
                    .and_then(|arg| const_str(tokens, arg));
                sets_html |= name.is_none();
                name.is_some_and(|name| {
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
    (enumerator_value && host_handed_over) || (sets_html && hides_text)
}
