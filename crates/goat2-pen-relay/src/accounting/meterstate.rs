//! Meter persistence: the relay saves the accounts that would lose something if forgotten, so a restart resets neither
//! a month's bytes nor a control allowance, and restores them before it serves. A snapshot that cannot be read whole,
//! or whose values could not have been counted, is refused, so a damaged file never starts the relay with counts
//! silently at zero.
//!
//! Ports: `pen/internal/relayserver/meterstate.go`. Go writes accounts in map order; this writes them sorted by key.
//! Where Go's error wraps an `encoding/json` error (`meter state: <json error>`) the JSON part's wording differs.

use std::io::{self, Write};

use goat2_pen_proto::control::go_quote;
use goat2_pen_proto::identity::valid_node_id;
use goat2_pen_proto::strictjson::Value;

use super::MAX_ACCOUNTS;
use super::meter::{
    ACCT_KEY_PREFIX, AccountState, MeterBook, NODE_KEY_PREFIX, Usage, account_billing_key,
    month_of, node_billing_key,
};
use crate::policy::entitlement::{MAX_COUNT, valid_account_id};
use crate::policy::gojson::{self, Raw};
use crate::policy::gotime::GoTime;

/// `meterStateVersion`.
pub const METER_STATE_VERSION: i64 = 2;

#[derive(Clone, Debug, Default)]
struct Saved {
    id: String,
    month: String,
    day: i64,
    used: u64,
    to_node: u64,
    from_node: u64,
    control_free: u64,
    control_over: u64,
    tokens: f64,
    refilled_ms: i64,
}

const SAVED_FIELDS: &[&str] = &[
    "id",
    "month",
    "day",
    "used",
    "toNode",
    "fromNode",
    "controlFree",
    "controlOver",
    "tokens",
    "refilledMs",
];

impl Saved {
    fn apply(&mut self, raw: Raw<'_>) -> gojson::Decoded<()> {
        gojson::decode_struct(raw, SAVED_FIELDS, false, self, |a, i, v| match i {
            0 => gojson::set_string(&mut a.id, v),
            1 => gojson::set_string(&mut a.month, v),
            2 => gojson::set_i64(&mut a.day, v),
            3 => gojson::set_u64(&mut a.used, v),
            4 => gojson::set_u64(&mut a.to_node, v),
            5 => gojson::set_u64(&mut a.from_node, v),
            6 => gojson::set_u64(&mut a.control_free, v),
            7 => gojson::set_u64(&mut a.control_over, v),
            8 => gojson::set_f64(&mut a.tokens, v),
            _ => gojson::set_i64(&mut a.refilled_ms, v),
        })
    }

    fn to_json(&self) -> Option<Value> {
        Some(Value::Object(vec![
            ("id".into(), Value::str(self.id.as_str())),
            ("month".into(), Value::str(self.month.as_str())),
            ("day".into(), Value::int(self.day)),
            ("used".into(), Value::int(self.used)),
            ("toNode".into(), Value::int(self.to_node)),
            ("fromNode".into(), Value::int(self.from_node)),
            ("controlFree".into(), Value::int(self.control_free)),
            ("controlOver".into(), Value::int(self.control_over)),
            (
                "tokens".into(),
                Value::Number(gojson::go_float(self.tokens)?),
            ),
            ("refilledMs".into(), Value::int(self.refilled_ms)),
        ]))
    }
}

/// Decodes `{"v":..,"accounts":[..]}` as `json.Unmarshal` into Go's `meterState`: a repeated `accounts` member decodes into the
/// elements the earlier one left, those a shorter array cut off included ([`gojson::GoSlice`]).
fn decode(b: &[u8]) -> gojson::Decoded<(i64, Vec<Saved>)> {
    let raw = Raw::document(b)?;
    let mut v = 0i64;
    let mut accounts = gojson::GoSlice::<Saved>::default();
    gojson::decode_struct(
        raw,
        &["v", "accounts"],
        false,
        &mut (&mut v, &mut accounts),
        |(v, acc), i, val| {
            if i == 0 {
                return gojson::set_int(v, val);
            }
            acc.apply(val, |a, el| a.apply(el))
        },
    )?;
    Ok((v, accounts.items().unwrap_or_default()))
}

