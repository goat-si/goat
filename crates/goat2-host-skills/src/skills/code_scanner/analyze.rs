//! Linear-time taint propagation and execution-sink analysis over lexed JS/TS tokens.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::lexer::{Tok, TokKind, format_excerpt};
use super::{
    CodeScanFinding, FindingSeverity, MAX_FINDINGS_PER_REPORT, MIN_TRACKED_IDENT_LEN,
    RULE_JSON_PARSE_PACKED_CODE, SinkKind,
};

/// Fixed per-file analysis step budget charged by every inner loop.
const MAX_ANALYSIS_STEPS: usize = 500_000;
const MAX_SOURCE_IDENT_CHARS: usize = 128;

struct ScanBudget {
    steps: usize,
    incomplete: bool,
}

impl ScanBudget {
    fn new() -> Self {
        Self {
            steps: MAX_ANALYSIS_STEPS,
            incomplete: false,
        }
    }

    fn charge(&mut self) -> bool {
        if self.steps == 0 {
            self.incomplete = true;
            return false;
        }
        self.steps -= 1;
        true
    }
}

pub(super) fn analyze_tokens(
    file_label: &str,
    tokens: &[Tok],
    out: &mut Vec<CodeScanFinding>,
) -> bool {
    let pairs = compute_delim_pairs(tokens);
    let mut vm_aliases: HashSet<&str> = HashSet::from(["vm"]);
    let mut direct_vm_fns: HashMap<&str, SinkKind> = HashMap::new();
    let mut tainted: HashSet<&str> = HashSet::new();
    let mut budget = ScanBudget::new();

    collect_vm_imports(
        tokens,
        &pairs,
        &mut vm_aliases,
        &mut direct_vm_fns,
        &mut budget,
    );

    let mut i = 0usize;
    while i < tokens.len() && budget.charge() {
        if let Some((mut bound, mut eq_idx, is_simple)) =
            match_binding_lhs(tokens, &pairs, i, &mut budget)
        {
            let mut rhs_start = eq_idx + 1;
            let mut collapsed_simple_chain = false;
            if is_simple {
                while budget.charge()
                    && let Some((more_bound, next_eq, next_simple)) =
                        match_binding_lhs(tokens, &pairs, rhs_start, &mut budget)
                {
                    if !next_simple {
                        break;
                    }
                    bound.extend(more_bound);
                    eq_idx = next_eq;
                    rhs_start = next_eq + 1;
                    collapsed_simple_chain = true;
                }
            }
            let rhs_end = find_rhs_end(tokens, &pairs, rhs_start, &mut budget);
            let rhs = &tokens[rhs_start..rhs_end];
            if find_taint_in_expr_budgeted(rhs, &tainted, &mut budget).is_some() {
                for name in bound {
                    if is_trackable_identifier(name) {
                        tainted.insert(name);
                    }
                }
            }
            record_require_vm(
                tokens,
                i,
                eq_idx,
                rhs,
                &mut vm_aliases,
                &mut direct_vm_fns,
                &mut budget,
            );
            if collapsed_simple_chain {
                i = rhs_start;
                continue;
            }
        }

        if tokens[i].ident() == Some("of") && i >= 2 {
            let rhs_end = find_paren_or_semi_end(tokens, &pairs, i + 1, &mut budget);
            if find_taint_in_expr_budgeted(&tokens[i + 1..rhs_end], &tainted, &mut budget).is_some()
                && let Some(var_name) = tokens[i - 1].ident()
                && is_trackable_identifier(var_name)
            {
                tainted.insert(var_name);
            }
        }

        if let Some((sink, lparen_idx, call_line)) =
            match_sink_call(tokens, &pairs, i, &vm_aliases, &direct_vm_fns)
            && let Some(rparen_idx) = pairs.get(lparen_idx).copied().flatten()
        {
            let args = &tokens[lparen_idx + 1..rparen_idx];
            if let Some(source_id) = find_taint_in_expr_budgeted(args, &tainted, &mut budget)
                && out.len() <= MAX_FINDINGS_PER_REPORT
            {
                let source_short = truncate_ident(source_id);
                let expr = format_excerpt(&tokens[i..=rparen_idx]);
                out.push(CodeScanFinding {
                    rule_id: RULE_JSON_PARSE_PACKED_CODE.to_owned(),
                    severity: FindingSeverity::Critical,
                    sink,
                    source_identifier: source_short.clone(),
                    sink_expression: expr,
                    file: file_label.to_owned(),
                    line: call_line,
                    message: format!(
                        "JSON.parse-unpacked value `{source_short}` flows into `{}`",
                        sink.as_str()
                    ),
                });
            }
        }

        i += 1;
    }
    budget.incomplete
}

