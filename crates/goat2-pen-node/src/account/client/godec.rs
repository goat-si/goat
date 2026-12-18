//! Go's `json.Unmarshal` into the login service's answer types: member names by exact match first, then case folding;
//! members applied in order (the last one wins); `null` leaving a plain field as it was and clearing a pointer or a
//! slice; a value of the wrong type recorded as the first error while decoding goes on (Go's `saveError`), so the
//! fields that decoded keep their values, as callers that drop the error (`_ = json.Unmarshal(...)`) rely on.
//!
//! Errors read as Go's `UnmarshalTypeError` (`json: cannot unmarshal string into Go struct field Start.interval of type
//! int`); a syntax error carries the reader's own text (Go's wording, `invalid character ...`, is not reproduced).
//!
//! Owner: lane P2-G (account), part `local`.

use goat2_pen_proto::strictjson::{self, Fields, Value};

/// One decode: the top-level Go type's name, the JSON path of the field being decoded and the first error.
pub(crate) struct Dec {
    top: &'static str,
    path: Vec<String>,
    pub(crate) err: Option<String>,
}

fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

impl Dec {
    pub(crate) fn new(top: &'static str) -> Self {
        Dec {
            top,
            path: Vec::new(),
            err: None,
        }
    }

    fn record(&mut self, value: String, last: String, gotype: &str, element: bool) {
        if self.err.is_some() {
            return;
        }
        let mut path = self.path.clone();
        path.push(last);
        let path = path.join(".");
        // Go 1.27 (v1 on the v2 engine): a struct member is a "Go struct field", an element of a slice is not.
        let into = if element { "" } else { "Go struct field " };
        self.err = Some(format!(
            "json: cannot unmarshal {value} into {into}{}.{path} of type {gotype}",
            self.top
        ));
    }

    fn type_error(&mut self, value: String, field: &str, gotype: &str) {
        self.record(value, field.to_owned(), gotype, false);
    }

    fn element_error(&mut self, value: String, field: &str, index: usize, gotype: &str) {
        self.record(value, format!("{field}.{index}"), gotype, true);
    }

    /// A `string` field.
    pub(crate) fn string(&mut self, f: &Fields<'_>, name: &'static str, dst: &mut String) {
        for v in f.each(name) {
            match v {
                Value::Null => {}
                Value::String(s) => s.clone_into(dst),
                v => self.type_error(kind(v).into(), name, "string"),
            }
        }
    }

    /// A `*bool` field: `null` is nil.
    pub(crate) fn opt_bool(&mut self, f: &Fields<'_>, name: &'static str, dst: &mut Option<bool>) {
        for v in f.each(name) {
            match v {
                Value::Null => *dst = None,
                Value::Bool(b) => *dst = Some(*b),
                v => self.type_error(kind(v).into(), name, "bool"),
            }
        }
    }

    /// A `bool` field.
    pub(crate) fn boolean(&mut self, f: &Fields<'_>, name: &'static str, dst: &mut bool) {
        for v in f.each(name) {
            match v {
                Value::Null => {}
                Value::Bool(b) => *dst = *b,
                v => self.type_error(kind(v).into(), name, "bool"),
            }
        }
    }

    fn number_i64(&mut self, v: &Value, name: &'static str, gotype: &str) -> Option<i64> {
        match v {
            Value::Number(n) => match n.parse::<i64>() {
                Ok(x) => Some(x),
                Err(_) => {
                    self.type_error(format!("number {n}"), name, gotype);
                    None
                }
            },
            v => {
                self.type_error(kind(v).into(), name, gotype);
                None
            }
        }
    }

    /// An `int` / `int64` field (64-bit).
    pub(crate) fn int(&mut self, f: &Fields<'_>, name: &'static str, gotype: &str, dst: &mut i64) {
        for v in f.each(name) {
            if *v == Value::Null {
                continue;
            }
            if let Some(x) = self.number_i64(v, name, gotype) {
                *dst = x;
            }
        }
    }

    /// A `*int` field: `null` is nil.
    pub(crate) fn opt_int(&mut self, f: &Fields<'_>, name: &'static str, dst: &mut Option<i64>) {
        for v in f.each(name) {
            if *v == Value::Null {
                *dst = None;
                continue;
            }
            if let Some(x) = self.number_i64(v, name, "int") {
                *dst = Some(x);
            }
        }
    }

    /// A `uint64` field.
    pub(crate) fn uint(&mut self, f: &Fields<'_>, name: &'static str, dst: &mut u64) {
        for v in f.each(name) {
            match v {
                Value::Null => {}
                Value::Number(n) => match v.as_u64() {
                    Some(x) => *dst = x,
                    None => self.type_error(format!("number {n}"), name, "uint64"),
                },
                v => self.type_error(kind(v).into(), name, "uint64"),
            }
        }
    }

