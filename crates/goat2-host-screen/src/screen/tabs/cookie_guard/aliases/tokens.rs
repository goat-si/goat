//! Token list with precomputed delimiter matching and prefix counts for `cookie_guard::aliases`.

use std::ops::Deref;

use super::state::SensitiveAliases;
use super::{DOC_PROTOTYPE_TARGETS, EXPRESSION_KEYWORDS, NONE};
use crate::screen::tabs::cookie_guard::tokenizer::EvalTok;

/// The token list with its delimiter matches, computed once in one stack pass.
pub(in super::super) struct Toks {
    toks: Vec<EvalTok>,
    /// For an opener: the index just past its matching closer (same kind), else `NONE`.
    end: Vec<usize>,
    /// For a closer: the index of its matching opener, else `NONE`.
    open: Vec<usize>,
    /// The opener of the innermost group holding each token, else `NONE`.
    parent: Vec<usize>,
    /// For "(": the innermost "(" reached by unwrapping groups that exactly wrap one another.
    pub(super) unwrap: Vec<usize>,
    /// Prefix count of identifiers in `DOC_PROTOTYPE_TARGETS`.
    doc_proto_prefix: Vec<u32>,
    /// For each index i: the first "return" identifier at or after i, else `len`.
    pub(super) next_return: Vec<usize>,
}

impl Deref for Toks {
    type Target = [EvalTok];
    fn deref(&self) -> &[EvalTok] {
        &self.toks
    }
}

impl Toks {
    pub(in super::super) fn new(toks: Vec<EvalTok>) -> Self {
        let n = toks.len();
        let mut end = vec![NONE; n];
        let mut open = vec![NONE; n];
        let mut parens: Vec<usize> = Vec::new();
        let mut brackets: Vec<usize> = Vec::new();
        let mut braces: Vec<usize> = Vec::new();
        for (i, tok) in toks.iter().enumerate() {
            let opener = match tok {
                EvalTok::LParen => {
                    parens.push(i);
                    continue;
                }
                EvalTok::LBracket => {
                    brackets.push(i);
                    continue;
                }
                EvalTok::LBrace => {
                    braces.push(i);
                    continue;
                }
                EvalTok::RParen => parens.pop(),
                EvalTok::RBracket => brackets.pop(),
                EvalTok::RBrace => braces.pop(),
                _ => continue,
            };
            if let Some(o) = opener {
                end[o] = i + 1;
                open[i] = o;
            }
        }
        let mut parent = vec![NONE; n];
        for i in 1..n {
            // Inside the group just opened, after the group just closed, or beside the token before.
            let before = i - 1;
            parent[i] = match toks[before] {
                EvalTok::LParen | EvalTok::LBracket | EvalTok::LBrace => before,
                EvalTok::RParen | EvalTok::RBracket | EvalTok::RBrace => {
                    if open[before] == NONE {
                        NONE
                    } else {
                        parent[open[before]]
                    }
                }
                _ => parent[before],
            };
        }
        let mut unwrap = vec![NONE; n];
        for i in (0..n).rev() {
            if toks[i] != EvalTok::LParen {
                continue;
            }
            let e = end[i];
            unwrap[i] =
                if e != NONE && toks.get(i + 1) == Some(&EvalTok::LParen) && end[i + 1] == e - 1 {
                    unwrap[i + 1]
                } else {
                    i
                };
        }
        let mut doc_proto_prefix = vec![0u32; n + 1];
        for (i, tok) in toks.iter().enumerate() {
            let hit =
                matches!(tok, EvalTok::Ident(id) if DOC_PROTOTYPE_TARGETS.contains(&id.as_str()));
            doc_proto_prefix[i + 1] = doc_proto_prefix[i] + u32::from(hit);
        }
        let mut next_return = vec![n; n + 1];
        for i in (0..n).rev() {
            next_return[i] = if matches!(&toks[i], EvalTok::Ident(id) if id == "return") {
                i
            } else {
                next_return[i + 1]
            };
        }
        Self {
            toks,
            end,
            open,
            parent,
            unwrap,
            doc_proto_prefix,
            next_return,
        }
    }

    pub(super) fn end_of(&self, opener: usize) -> Option<usize> {
        self.end.get(opener).copied().filter(|&e| e != NONE)
    }

    pub(in super::super) fn open_of(&self, closer: usize) -> Option<usize> {
        self.open.get(closer).copied().filter(|&o| o != NONE)
    }
}

pub(in super::super) fn is_dot(tok: Option<&EvalTok>) -> bool {
    matches!(tok, Some(EvalTok::Dot | EvalTok::OptDot))
}

