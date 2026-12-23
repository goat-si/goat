//! Fixpoint sensitive-host alias & container flow analyzer for `cookie_guard`.
//!
//! Linear-time structure (Wave 19): every bracket, paren and brace is matched once in one stack pass
//! (`Toks`), scans jump over nested groups instead of rescanning them, classification is memoized
//! per alias version, and range checks use prefix counts. Mirrors
//! packages/secret-redaction/src/evaluateGuardAliases.ts rule for rule.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Deref;

use super::tokenizer::EvalTok;

/// Names that hold a window. `this` is the window in a page-level `evaluate` (and anything else it
/// can be is treated as one, failing closed); `opener` is the window that opened this one.
pub(super) const GLOBAL_HOSTS: &[&str] = &[
    "window",
    "self",
    "globalThis",
    "top",
    "parent",
    "frames",
    "this",
    "opener",
];
pub(super) const DOC_PROTOTYPE_TARGETS: &[&str] = &["document", "Document", "HTMLDocument"];
pub(super) const SENSITIVE_PROTO_TARGETS: &[&str] = &[
    "document",
    "Document",
    "HTMLDocument",
    "Storage",
    "Navigator",
    "Performance",
];
/// Methods whose result may still hold (or be) an element of the container they were called on,
/// including callback results that can hand the element straight back (`map(x => x)`, `reduce((a, x) => x)`).
const CONTAINER_KEEP_METHODS: &[&str] = &[
    "at",
    "pop",
    "shift",
    "find",
    "findLast",
    "slice",
    "filter",
    "reverse",
    "toReversed",
    "sort",
    "toSorted",
    "concat",
    "flat",
    "splice",
    "values",
    "entries",
    "keys",
    "get",
    "with",
    "deref",
    "next",
    "map",
    "flatMap",
    "reduce",
    "reduceRight",
];
/// Methods that hand each element of the container to a callback.
const ITERATION_CALLBACK_METHODS: &[&str] = &[
    "map",
    "forEach",
    "filter",
    "find",
    "findLast",
    "findIndex",
    "findLastIndex",
    "some",
    "every",
    "reduce",
    "reduceRight",
    "flatMap",
    "sort",
    "toSorted",
];
const ARRAY_FACTORY_METHODS: &[&str] = &["from", "of"];
const CONTAINER_CONSTRUCTORS: &[&str] = &[
    "Array", "Set", "Map", "WeakSet", "WeakMap", "WeakRef", "Proxy",
];
/// Keywords after which `[` or `(` starts a new expression rather than indexing or calling.
const EXPRESSION_KEYWORDS: &[&str] = &[
    "return",
    "typeof",
    "void",
    "delete",
    "in",
    "of",
    "case",
    "yield",
    "await",
    "new",
    "throw",
    "else",
    "do",
    "instanceof",
];
/// Nested classifications (array in array, group in group, getPrototypeOf of getPrototypeOf, ...)
/// deeper than this stop recursing and mark the expression `too_deep`, which the guard refuses.
pub(super) const MAX_HOST_NESTING: usize = 64;

const NONE: usize = usize::MAX;

/// Classification cache: (start, end) -> (alias version it was computed at, kind).
type ClassifyMemo = HashMap<(usize, usize), (u64, Option<HostKind>)>;

/// The token list with its delimiter matches, computed once in one stack pass.
pub(super) struct Toks {
    toks: Vec<EvalTok>,
    /// For an opener: the index just past its matching closer (same kind), else `NONE`.
    end: Vec<usize>,
    /// For a closer: the index of its matching opener, else `NONE`.
    open: Vec<usize>,
    /// The opener of the innermost group holding each token, else `NONE`.
    parent: Vec<usize>,
    /// For "(": the innermost "(" reached by unwrapping groups that exactly wrap one another.
    unwrap: Vec<usize>,
    /// Prefix count of identifiers in `DOC_PROTOTYPE_TARGETS`.
    doc_proto_prefix: Vec<u32>,
    /// For each index i: the first "return" identifier at or after i, else `len`.
    next_return: Vec<usize>,
}

impl Deref for Toks {
    type Target = [EvalTok];
    fn deref(&self) -> &[EvalTok] {
        &self.toks
    }
}