    /// A `[]string` field: `None` is nil. Element `i` decodes into what an earlier duplicate left at `i`.
    pub(crate) fn strings(
        &mut self,
        f: &Fields<'_>,
        name: &'static str,
        dst: &mut Option<Vec<String>>,
    ) {
        for v in f.each(name) {
            match v {
                Value::Null => *dst = None,
                Value::Array(items) => {
                    let prev = dst.take().unwrap_or_default();
                    let mut out = Vec::with_capacity(items.len());
                    for (i, it) in items.iter().enumerate() {
                        let mut s = prev.get(i).cloned().unwrap_or_default();
                        match it {
                            Value::Null => {}
                            Value::String(x) => x.clone_into(&mut s),
                            it => self.element_error(kind(it).into(), name, i, "string"),
                        }
                        out.push(s);
                    }
                    *dst = Some(out);
                }
                v => self.type_error(kind(v).into(), name, "[]string"),
            }
        }
    }

    /// Decodes a nested value under `name` (for errors' field path).
    pub(crate) fn nested(&mut self, name: &'static str, apply: impl FnOnce(&mut Dec)) {
        self.path.push(name.to_owned());
        apply(self);
        self.path.pop();
    }

    /// Records that `v` cannot decode into field `name` of Go type `gotype`.
    pub(crate) fn mistyped(&mut self, v: &Value, name: &'static str, gotype: &str) {
        self.type_error(kind(v).into(), name, gotype);
    }

    /// A struct field: an object decodes into the current value (duplicates merge), `null` leaves it.
    pub(crate) fn object(
        &mut self,
        f: &Fields<'_>,
        name: &'static str,
        gotype: &str,
        mut apply: impl FnMut(&mut Dec, &Value),
    ) {
        for v in f.each(name) {
            match v {
                Value::Null => {}
                Value::Object(_) => {
                    self.path.push(name.to_owned());
                    apply(self, v);
                    self.path.pop();
                }
                v => self.type_error(kind(v).into(), name, gotype),
            }
        }
    }

    /// A slice of structs: `None` is nil; element `i` decodes into what an earlier duplicate left at `i`.
    pub(crate) fn list<T: Default + Clone>(
        &mut self,
        f: &Fields<'_>,
        name: &'static str,
        gotype: &str,
        dst: &mut Option<Vec<T>>,
        mut apply: impl FnMut(&mut Dec, &Value, &mut T),
    ) {
        for v in f.each(name) {
            match v {
                Value::Null => *dst = None,
                Value::Array(items) => {
                    let prev = dst.take().unwrap_or_default();
                    let mut out = Vec::with_capacity(items.len());
                    self.path.push(name.to_owned());
                    for (i, it) in items.iter().enumerate() {
                        let mut x = prev.get(i).cloned().unwrap_or_default();
                        match it {
                            Value::Null => {}
                            Value::Object(_) => {
                                self.path.push(i.to_string());
                                apply(self, it, &mut x);
                                self.path.pop();
                            }
                            it => {
                                self.path.pop();
                                self.element_error(kind(it).into(), name, i, gotype);
                                self.path.push(name.to_owned());
                            }
                        }
                        out.push(x);
                    }
                    self.path.pop();
                    *dst = Some(out);
                }
                v => self.type_error(kind(v).into(), name, &format!("[]{gotype}")),
            }
        }
    }

    /// The members of object `v` for `names` (a non-object has none).
    pub(crate) fn fields<'a>(v: &'a Value, names: &'a [&'a str]) -> Fields<'a> {
        static EMPTY: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
        let v = if matches!(v, Value::Object(_)) {
            v
        } else {
            EMPTY.get_or_init(|| Value::Object(Vec::new()))
        };
        match Fields::of(v, names) {
            Ok(f) => f,
            Err(_) => unreachable!("an object always groups its members"),
        }
    }
}

/// A Go type decoded with `json.Unmarshal` rules.
pub(crate) trait GoJson: Default {
    /// The Go type's name in errors (`Start`, `Token`; "" for an anonymous struct).
    const NAME: &'static str;
    /// Applies the members of object `v` to `self`.
    fn apply(&mut self, d: &mut Dec, v: &Value);
}

