//! Go's `flag` package as `relay serve` and `relay check` use it: `flag.NewFlagSet(name, ContinueOnError)` writing to the verb's
//! stderr, with string, bool, int (`strconv.ParseInt(s, 0, 64)`), float64 (`strconv.ParseFloat`), duration
//! (`time.ParseDuration`) and repeatable flags, `Parse` stopping at the first positional argument, and `PrintDefaults` for the usage.

use std::collections::BTreeMap;
use std::io::Write;

use goat2_pen_proto::control::goquote::go_quote;

enum Kind {
    Bool(bool),
    Int(i64),
    Float(f64),
    /// The default as Go prints it.
    Duration(&'static str),
    Str(String),
    Multi,
}

struct Def {
    kind: Kind,
    usage: &'static str,
}

#[derive(Clone, Debug)]
enum Val {
    Bool(bool),
    Int(i64),
    Float(f64),
    /// Nanoseconds.
    Duration(i64),
    Str(String),
    Multi(Vec<String>),
}

/// What `Parse` ended with.
pub(super) enum Parse {
    /// The arguments after the flags.
    Ok(Vec<String>),
    /// `-h` or `-help` (`flag.ErrHelp`): the usage was printed.
    Help,
    /// A flag error; the error line and the usage were printed, as Go's `failf` does.
    Err(String),
}

pub(super) struct FlagSet {
    name: &'static str,
    defs: BTreeMap<&'static str, Def>,
    vals: BTreeMap<&'static str, Val>,
}

/// strconv's `underscoreOK`: underscores only between digits or after a base prefix.
fn underscore_ok(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    let mut saw = b'^';
    let b = match b.first() {
        Some(b'+' | b'-') => &b[1..],
        _ => b,
    };
    let mut hex = false;
    if b.len() >= 2 && b[0] == b'0' && matches!(b[1].to_ascii_lowercase(), b'b' | b'o' | b'x') {
        i = 2;
        saw = b'0';
        hex = b[1].eq_ignore_ascii_case(&b'x');
    }
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_digit() || (hex && c.is_ascii_hexdigit()) {
            saw = b'0';
        } else if c == b'_' {
            if saw != b'0' {
                return false;
            }
            saw = b'_';
        } else {
            if saw == b'_' {
                return false;
            }
            saw = b'!';
        }
        i += 1;
    }
    saw != b'_'
}

/// The two errors Go's flag package reports for numbers (`numError`).
#[derive(Debug, PartialEq, Eq)]
enum NumErr {
    Syntax,
    Range,
}

impl NumErr {
    fn text(&self) -> &'static str {
        match self {
            NumErr::Syntax => "parse error",
            NumErr::Range => "value out of range",
        }
    }
}

/// `strconv.ParseInt(s, 0, 64)`.
fn parse_int(s0: &str) -> Result<i64, NumErr> {
    let (neg, s) = match s0.as_bytes().first() {
        Some(b'+') => (false, &s0[1..]),
        Some(b'-') => (true, &s0[1..]),
        _ => (false, s0),
    };
    if s.is_empty() {
        return Err(NumErr::Syntax);
    }
    let lower = s.to_ascii_lowercase();
    let (base, digits) = if let Some(d) = lower.strip_prefix("0x") {
        (16, d.to_owned())
    } else if let Some(d) = lower.strip_prefix("0o") {
        (8, d.to_owned())
    } else if let Some(d) = lower.strip_prefix("0b") {
        (2, d.to_owned())
    } else if lower.len() > 1 && lower.starts_with('0') {
        (8, lower[1..].to_owned())
    } else {
        (10, lower.clone())
    };
    if s.contains('_') && !underscore_ok(s0) {
        return Err(NumErr::Syntax);
    }
    let digits: String = digits.chars().filter(|c| *c != '_').collect();
    if digits.is_empty() {
        return Err(NumErr::Syntax);
    }
    let mut n: u64 = 0;
    for c in digits.chars() {
        let d = c.to_digit(base).ok_or(NumErr::Syntax)?;
        n = n
            .checked_mul(u64::from(base))
            .and_then(|n| n.checked_add(u64::from(d)))
            .ok_or(NumErr::Range)?;
    }
    if neg {
        if n > 1u64 << 63 {
            return Err(NumErr::Range);
        }
        Ok((n as i64).wrapping_neg())
    } else {
        i64::try_from(n).map_err(|_| NumErr::Range)
    }
}