impl Toks {
    pub(super) fn new(toks: Vec<EvalTok>) -> Self {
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

    fn end_of(&self, opener: usize) -> Option<usize> {
        self.end.get(opener).copied().filter(|&e| e != NONE)
    }

    pub(super) fn open_of(&self, closer: usize) -> Option<usize> {
        self.open.get(closer).copied().filter(|&o| o != NONE)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum HostKind {
    Doc,
    Global,
    Nav,
    Perf,
}

/// Which rules find aliases.
#[derive(Clone, Copy)]
pub(super) struct AliasRules {
    /// `Object.create`, `Proxy`, a callback after a spread, a statement ended by a line break, and a frame's window
    /// or document read off a known host.
    pub(super) wide: bool,
    /// `?.['name']` on a host is read by its name, else it stays a host's.
    pub(super) names: bool,
}

pub(super) struct SensitiveAliases {
    pub(super) doc: HashSet<String>,
    pub(super) global: HashSet<String>,
    pub(super) nav: HashSet<String>,
    pub(super) perf: HashSet<String>,
    pub(super) doc_props: HashSet<String>,
    pub(super) global_props: HashSet<String>,
    pub(super) nav_props: HashSet<String>,
    pub(super) perf_props: HashSet<String>,
    pub(super) doc_fns: HashSet<String>,
    pub(super) global_fns: HashSet<String>,
    pub(super) nav_fns: HashSet<String>,
    pub(super) perf_fns: HashSet<String>,
    /// Bumped on every new alias; memoized classifications from older versions are ignored.
    version: u64,
    classify_memo: RefCell<ClassifyMemo>,
    depth: Cell<usize>,
    too_deep: Cell<bool>,
    /// An alias one rule adds can hide one of another kind, so the guard judges the expression again without
    /// the rules it used (`widened`, `named`).
    rules: AliasRules,
    widened: Cell<bool>,
    named: Cell<bool>,
}

impl SensitiveAliases {
    fn new(rules: AliasRules) -> Self {
        Self {
            doc: HashSet::from(["document".to_string()]),
            global: GLOBAL_HOSTS.iter().map(|s| (*s).to_string()).collect(),
            nav: HashSet::from(["navigator".to_string()]),
            perf: HashSet::from(["performance".to_string()]),
            doc_props: HashSet::from(["ownerDocument".to_string(), "contentDocument".to_string()]),
            global_props: HashSet::from([
                "contentWindow".to_string(),
                "defaultView".to_string(),
                "opener".to_string(),
            ]),
            nav_props: HashSet::new(),
            perf_props: HashSet::new(),
            doc_fns: HashSet::new(),
            global_fns: HashSet::new(),
            nav_fns: HashSet::new(),
            perf_fns: HashSet::new(),
            version: 0,
            classify_memo: RefCell::new(HashMap::new()),
            depth: Cell::new(0),
            too_deep: Cell::new(false),
            rules,
            widened: Cell::new(false),
            named: Cell::new(false),
        }
    }

    /// Whether a wider rule that matched may be used here; notes that it was.
    fn widens(&self) -> bool {
        self.widened.set(self.widened.get() || self.rules.wide);
        self.rules.wide
    }

    /// Whether a wider rule was used.
    pub(super) fn widened(&self) -> bool {
        self.widened.get()
    }

    /// Whether the chain of a host held a `?.['name']`.
    pub(super) fn named(&self) -> bool {
        self.named.get()
    }

    /// True once a classification nested deeper than `MAX_HOST_NESTING`; the guard then refuses.
    pub(super) fn too_deep(&self) -> bool {
        self.too_deep.get()
    }

    fn insert(&mut self, kind: HostKind, name: &str, as_prop: bool) -> bool {
        let target = match (kind, as_prop) {
            (HostKind::Doc, false) => &mut self.doc,
            (HostKind::Global, false) => &mut self.global,
            (HostKind::Nav, false) => &mut self.nav,
            (HostKind::Perf, false) => &mut self.perf,
            (HostKind::Doc, true) => &mut self.doc_props,
            (HostKind::Global, true) => &mut self.global_props,
            (HostKind::Nav, true) => &mut self.nav_props,
            (HostKind::Perf, true) => &mut self.perf_props,
        };
        let added = target.insert(name.to_string());
        if added {
            self.version += 1;
        }
        added
    }

    fn insert_fn(&mut self, kind: HostKind, name: &str) -> bool {
        let target = match kind {
            HostKind::Doc => &mut self.doc_fns,
            HostKind::Global => &mut self.global_fns,
            HostKind::Nav => &mut self.nav_fns,
            HostKind::Perf => &mut self.perf_fns,
        };
        let added = target.insert(name.to_string());
        if added {
            self.version += 1;
        }
        added
    }

    pub(super) fn fn_kind(&self, name: &str) -> Option<HostKind> {
        if self.doc_fns.contains(name) {
            Some(HostKind::Doc)
        } else if self.global_fns.contains(name) {
            Some(HostKind::Global)
        } else if self.nav_fns.contains(name) {
            Some(HostKind::Nav)
        } else if self.perf_fns.contains(name) {
            Some(HostKind::Perf)
        } else {
            None
        }
    }

    /// Whether a member of this name holds a host object whatever it is read from (`frame.contentWindow`).
    pub(super) fn is_host_prop(&self, name: &str) -> bool {
        [
            &self.doc_props,
            &self.global_props,
            &self.nav_props,
            &self.perf_props,
        ]
        .iter()
        .any(|props| props.contains(name))
    }

    pub(super) fn var_kind(&self, name: &str) -> Option<HostKind> {
        if self.doc.contains(name) {
            Some(HostKind::Doc)
        } else if self.global.contains(name) {
            Some(HostKind::Global)
        } else if self.nav.contains(name) {
            Some(HostKind::Nav)
        } else if self.perf.contains(name) {
            Some(HostKind::Perf)
        } else {
            None
        }
    }

    /// What `name[...]` is read from; a document's own keys are checked apart.
    pub(super) fn indexed_kind(&self, name: &str) -> Option<HostKind> {
        [
            (&self.global, HostKind::Global),
            (&self.nav, HostKind::Nav),
            (&self.perf, HostKind::Perf),
        ]
        .into_iter()
        .find_map(|(names, kind)| names.contains(name).then_some(kind))
    }

    fn is_sensitive_target_ident(&self, id: &str) -> bool {
        SENSITIVE_PROTO_TARGETS.contains(&id)
            || self.doc.contains(id)
            || self.global.contains(id)
            || self.nav.contains(id)
            || self.perf.contains(id)
            || self.doc_props.contains(id)
            || self.global_props.contains(id)
            || self.nav_props.contains(id)
            || self.perf_props.contains(id)
            || self.doc_fns.contains(id)
            || self.global_fns.contains(id)
            || self.nav_fns.contains(id)
            || self.perf_fns.contains(id)
    }
}

pub(super) fn is_dot(tok: Option<&EvalTok>) -> bool {
    matches!(tok, Some(EvalTok::Dot | EvalTok::OptDot))
}

pub(super) fn skip_opt_dot(tokens: &Toks, pos: usize) -> usize {
    if tokens.get(pos) == Some(&EvalTok::OptDot) {
        pos + 1
    } else {
        pos
    }
}

fn is_opener(tok: Option<&EvalTok>) -> bool {
    matches!(
        tok,
        Some(EvalTok::LParen | EvalTok::LBracket | EvalTok::LBrace)
    )
}

fn is_closer(tok: Option<&EvalTok>) -> bool {
    matches!(
        tok,
        Some(EvalTok::RParen | EvalTok::RBracket | EvalTok::RBrace)
    )
}

fn is_ident(tok: Option<&EvalTok>, name: &str) -> bool {
    matches!(tok, Some(EvalTok::Ident(id)) if id == name)
}

fn find_matching_delim_end(tokens: &Toks, open_pos: usize, open: &EvalTok) -> Option<usize> {
    if tokens.get(open_pos) != Some(open) {
        return None;
    }
    tokens.end_of(open_pos)
}

pub(super) fn find_matching_paren_end(tokens: &Toks, open_paren: usize) -> Option<usize> {
    find_matching_delim_end(tokens, open_paren, &EvalTok::LParen)
}

pub(super) fn find_matching_bracket_end(tokens: &Toks, open_bracket: usize) -> Option<usize> {
    find_matching_delim_end(tokens, open_bracket, &EvalTok::LBracket)
}

pub(super) fn find_matching_brace_end(tokens: &Toks, open_brace: usize) -> Option<usize> {
    find_matching_delim_end(tokens, open_brace, &EvalTok::LBrace)
}

/// Splits [start, end) at top-level commas, jumping over nested groups. An opener left open inside
/// the range keeps the rest of the range in the current segment.
pub(super) fn split_top_level(tokens: &Toks, start: usize, end: usize) -> Vec<(usize, usize)> {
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
pub(super) fn find_opening_delim(tokens: &Toks, pos: usize) -> Option<usize> {
    tokens.parent.get(pos).copied().filter(|&o| o != NONE)
}

pub(super) fn split_top_level_args(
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

pub(super) fn match_simple_member_name(tokens: &Toks, pos: usize) -> Option<(&str, usize)> {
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

pub(super) fn match_method_after(tokens: &Toks, pos: usize, names: &[&str]) -> Option<usize> {
    let (name, next) = match_simple_member_name(tokens, pos)?;
    names.contains(&name).then_some(next)
}

/// The member read at `pos`, for a host's chain; `?.['name']` counts only under the `names` rule.
fn read_member<'a>(
    tokens: &'a Toks,
    pos: usize,
    aliases: &SensitiveAliases,
) -> Option<(&'a str, usize)> {
    let optional_key = tokens.get(pos) == Some(&EvalTok::OptDot)
        && tokens.get(pos + 1) == Some(&EvalTok::LBracket);
    let member = match_simple_member_name(tokens, pos)?;
    if optional_key {
        aliases.named.set(true);
    }
    (!optional_key || aliases.rules.names).then_some(member)
}

fn read_method(
    tokens: &Toks,
    pos: usize,
    names: &[&str],
    aliases: &SensitiveAliases,
) -> Option<usize> {
    let (name, next) = read_member(tokens, pos, aliases)?;
    names.contains(&name).then_some(next)
}

fn slice_mentions_doc_proto_target(tokens: &Toks, start: usize, end: usize) -> bool {
    let hi = end.min(tokens.len());
    hi > start && tokens.doc_proto_prefix[hi] > tokens.doc_proto_prefix[start]
}

/// Prefix counts of identifiers naming a sensitive host or alias; built once the aliases are final.
pub(super) fn build_sensitive_target_prefix(tokens: &Toks, aliases: &SensitiveAliases) -> Vec<u32> {
    let mut prefix = vec![0u32; tokens.len() + 1];
    for (i, tok) in tokens.iter().enumerate() {
        let hit = matches!(tok, EvalTok::Ident(id) if aliases.is_sensitive_target_ident(id));
        prefix[i + 1] = prefix[i] + u32::from(hit);
    }
    prefix
}

pub(super) fn slice_mentions_sensitive_target(prefix: &[u32], start: usize, end: usize) -> bool {
    let hi = end.min(prefix.len().saturating_sub(1));
    hi > start && prefix[hi] > prefix[start]
}

/// Whether a new statement starts at `pos`: a value and then another one stand side by side only where a line
/// break ends the first (`const d = document`, then `d[k]` on the next line).
fn starts_statement(tokens: &Toks, pos: usize) -> bool {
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
pub(super) fn find_expr_end(tokens: &Toks, start: usize) -> usize {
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
pub(super) fn is_spread(tokens: &Toks, pos: usize) -> bool {
    pos >= 3 && tokens[pos - 3..pos].iter().all(|tok| *tok == EvalTok::Dot)
}

/// Whether the word at `pos` is a member or a private name (`o.class`, `this.#class`), so never a keyword.
pub(super) fn is_member_name(tokens: &Toks, pos: usize) -> bool {
    pos.checked_sub(1)
        .is_some_and(|p| matches!(tokens[p], EvalTok::Dot | EvalTok::OptDot | EvalTok::Hash))
}

/// Whether the value at `i`, ending before `next`, is only what `typeof` or `instanceof` looks at. Called,
/// indexed, read further or used as a tag, it runs first.
pub(super) fn is_type_tested(tokens: &Toks, i: usize, next: usize) -> bool {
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

/// What the expression at `start` holds. Values side by side may be one expression (a tag and its template,
/// `new function () {}`) or two statements, so the first statement alone counts only where the whole names no
/// host.
pub(super) fn classify_expr_at(
    tokens: &Toks,
    start: usize,
    aliases: &SensitiveAliases,
) -> Option<HostKind> {
    let end = find_expr_end(tokens, start);
    classify_host_expr(tokens, start, end, aliases).or_else(|| {
        if !aliases.rules.wide {
            return None;
        }
        let mut i = start;
        let (mut definition, mut saw_text) = (false, false);
        while i < end {
            let tok = tokens.get(i);
            definition |= is_ident(tok, "function") || is_ident(tok, "class");
            let boundary = i > start
                && starts_statement(tokens, i)
                && !(definition && tok == Some(&EvalTok::LBrace));
            // A template after a value is a tag's, so the statement may go on.
            let is_text = matches!(tok, Some(EvalTok::Str(_)));
            if boundary && !(is_text && saw_text) {
                let kind = classify_host_expr(tokens, start, i, aliases);
                if kind.is_some() && aliases.widens() {
                    return kind;
                }
                if !is_text {
                    return None;
                }
                saw_text = true;
            }
            i = match tokens.get(i) {
                tok if is_opener(tok) => tokens.end_of(i).unwrap_or(i + 1),
                _ => i + 1,
            };
        }
        None
    })
}

/// True when the token before pos ends a value, so "[" / "(" at pos indexes or calls it.
pub(super) fn ends_value(tokens: &Toks, pos: usize) -> bool {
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

pub(super) struct ChainWalk {
    pub(super) kind: Option<HostKind>,
    pub(super) cur: usize,
    pub(super) blocked: bool,
    pub(super) atom_kind: Option<HostKind>,
}

/// Resolves the atom at pos (alias, host prototype, array literal, container factory, group).
fn resolve_chain_atom(
    tokens: &Toks,
    pos: usize,
    end: usize,
    aliases: &SensitiveAliases,
) -> (Option<HostKind>, usize) {
    let none = (None, pos);
    match tokens.get(pos) {
        Some(EvalTok::LBracket) => {
            return match find_matching_bracket_end(tokens, pos) {
                Some(close) if close <= end => {
                    (classify_array_literal_host(tokens, pos, aliases), close)
                }
                _ => none,
            };
        }
        Some(EvalTok::LParen) => {
            return match find_matching_paren_end(tokens, pos) {
                Some(close) if close <= end => (
                    classify_host_expr(tokens, pos + 1, close - 1, aliases),
                    close,
                ),
                _ => none,
            };
        }
        _ => {}
    }
    let Some(EvalTok::Ident(first)) = tokens.get(pos) else {
        return none;
    };
    if let Some(vk) = aliases.var_kind(first) {
        return (Some(vk), pos + 1);
    }
    if tokens.get(pos + 1) == Some(&EvalTok::LParen) {
        if let Some(fk) = aliases.fn_kind(first)
            && let Some(close) = find_matching_paren_end(tokens, pos + 1)
            && close <= end
        {
            return (Some(fk), close);
        }
        return none;
    }
    let prototype_of = |kind: HostKind| match read_member(tokens, pos + 1, aliases) {
        Some(("prototype", next)) => (Some(kind), next),
        _ => none,
    };
    match first.as_str() {
        "Document" | "HTMLDocument" => prototype_of(HostKind::Doc),
        "Navigator" => prototype_of(HostKind::Nav),
        "Performance" => prototype_of(HostKind::Perf),
        "Object"
            if read_method(tokens, pos + 1, &["create"], aliases).is_some() && aliases.widens() =>
        {
            // What `Object.create(proto)` returns reads through to proto, so it is judged as proto.
            let Some(paren) = read_method(tokens, pos + 1, &["create"], aliases) else {
                return none;
            };
            let Some(close) = find_matching_paren_end(tokens, paren).filter(|&c| c <= end) else {
                return none;
            };
            match split_top_level_args(tokens, paren).and_then(|args| args.first().copied()) {
                Some((s, e)) => (classify_spreadable_host(tokens, s, e, aliases), close),
                None => none,
            }
        }
        "Object" | "Reflect" => {
            let Some(proto_paren) = read_method(tokens, pos + 1, &["getPrototypeOf"], aliases)
            else {
                return none;
            };
            let Some(close) = find_matching_paren_end(tokens, proto_paren).filter(|&c| c <= end)
            else {
                return none;
            };
            if let Some(inner) = classify_host_expr(tokens, proto_paren + 1, close - 1, aliases) {
                (Some(inner), close)
            } else if slice_mentions_doc_proto_target(tokens, proto_paren + 1, close - 1) {
                (Some(HostKind::Doc), close)
            } else {
                none
            }
        }
        "Array" => match read_method(tokens, pos + 1, ARRAY_FACTORY_METHODS, aliases) {
            Some(paren) if tokens.get(paren) == Some(&EvalTok::LParen) => {
                resolve_args_host(tokens, paren, end, aliases)
            }
            _ => none,
        },
        "new" => match (tokens.get(pos + 1), tokens.get(pos + 2)) {
            (Some(EvalTok::Ident(ctor)), Some(EvalTok::LParen))
                if CONTAINER_CONSTRUCTORS.contains(&ctor.as_str())
                    && (ctor != "Proxy" || aliases.widens()) =>
            {
                resolve_args_host(tokens, pos + 2, end, aliases)
            }
            _ => none,
        },
        _ => none,
    }
}

/// A call whose result holds its arguments (Array.from/of, new Set/Map/WeakRef): the first host
/// argument.
fn resolve_args_host(
    tokens: &Toks,
    open_paren: usize,
    end: usize,
    aliases: &SensitiveAliases,
) -> (Option<HostKind>, usize) {
    let Some(close) = find_matching_paren_end(tokens, open_paren).filter(|&c| c <= end) else {
        return (None, open_paren);
    };
    for (s, e) in split_top_level(tokens, open_paren + 1, close - 1) {
        if let Some(kind) = classify_spreadable_host(tokens, s, e, aliases) {
            return (Some(kind), close);
        }
    }
    (None, close)
}

/// Walks the postfix chain from the atom at pos (member names, container methods, index steps),
/// keeping the host kind a container of document/window/navigator/performance carries. Stops at the
/// first step that leaves the host (or at end); with `is_blocked_at` it also checks every step for a
/// sensitive read, and with `iterations` it records iteration callbacks called on a host container.
pub(super) fn walk_host_chain(
    tokens: &Toks,
    pos: usize,
    end: usize,
    aliases: &SensitiveAliases,
    is_blocked_at: Option<&dyn Fn(usize, HostKind) -> bool>,
    mut iterations: Option<&mut Vec<(usize, HostKind)>>,
) -> ChainWalk {
    let (atom_kind, atom_cur) = resolve_chain_atom(tokens, pos, end, aliases);
    let stop = |kind: Option<HostKind>, cur: usize, blocked: bool| ChainWalk {
        kind,
        cur,
        blocked,
        atom_kind,
    };
    let mut kind = atom_kind;
    let mut cur = atom_cur;
    let mut after_next = false;
    while let Some(k) = kind
        && cur < end
    {
        if is_blocked_at.is_some_and(|check| check(cur, k)) {
            return stop(kind, cur, true);
        }
        if let Some((name, next)) = read_member(tokens, cur, aliases) {
            let mapped = match name {
                "__proto__" => Some(k),
                "document" if k == HostKind::Global => Some(HostKind::Doc),
                "navigator" if k == HostKind::Global => Some(HostKind::Nav),
                "performance" if k == HostKind::Global => Some(HostKind::Perf),
                n if k == HostKind::Global && GLOBAL_HOSTS.contains(&n) => Some(k),
                n if aliases.doc_props.contains(n) => Some(HostKind::Doc),
                n if aliases.global_props.contains(n) => Some(HostKind::Global),
                n if aliases.nav_props.contains(n) => Some(HostKind::Nav),
                n if aliases.perf_props.contains(n) => Some(HostKind::Perf),
                "value" if after_next => Some(k),
                _ => None,
            };
            if let Some(m) = mapped {
                kind = Some(m);
                cur = next;
                after_next = false;
                continue;
            }
            let keeps = CONTAINER_KEEP_METHODS.contains(&name);
            let iterates = ITERATION_CALLBACK_METHODS.contains(&name);
            if (keeps || iterates) && tokens.get(next) == Some(&EvalTok::LParen) {
                let Some(close) = find_matching_paren_end(tokens, next).filter(|&c| c <= end)
                else {
                    return stop(None, cur, false);
                };
                if iterates && let Some(out) = iterations.as_deref_mut() {
                    out.push((next, k));
                }
                if !keeps {
                    return stop(None, close, false);
                }
                after_next = name == "next";
                cur = close;
                continue;
            }
            return stop(None, cur, false);
        }
        let p = skip_opt_dot(tokens, cur);
        if tokens.get(p) == Some(&EvalTok::LBracket) {
            let Some(close) = find_matching_bracket_end(tokens, p).filter(|&c| c <= end) else {
                return stop(None, cur, false);
            };
            cur = close;
            after_next = false;
            continue;
        }
        break;
    }
    stop(kind, cur, false)
}

pub(super) fn classify_spreadable_host(
    tokens: &Toks,
    start: usize,
    end: usize,
    aliases: &SensitiveAliases,
) -> Option<HostKind> {
    let mut s = start;
    if tokens.get(s) == Some(&EvalTok::Dot)
        && tokens.get(s + 1) == Some(&EvalTok::Dot)
        && tokens.get(s + 2) == Some(&EvalTok::Dot)
    {
        s += 3;
    }
    classify_host_expr(tokens, s, end, aliases)
}

pub(super) fn classify_host_expr(
    tokens: &Toks,
    start: usize,
    end: usize,
    aliases: &SensitiveAliases,
) -> Option<HostKind> {
    #[cfg(test)]
    super::tokenizer::record_classify_call();
    if let Some(&(version, kind)) = aliases.classify_memo.borrow().get(&(start, end))
        && version == aliases.version
    {
        return kind;
    }
    if aliases.depth.get() >= MAX_HOST_NESTING {
        aliases.too_deep.set(true);
        return None;
    }
    aliases.depth.set(aliases.depth.get() + 1);
    let kind = classify_host_expr_uncached(tokens, start, end, aliases);
    aliases.depth.set(aliases.depth.get() - 1);
    aliases
        .classify_memo
        .borrow_mut()
        .insert((start, end), (aliases.version, kind));
    kind
}

fn classify_host_expr_uncached(
    tokens: &Toks,
    start: usize,
    mut end: usize,
    aliases: &SensitiveAliases,
) -> Option<HostKind> {
    let mut pos = start;
    if pos < end && tokens.get(pos) == Some(&EvalTok::LParen) && tokens.end_of(pos) == Some(end) {
        let inner = tokens.unwrap[pos];
        pos = inner + 1;
        end = tokens.end_of(inner).unwrap_or(pos + 1) - 1;
    }
    if pos >= end {
        return None;
    }
    let segs = split_top_level(tokens, pos, end);
    if segs.len() > 1
        && let Some(&(last_start, _)) = segs.last()
    {
        return classify_host_expr(tokens, last_start, end, aliases);
    }

    let walk = walk_host_chain(tokens, pos, end, aliases, None, None);
    if walk.atom_kind.is_some() {
        if walk.kind.is_some() && walk.cur == end {
            return walk.kind;
        }
        // `document.querySelector('iframe').contentWindow`.
        let dotted = end >= 2 && is_dot(tokens.get(end - 2));
        let kind = match tokens.get(end - 1) {
            Some(EvalTok::Ident(tail)) if dotted => match tail.as_str() {
                "contentWindow" => Some(HostKind::Global),
                "contentDocument" => Some(HostKind::Doc),
                _ => None,
            },
            _ => None,
        };
        return kind.filter(|_| aliases.widens());
    }
    if end >= pos + 2
        && is_dot(tokens.get(end - 2))
        && let Some(EvalTok::Ident(tail)) = tokens.get(end - 1)
    {
        if aliases.doc_props.contains(tail.as_str()) {
            return Some(HostKind::Doc);
        }
        if aliases.global_props.contains(tail.as_str()) {
            return Some(HostKind::Global);
        }
        if aliases.nav_props.contains(tail.as_str()) {
            return Some(HostKind::Nav);
        }
        if aliases.perf_props.contains(tail.as_str()) {
            return Some(HostKind::Perf);
        }
    }
    None
}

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
                let p_start = if tokens.get(i + 1) == Some(&EvalTok::LParen) {
                    Some(i + 1)
                } else if tokens.get(i + 2) == Some(&EvalTok::LParen) {
                    Some(i + 2)
                } else {
                    None
                };
                if let Some(ps) = p_start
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

fn classify_array_literal_host(
    tokens: &Toks,
    open_bracket: usize,
    aliases: &SensitiveAliases,
) -> Option<HostKind> {
    let close = find_matching_bracket_end(tokens, open_bracket)?;
    split_top_level(tokens, open_bracket + 1, close - 1)
        .into_iter()
        .filter(|&(s, e)| s < e)
        .find_map(|(s, e)| classify_spreadable_host(tokens, s, e, aliases))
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
            let p_start = if tokens.get(s + 1) == Some(&EvalTok::LParen) {
                Some(s + 1)
            } else if tokens.get(s + 2) == Some(&EvalTok::LParen) {
                Some(s + 2)
            } else {
                None
            };
            if let Some(ps) = p_start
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

pub(super) fn collect_sensitive_aliases(tokens: &Toks, rules: AliasRules) -> SensitiveAliases {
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
                    if let Some(EvalTok::Ident(lhs)) = tokens.get(i - 1) {
                        let as_prop = i >= 2 && is_dot(tokens.get(i - 2));
                        let kind = classify_expr_at(tokens, i + 1, &aliases).or_else(|| {
                            (tokens.get(i + 1) == Some(&EvalTok::LBracket))
                                .then(|| classify_array_literal_host(tokens, i + 1, &aliases))
                                .flatten()
                        });
                        if let Some(k) = kind {
                            aliases.insert(k, lhs, as_prop);
                        }
                        if !as_prop {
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
                                    find_matching_brace_end(tokens, ap + 1).and_then(|b_end| {
                                        bodies.first_host(tokens, ap + 2, b_end - 1, &aliases)
                                    })
                                } else {
                                    classify_expr_at(tokens, ap + 1, &aliases)
                                };
                                if let Some(rk) = ret_kind {
                                    aliases.insert_fn(rk, lhs);
                                }
                            } else if is_ident(tokens.get(i + 1), "function") {
                                let p_start = if tokens.get(i + 2) == Some(&EvalTok::LParen) {
                                    Some(i + 2)
                                } else if tokens.get(i + 3) == Some(&EvalTok::LParen) {
                                    Some(i + 3)
                                } else {
                                    None
                                };
                                if let Some(ps) = p_start
                                    && let Some(p_end) = find_matching_paren_end(tokens, ps)
                                    && tokens.get(p_end) == Some(&EvalTok::LBrace)
                                    && let Some(b_end) = find_matching_brace_end(tokens, p_end)
                                    && let Some(rk) =
                                        bodies.first_host(tokens, p_end + 1, b_end - 1, &aliases)
                                {
                                    aliases.insert_fn(rk, lhs);
                                }
                            }
                        }
                    }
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
                    if let Some(brace_end) = find_matching_brace_end(tokens, i)
                        && tokens.get(brace_end) == Some(&EvalTok::Eq)
                        && let Some(rhs_kind) = classify_expr_at(tokens, brace_end + 1, &aliases)
                    {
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
                            let target_kind = match key {
                                "document" => Some(HostKind::Doc),
                                "navigator" => Some(HostKind::Nav),
                                "performance" => Some(HostKind::Perf),
                                k if GLOBAL_HOSTS.contains(&k) => Some(HostKind::Global),
                                _ => None,
                            };
                            if let Some(kind) = target_kind {
                                aliases.insert(kind, alias_name, false);
                            }
                        }
                    }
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