/// `parseMeterAccountKey`: `acct:<accountId>`, `node:<nodeId>`, or a legacy bare node id or account id (3 bytes or
/// more).
pub fn parse_meter_account_key(id: &str) -> Option<String> {
    if let Some(rest) = id.strip_prefix(ACCT_KEY_PREFIX) {
        return valid_account_id(rest).then(|| account_billing_key(rest));
    }
    if let Some(rest) = id.strip_prefix(NODE_KEY_PREFIX) {
        return valid_node_id(rest).then(|| node_billing_key(rest));
    }
    if valid_node_id(id) {
        return Some(node_billing_key(id));
    }
    (id.len() >= 3 && valid_account_id(id)).then(|| account_billing_key(id))
}

/// `fmt.Sscanf(month, "%04d-%02d")` and the check that `fmt.Sprintf` of the result gives the text back: `YYYY-MM`
/// or `-YYY-MM` (a non-zero negative year), month 01 to 12.
fn parse_month(s: &str) -> Option<(i64, i64)> {
    let (ys, ms) = if let Some(rest) = s.strip_prefix('-') {
        let (y, m) = rest.split_once('-')?;
        if y.len() != 3 {
            return None;
        }
        (format!("-{y}"), m)
    } else {
        let (y, m) = s.split_once('-')?;
        if y.len() != 4 {
            return None;
        }
        (y.to_owned(), m)
    };
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|c| c.is_ascii_digit());
    if !digits(ys.trim_start_matches('-')) || ms.len() != 2 || !digits(ms) {
        return None;
    }
    let y: i64 = ys.parse().ok()?;
    let m: i64 = ms.parse().ok()?;
    if !(1..=12).contains(&m) || (ys.starts_with('-') && y == 0) {
        return None;
    }
    Some((y, m))
}

impl MeterBook {
    /// `WriteMeter`: the accounts that are not idle, as `{"v":2,"accounts":[...]}` and a newline, streamed through a buffer
    /// one account at a time (the book's lock is held only to copy the account handles).
    pub fn write_meter(&self, w: &mut dyn Write) -> io::Result<()> {
        let now = self.now();
        let mut bw = io::BufWriter::with_capacity(64 << 10, w);
        write!(bw, "{{\"v\":{METER_STATE_VERSION},\"accounts\":[")?;
        let mut first = true;
        for (id, a) in self.snapshot() {
            if a.idle(now, self.meter) {
                continue;
            }
            let st = {
                let s = a.lock();
                Saved {
                    id,
                    month: s.usage.month.clone(),
                    day: s.day,
                    used: s.usage.used,
                    to_node: s.usage.to_node,
                    from_node: s.usage.from_node,
                    control_free: s.usage.control_free,
                    control_over: s.usage.control_over,
                    tokens: s.tokens,
                    refilled_ms: s.refilled.unix_millis(),
                }
            };
            let v = st
                .to_json()
                .ok_or_else(|| io::Error::other("json: unsupported value: NaN or Inf"))?;
            if !first {
                bw.write_all(b",")?;
            }
            first = false;
            bw.write_all(&gojson::marshal(&v))?;
        }
        bw.write_all(b"]}\n")?;
        bw.flush()
    }