/// `strconv.ParseFloat(s, 64)` for decimal input and the special words; Go's hexadecimal floats are refused.
fn parse_float(s: &str) -> Result<f64, NumErr> {
    let body = s.strip_prefix(['+', '-']).unwrap_or(s).to_ascii_lowercase();
    // Go takes a sign before "inf" and "infinity" but not before "nan".
    if body == "nan" && s.starts_with(['+', '-']) {
        return Err(NumErr::Syntax);
    }
    if matches!(body.as_str(), "inf" | "infinity" | "nan") {
        return s.parse::<f64>().map_err(|_| NumErr::Syntax);
    }
    if !body
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'_' | b'+' | b'-'))
    {
        return Err(NumErr::Syntax);
    }
    if s.contains('_') && !underscore_ok(s) {
        return Err(NumErr::Syntax);
    }
    let cleaned: String = s.chars().filter(|c| *c != '_').collect();
    let v = cleaned.parse::<f64>().map_err(|_| NumErr::Syntax)?;
    if v.is_infinite() {
        return Err(NumErr::Range);
    }
    Ok(v)
}

/// `time.ParseDuration` in nanoseconds: a sign, then numbers with an optional fraction and a unit each; None when it is
/// malformed or out of range.
pub(super) fn parse_duration(s: &str) -> Option<i64> {
    const LIMIT: u64 = 1 << 63;
    let (neg, mut s) = match s.as_bytes().first() {
        Some(b'+') => (false, &s[1..]),
        Some(b'-') => (true, &s[1..]),
        _ => (false, s),
    };
    if s == "0" {
        return Some(0);
    }
    if s.is_empty() {
        return None;
    }
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    let mut total: u64 = 0;
    while !s.is_empty() {
        let whole = digits(s);
        let mut v: u64 = if whole == 0 {
            0
        } else {
            s[..whole].parse().ok().filter(|v| *v <= LIMIT)?
        };
        s = &s[whole..];
        let (mut frac, mut scale, mut fraction) = (0u64, 1f64, 0);
        if let Some(rest) = s.strip_prefix('.') {
            fraction = digits(rest);
            for b in rest[..fraction].bytes() {
                // digits past what fits change nothing Go keeps
                let next = frac
                    .checked_mul(10)
                    .and_then(|f| f.checked_add(u64::from(b - b'0')));
                let Some(next) = next.filter(|f| *f < LIMIT) else {
                    break;
                };
                frac = next;
                scale *= 10.0;
            }
            s = &rest[fraction..];
        }
        if whole == 0 && fraction == 0 {
            return None;
        }
        let end = s
            .find(|c: char| c == '.' || c.is_ascii_digit())
            .unwrap_or(s.len());
        let unit: u64 = match &s[..end] {
            "ns" => 1,
            "us" | "\u{b5}s" | "\u{3bc}s" => 1_000,
            "ms" => 1_000_000,
            "s" => 1_000_000_000,
            "m" => 60_000_000_000,
            "h" => 3_600_000_000_000,
            _ => return None,
        };
        s = &s[end..];
        v = v.checked_mul(unit).filter(|v| *v <= LIMIT)?;
        if frac > 0 {
            v = v.checked_add((frac as f64 * (unit as f64 / scale)) as u64)?;
        }
        total = total.checked_add(v).filter(|t| *t <= LIMIT)?;
    }
    if neg {
        Some((total as i64).wrapping_neg())
    } else {
        i64::try_from(total).ok()
    }
}

/// `strconv.ParseBool`.
fn parse_bool(s: &str) -> Option<bool> {
    match s {
        "1" | "t" | "T" | "TRUE" | "true" | "True" => Some(true),
        "0" | "f" | "F" | "FALSE" | "false" | "False" => Some(false),
        _ => None,
    }
}

