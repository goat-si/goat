//! `approve`, ported from pen/internal/cli/account.go.
use super::Invocation;
use super::common::{Flags, open_state, sanitize, short, shown_email};
use super::revoke::{call, fingerprint_of, str_of};
use chrono::{Local, TimeZone};
use goat2_pen_store::Home;
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    let Ok(pos) = Flags::new("approve").parse(inv.args) else {
        return 2;
    };
    let (mut out, mut err) = (io::stdout().lock(), io::stderr().lock());
    let home = match open_state(inv.channel) {
        Ok(h) => h,
        Err(e) => {
            let _ = writeln!(err, "pen: {e}");
            return 1;
        }
    };
    run_with(&home, &pos, &mut io::stdin().lock(), &mut out, &mut err)
}
/// `daemon.NormalizeFingerprint`: Go's `strings.ToUpper` maps each rune by its simple case mapping, so a rune whose
/// upper case is several runes (`ß`) stays as it is.
fn norm(s: &str) -> String {
    s.trim()
        .replace(' ', "")
        .chars()
        .map(|c| {
            let mut up = c.to_uppercase();
            match (up.next(), up.next()) {
                (Some(u), None) => u,
                _ => c,
            }
        })
        .collect()
}
fn pending(home: &Home) -> Result<Vec<Value>, String> {
    call(home, &json!({"op":"pending"}), None)
        .map(|v| v["pending"].as_array().cloned().unwrap_or_default())
        .map_err(|e| e.text())
}
fn print_pending(out: &mut dyn Write, p: &Value) {
    let time = Local
        .timestamp_millis_opt(p["at"].as_i64().unwrap_or(0))
        .single()
        .map(|t| t.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_default();
    let _ = writeln!(
        out,
        "request {}: {} ({}), signed in as {} at {}\n  fingerprint {}",
        str_of(p, "id"),
        sanitize(str_of(p, "name")),
        short(str_of(p, "nodeId")),
        shown_email(str_of(p, "email")),
        time,
        str_of(p, "fingerprint")
    );
}
fn run_with(
    home: &Home,
    pos: &[String],
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let result = execute(home, pos, input, out);
    match result {
        Ok(()) => 0,
        Err(e) => {
            let _ = writeln!(err, "pen: {e}");
            1
        }
    }
}
fn execute(
    home: &Home,
    pos: &[String],
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> Result<(), String> {
    if pos.is_empty() {
        let ps = pending(home)?;
        if ps.is_empty() {
            let _ = writeln!(out, "no pending requests");
        } else {
            for p in &ps {
                print_pending(out, p);
            }
            let _ = writeln!(out, "approve one with: goat2-pen approve '<fingerprint>'");
        }
        return Ok(());
    }
    let mut arg = pos.join(" ");
    match norm(&arg).len() {
        40 => (),
        8 => {
            let ps = pending(home)?;
            let want = norm(&arg);
            let hits: Vec<_> = ps
                .iter()
                .filter(|p| norm(str_of(p, "fingerprint")).starts_with(&want))
                .collect();
            let p = match hits.as_slice() {
                [p] => *p,
                [] => {
                    return Err(format!(
                        "no pending request matches {}",
                        crate::pq_flag::quote(&arg)
                    ));
                }
                _ => {
                    return Err(format!(
                        "{} pending requests match {}; give the full fingerprint",
                        hits.len(),
                        crate::pq_flag::quote(&arg)
                    ));
                }
            };
            print_pending(out, p);
            let _ = write!(
                out,
                "Approve this machine? It gets full access to every machine in the mesh. [y/N] "
            );
            let _ = out.flush();
            let mut answer = String::new();
            let _ = input.read_line(&mut answer);
            if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
                return Err("not approved".into());
            }
            arg = str_of(p, "fingerprint").to_owned();
        }
        _ => {
            return Err(format!(
                "give the request id or the full fingerprint (8 or 40 hex characters), not {}",
                crate::pq_flag::quote(&arg)
            ));
        }
    }
    let v = call(home, &json!({"op":"approve","subject":arg}), None).map_err(|e| e.text())?;
    let m = &v["member"];
    let _ = writeln!(
        out,
        "approved {} ({}, {}), fingerprint {}; told:",
        str_of(m, "name"),
        short(str_of(m, "nodeId")),
        shown_email(str_of(m, "email")),
        fingerprint_of(str_of(m, "noisePub"))
    );
    let results: &[Value] = v["results"].as_array().map_or(&[], Vec::as_slice);
    if results.is_empty() {
        let _ = writeln!(out, "no other members to tell");
    }
    for r in results {
        let _ = writeln!(
            out,
            "  {} ({}): {}",
            str_of(r, "name"),
            short(str_of(r, "nodeId")),
            str_of(r, "result")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `printable_test.go`: an account may share no email, and the output says so.
    #[test]
    fn a_request_without_an_email_says_so() {
        let mut out = Vec::new();
        print_pending(
            &mut out,
            &json!({"id":"1234","name":"n","nodeId":"abcdefgh","email":""}),
        );
        let out = String::from_utf8(out).unwrap();
        assert!(
            out.contains("signed in as an account without an email at "),
            "{out}"
        );
    }

    #[test]
    fn fingerprints_normalize_as_go() {
        assert_eq!(norm(" ab cd	"), "ABCD");
        assert_eq!(norm("straße"), "STRAßE");
    }
    #[cfg(unix)] // a Unix-socket fake daemon
    #[test]
    fn empty_pending_and_unknown_id() {
        use goat2_pen_store::ChannelTag;
        use std::io::{BufRead, BufReader};
        use std::os::unix::net::UnixListener;
        for (args, expected_code, expected) in [
            (vec![], 0, "no pending requests\n"),
            (
                vec!["12345678".into()],
                1,
                "pen: no pending request matches \"12345678\"\n",
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let home =
                Home::open_dir_with(ChannelTag::Release, dir.path(), Some(dir.path())).unwrap();
            let listener = UnixListener::bind(home.path("control.sock")).unwrap();
            let worker = std::thread::spawn(move || {
                let (mut s, _) = listener.accept().unwrap();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                assert_eq!(
                    serde_json::from_str::<Value>(&line).unwrap(),
                    json!({"op":"status","continue":true})
                );
                s.write_all(b"{\"impl\":\"rust\"}\n").unwrap();
                line.clear();
                r.read_line(&mut line).unwrap();
                assert_eq!(
                    serde_json::from_str::<Value>(&line).unwrap(),
                    json!({"op":"pending"})
                );
                s.write_all(b"{\"pending\":[]}\n").unwrap();
            });
            let (mut out, mut err) = (Vec::new(), Vec::new());
            assert_eq!(
                run_with(&home, &args, &mut &b""[..], &mut out, &mut err),
                expected_code
            );
            worker.join().unwrap();
            assert_eq!(
                if expected_code == 0 { out } else { err },
                expected.as_bytes()
            );
        }
    }
}
