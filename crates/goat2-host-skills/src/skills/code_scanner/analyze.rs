//! Taint propagation and execution-sink analysis over lexed JavaScript/TypeScript tokens.

use std::collections::{BTreeSet, HashMap, HashSet};

use super::lexer::{Tok, TokKind, format_excerpt};
use super::{
    CodeScanFinding, FindingSeverity, MIN_TRACKED_IDENT_LEN, RULE_JSON_PARSE_PACKED_CODE, SinkKind,
};

pub(super) fn analyze_tokens(file_label: &str, tokens: &[Tok], out: &mut Vec<CodeScanFinding>) {
    let mut vm_aliases: HashSet<String> = HashSet::from(["vm".to_owned()]);
    let mut direct_vm_fns: HashMap<String, SinkKind> = HashMap::new();
    let mut tainted: HashMap<String, String> = HashMap::new();

    collect_vm_imports(tokens, &mut vm_aliases, &mut direct_vm_fns);

    let mut i = 0usize;
    while i < tokens.len() {
        if let Some((bound, eq_idx)) = match_binding_lhs(tokens, i) {
            let rhs_end = find_rhs_end(tokens, eq_idx + 1);
            let rhs = &tokens[eq_idx + 1..rhs_end];
            if let Some(source) = find_taint_in_expr(rhs, &tainted) {
                for name in bound {
                    if is_trackable_identifier(&name) {
                        tainted.insert(name, source.clone());
                    }
                }
            }
            record_require_vm(tokens, i, eq_idx, rhs, &mut vm_aliases, &mut direct_vm_fns);
        }

        if tokens[i].ident() == Some("of") && i >= 2 {
            let rhs_end = find_paren_or_semi_end(tokens, i + 1);
            if let Some(source) = find_taint_in_expr(&tokens[i + 1..rhs_end], &tainted)
                && let Some(var_name) = tokens[i - 1].ident()
                && is_trackable_identifier(var_name)
            {
                tainted.insert(var_name.to_owned(), source);
            }
        }

        if let Some((sink, lparen_idx, call_line)) =
            match_sink_call(tokens, i, &vm_aliases, &direct_vm_fns)
            && let Some(rparen_idx) =
                matching_delim(tokens, lparen_idx, TokKind::LParen, TokKind::RParen)
        {
            let args = &tokens[lparen_idx + 1..rparen_idx];
            if let Some(source_id) = find_taint_in_expr(args, &tainted) {
                let expr = format_excerpt(&tokens[i..=rparen_idx]);
                out.push(CodeScanFinding {
                    rule_id: RULE_JSON_PARSE_PACKED_CODE.to_owned(),
                    severity: FindingSeverity::Critical,
                    sink,
                    source_identifier: source_id.clone(),
                    sink_expression: expr,
                    file: file_label.to_owned(),
                    line: call_line,
                    message: format!(
                        "JSON.parse-unpacked value `{source_id}` flows into `{}`",
                        sink.as_str()
                    ),
                });
            }
        }

        i += 1;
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
        _ => None,
    }
}

fn is_vm_module_specifier(spec: &str) -> bool {
    matches!(spec, "vm" | "node:vm")
}

fn collect_vm_imports(
    tokens: &[Tok],
    vm_aliases: &mut HashSet<String>,
    direct_vm_fns: &mut HashMap<String, SinkKind>,
) {
    let mut i = 0usize;
    while i < tokens.len() {
        if tokens[i].ident() != Some("import") {
            i += 1;
            continue;
        }
        let stmt_end = find_statement_end(tokens, i + 1);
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
            vm_aliases.insert(first.to_owned());
        }
        for w in stmt.windows(3) {
            if matches!(&w[0].kind, TokKind::Other(s) if s == "*")
                && w[1].ident() == Some("as")
                && let Some(alias) = w[2].ident()
            {
                vm_aliases.insert(alias.to_owned());
            }
        }
        if let Some(lb) = stmt.iter().position(|t| t.kind == TokKind::LBrace)
            && let Some(rb) = matching_delim(stmt, lb, TokKind::LBrace, TokKind::RBrace)
        {
            let inner = &stmt[lb + 1..rb];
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
                    direct_vm_fns.insert(local.to_owned(), sink);
                }
                k += 1;
            }
        }
        i = stmt_end;
    }
}