/// `strconv.FormatFloat(v, 'g', -1, 64)` for the defaults the relay uses (whole numbers and short decimals).
fn format_float(v: f64) -> String {
    if v == v.trunc() && v.abs() < 1e21 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

impl FlagSet {
    pub(super) fn new(name: &'static str) -> Self {
        FlagSet {
            name,
            defs: BTreeMap::new(),
            vals: BTreeMap::new(),
        }
    }

    fn def(&mut self, name: &'static str, kind: Kind, val: Val, usage: &'static str) {
        self.defs.insert(name, Def { kind, usage });
        self.vals.insert(name, val);
    }

    pub(super) fn bool(&mut self, name: &'static str, default: bool, usage: &'static str) {
        self.def(name, Kind::Bool(default), Val::Bool(default), usage);
    }

    pub(super) fn int(&mut self, name: &'static str, default: i64, usage: &'static str) {
        self.def(name, Kind::Int(default), Val::Int(default), usage);
    }

    pub(super) fn float(&mut self, name: &'static str, default: f64, usage: &'static str) {
        self.def(name, Kind::Float(default), Val::Float(default), usage);
    }

    /// A duration flag; `default` is written as Go's `Duration.String` prints it.
    pub(super) fn duration(
        &mut self,
        name: &'static str,
        default: &'static str,
        usage: &'static str,
    ) {
        let val = Val::Duration(parse_duration(default).unwrap_or_default());
        self.def(name, Kind::Duration(default), val, usage);
    }

    pub(super) fn string(&mut self, name: &'static str, default: &str, usage: &'static str) {
        self.def(
            name,
            Kind::Str(default.to_owned()),
            Val::Str(default.to_owned()),
            usage,
        );
    }

    pub(super) fn multi(&mut self, name: &'static str, usage: &'static str) {
        self.def(name, Kind::Multi, Val::Multi(Vec::new()), usage);
    }

    pub(super) fn flag(&self, name: &str) -> bool {
        matches!(self.vals.get(name), Some(Val::Bool(true)))
    }

    pub(super) fn num(&self, name: &str) -> i64 {
        match self.vals.get(name) {
            Some(Val::Int(v)) => *v,
            _ => 0,
        }
    }

    pub(super) fn real(&self, name: &str) -> f64 {
        match self.vals.get(name) {
            Some(Val::Float(v)) => *v,
            _ => 0.0,
        }
    }

    /// A duration flag's value; one below zero is zero.
    pub(super) fn time(&self, name: &str) -> std::time::Duration {
        match self.vals.get(name) {
            Some(Val::Duration(ns)) => {
                std::time::Duration::from_nanos(u64::try_from(*ns).unwrap_or(0))
            }
            _ => std::time::Duration::ZERO,
        }
    }

    pub(super) fn str(&self, name: &str) -> String {
        match self.vals.get(name) {
            Some(Val::Str(v)) => v.clone(),
            _ => String::new(),
        }
    }

    pub(super) fn multi_values(&self, name: &str) -> Vec<String> {
        match self.vals.get(name) {
            Some(Val::Multi(v)) => v.clone(),
            _ => Vec::new(),
        }
    }

    /// The default usage: `Usage of <name>:` and `PrintDefaults`.
    pub(super) fn usage(&self) -> String {
        let mut out = format!("Usage of {}:\n", self.name);
        for (name, d) in &self.defs {
            let tname = match d.kind {
                Kind::Bool(_) => "",
                Kind::Int(_) => "int",
                Kind::Float(_) => "float",
                Kind::Duration(_) => "duration",
                Kind::Str(_) => "string",
                Kind::Multi => "value",
            };
            let mut b = format!("  -{name}");
            if !tname.is_empty() {
                b.push(' ');
                b.push_str(tname);
            }
            if b.len() <= 4 {
                b.push('\t');
            } else {
                b.push_str("\n    \t");
            }
            b.push_str(&d.usage.replace('\n', "\n    \t"));
            match &d.kind {
                Kind::Bool(true) => b.push_str(" (default true)"),
                Kind::Int(v) if *v != 0 => b.push_str(&format!(" (default {v})")),
                Kind::Float(v) if *v != 0.0 => {
                    b.push_str(&format!(" (default {})", format_float(*v)))
                }
                Kind::Duration(v) => b.push_str(&format!(" (default {v})")),
                Kind::Str(s) if !s.is_empty() => {
                    b.push_str(&format!(" (default {})", go_quote(s.as_bytes())));
                }
                _ => {}
            }
            out.push_str(&b);
            out.push('\n');
        }
        out
    }

    fn fail(&self, err: &mut dyn Write, msg: String) -> Parse {
        let _ = write!(err, "{msg}\n{}", self.usage());
        Parse::Err(msg)
    }

    /// `(*FlagSet).Parse`: flags up to the first argument that is not one, or `--` (consumed).
    pub(super) fn parse(&mut self, args: &[String], err: &mut dyn Write) -> Parse {
        let mut i = 0;
        while i < args.len() {
            let a = &args[i];
            if a.len() < 2 || !a.starts_with('-') {
                break;
            }
            let dashes = if a.starts_with("--") { 2 } else { 1 };
            if dashes == 2 && a.len() == 2 {
                i += 1;
                break;
            }
            i += 1;
            let body = &a[dashes..];
            if body.is_empty() || body.starts_with('-') || body.starts_with('=') {
                return self.fail(err, format!("bad flag syntax: {a}"));
            }
            let (name, value) = match body.split_once('=') {
                Some((n, v)) => (n, Some(v.to_owned())),
                None => (body, None),
            };
            let Some((&key, def)) = self.defs.get_key_value(name) else {
                if name == "help" || name == "h" {
                    let _ = write!(err, "{}", self.usage());
                    return Parse::Help;
                }
                return self.fail(err, format!("flag provided but not defined: -{name}"));
            };
            if let Kind::Bool(_) = def.kind {
                let v = match value {
                    None => true,
                    Some(v) => match parse_bool(&v) {
                        Some(b) => b,
                        None => {
                            return self.fail(
                                err,
                                format!(
                                    "invalid boolean value {} for -{name}: parse error",
                                    go_quote(v.as_bytes())
                                ),
                            );
                        }
                    },
                };
                self.vals.insert(key, Val::Bool(v));
                continue;
            }
            let v = match value {
                Some(v) => v,
                None => match args.get(i) {
                    Some(v) => {
                        i += 1;
                        v.clone()
                    }
                    None => return self.fail(err, format!("flag needs an argument: -{name}")),
                },
            };
            let invalid = |e: NumErr| {
                format!(
                    "invalid value {} for flag -{name}: {}",
                    go_quote(v.as_bytes()),
                    e.text()
                )
            };
            let val = match &def.kind {
                Kind::Int(_) => match parse_int(&v) {
                    Ok(n) => Val::Int(n),
                    Err(e) => return self.fail(err, invalid(e)),
                },
                Kind::Float(_) => match parse_float(&v) {
                    Ok(f) => Val::Float(f),
                    Err(e) => return self.fail(err, invalid(e)),
                },
                Kind::Duration(_) => match parse_duration(&v) {
                    Some(ns) => Val::Duration(ns),
                    None => return self.fail(err, invalid(NumErr::Syntax)),
                },
                Kind::Multi => {
                    let mut all = match self.vals.get(key) {
                        Some(Val::Multi(old)) => old.clone(),
                        _ => Vec::new(),
                    };
                    all.push(v);
                    Val::Multi(all)
                }
                Kind::Str(_) | Kind::Bool(_) => Val::Str(v),
            };
            self.vals.insert(key, val);
        }
        Parse::Ok(args[i..].to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p3d_ints_parse_as_strconv_base_0() {
        for (s, want) in [
            ("0", 0),
            ("4096", 4096),
            ("+7", 7),
            ("-3", -3),
            ("0x10", 16),
            ("0X1f", 31),
            ("0o17", 15),
            ("017", 15),
            ("0b101", 5),
            ("1_000", 1000),
            ("0x_ff", 255),
            ("9223372036854775807", i64::MAX),
            ("-9223372036854775808", i64::MIN),
        ] {
            assert_eq!(parse_int(s), Ok(want), "{s}");
        }
        for s in [
            "", "-", "x", "1.5", "08", "0x", "1__0", "_1", "1_", " 1", "0b2",
        ] {
            assert_eq!(parse_int(s), Err(NumErr::Syntax), "{s}");
        }
        for s in [
            "9223372036854775808",
            "-9223372036854775809",
            "0xffffffffffffffffff",
        ] {
            assert_eq!(parse_int(s), Err(NumErr::Range), "{s}");
        }
    }

    #[test]
    fn durations_parse_as_time_parse_duration() {
        for (s, want) in [
            ("0", 0),
            ("30s", 30_000_000_000),
            ("1m30s", 90_000_000_000),
            ("1.5h", 5_400_000_000_000),
            ("-1.5s", -1_500_000_000),
            ("+5s", 5_000_000_000),
            (".5s", 500_000_000),
            ("1.s", 1_000_000_000),
            ("10ms5us3ns", 10_005_003),
            ("1\u{b5}s", 1_000),
            ("1\u{3bc}s", 1_000),
            ("0.3333333333333333333h", 1_200_000_000_000),
            ("9223372036854775807ns", i64::MAX),
            ("-9223372036854775808ns", i64::MIN),
        ] {
            assert_eq!(parse_duration(s), Some(want), "{s}");
        }
        for s in [
            "",
            "-",
            "3",
            "s",
            ".s",
            "1",
            "1d",
            "1 s",
            "soon",
            "+-5s",
            "9223372036854775808ns",
            "9223372036854775808h",
            "2562048h",
        ] {
            assert_eq!(parse_duration(s), None, "{s}");
        }
    }

    #[test]
    fn p3d_floats_parse_as_strconv() {
        assert_eq!(parse_float("1.5"), Ok(1.5));
        assert_eq!(parse_float(".5"), Ok(0.5));
        assert_eq!(parse_float("2e3"), Ok(2000.0));
        assert_eq!(parse_float("1_0.5"), Ok(10.5));
        assert!(parse_float("NaN").unwrap().is_nan());
        assert_eq!(parse_float("+NaN"), Err(NumErr::Syntax));
        assert_eq!(parse_float("-nan"), Err(NumErr::Syntax));
        assert_eq!(parse_float("+Inf"), Ok(f64::INFINITY));
        assert_eq!(parse_float("-Inf"), Ok(f64::NEG_INFINITY));
        assert_eq!(parse_float("1e400"), Err(NumErr::Range));
        for s in ["", "x", "1.5.5", "1,5", "_1"] {
            assert_eq!(parse_float(s), Err(NumErr::Syntax), "{s}");
        }
    }
}
