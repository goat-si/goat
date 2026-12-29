//! Go JSON for Pen state and signed records (`pen/internal/strictjson/strictjson.go`).
//! Go 1.26 uses the v1 engine and 1.27 runs v1 on v2 with the same results here.
//!
//! [`parse`] preserves duplicate members in order. [`Fields`] tries exact names before [`fold_eq`].
//! Later scalar values win. `null` preserves scalars, clears pointers, slices and maps, and reaches custom decoders.
//! Lone surrogates and each invalid UTF-8 byte become U+FFFD. [`Value::as_i64`] and
//! [`Value::as_u64`] apply Go integer parsing to the original spelling.
//!
//! [`encode`] and [`encode_indent`] escape `<`, `>`, `&`, U+2028 and U+2029. Control bytes use
//! `\b \f \n \r \t` where possible and `\u00xx` otherwise. Indentation uses two spaces.
//! Callers supply Go field order and omit `omitempty` members.

use std::fmt;

use zeroize::{Zeroize as _, ZeroizeOnDrop};

/// Ordered JSON with duplicates. Parsing, cloning, writing and dropping avoid recursion even
/// at Go's 10,000-level limit. `Debug` shows one level.
#[derive(PartialEq, Eq)]
pub enum Value {
    Null,
    Bool(bool),
    /// The number's literal text, as written (always valid JSON number syntax).
    Number(String),
    String(String),
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Null => f.write_str("null"),
            Value::Bool(b) => write!(f, "{b}"),
            Value::Number(n) => f.write_str(n),
            Value::String(s) => write!(f, "{s:?}"),
            Value::Array(a) => write!(f, "[{} items]", a.len()),
            Value::Object(m) => write!(f, "{{{} members}}", m.len()),
        }
    }
}

enum CloneFrame<'a> {
    Arr(std::slice::Iter<'a, Value>, Vec<Value>),
    Obj(
        std::slice::Iter<'a, (String, Value)>,
        Vec<(String, Value)>,
        String,
    ),
}

fn clone_open(v: &Value) -> Result<CloneFrame<'_>, Value> {
    match v {
        Value::Array(a) => Ok(CloneFrame::Arr(a.iter(), Vec::with_capacity(a.len()))),
        Value::Object(m) => Ok(CloneFrame::Obj(
            m.iter(),
            Vec::with_capacity(m.len()),
            String::new(),
        )),
        Value::Null => Err(Value::Null),
        Value::Bool(b) => Err(Value::Bool(*b)),
        Value::Number(n) => Err(Value::Number(n.clone())),
        Value::String(s) => Err(Value::String(s.clone())),
    }
}

fn clone_push(f: &mut CloneFrame<'_>, v: Value) {
    match f {
        CloneFrame::Arr(_, out) => out.push(v),
        CloneFrame::Obj(_, out, key) => out.push((std::mem::take(key), v)),
    }
}

impl Clone for Value {
    fn clone(&self) -> Self {
        let mut stack = match clone_open(self) {
            Err(leaf) => return leaf,
            Ok(f) => vec![f],
        };
        loop {
            let Some(top) = stack.last_mut() else {
                return Value::Null;
            };
            let next = match top {
                CloneFrame::Arr(it, _) => it.next(),
                CloneFrame::Obj(it, _, key) => it.next().map(|(k, v)| {
                    key.clone_from(k);
                    v
                }),
            };
            match next {
                Some(child) => match clone_open(child) {
                    Ok(f) => stack.push(f),
                    Err(leaf) => clone_push(top, leaf),
                },
                None => {
                    let done = match stack.pop() {
                        Some(CloneFrame::Arr(_, out)) => Value::Array(out),
                        Some(CloneFrame::Obj(_, out, _)) => Value::Object(out),
                        None => Value::Null,
                    };
                    match stack.last_mut() {
                        Some(parent) => clone_push(parent, done),
                        None => return done,
                    }
                }
            }
        }
    }
}

