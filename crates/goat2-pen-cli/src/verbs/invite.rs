//! `invite [--ttl 10m] [--auto]`: print a single-use join token and its install one-liners, then wait for the join
//! (plain invites; bound invites are P2-G's).
//!
//! Owner: lane P2-B (membership). Ports: `pen/internal/cli/invite.go`.

use goat2_pen_proto::tokens::invite::token_prefix;
use goat2_pen_store::dirs::binary;
use serde_json::{Value, json};

use super::Invocation;
use super::common::{Dialed, Flags, answer_error, dial_checked, fail, open_state, short, tag};
use super::revoke::{NOT_RUNNING, fingerprint_of, str_of};

/// Go's `time.ParseDuration`, in whole milliseconds (`Duration.Milliseconds` truncates).
pub(super) fn parse_go_duration(s: &str) -> Option<i64> {
    let (neg, mut rest) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    if rest == "0" {
        return Some(0);
    }
    if rest.is_empty() {
        return None;
    }
    let mut nanos: f64 = 0.0;
    while !rest.is_empty() {
        let num_len = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(rest.len());
        let num = &rest[..num_len];
        if num.is_empty() || num == "." || num.matches('.').count() > 1 {
            return None;
        }
        rest = &rest[num_len..];
        let unit_len = rest
            .find(|c: char| c.is_ascii_digit() || c == '.')
            .unwrap_or(rest.len());
        let scale = match &rest[..unit_len] {
            "ns" => 1.0,
            "us" | "\u{b5}s" | "\u{3bc}s" => 1e3,
            "ms" => 1e6,
            "s" => 1e9,
            "m" => 60e9,
            "h" => 3600e9,
            _ => return None,
        };
        rest = &rest[unit_len..];
        nanos += num.parse::<f64>().ok()? * scale;
    }
    if nanos > 9.223_372_036_854_775e18 {
        return None;
    }
    #[allow(clippy::cast_possible_truncation)] // reason: bounded above to Go's int64 range
    let ms = (nanos / 1e6) as i64;
    Some(if neg { -ms } else { ms })
}

/// `time.Kitchen` in local time.
fn kitchen(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%-I:%M%p")
                .to_string()
        })
        .unwrap_or_default()
}

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    let mut f = Flags::new("invite")
        .string("ttl", "10m0s", "how long the invite stays valid")
        .bool(
            "auto",
            false,
            "print the token and exit instead of waiting for the join",
        );
    if f.parse(inv.args).is_err() {
        return 2;
    }
    let ttl = f.get_str("ttl");
    let Some(ttl_ms) = parse_go_duration(&ttl) else {
        eprintln!(
            "invalid value {} for flag -ttl: parse error",
            crate::pq_flag::quote(&ttl)
        );
        return 2;
    };
    let auto = f.get_bool("auto");
    let home = match open_state(inv.channel) {
        Ok(h) => h,
        Err(e) => return fail(e),
    };
    let mut c = match dial_checked(&home) {
        Ok(Dialed::Rust(c)) => c,
        Ok(Dialed::NotRunning) => return fail(NOT_RUNNING),
        Err(e) => return fail(e),
    };
    let mut req = json!({"op": "invite", "ttlMs": ttl_ms});
    if !auto {
        req["wait"] = Value::Bool(true);
    }
    if let Err(e) = c.send(req.to_string().as_bytes()) {
        return fail(e);
    }
    let next = |c: &mut super::common::Checked| -> Result<Value, String> {
        let line = c.next(None)?;
        if let Some(e) = answer_error(&line) {
            return Err(e);
        }
        serde_json::from_slice(&line).map_err(|e| e.to_string())
    };
    let r = match next(&mut c) {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let token = str_of(&r, "token");
    let prefix = token_prefix(tag(inv.channel));
    // a daemon of the other channel hands out tokens this build's nodes refuse: never print one
    if !token.starts_with(prefix) {
        let b = binary(tag(inv.channel));
        return fail(format!(
            "the running daemon is not a current {b} (its invite is not {prefix}...); restart it: {b} down, then {b} up"
        ));
    }
    if auto {
        println!("{token}");
        return 0;
    }
    print!(
        "invite (single use, expires {}):\n  {token}\n\non the new machine:\n  {}\n\non a new Windows machine, in PowerShell:\n  {}\n\nwaiting for the join (Ctrl-C leaves the invite valid)...\n",
        kitchen(r["expiresAt"].as_i64().unwrap_or(0)),
        str_of(&r, "command"),
        str_of(&r, "windowsCommand")
    );
    let ev = match next(&mut c) {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let t = str_of(&ev, "t");
    match t {
        "expired" => {
            eprintln!("pen: the invite expired unused");
            return 1;
        }
        "cancelled" => {
            eprintln!("pen: the invite was cancelled");
            return 1;
        }
        "burned" => {
            eprintln!(
                "pen: the invite was used, but no admission was reported (goat2-pen ls shows whether the machine joined)"
            );
            return 1;
        }
        "admitted" => {}
        other => {
            eprintln!(
                "pen: the invite ended with {}, not a join",
                crate::pq_flag::quote(other)
            );
            return 1;
        }
    }
    let m = &ev["member"];
    let (name, id) = (str_of(m, "name"), short(str_of(m, "nodeId")));
    let fp = fingerprint_of(str_of(m, "noisePub"));
    if ev.get("delivered") == Some(&Value::Bool(false)) {
        eprintln!(
            "pen: admitted {name} ({id}), fingerprint {fp}, but its join did not finish on that machine, which is now a member without a copy of the mesh"
        );
        return 1;
    }
    println!("admitted {name} ({id}), fingerprint {fp}");
    0
}

#[cfg(test)]
mod tests {
    use super::parse_go_duration;

    #[test]
    fn durations_as_go_parses_them() {
        assert_eq!(parse_go_duration("10m0s"), Some(600_000));
        assert_eq!(parse_go_duration("1h30m"), Some(5_400_000));
        assert_eq!(parse_go_duration("1.5s"), Some(1500));
        assert_eq!(parse_go_duration("0"), Some(0));
        assert_eq!(parse_go_duration("-2s"), Some(-2000));
        assert_eq!(parse_go_duration("999us"), Some(0));
        for bad in ["", "10", "m", "1x", "1..2s", "."] {
            assert_eq!(parse_go_duration(bad), None, "{bad}");
        }
    }
}