pub(in super::super) fn skip_opt_dot(tokens: &Toks, pos: usize) -> usize {
    if tokens.get(pos) == Some(&EvalTok::OptDot) {
        pos + 1
    } else {
        pos
    }
}

pub(super) fn is_opener(tok: Option<&EvalTok>) -> bool {
    matches!(
        tok,
        Some(EvalTok::LParen | EvalTok::LBracket | EvalTok::LBrace)
    )
}

pub(super) fn is_closer(tok: Option<&EvalTok>) -> bool {
    matches!(
        tok,
        Some(EvalTok::RParen | EvalTok::RBracket | EvalTok::RBrace)
    )
}

pub(super) fn is_ident(tok: Option<&EvalTok>, name: &str) -> bool {
    matches!(tok, Some(EvalTok::Ident(id)) if id == name)
}

fn find_matching_delim_end(tokens: &Toks, open_pos: usize, open: &EvalTok) -> Option<usize> {
    if tokens.get(open_pos) != Some(open) {
        return None;
    }
    tokens.end_of(open_pos)
}

pub(in super::super) fn find_matching_paren_end(tokens: &Toks, open_paren: usize) -> Option<usize> {
    find_matching_delim_end(tokens, open_paren, &EvalTok::LParen)
}

pub(in super::super) fn find_matching_bracket_end(
    tokens: &Toks,
    open_bracket: usize,
) -> Option<usize> {
    find_matching_delim_end(tokens, open_bracket, &EvalTok::LBracket)
}

pub(in super::super) fn find_matching_brace_end(tokens: &Toks, open_brace: usize) -> Option<usize> {
    find_matching_delim_end(tokens, open_brace, &EvalTok::LBrace)
}

/// Splits [start, end) at top-level commas, jumping over nested groups. An opener left open inside
/// the range keeps the rest of the range in the current segment.
pub(in super::super) fn split_top_level(
    tokens: &Toks,
    start: usize,
    end: usize,
) -> Vec<(usize, usize)> {
    let mut segs = Vec::new();
    let mut seg_start = start;
    let mut i = start;
    while i < end {
        let tok = tokens.get(i);
        if is_opener(tok) {
            match tokens.end_of(i) {
                Some(e) if e <= end => {
                    i = e;
                    continue;
                }
                _ => break,
            }
        }
        if tok == Some(&EvalTok::Comma) {
            segs.push((seg_start, i));
            seg_start = i + 1;
        }
        i += 1;
    }
    segs.push((seg_start, end));
    segs
}

/// The opener of the innermost group holding `pos`.
pub(in super::super) fn find_opening_delim(tokens: &Toks, pos: usize) -> Option<usize> {
    tokens.parent.get(pos).copied().filter(|&o| o != NONE)
}

pub(in super::super) fn split_top_level_args(
    tokens: &Toks,
    open_paren: usize,
) -> Option<Vec<(usize, usize)>> {
    let close = find_matching_paren_end(tokens, open_paren)?;
    let mut segs = split_top_level(tokens, open_paren + 1, close - 1);
    if segs.last().is_some_and(|&(s, e)| s >= e) {
        segs.pop();
    }
    Some(segs)
}

pub(in super::super) fn match_simple_member_name(
    tokens: &Toks,
    pos: usize,
) -> Option<(&str, usize)> {
    if is_dot(tokens.get(pos))
        && let Some(EvalTok::Ident(name)) = tokens.get(pos + 1)
    {
        return Some((name.as_str(), pos + 2));
    }
    let p = skip_opt_dot(tokens, pos);
    if tokens.get(p) == Some(&EvalTok::LBracket)
        && let Some(EvalTok::Str(name)) = tokens.get(p + 1)
        && tokens.get(p + 2) == Some(&EvalTok::RBracket)
    {
        return Some((name.as_str(), p + 3));
    }
    None
}

pub(in super::super) fn match_method_after(
    tokens: &Toks,
    pos: usize,
    names: &[&str],
) -> Option<usize> {
    let (name, next) = match_simple_member_name(tokens, pos)?;
    names.contains(&name).then_some(next)
}

pub(super) fn slice_mentions_doc_proto_target(tokens: &Toks, start: usize, end: usize) -> bool {
    let hi = end.min(tokens.len());
    hi > start && tokens.doc_proto_prefix[hi] > tokens.doc_proto_prefix[start]
}

/// Prefix counts of identifiers naming a sensitive host or alias; built once the aliases are final.
pub(in super::super) fn build_sensitive_target_prefix(
    tokens: &Toks,
    aliases: &SensitiveAliases,
) -> Vec<u32> {
    let mut prefix = vec![0u32; tokens.len() + 1];
    for (i, tok) in tokens.iter().enumerate() {
        let hit = matches!(tok, EvalTok::Ident(id) if aliases.is_sensitive_target_ident(id));
        prefix[i + 1] = prefix[i] + u32::from(hit);
    }
    prefix
}

