//! Writing as `json.Marshal` and `json.MarshalIndent` do.

use zeroize::Zeroizing;

use super::*;

// ---- writing --------------------------------------------------------------------------------------------------

/// `json.Marshal`'s bytes for `v`.
pub fn encode(v: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    write_value(&mut out, v, false);
    out
}

/// `json.MarshalIndent(v, "", "  ")`'s bytes for `v` (no final newline; Go's `WriteJSON` adds one).
pub fn encode_indent(v: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    write_value(&mut out, v, true);
    out
}

/// `json.MarshalIndent(v, "", "  ")` plus a final LF, pre-sized into a single [`Zeroizing`] allocation so
/// intermediate reallocations never leave unzeroized copies of secret-bearing JSON on the heap.
pub fn encode_indent_zeroizing_line(v: &Value) -> Zeroizing<Vec<u8>> {
    let exact = measure_value(v, true) + 1;
    let mut out = Zeroizing::new(Vec::with_capacity(exact));
    write_value(&mut out, v, true);
    out.push(b'\n');
    debug_assert_eq!(out.len(), exact);
    out
}

fn measure_newline(indent: bool, depth: usize) -> usize {
    if indent { 1 + depth * 2 } else { 0 }
}

fn measure_string(s: &str) -> usize {
    let mut len = 2; // quotes
    for c in s.chars() {
        len += match c {
            '"' | '\\' | '\u{8}' | '\u{c}' | '\n' | '\r' | '\t' => 2,
            c if (c as u32) < 0x20 || c == '<' || c == '>' || c == '&' => 6,
            '\u{2028}' | '\u{2029}' => 6,
            c => c.len_utf8(),
        };
    }
    len
}

fn measure_value(v: &Value, indent: bool) -> usize {
    let mut len = 0usize;
    let mut stack: Vec<WriteFrame<'_>> = Vec::new();
    let mut next = Some(v);
    loop {
        if let Some(v) = next.take() {
            match v {
                Value::Null => len += 4,
                Value::Bool(true) => len += 4,
                Value::Bool(false) => len += 5,
                Value::Number(n) => len += n.len(),
                Value::String(s) => len += measure_string(s),
                Value::Array(items) if items.is_empty() => len += 2,
                Value::Object(m) if m.is_empty() => len += 2,
                Value::Array(items) => {
                    len += 1;
                    stack.push(WriteFrame::Arr(items.iter(), true));
                }
                Value::Object(m) => {
                    len += 1;
                    stack.push(WriteFrame::Obj(m.iter(), true));
                }
            }
        }
        let depth = stack.len();
        let closed = match stack.last_mut() {
            None => return len,
            Some(WriteFrame::Arr(it, first)) => match it.next() {
                Some(child) => {
                    if !*first {
                        len += 1;
                    }
                    *first = false;
                    len += measure_newline(indent, depth);
                    next = Some(child);
                    false
                }
                None => true,
            },
            Some(WriteFrame::Obj(it, first)) => match it.next() {
                Some((k, child)) => {
                    if !*first {
                        len += 1;
                    }
                    *first = false;
                    len += measure_newline(indent, depth);
                    len += measure_string(k);
                    len += if indent { 2 } else { 1 };
                    next = Some(child);
                    false
                }
                None => true,
            },
        };
        if closed {
            stack.pop();
            len += measure_newline(indent, depth - 1) + 1;
        }
    }
}

fn newline(out: &mut Vec<u8>, indent: bool, depth: usize) {
    if indent {
        out.push(b'\n');
        for _ in 0..depth {
            out.extend_from_slice(b"  ");
        }
    }
}

enum WriteFrame<'a> {
    Arr(std::slice::Iter<'a, Value>, bool),
    Obj(std::slice::Iter<'a, (String, Value)>, bool),
}

/// Writes `v` with an explicit stack of open containers.
fn write_value(out: &mut Vec<u8>, v: &Value, indent: bool) {
    let mut stack: Vec<WriteFrame<'_>> = Vec::new();
    let mut next = Some(v);
    loop {
        if let Some(v) = next.take() {
            match v {
                Value::Null => out.extend_from_slice(b"null"),
                Value::Bool(true) => out.extend_from_slice(b"true"),
                Value::Bool(false) => out.extend_from_slice(b"false"),
                Value::Number(n) => out.extend_from_slice(n.as_bytes()),
                Value::String(s) => write_string(out, s),
                Value::Array(items) if items.is_empty() => out.extend_from_slice(b"[]"),
                Value::Object(m) if m.is_empty() => out.extend_from_slice(b"{}"),
                Value::Array(items) => {
                    out.push(b'[');
                    stack.push(WriteFrame::Arr(items.iter(), true));
                }
                Value::Object(m) => {
                    out.push(b'{');
                    stack.push(WriteFrame::Obj(m.iter(), true));
                }
            }
        }
        let depth = stack.len();
        let closed = match stack.last_mut() {
            None => return,
            Some(WriteFrame::Arr(it, first)) => match it.next() {
                Some(child) => {
                    if !*first {
                        out.push(b',');
                    }
                    *first = false;
                    newline(out, indent, depth);
                    next = Some(child);
                    None
                }
                None => Some(b']'),
            },
            Some(WriteFrame::Obj(it, first)) => match it.next() {
                Some((k, child)) => {
                    if !*first {
                        out.push(b',');
                    }
                    *first = false;
                    newline(out, indent, depth);
                    write_string(out, k);
                    out.push(b':');
                    if indent {
                        out.push(b' ');
                    }
                    next = Some(child);
                    None
                }
                None => Some(b'}'),
            },
        };
        if let Some(c) = closed {
            stack.pop();
            newline(out, indent, depth - 1);
            out.push(c);
        }
    }
}

const HEX: &[u8; 16] = b"0123456789abcdef";

/// A Go string literal with `encoding/json`'s escaping (HTML-safe).
pub fn write_string(out: &mut Vec<u8>, s: &str) {
    out.push(b'"');
    for c in s.chars() {
        match c {
            '"' => out.extend_from_slice(b"\\\""),
            '\\' => out.extend_from_slice(b"\\\\"),
            '\u{8}' => out.extend_from_slice(b"\\b"),
            '\u{c}' => out.extend_from_slice(b"\\f"),
            '\n' => out.extend_from_slice(b"\\n"),
            '\r' => out.extend_from_slice(b"\\r"),
            '\t' => out.extend_from_slice(b"\\t"),
            c if (c as u32) < 0x20 || c == '<' || c == '>' || c == '&' => {
                let n = c as u32 as usize;
                out.extend_from_slice(b"\\u00");
                out.push(HEX[n >> 4]);
                out.push(HEX[n & 15]);
            }
            '\u{2028}' => out.extend_from_slice(b"\\u2028"),
            '\u{2029}' => out.extend_from_slice(b"\\u2029"),
            c => {
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
        }
    }
    out.push(b'"');
}
