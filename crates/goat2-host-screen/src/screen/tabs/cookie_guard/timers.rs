//! Which timer calls may run text in the evaluate guard: a timer used as a value, or called with a
//! first argument other than a function literal or a callback bound once to a function.

use super::aliases::{
    Toks, find_matching_brace_end, find_matching_bracket_end, find_matching_paren_end, is_dot,
    split_top_level_args,
};
use super::ident_at;
use super::tokenizer::EvalTok;
use std::collections::{HashMap, HashSet};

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
pub(super) fn timer_callbacks(tokens: &Toks) -> HashSet<&str> {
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
pub(super) fn timer_runs_text(
    tokens: &Toks,
    at: usize,
    callbacks: &HashSet<&str>,
    in_string: bool,
) -> bool {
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