pub(in super::super) fn slice_mentions_sensitive_target(
    prefix: &[u32],
    start: usize,
    end: usize,
) -> bool {
    let hi = end.min(prefix.len().saturating_sub(1));
    hi > start && prefix[hi] > prefix[start]
}

/// Whether a new statement starts at `pos`: a value and then another one stand side by side only where a line
/// break ends the first (`const d = document`, then `d[k]` on the next line).
pub(super) fn starts_statement(tokens: &Toks, pos: usize) -> bool {
    let starts_value = match tokens.get(pos) {
        Some(EvalTok::Ident(word)) => !matches!(word.as_str(), "in" | "instanceof" | "of"),
        Some(EvalTok::Str(_) | EvalTok::Num | EvalTok::LBrace) => true,
        _ => false,
    };
    starts_value
        && (ends_value(tokens, pos)
            || pos
                .checked_sub(1)
                .is_some_and(|p| tokens[p] == EvalTok::RBrace))
}

/// End of the expression starting at start: the first top-level , ; : = => or closer, jumping nested
/// groups.
pub(in super::super) fn find_expr_end(tokens: &Toks, start: usize) -> usize {
    let mut i = start;
    while i < tokens.len() {
        let tok = tokens.get(i);
        if is_opener(tok) {
            match tokens.end_of(i) {
                Some(e) => {
                    i = e;
                    continue;
                }
                None => return tokens.len(),
            }
        }
        if is_closer(tok) {
            break;
        }
        if matches!(
            tok,
            Some(
                EvalTok::Comma
                    | EvalTok::Other
                    | EvalTok::Semi
                    | EvalTok::Compare
                    | EvalTok::Hash
                    | EvalTok::Colon
                    | EvalTok::Eq
                    | EvalTok::Arrow
            )
        ) {
            break;
        }
        i += 1;
    }
    i
}

/// Whether `...` stands before `pos`: its last dot reads no member.
pub(in super::super) fn is_spread(tokens: &Toks, pos: usize) -> bool {
    pos >= 3 && tokens[pos - 3..pos].iter().all(|tok| *tok == EvalTok::Dot)
}

/// Whether the word at `pos` is a member or a private name (`o.class`, `this.#class`), so never a keyword.
pub(in super::super) fn is_member_name(tokens: &Toks, pos: usize) -> bool {
    pos.checked_sub(1)
        .is_some_and(|p| matches!(tokens[p], EvalTok::Dot | EvalTok::OptDot | EvalTok::Hash))
}

/// Whether the value at `i`, ending before `next`, is only what `typeof` or `instanceof` looks at. Called,
/// indexed, read further or used as a tag, it runs first.
pub(in super::super) fn is_type_tested(tokens: &Toks, i: usize, next: usize) -> bool {
    let operator = i.checked_sub(1).filter(
        |&p| matches!(&tokens[p], EvalTok::Ident(word) if word == "typeof" || word == "instanceof"),
    );
    operator.is_some_and(|p| !is_member_name(tokens, p))
        && !matches!(
            tokens.get(next),
            Some(
                EvalTok::LParen
                    | EvalTok::LBracket
                    | EvalTok::Dot
                    | EvalTok::OptDot
                    | EvalTok::Str(_)
                    | EvalTok::TmplStart
            )
        )
}

/// True when the token before pos ends a value, so "[" / "(" at pos indexes or calls it.
pub(in super::super) fn ends_value(tokens: &Toks, pos: usize) -> bool {
    if pos == 0 {
        return false;
    }
    match tokens.get(pos - 1) {
        Some(EvalTok::Ident(id)) => !EXPRESSION_KEYWORDS.contains(&id.as_str()),
        Some(
            EvalTok::Str(_) | EvalTok::Num | EvalTok::RParen | EvalTok::RBracket | EvalTok::TmplEnd,
        ) => true,
        _ => false,
    }
}

/// The `(` opening the parameter list of a `function` keyword at `fn_pos` (anonymous or named).
pub(super) fn function_param_open(tokens: &Toks, fn_pos: usize) -> Option<usize> {
    if tokens.get(fn_pos + 1) == Some(&EvalTok::LParen) {
        Some(fn_pos + 1)
    } else if tokens.get(fn_pos + 2) == Some(&EvalTok::LParen) {
        Some(fn_pos + 2)
    } else {
        None
    }
}
