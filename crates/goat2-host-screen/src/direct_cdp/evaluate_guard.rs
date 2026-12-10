#[derive(Debug)]
pub(crate) struct EvaluateGuardVerdict {
    pub blocked: bool,
    pub reason: Option<&'static str>,
}
const REASON: &str =
    "evaluate cannot read or modify browser cookies (document.cookie / cookieStore).";
#[derive(Clone, Debug, PartialEq, Eq)]
enum Tok {
    Id(String),
    Str(String),
    Dot,
    Opt,
    Lb,
    Rb,
    Lp,
    Rp,
    Lc,
    Rc,
    Eq,
    Plus,
    Other,
}
fn decode(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < c.len() {
        if c[i] == '\\' && i + 1 < c.len() && (c[i + 1] == 'u' || c[i + 1] == 'x') {
            let start = i;
            let u = c[i + 1] == 'u';
            i += 2;
            let brace = u && c.get(i) == Some(&'{');
            if brace {
                i += 1;
            }
            let beg = i;
            let count = if u { 4 } else { 2 };
            if brace {
                while i < c.len() && c[i].is_ascii_hexdigit() && i - beg < 6 {
                    i += 1;
                }
            } else {
                while i < c.len() && i - beg < count && c[i].is_ascii_hexdigit() {
                    i += 1;
                }
            }
            let valid = if brace {
                i > beg && c.get(i) == Some(&'}')
            } else {
                i - beg == count
            };
            if valid {
                let hex: String = c[beg..i].iter().collect();
                if brace {
                    i += 1;
                }
                if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    out.push(ch);
                    continue;
                }
            }
            i = start;
        }
        out.push(c[i]);
        i += 1;
    }
    out
}
fn tokenize(s: &str) -> Vec<Tok> {
    let c: Vec<char> = s.chars().collect();
    let mut raw = Vec::new();
    let mut i = 0;
    let mut depth = 0usize;
    let mut stack = Vec::new();
    let mut template: Option<bool> = None;
    while i < c.len() || template.is_some() {
        if let Some(head) = template.take() {
            let mut buf = String::new();
            let mut end = false;
            while i < c.len() {
                let ch = c[i];
                if ch == '\\' && i + 1 < c.len() {
                    buf.push(ch);
                    buf.push(c[i + 1]);
                    i += 2;
                    continue;
                }
                if ch == '$' && c.get(i + 1) == Some(&'{') {
                    raw.push(Tok::Other);
                    stack.push(depth);
                    depth += 1;
                    i += 2;
                    end = true;
                    break;
                }
                i += 1;
                if ch == '`' {
                    raw.push(if head {
                        Tok::Str(decode(&buf))
                    } else {
                        Tok::Other
                    });
                    end = true;
                    break;
                }
                buf.push(ch);
            }
            if !end {
                raw.push(Tok::Other);
            }
            continue;
        }
        let ch = c[i];
        let n = c.get(i + 1).copied();
        if ch.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if ch == '/' && n == Some('/') {
            i += 2;
            while i < c.len() && c[i] != '\n' && c[i] != '\r' {
                i += 1;
            }
            continue;
        }
        if ch == '/' && n == Some('*') {
            i += 2;
            while i + 1 < c.len() && !(c[i] == '*' && c[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(c.len());
            continue;
        }
        if ch == '\'' || ch == '"' {
            i += 1;
            let mut b = String::new();
            while i < c.len() {
                let x = c[i];
                if x == '\\' && i + 1 < c.len() {
                    b.push(x);
                    b.push(c[i + 1]);
                    i += 2;
                    continue;
                }
                i += 1;
                if x == ch {
                    break;
                }
                b.push(x);
            }
            raw.push(Tok::Str(decode(&b)));
            continue;
        }
        if ch == '`' {
            i += 1;
            template = Some(true);
            continue;
        }
        if ch == '}' && stack.last().is_some_and(|x| depth > 0 && *x == depth - 1) {
            stack.pop();
            depth -= 1;
            i += 1;
            template = Some(false);
            continue;
        }
        if ch.is_ascii_alphabetic() || ch == '_' || ch == '$' || ch == '\\' {
            let mut b = String::new();
            while i < c.len() {
                let x = c[i];
                if x == '\\' && matches!(c.get(i + 1), Some('u' | 'x')) {
                    b.push(x);
                    b.push(c[i + 1]);
                    i += 2;
                    if c.get(i) == Some(&'{') {
                        while i < c.len() && c[i] != '}' {
                            b.push(c[i]);
                            i += 1;
                        }
                        if i < c.len() {
                            b.push('}');
                            i += 1;
                        }
                    }
                    continue;
                }
                if x.is_ascii_alphanumeric() || x == '_' || x == '$' {
                    b.push(x);
                    i += 1;
                } else {
                    break;
                }
            }
            if b.is_empty() {
                i += 1;
                raw.push(Tok::Other);
            } else {
                raw.push(Tok::Id(decode(&b)));
            }
            continue;
        }
        if ch == '?' && n == Some('.') {
            raw.push(Tok::Opt);
            i += 2;
            continue;
        }
        raw.push(match ch {
            '.' => Tok::Dot,
            '[' => Tok::Lb,
            ']' => Tok::Rb,
            '(' => Tok::Lp,
            ')' => Tok::Rp,
            '{' => {
                depth += 1;
                Tok::Lc
            }
            '}' => {
                depth = depth.saturating_sub(1);
                Tok::Rc
            }
            '=' => Tok::Eq,
            '+' => Tok::Plus,
            _ => Tok::Other,
        });
        i += 1;
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        if let Tok::Str(mut s) = raw[i].clone() {
            i += 1;
            while raw.get(i) == Some(&Tok::Plus) {
                if let Some(Tok::Str(v)) = raw.get(i + 1) {
                    s.push_str(v);
                    i += 2;
                } else {
                    break;
                }
            }
            out.push(Tok::Str(s));
        } else {
            out.push(raw[i].clone());
            i += 1;
        }
    }
    out
}
fn id(t: &[Tok], i: usize, s: &str) -> bool {
    matches!(t.get(i),Some(Tok::Id(v)) if v==s)
}
fn string(t: &[Tok], i: usize, s: &str) -> bool {
    matches!(t.get(i),Some(Tok::Str(v)) if v==s)
}
fn dot(t: &[Tok], i: usize) -> bool {
    matches!(t.get(i), Some(Tok::Dot | Tok::Opt))
}
fn skip(t: &[Tok], i: usize) -> usize {
    i + usize::from(t.get(i) == Some(&Tok::Opt))
}
fn member(t: &[Tok], i: usize) -> bool {
    if dot(t, i) && id(t, i + 1, "cookie") {
        return true;
    }
    let p = skip(t, i);
    t.get(p) == Some(&Tok::Lb) && string(t, p + 1, "cookie") && t.get(p + 2) == Some(&Tok::Rb)
}
fn method(t: &[Tok], i: usize, names: &[&str]) -> Option<usize> {
    if dot(t, i) && matches!(t.get(i+1),Some(Tok::Id(s)) if names.contains(&s.as_str())) {
        return Some(i + 2);
    }
    let p = skip(t, i);
    if t.get(p) == Some(&Tok::Lb)
        && matches!(t.get(p+1),Some(Tok::Str(s)) if names.contains(&s.as_str()))
        && t.get(p + 2) == Some(&Tok::Rb)
    {
        return Some(p + 3);
    }
    None
}
fn end(t: &[Tok], p: usize) -> Option<usize> {
    if t.get(p) != Some(&Tok::Lp) {
        return None;
    }
    let mut d = 0;
    for (i, x) in t.iter().enumerate().skip(p) {
        if *x == Tok::Lp {
            d += 1;
        } else if *x == Tok::Rp {
            d -= 1;
            if d == 0 {
                return Some(i + 1);
            }
        }
    }
    None
}
fn contains(t: &[Tok], p: usize, names: &[&str], is_string: bool) -> bool {
    end(t, p).is_some_and(|e| {
        t[p + 1..e - 1].iter().any(|x| match x {
            Tok::Str(s) if is_string => names.contains(&s.as_str()),
            Tok::Id(s) if !is_string => names.contains(&s.as_str()),
            _ => false,
        })
    })
}
fn document_rhs(t: &[Tok], i: usize) -> bool {
    id(t, i, "document")
        || (matches!(t.get(i),Some(Tok::Id(s)) if ["window","self","globalThis","top","parent"].contains(&s.as_str()))
            && dot(t, i + 1)
            && id(t, i + 2, "document"))
        || ((id(t, i, "Document") || id(t, i, "HTMLDocument"))
            && dot(t, i + 1)
            && id(t, i + 2, "prototype"))
        || ((id(t, i, "Object") || id(t, i, "Reflect"))
            && method(t, i + 1, &["getPrototypeOf"])
                .is_some_and(|p| contains(t, p, &["document", "Document", "HTMLDocument"], false)))
}
pub(crate) fn check_blocked_evaluate_expression(expression: &str) -> EvaluateGuardVerdict {
    let t = tokenize(expression);
    let docs = ["document", "Document", "HTMLDocument"];
    let globals = ["window", "self", "globalThis", "top", "parent"];
    for i in 0..t.len() {
        let global = matches!(&t[i],Tok::Id(s) if globals.contains(&s.as_str()));
        let p = skip(&t, i + 1);
        let mut blocked = id(&t, i, "cookieStore")
            || (global
                && t.get(p) == Some(&Tok::Lb)
                && string(&t, p + 1, "cookieStore")
                && t.get(p + 2) == Some(&Tok::Rb));
        blocked |= id(&t, i, "document")
            && (member(&t, i + 1)
                || (dot(&t, i + 1) && id(&t, i + 2, "__proto__") && member(&t, i + 3)));
        blocked |= (id(&t, i, "Document") || id(&t, i, "HTMLDocument"))
            && dot(&t, i + 1)
            && id(&t, i + 2, "prototype")
            && member(&t, i + 3);
        blocked |= t[i] == Tok::Lb
            && string(&t, i + 1, "document")
            && t.get(i + 2) == Some(&Tok::Rb)
            && member(&t, i + 3);
        if (id(&t, i, "Object") || id(&t, i, "Reflect"))
            && let Some(p) = method(&t, i + 1, &["getPrototypeOf"])
        {
            blocked |= contains(&t, p, &docs, false) && end(&t, p).is_some_and(|e| member(&t, e));
        }
        if id(&t, i, "Reflect")
            && let Some(p) = method(&t, i + 1, &["get", "set", "getOwnPropertyDescriptor"])
        {
            blocked |= contains(&t, p, &["cookie"], true);
        }
        if id(&t, i, "Object") {
            if let Some(p) = method(&t, i + 1, &["getOwnPropertyDescriptor"]) {
                blocked |= contains(&t, p, &["cookie"], true);
            }
            if let Some(p) = method(&t, i + 1, &["getOwnPropertyDescriptors"]) {
                blocked |= contains(&t, p, &docs, false);
            }
        }
        if id(&t, i, "__lookupGetter__") || id(&t, i, "__lookupSetter__") {
            blocked |= contains(&t, i + 1, &["cookie"], true);
        }
        if t[i] == Tok::Lc {
            let mut d = 1;
            let mut j = i + 1;
            let mut saw = false;
            while j < t.len() && d > 0 {
                match &t[j] {
                    Tok::Lc => d += 1,
                    Tok::Rc => {
                        d -= 1;
                        if d == 0 {
                            break;
                        }
                    }
                    Tok::Id(s) | Tok::Str(s) if s == "cookie" => saw = true,
                    _ => {}
                }
                j += 1;
            }
            blocked |= saw
                && t.get(j) == Some(&Tok::Rc)
                && t.get(j + 1) == Some(&Tok::Eq)
                && document_rhs(&t, j + 2);
        }
        if blocked {
            return EvaluateGuardVerdict {
                blocked: true,
                reason: Some(REASON),
            };
        }
    }
    EvaluateGuardVerdict {
        blocked: false,
        reason: None,
    }
}
#[cfg(test)]
#[path = "evaluate_guard_tests.rs"]
mod tests;