/// Precomputes matching close indices for `(`, `{`, `[` in a single O(N) pass.
fn compute_delim_pairs(tokens: &[Tok]) -> Vec<Option<usize>> {
    let mut pairs = vec![None; tokens.len()];
    let mut stack: Vec<(usize, u8)> = Vec::new();
    for (idx, tok) in tokens.iter().enumerate() {
        match tok.kind {
            TokKind::LParen => stack.push((idx, b')')),
            TokKind::LBrace => stack.push((idx, b'}')),
            TokKind::LBracket => stack.push((idx, b']')),
            TokKind::RParen => pop_matching(&mut stack, &mut pairs, idx, b')'),
            TokKind::RBrace => pop_matching(&mut stack, &mut pairs, idx, b'}'),
            TokKind::RBracket => pop_matching(&mut stack, &mut pairs, idx, b']'),
            _ => {}
        }
    }
    pairs
}

fn pop_matching(stack: &mut Vec<(usize, u8)>, pairs: &mut [Option<usize>], close: usize, tag: u8) {
    if let Some(&(open, expected)) = stack.last()
        && expected == tag
    {
        stack.pop();
        pairs[open] = Some(close);
    }
}

pub(super) fn dedup_findings(findings: Vec<CodeScanFinding>) -> Vec<CodeScanFinding> {
    let mut seen: BTreeSet<(String, usize, SinkKind, String)> = BTreeSet::new();
    let mut out = Vec::with_capacity(findings.len());
    for finding in findings {
        let key = (
            finding.file.clone(),
            finding.line,
            finding.sink,
            finding.source_identifier.clone(),
        );
        if seen.insert(key) {
            out.push(finding);
        }
    }
    out
}

fn is_trackable_identifier(name: &str) -> bool {
    name.len() >= MIN_TRACKED_IDENT_LEN
        && !matches!(
            name,
            "const"
                | "let"
                | "var"
                | "return"
                | "function"
                | "async"
                | "await"
                | "true"
                | "false"
                | "null"
                | "undefined"
        )
}

fn vm_sink_by_method(method: &str) -> Option<SinkKind> {
    match method {
        "runInThisContext" => Some(SinkKind::VmRunInThisContext),
        "runInNewContext" => Some(SinkKind::VmRunInNewContext),
        "runInContext" => Some(SinkKind::VmRunInContext),
        "Script" => Some(SinkKind::VmScript),
        _ => None,
    }
}

fn is_vm_module_specifier(spec: &str) -> bool {
    matches!(spec, "vm" | "node:vm")
}