    /// `RestoreMeter`: load a snapshot [`MeterBook::write_meter`] wrote, before the relay counts anything. An
    /// allowance above the burst is cut to it, and a refill time after now starts from now. Errors carry Go's text.
    pub fn restore_meter(&self, b: &[u8]) -> Result<(), String> {
        let (v, accounts) = decode(b).map_err(|_| "meter state: invalid JSON".to_string())?;
        if v != METER_STATE_VERSION {
            return Err(format!(
                "meter state: version {v}, want {METER_STATE_VERSION}"
            ));
        }
        if accounts.len() > MAX_ACCOUNTS {
            return Err(format!(
                "meter state: {} accounts, more than {MAX_ACCOUNTS}",
                accounts.len()
            ));
        }
        let now = self.now();
        let (_, burst) = AccountState::default().refill(now, self.meter);
        let skewed = now.add_duration(std::time::Duration::from_secs(24 * 3600));
        let mut out: Vec<(String, AccountState)> = Vec::with_capacity(accounts.len());
        let mut seen = std::collections::HashSet::new();
        for a in accounts {
            let bad =
                |what: &str| format!("meter state: account {}: {what}", go_quote(a.id.as_bytes()));
            let Some(key) = parse_meter_account_key(&a.id) else {
                return Err(bad("bad id"));
            };
            if !seen.insert(key.clone()) {
                return Err(bad("listed twice"));
            }
            let Some((y, m)) = parse_month(&a.month) else {
                return Err(bad("bad month"));
            };
            let month = y * 12 + m - 1;
            if month > month_of(skewed) || a.day < 0 || a.day > skewed.unix_secs() / 86_400 {
                return Err(bad("month or day after now"));
            }
            if a.tokens.is_nan() || a.tokens < 0.0 {
                return Err(bad("negative control allowance"));
            }
            if [
                a.used,
                a.to_node,
                a.from_node,
                a.control_free,
                a.control_over,
            ]
            .iter()
            .any(|c| *c > MAX_COUNT)
            {
                return Err(bad("count out of range"));
            }
            let refilled = if a.refilled_ms == 0 {
                GoTime::ZERO
            } else {
                GoTime::unix_milli(a.refilled_ms.min(now.unix_millis()))
            };
            let usage = Usage {
                month: a.month.clone(),
                used: a.used,
                to_node: a.to_node,
                from_node: a.from_node,
                control_free: a.control_free,
                control_over: a.control_over,
            };
            out.push((
                key,
                AccountState::restored(month, a.day, a.tokens.min(burst), usage, refilled),
            ));
        }
        self.install(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounting::Meter;
    use crate::clock::Clock;
    use std::sync::Arc;
    use std::time::{Duration, SystemTime};

    struct Fixed(SystemTime);
    impl Clock for Fixed {
        fn now(&self) -> SystemTime {
            self.0
        }
    }

    fn book() -> MeterBook {
        let clock = Arc::new(Fixed(
            SystemTime::UNIX_EPOCH + Duration::from_secs(1_767_225_600),
        ));
        MeterBook::new(
            Meter {
                cap: 1000,
                control_rate: 1.0,
                control_burst: 64.0,
            },
            clock,
            0,
        )
    }

    #[test]
    fn restore_then_write_round_trips() {
        let b = book();
        let state = br#"{"v":2,"accounts":[{"id":"acct:a","month":"2026-01","day":20454,"used":9,"toNode":4,"fromNode":5,"controlFree":0,"controlOver":0,"tokens":100.5,"refilledMs":99999999999999}]}"#;
        b.restore_meter(state).unwrap();
        assert_eq!(b.usage("a").unwrap().used, 9);
        let mut out = Vec::new();
        b.write_meter(&mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "{\"v\":2,\"accounts\":[{\"id\":\"acct:a\",\"month\":\"2026-01\",\"day\":20454,\"used\":9,\"toNode\":4,\"fromNode\":5,\"controlFree\":0,\"controlOver\":0,\"tokens\":64,\"refilledMs\":1767225600000}]}\n"
        );
        assert_eq!(
            b.restore_meter(br#"{"v":2,"accounts":[]}"#),
            Err("meter state: restore after the relay started counting".into())
        );
    }

    #[test]
    fn damaged_snapshots_are_refused_with_go_messages() {
        let cases: &[(&str, &str)] = &[
            (r#"{"v":1}"#, "meter state: version 1, want 2"),
            (
                r#"{"v":2,"accounts":[{"id":"x"}]}"#,
                "meter state: account \"x\": bad id",
            ),
            (
                r#"{"v":2,"accounts":[{"id":"abc","month":"2026-1"}]}"#,
                "meter state: account \"abc\": bad month",
            ),
            (
                r#"{"v":2,"accounts":[{"id":"abc","month":"2026-03"}]}"#,
                "meter state: account \"abc\": month or day after now",
            ),
            (
                r#"{"v":2,"accounts":[{"id":"abc","month":"2026-01","tokens":-1}]}"#,
                "meter state: account \"abc\": negative control allowance",
            ),
            (
                r#"{"v":2,"accounts":[{"id":"abc","month":"2026-01","used":4611686018427387905}]}"#,
                "meter state: account \"abc\": count out of range",
            ),
            (
                r#"{"v":2,"accounts":[{"id":"abc","month":"2026-01"},{"id":"acct:abc","month":"2026-01"}]}"#,
                "meter state: account \"acct:abc\": listed twice",
            ),
        ];
        for (input, want) in cases {
            assert_eq!(
                book().restore_meter(input.as_bytes()).unwrap_err(),
                *want,
                "{input}"
            );
        }
        assert_eq!(parse_month("-001-05"), Some((-1, 5)));
        assert_eq!(parse_month("-000-05"), None);
        assert_eq!(parse_month("+001-05"), None);
        assert_eq!(
            parse_meter_account_key("aaaaaaaaaaaaaaaaaaaaaaaaaa").as_deref(),
            Some("node:aaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
    }
}