impl Drop for Value {
    fn drop(&mut self) {
        let mut stack: Vec<Value> = match self {
            Value::Null | Value::Bool(_) => return,
            Value::Number(s) | Value::String(s) => {
                s.zeroize();
                return;
            }
            Value::Array(a) if !a.is_empty() => std::mem::take(a),
            Value::Object(m) if !m.is_empty() => std::mem::take(m)
                .into_iter()
                .map(|(mut k, v)| {
                    k.zeroize();
                    v
                })
                .collect(),
            _ => return,
        };
        while let Some(mut v) = stack.pop() {
            match &mut v {
                Value::Null | Value::Bool(_) => {}
                Value::Number(s) | Value::String(s) => s.zeroize(),
                Value::Array(a) => stack.append(a),
                Value::Object(m) => {
                    for (mut k, val) in std::mem::take(m) {
                        k.zeroize();
                        stack.push(val);
                    }
                }
            }
        }
    }
}

impl ZeroizeOnDrop for Value {}

/// A JSON syntax, type or strictness error. The text names the problem; Go's exact wording is not reproduced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

fn err<T>(msg: impl Into<String>) -> Result<T, Error> {
    Err(Error(msg.into()))
}

mod fields;
mod read;
mod write;

pub use fields::{Fields, std_b64_decode, std_b64_decode_zeroizing, std_b64_encode};
pub use read::{exact_keys, fold_eq, keys, parse, unmarshal_exact, unmarshal_nested, utf8_valid};
pub use write::{encode, encode_indent, encode_indent_zeroizing_line, write_string};

#[cfg(test)]
mod tests {
    use super::read::MAX_DEPTH;
    use super::*;

    #[test]
    fn strings_decode_as_go() {
        let v = parse(b"\"a\\ud800b\\udc00\\ud83d\\ude00\xffz\"").expect("parse");
        assert_eq!(
            v,
            Value::String("a\u{FFFD}b\u{FFFD}\u{1F600}\u{FFFD}z".into())
        );
        assert!(parse(b"\"a\x01\"").is_err());
        // A truncated 3-byte sequence is one U+FFFD per byte, as utf8.DecodeRune reads it.
        assert_eq!(
            parse(b"\"\xe2\x82a\"").expect("parse"),
            Value::String("\u{FFFD}\u{FFFD}a".into())
        );
    }

    #[test]
    fn writes_as_go() {
        let s = Value::String("\u{8}\u{c}\n<>&\u{2028}\u{2029}\u{1}\u{7f}é".into());
        assert_eq!(
            encode(&s),
            "\"\\b\\f\\n\\u003c\\u003e\\u0026\\u2028\\u2029\\u0001\u{7f}é\"".as_bytes()
        );
        let v = Value::Object(vec![
            ("a".into(), Value::Array(vec![])),
            ("b".into(), Value::Object(vec![])),
            (
                "c".into(),
                Value::Array(vec![
                    Value::int(1),
                    Value::Object(vec![("d".into(), Value::Null)]),
                ]),
            ),
        ]);
        assert_eq!(
            String::from_utf8(encode_indent(&v)).expect("utf8"),
            "{\n  \"a\": [],\n  \"b\": {},\n  \"c\": [\n    1,\n    {\n      \"d\": null\n    }\n  ]\n}"
        );
    }