/// `json.Unmarshal(body, &out)`: the value (with every field that decoded) and the first error.
pub(crate) fn unmarshal_into<T: GoJson>(body: &[u8], out: &mut T) -> Result<(), String> {
    let v = strictjson::parse(body).map_err(|e| e.to_string())?;
    let mut d = Dec::new(T::NAME.rsplit('.').next().unwrap_or_default());
    match &v {
        Value::Null => {}
        Value::Object(_) => out.apply(&mut d, &v),
        v => {
            let what = kind(v);
            d.err = Some(format!(
                "json: cannot unmarshal {what} into Go value of type {}",
                if T::NAME.is_empty() {
                    "struct"
                } else {
                    T::NAME
                }
            ));
        }
    }
    match d.err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// [`unmarshal_into`] a zero value.
pub(crate) fn unmarshal<T: GoJson>(body: &[u8]) -> (T, Result<(), String>) {
    let mut out = T::default();
    let r = unmarshal_into(body, &mut out);
    (out, r)
}

/// `json.Unmarshal(body, &v)` for a Go struct `go_type` (`cli.loginState`) whose fields are all strings, with the JSON
/// names `names`: the values in `names` order (empty when absent or `null`), member names matched exactly or else by
/// case folding (the last matching member wins), unknown members ignored. Errors read as Go's: a member of another type
/// (`json: cannot unmarshal number into Go struct field loginState.loginUrl of type string`), a top-level value that is
/// not an object or `null` (`... into Go value of type cli.loginState`), and a syntax error in the reader's own words.
pub fn unmarshal_string_fields(
    body: &[u8],
    go_type: &'static str,
    names: &[&'static str],
) -> Result<Vec<String>, String> {
    let v = strictjson::parse(body).map_err(|e| e.to_string())?;
    let mut d = Dec::new(go_type.rsplit('.').next().unwrap_or_default());
    let mut out = vec![String::new(); names.len()];
    match &v {
        Value::Null => {}
        Value::Object(_) => {
            let f = Dec::fields(&v, names);
            for (name, dst) in names.iter().zip(out.iter_mut()) {
                d.string(&f, name, dst);
            }
        }
        v => {
            d.err = Some(format!(
                "json: cannot unmarshal {} into Go value of type {go_type}",
                kind(v)
            ));
        }
    }
    match d.err {
        Some(e) => Err(e),
        None => Ok(out),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default, Debug)]
    struct S {
        a: String,
        n: i64,
        p: Option<i64>,
        l: Option<Vec<String>>,
    }

    impl GoJson for S {
        const NAME: &'static str = "S";
        fn apply(&mut self, d: &mut Dec, v: &Value) {
            let f = Dec::fields(v, &["a", "n", "p", "l"]);
            d.string(&f, "a", &mut self.a);
            d.int(&f, "n", "int", &mut self.n);
            d.opt_int(&f, "p", &mut self.p);
            d.strings(&f, "l", &mut self.l);
        }
    }

    #[test]
    fn go_rules() {
        let (s, r) = unmarshal::<S>(
            br#"{"A":"x","a":"y","n":5,"n":"bad","p":1,"p":null,"l":["a","b"],"l":[null]}"#,
        );
        assert_eq!(s.a, "y");
        assert_eq!(s.n, 5);
        assert_eq!(s.p, None);
        assert_eq!(s.l, Some(vec!["a".into()]));
        assert_eq!(
            r.unwrap_err(),
            "json: cannot unmarshal string into Go struct field S.n of type int"
        );
        let (_, r) = unmarshal::<S>(br#"{"n":1.5}"#);
        assert_eq!(
            r.unwrap_err(),
            "json: cannot unmarshal number 1.5 into Go struct field S.n of type int"
        );
        let (s, r) = unmarshal::<S>(b"null");
        assert!(r.is_ok() && s.a.is_empty());
        assert!(unmarshal::<S>(b"{").1.is_err());
        assert!(unmarshal::<S>(b"[]").1.is_err());
    }

    /// The string-struct entry `logout` reads login.json with: case folding, last member wins, null and unknown
    /// members ignored, Go's type errors.
    #[test]
    fn string_fields_as_go() {
        let names = ["loginUrl", "sub", "meshId"];
        let got = unmarshal_string_fields(
            br#"{"LOGINURL":"https://a","loginurl":"https://b","Sub":"s","meshId":null,"other":1}"#,
            "cli.loginState",
            &names,
        );
        assert_eq!(got.unwrap(), ["https://b", "s", ""]);
        assert_eq!(
            unmarshal_string_fields(b"null", "cli.loginState", &names).unwrap(),
            ["", "", ""]
        );
        assert_eq!(
            unmarshal_string_fields(br#"{"LoginUrl":5}"#, "cli.loginState", &names).unwrap_err(),
            "json: cannot unmarshal number into Go struct field loginState.loginUrl of type string"
        );
        assert_eq!(
            unmarshal_string_fields(b"[]", "cli.loginState", &names).unwrap_err(),
            "json: cannot unmarshal array into Go value of type cli.loginState"
        );
        assert!(unmarshal_string_fields(b"{", "cli.loginState", &names).is_err());
    }
}