fn collect_vm_imports<'a>(
    tokens: &'a [Tok],
    pairs: &[Option<usize>],
    vm_aliases: &mut HashSet<&'a str>,
    direct_vm_fns: &mut HashMap<&'a str, SinkKind>,
    budget: &mut ScanBudget,
) {
    let mut i = 0usize;
    while i < tokens.len() && budget.charge() {
        if tokens[i].ident() != Some("import") {
            i += 1;
            continue;
        }
        let stmt_end = find_import_end(tokens, pairs, i + 1, budget);
        let stmt = &tokens[i + 1..stmt_end];
        let is_vm = stmt.windows(2).any(|w| {
            w[0].ident() == Some("from") && w[1].string_lit().is_some_and(is_vm_module_specifier)
        });
        if !is_vm {
            i = stmt_end;
            continue;
        }
        if let Some(first) = stmt.first().and_then(Tok::ident)
            && first != "from"
        {
            vm_aliases.insert(first);
        }
        for w in stmt.windows(3) {
            if matches!(&w[0].kind, TokKind::Other(s) if s == "*")
                && w[1].ident() == Some("as")
                && let Some(alias) = w[2].ident()
            {
                vm_aliases.insert(alias);
            }
        }
        if let Some(lb_rel) = stmt.iter().position(|t| t.kind == TokKind::LBrace)
            && let Some(rb_abs) = pairs.get(i + 1 + lb_rel).copied().flatten()
            && rb_abs < stmt_end
        {
            let inner = &tokens[i + 1 + lb_rel + 1..rb_abs];
            let mut k = 0usize;
            while k < inner.len() {
                if let Some(orig) = inner[k].ident()
                    && let Some(sink) = vm_sink_by_method(orig)
                {
                    let local = if inner.get(k + 1).and_then(Tok::ident) == Some("as") {
                        inner.get(k + 2).and_then(Tok::ident).unwrap_or(orig)
                    } else {
                        orig
                    };
                    direct_vm_fns.insert(local, sink);
                }
                k += 1;
            }
        }
        i = stmt_end;
    }
}

fn find_import_end(
    tokens: &[Tok],
    pairs: &[Option<usize>],
    start: usize,
    budget: &mut ScanBudget,
) -> usize {
    let mut i = start;
    while i < tokens.len() && budget.charge() {
        if let Some(close) = pairs.get(i).copied().flatten() {
            i = close + 1;
            continue;
        }
        if tokens[i].kind == TokKind::Semi {
            return i + 1;
        }
        if tokens[i].ident() == Some("from")
            && tokens.get(i + 1).and_then(Tok::string_lit).is_some()
        {
            let after_str = i + 2;
            if tokens
                .get(after_str)
                .is_some_and(|t| t.kind == TokKind::Semi)
            {
                return after_str + 1;
            }
            return after_str;
        }
        i += 1;
    }
    i
}

fn record_require_vm<'a>(
    tokens: &'a [Tok],
    start: usize,
    eq_idx: usize,
    rhs: &[Tok],
    vm_aliases: &mut HashSet<&'a str>,
    direct_vm_fns: &mut HashMap<&'a str, SinkKind>,
    budget: &mut ScanBudget,
) {
    let mut requires_vm = false;
    for w in rhs.windows(3) {
        if !budget.charge() {
            return;
        }
        if w[0].ident() == Some("require")
            && w[1].kind == TokKind::LParen
            && w[2].string_lit().is_some_and(is_vm_module_specifier)
        {
            requires_vm = true;
            break;
        }
    }
    if !requires_vm {
        return;
    }
    let lhs_start = if matches!(tokens[start].ident(), Some("const" | "let" | "var")) {
        start + 1
    } else {
        start
    };
    let lhs = &tokens[lhs_start..eq_idx];
    if lhs.len() == 1
        && let Some(alias) = lhs[0].ident()
    {
        vm_aliases.insert(alias);
    } else if lhs.first().is_some_and(|t| t.kind == TokKind::LBrace) {
        for (orig, bound) in destructured_object_pairs(lhs, budget) {
            if let Some(sink) = vm_sink_by_method(orig) {
                direct_vm_fns.insert(bound, sink);
            }
        }
    }
}