    #[test]
    fn keys_follow_the_decoder() {
        assert!(keys(br#"{"a":1,"a":2}"#).is_err());
        assert_eq!(
            keys(br#"{"a":1}}"#).expect("Go's decoder stops at the first value"),
            vec!["a".to_owned()]
        );
        assert!(keys(br#"{"a":1}x"#).is_err());
        assert!(keys(b"[1]").is_err());
    }

    #[test]
    fn folding_matches_go() {
        assert!(fold_eq("INVITER", "inviter"));
        assert!(fold_eq("\u{17F}ignPub", "signPub"));
        assert!(fold_eq("\u{212A}eys", "keys"));
        assert!(!fold_eq("\u{131}nviter", "inviter"));
        assert!(!fold_eq("sign_pub", "signPub"));
        let v =
            parse(br#"{"Inviter":"x","inviter":"y","INVITER":"z","n":1,"n":null}"#).expect("parse");
        let f = Fields::of(&v, &["inviter", "n"]).expect("object");
        assert_eq!(f.string("inviter").expect("string"), "z");
        assert_eq!(f.i64("n").expect("int"), 1);
    }

    #[test]
    fn numbers_follow_strconv() {
        assert_eq!(Value::Number("-0".into()).as_i64(), Some(0));
        assert_eq!(Value::Number("-0".into()).as_u64(), None);
        assert_eq!(Value::Number("1.0".into()).as_i64(), None);
        assert_eq!(Value::Number("1e2".into()).as_i64(), None);
        assert_eq!(Value::Number("9223372036854775808".into()).as_i64(), None);
        assert!(parse(b"01").is_err());
    }

    #[test]
    fn deep_nesting_needs_no_stack() {
        // 10000 levels is Go's limit; parse, clone, write and drop on a 256 KiB stack prove none of them recurse.
        let ok = std::thread::Builder::new()
            .stack_size(256 << 10)
            .spawn(|| {
                let deep = format!("{}{}", "[".repeat(MAX_DEPTH), "]".repeat(MAX_DEPTH));
                let v = parse(deep.as_bytes()).expect("Go accepts 10000 levels");
                let copy = v.clone();
                assert_eq!(encode(&copy), deep.as_bytes());
                assert!(!encode_indent(&v).is_empty());
                let obj = format!("{}1{}", "{\"a\":".repeat(MAX_DEPTH), "}".repeat(MAX_DEPTH));
                drop(parse(obj.as_bytes()).expect("objects too"));
                let over = format!("{}{}", "[".repeat(MAX_DEPTH + 1), "]".repeat(MAX_DEPTH + 1));
                assert!(
                    parse(over.as_bytes()).is_err(),
                    "one level more is refused, as Go does"
                );
            })
            .expect("spawn")
            .join();
        assert!(ok.is_ok());
    }

    #[test]
    fn repeated_members_and_byte_slices_as_go() {
        // A repeated slice member decodes into the earlier slice: a null element keeps the earlier element.
        let v = parse(br#"{"r":["a","b"],"r":[null,"c",null]}"#).expect("parse");
        let f = Fields::of(&v, &["r"]).expect("object");
        assert_eq!(
            f.strings("r").expect("strings"),
            Some(vec!["a".to_owned(), "c".to_owned(), String::new()])
        );
        // []byte: standard base64 with line breaks skipped, or an array of numbers.
        let v = parse(b"{\"b\":\"AQ\\r\\nID+g==\",\"c\":[1,2,255],\"d\":[256]}").expect("parse");
        let f = Fields::of(&v, &["b", "c", "d"]).expect("object");
        assert_eq!(f.bytes("b").expect("b"), Some(vec![1, 2, 3, 250]));
        assert_eq!(f.bytes("c").expect("c"), Some(vec![1, 2, 255]));
        assert!(f.bytes("d").is_err());
    }

    #[test]
    fn std_base64_as_encoding_json() {
        assert_eq!(std_b64_encode(&[1, 2, 3, 250]), "AQID+g==");
        assert_eq!(std_b64_decode("AQID+g=="), Some(vec![1, 2, 3, 250]));
        assert_eq!(std_b64_decode("AQID+h=="), Some(vec![1, 2, 3, 250]));
        assert_eq!(std_b64_decode("AQID+g"), None);
        assert_eq!(std_b64_decode("AQID-g=="), None);
        assert_eq!(std_b64_decode(""), Some(vec![]));
    }

    #[test]
    fn duplicate_string_members_with_mixed_lengths_follow_go_linearly() {
        let big = "X".repeat(8192);
        let mut parts = vec![format!(r#""s":"{big}""#)];
        for i in 0..500 {
            parts.push(format!(r#""s":"v{i}""#));
        }
        parts.push(r#""s":null"#.into());
        let raw = format!("{{{}}}", parts.join(","));
        let v = parse(raw.as_bytes()).expect("parse");
        let f = Fields::of(&v, &["s"]).expect("fields");
        assert_eq!(f.string_zeroizing("s").expect("decode").as_str(), "v499");

        // A later non-string duplicate still triggers the Go type error.
        let bad = format!(r#"{{"s":"{big}","s":"short","s":123}}"#);
        let bv = parse(bad.as_bytes()).expect("parse bad");
        let bf = Fields::of(&bv, &["s"]).expect("fields bad");
        assert!(bf.string_zeroizing("s").is_err());
    }
}