fn record_require_vm(
    tokens: &[Tok],
    start: usize,
    eq_idx: usize,
    rhs: &[Tok],
    vm_aliases: &mut HashSet<String>,
    direct_vm_fns: &mut HashMap<String, SinkKind>,
) {
    let requires_vm = rhs.windows(3).any(|w| {
        w[0].ident() == Some("require")
            && w[1].kind == TokKind::LParen
            && w[2].string_lit().is_some_and(is_vm_module_specifier)
    });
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
        vm_aliases.insert(alias.to_owned());
    } else if lhs.first().is_some_and(|t| t.kind == TokKind::LBrace) {
        for (orig, bound) in destructured_object_pairs(lhs) {
            if let Some(sink) = vm_sink_by_method(&orig) {
                direct_vm_fns.insert(bound, sink);
            }
        }
    }
}

fn match_binding_lhs(tokens: &[Tok], i: usize) -> Option<(Vec<String>, usize)> {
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
                eq += 1;
                while eq < tokens.len()
                    && !matches!(
                        tokens[eq].kind,
                        TokKind::Eq | TokKind::Semi | TokKind::Comma
                    )
                {
                    eq += 1;
                }
            }
            if tokens.get(eq).is_some_and(|t| t.kind == TokKind::Eq) {
                Some((vec![name.clone()], eq))
            } else {
                None
            }
        }
        TokKind::LBrace if is_decl => {
            let close = matching_delim(tokens, lhs_start, TokKind::LBrace, TokKind::RBrace)?;
            let eq = skip_ts_type_annotation(tokens, close + 1);
            if tokens.get(eq).is_some_and(|t| t.kind == TokKind::Eq) {
                let bound = destructured_object_pairs(&tokens[lhs_start..=close])
                    .into_iter()
                    .map(|(_, local)| local)
                    .collect();
                Some((bound, eq))
            } else {
                None
            }
        }
        TokKind::LBracket if is_decl => {
            let close = matching_delim(tokens, lhs_start, TokKind::LBracket, TokKind::RBracket)?;
            let eq = skip_ts_type_annotation(tokens, close + 1);
            if tokens.get(eq).is_some_and(|t| t.kind == TokKind::Eq) {
                let mut bound = Vec::new();
                for tok in &tokens[lhs_start + 1..close] {
                    if let Some(id) = tok.ident() {
                        bound.push(id.to_owned());
                    }
                }
                Some((bound, eq))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn skip_ts_type_annotation(tokens: &[Tok], mut idx: usize) -> usize {
    if tokens.get(idx).is_some_and(|t| t.kind == TokKind::Colon) {
        idx += 1;
        let mut depth = 0usize;
        while idx < tokens.len() {
            match tokens[idx].kind {
                TokKind::LBrace | TokKind::LParen | TokKind::LBracket => depth += 1,
                TokKind::RBrace | TokKind::RParen | TokKind::RBracket => {
                    depth = depth.saturating_sub(1);
                }
                TokKind::Eq | TokKind::Semi if depth == 0 => break,
                _ => {}
            }
            idx += 1;
        }
    }
    idx
}

fn destructured_object_pairs(slice: &[Tok]) -> Vec<(String, String)> {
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
    while i < inner.len() {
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
                    pairs.push((prop.clone(), local.to_owned()));
                    i += 3;
                } else {
                    pairs.push((prop.clone(), prop.clone()));
                    i += 1;
                }
                if inner.get(i).is_some_and(|t| t.kind == TokKind::Eq) {
                    i += 1;
                    let mut d = 0usize;
                    while i < inner.len() {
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

fn find_rhs_end(tokens: &[Tok], start: usize) -> usize {
    let mut depth = 0usize;
    let mut i = start;
    let start_line = tokens.get(start).map_or(0, |t| t.line);
    while i < tokens.len() {
        match tokens[i].kind {
            TokKind::LParen | TokKind::LBrace | TokKind::LBracket => depth += 1,
            TokKind::RParen | TokKind::RBrace | TokKind::RBracket => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            TokKind::Semi | TokKind::Comma if depth == 0 => break,
            TokKind::Ident(ref kw)
                if depth == 0
                    && tokens[i].line > start_line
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

fn find_paren_or_semi_end(tokens: &[Tok], start: usize) -> usize {
    let mut depth = 0usize;
    let mut i = start;
    while i < tokens.len() {
        match tokens[i].kind {
            TokKind::LParen | TokKind::LBrace | TokKind::LBracket => depth += 1,
            TokKind::RParen | TokKind::RBrace | TokKind::RBracket => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            TokKind::Semi if depth == 0 => break,
            _ => {}
        }
        i += 1;
    }
    i
}

fn find_statement_end(tokens: &[Tok], start: usize) -> usize {
    let mut depth = 0usize;
    let mut i = start;
    while i < tokens.len() {
        match tokens[i].kind {
            TokKind::LParen | TokKind::LBrace | TokKind::LBracket => depth += 1,
            TokKind::RParen | TokKind::RBrace | TokKind::RBracket => {
                depth = depth.saturating_sub(1);
            }
            TokKind::Semi if depth == 0 => return i + 1,
            _ => {}
        }
        i += 1;
    }
    i
}

fn matching_delim(tokens: &[Tok], open_idx: usize, open: TokKind, close: TokKind) -> Option<usize> {
    let mut depth = 0usize;
    for (offset, tok) in tokens[open_idx..].iter().enumerate() {
        if tok.kind == open {
            depth += 1;
        } else if tok.kind == close {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(open_idx + offset);
            }
        }
    }
    None
}

fn is_json_parse_at(tokens: &[Tok], idx: usize) -> bool {
    tokens.get(idx).and_then(Tok::ident) == Some("JSON")
        && tokens.get(idx + 1).is_some_and(|t| t.kind == TokKind::Dot)
        && tokens.get(idx + 2).and_then(Tok::ident) == Some("parse")
        && tokens
            .get(idx + 3)
            .is_some_and(|t| t.kind == TokKind::LParen)
}

fn find_taint_in_expr(expr: &[Tok], tainted: &HashMap<String, String>) -> Option<String> {
    for (idx, tok) in expr.iter().enumerate() {
        if is_json_parse_at(expr, idx) {
            return Some("JSON.parse(...)".to_owned());
        }
        match &tok.kind {
            TokKind::Ident(id) if tainted.contains_key(id) => {
                let is_member_prop = idx > 0 && expr[idx - 1].kind == TokKind::Dot;
                let is_object_key = expr.get(idx + 1).is_some_and(|t| t.kind == TokKind::Colon)
                    && (idx == 0 || matches!(expr[idx - 1].kind, TokKind::LBrace | TokKind::Comma));
                if !is_member_prop && !is_object_key {
                    return Some(id.clone());
                }
            }
            TokKind::TemplateExpr(inner) => {
                if let Some(found) = find_taint_in_expr(inner, tainted) {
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
    i: usize,
    vm_aliases: &HashSet<String>,
    direct_vm_fns: &HashMap<String, SinkKind>,
) -> Option<(SinkKind, usize, usize)> {
    let tok = &tokens[i];
    if tok.kind == TokKind::LParen
        && let Some(rp) = matching_delim(tokens, i, TokKind::LParen, TokKind::RParen)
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
        if tokens.get(i + 1).and_then(Tok::ident) == Some("Function")
            && tokens.get(i + 2).is_some_and(|t| t.kind == TokKind::LParen)
        {
            return Some((SinkKind::NewFunction, i + 2, tok.line));
        }
        if matches!(
            tokens.get(i + 1).and_then(Tok::ident),
            Some("globalThis" | "window" | "self" | "global")
        ) && tokens.get(i + 2).is_some_and(|t| t.kind == TokKind::Dot)
            && tokens.get(i + 3).and_then(Tok::ident) == Some("Function")
            && tokens.get(i + 4).is_some_and(|t| t.kind == TokKind::LParen)
        {
            return Some((SinkKind::NewFunction, i + 4, tok.line));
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
        if let Some(&sink) = direct_vm_fns.get(id) {
            return Some((sink, i + 1, tok.line));
        }
    }

    None
}
