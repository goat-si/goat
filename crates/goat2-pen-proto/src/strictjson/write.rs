//! Writing as `json.Marshal` and `json.MarshalIndent` do.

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