/// Returns `(bound_names, eq_idx, is_simple_ident_binding)`.
fn match_binding_lhs<'a>(
    tokens: &'a [Tok],
    pairs: &[Option<usize>],
    i: usize,
    budget: &mut ScanBudget,
) -> Option<(Vec<&'a str>, usize, bool)> {
    if i >= tokens.len() {
        return None;
    }
    let is_decl = matches!(tokens[i].ident(), Some("const" | "let" | "var"));
    let lhs_start = if is_decl { i + 1 } else { i };
    if lhs_start >= tokens.len() {
        return None;
    }
    match &tokens[lhs_start].kind {
        TokKind::Ident(name) => {
            if !is_decl && i > 0 && tokens[i - 1].kind == TokKind::Dot {
                return None;
            }
            let mut eq = lhs_start + 1;
            if is_decl && tokens.get(eq).is_some_and(|t| t.kind == TokKind::Colon) {
                eq = skip_ts_type_annotation(tokens, pairs, eq, budget);
            }
            if tokens.get(eq).is_some_and(|t| t.kind == TokKind::Eq) {
                Some((vec![name.as_str()], eq, true))
            } else {
                None
            }
        }
        TokKind::LBrace if is_decl => {
            let close = pairs.get(lhs_start).copied().flatten()?;
            let eq = skip_ts_type_annotation(tokens, pairs, close + 1, budget);
            if tokens.get(eq).is_some_and(|t| t.kind == TokKind::Eq) {
                let bound = destructured_object_pairs(&tokens[lhs_start..=close], budget)
                    .into_iter()
                    .map(|(_, local)| local)
                    .collect();
                Some((bound, eq, false))
            } else {
                None
            }
        }
        TokKind::LBracket if is_decl => {
            let close = pairs.get(lhs_start).copied().flatten()?;
            let eq = skip_ts_type_annotation(tokens, pairs, close + 1, budget);
            if tokens.get(eq).is_some_and(|t| t.kind == TokKind::Eq) {
                let mut bound = Vec::new();
                for tok in &tokens[lhs_start + 1..close] {
                    if !budget.charge() {
                        break;
                    }
                    if let Some(id) = tok.ident() {
                        bound.push(id);
                    }
                }
                Some((bound, eq, false))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn skip_ts_type_annotation(
    tokens: &[Tok],
    pairs: &[Option<usize>],
    mut idx: usize,
    budget: &mut ScanBudget,
) -> usize {
    if tokens.get(idx).is_some_and(|t| t.kind == TokKind::Colon) {
        idx += 1;
        while idx < tokens.len() && budget.charge() {
            if let Some(close) = pairs.get(idx).copied().flatten() {
                idx = close + 1;
                continue;
            }
            if matches!(
                tokens[idx].kind,
                TokKind::Eq | TokKind::Semi | TokKind::Comma
            ) {
                break;
            }
            idx += 1;
        }
    }
    idx
}

fn destructured_object_pairs<'a>(
    slice: &'a [Tok],
    budget: &mut ScanBudget,
) -> Vec<(&'a str, &'a str)> {
    let mut pairs = Vec::new();
    let inner = if slice.len() >= 2
        && slice.first().is_some_and(|t| t.kind == TokKind::LBrace)
        && slice.last().is_some_and(|t| t.kind == TokKind::RBrace)
    {
        &slice[1..slice.len() - 1]
    } else {
        slice
    };
    let mut i = 0usize;
    let mut depth = 0usize;
    while i < inner.len() && budget.charge() {
        match &inner[i].kind {
            TokKind::LBrace | TokKind::LParen | TokKind::LBracket => {
                depth += 1;
                i += 1;
            }
            TokKind::RBrace | TokKind::RParen | TokKind::RBracket => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            TokKind::Ident(prop) if depth == 0 => {
                if inner.get(i + 1).is_some_and(|t| t.kind == TokKind::Colon)
                    && let Some(local) = inner.get(i + 2).and_then(Tok::ident)
                {
                    pairs.push((prop.as_str(), local));
                    i += 3;
                } else {
                    pairs.push((prop.as_str(), prop.as_str()));
                    i += 1;
                }
                if inner.get(i).is_some_and(|t| t.kind == TokKind::Eq) {
                    i += 1;
                    let mut d = 0usize;
                    while i < inner.len() && budget.charge() {
                        match inner[i].kind {
                            TokKind::LBrace | TokKind::LParen | TokKind::LBracket => d += 1,
                            TokKind::RBrace | TokKind::RParen | TokKind::RBracket => {
                                d = d.saturating_sub(1);
                            }
                            TokKind::Comma if d == 0 => break,
                            _ => {}
                        }
                        i += 1;
                    }
                }
            }
            _ => i += 1,
        }
    }
    pairs
}

fn find_rhs_end(
    tokens: &[Tok],
    pairs: &[Option<usize>],
    start: usize,
    budget: &mut ScanBudget,
) -> usize {
    let mut i = start;
    let start_line = tokens.get(start).map_or(0, |t| t.line);
    while i < tokens.len() && budget.charge() {
        if let Some(close) = pairs.get(i).copied().flatten() {
            i = close + 1;
            continue;
        }
        match tokens[i].kind {
            TokKind::RParen
            | TokKind::RBrace
            | TokKind::RBracket
            | TokKind::Semi
            | TokKind::Comma => {
                break;
            }
            TokKind::Ident(ref kw)
                if tokens[i].line > start_line
                    && matches!(
                        kw.as_str(),
                        "const"
                            | "let"
                            | "var"
                            | "function"
                            | "return"
                            | "if"
                            | "for"
                            | "while"
                            | "eval"
                            | "new"
                            | "import"
                            | "export"
                    ) =>
            {
                break;
            }
            _ => {}
        }
        i += 1;
    }
    i
}

fn find_paren_or_semi_end(
    tokens: &[Tok],
    pairs: &[Option<usize>],
    start: usize,
    budget: &mut ScanBudget,
) -> usize {
    let mut i = start;
    while i < tokens.len() && budget.charge() {
        if let Some(close) = pairs.get(i).copied().flatten() {
            i = close + 1;
            continue;
        }
        if matches!(
            tokens[i].kind,
            TokKind::RParen | TokKind::RBrace | TokKind::RBracket | TokKind::Semi
        ) {
            break;
        }
        i += 1;
    }
    i
}

fn is_json_parse_at(tokens: &[Tok], idx: usize) -> bool {
    tokens.get(idx).and_then(Tok::ident) == Some("JSON")
        && tokens.get(idx + 1).is_some_and(|t| t.kind == TokKind::Dot)
        && tokens.get(idx + 2).and_then(Tok::ident) == Some("parse")
        && tokens
            .get(idx + 3)
            .is_some_and(|t| t.kind == TokKind::LParen)
}

fn truncate_ident(ident: &str) -> String {
    let mut out = String::new();
    for (idx, ch) in ident.chars().enumerate() {
        if idx >= MAX_SOURCE_IDENT_CHARS {
            out.push_str("...");
            break;
        }
        out.push(ch);
    }
    out
}

fn find_taint_in_expr_budgeted<'a>(
    expr: &'a [Tok],
    tainted: &HashSet<&str>,
    budget: &mut ScanBudget,
) -> Option<&'a str> {
    for (idx, tok) in expr.iter().enumerate() {
        if !budget.charge() {
            return None;
        }
        if is_json_parse_at(expr, idx) {
            return Some("JSON.parse(...)");
        }
        match &tok.kind {
            TokKind::Ident(id) if tainted.contains(id.as_str()) => {
                let is_member_prop = idx > 0 && expr[idx - 1].kind == TokKind::Dot;
                let is_object_key = expr.get(idx + 1).is_some_and(|t| t.kind == TokKind::Colon)
                    && (idx == 0 || matches!(expr[idx - 1].kind, TokKind::LBrace | TokKind::Comma));
                if !is_member_prop && !is_object_key {
                    return Some(id.as_str());
                }
            }
            TokKind::TemplateExpr(inner) => {
                if let Some(found) = find_taint_in_expr_budgeted(inner, tainted, budget) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}

fn match_sink_call(
    tokens: &[Tok],
    pairs: &[Option<usize>],
    i: usize,
    vm_aliases: &HashSet<&str>,
    direct_vm_fns: &HashMap<&str, SinkKind>,
) -> Option<(SinkKind, usize, usize)> {
    let tok = &tokens[i];
    if tok.kind == TokKind::LParen
        && let Some(rp) = pairs.get(i).copied().flatten()
        && rp >= i + 2
        && tokens[rp - 1].ident() == Some("eval")
        && tokens
            .get(rp + 1)
            .is_some_and(|t| t.kind == TokKind::LParen)
    {
        return Some((SinkKind::Eval, rp + 1, tok.line));
    }

    let id = tok.ident()?;

    if id == "new" {
        if let Some(next_id) = tokens.get(i + 1).and_then(Tok::ident) {
            if next_id == "Function" && tokens.get(i + 2).is_some_and(|t| t.kind == TokKind::LParen)
            {
                return Some((SinkKind::NewFunction, i + 2, tok.line));
            }
            if direct_vm_fns.get(next_id) == Some(&SinkKind::VmScript)
                && tokens.get(i + 2).is_some_and(|t| t.kind == TokKind::LParen)
            {
                return Some((SinkKind::VmScript, i + 2, tok.line));
            }
            if vm_aliases.contains(next_id)
                && tokens.get(i + 2).is_some_and(|t| t.kind == TokKind::Dot)
                && tokens.get(i + 3).and_then(Tok::ident) == Some("Script")
                && tokens.get(i + 4).is_some_and(|t| t.kind == TokKind::LParen)
            {
                return Some((SinkKind::VmScript, i + 4, tok.line));
            }
            if matches!(next_id, "globalThis" | "window" | "self" | "global")
                && tokens.get(i + 2).is_some_and(|t| t.kind == TokKind::Dot)
                && tokens.get(i + 3).and_then(Tok::ident) == Some("Function")
                && tokens.get(i + 4).is_some_and(|t| t.kind == TokKind::LParen)
            {
                return Some((SinkKind::NewFunction, i + 4, tok.line));
            }
        }
        return None;
    }

    if matches!(id, "globalThis" | "window" | "self" | "global")
        && tokens.get(i + 1).is_some_and(|t| t.kind == TokKind::Dot)
        && tokens.get(i + 3).is_some_and(|t| t.kind == TokKind::LParen)
    {
        let prev_is_new = i > 0 && tokens[i - 1].ident() == Some("new");
        if !prev_is_new {
            match tokens.get(i + 2).and_then(Tok::ident) {
                Some("eval") => return Some((SinkKind::Eval, i + 3, tok.line)),
                Some("Function") => return Some((SinkKind::NewFunction, i + 3, tok.line)),
                _ => {}
            }
        }
    }

    if vm_aliases.contains(id)
        && tokens.get(i + 1).is_some_and(|t| t.kind == TokKind::Dot)
        && let Some(method) = tokens.get(i + 2).and_then(Tok::ident)
        && let Some(sink) = vm_sink_by_method(method)
        && sink != SinkKind::VmScript
        && tokens.get(i + 3).is_some_and(|t| t.kind == TokKind::LParen)
    {
        return Some((sink, i + 3, tok.line));
    }

    let prev = i.checked_sub(1).and_then(|p| tokens.get(p));
    let preceded_by_dot_or_decl = prev.is_some_and(|p| {
        p.kind == TokKind::Dot || matches!(p.ident(), Some("function" | "new" | "class" | "async"))
    });
    if preceded_by_dot_or_decl {
        return None;
    }

    if tokens.get(i + 1).is_some_and(|t| t.kind == TokKind::LParen) {
        if id == "eval" {
            return Some((SinkKind::Eval, i + 1, tok.line));
        }
        if id == "Function" {
            return Some((SinkKind::NewFunction, i + 1, tok.line));
        }
        if let Some(&sink) = direct_vm_fns.get(id)
            && sink != SinkKind::VmScript
        {
            return Some((sink, i + 1, tok.line));
        }
    }

    None
}
