//! `account [unbind]`, ported from pen/internal/cli/account.go.
use super::Invocation;
use super::common::{Flags, open_state, sanitize, short};
use super::revoke::{call, str_of};
use goat2_pen_proto::mesh::set::{MAX_ORDINARY, MAX_RECORDS};
use goat2_pen_store::Home;
use serde_json::{Value, json};
use std::io::{self, Write};

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    let Ok(pos) = Flags::new("account").parse(inv.args) else {
        return 2;
    };
    let mut out = io::stdout().lock();
    let mut err = io::stderr().lock();
    let home = match open_state(inv.channel) {
        Ok(h) => h,
        Err(e) => {
            let _ = writeln!(err, "pen: {e}");
            return 1;
        }
    };
    run_with(&home, &pos, &mut out, &mut err)
}

fn run_with(home: &Home, pos: &[String], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let op = if pos.is_empty() {
        "ls"
    } else if pos.len() == 1 && pos[0] == "unbind" {
        "account-unbind"
    } else {
        let _ = writeln!(err, "usage: goat2-pen account [unbind]");
        return 2;
    };
    let v = match call(home, &json!({"op":op}), None) {
        Ok(v) => v,
        Err(e) => {
            let _ = writeln!(err, "pen: {}", e.text());
            return 1;
        }
    };
    if op == "account-unbind" {
        let _ = writeln!(
            out,
            "the mesh is no longer bound to a Google account; machines join by invite only"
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
    } else {
        print_account(&v, out);
    }
    0
}

fn print_account(v: &Value, out: &mut dyn Write) {
    if v["account"].is_null() {
        let _ = writeln!(out, "account  none (machines join by invite)");
    } else {
        let a = &v["account"];
        let _ = writeln!(
            out,
            "account  Google sub {} via {}, login key {}",
            sanitize(str_of(a, "sub")),
            sanitize(str_of(a, "loginUrl")),
            str_of(&a["loginKey"], "kid")
        );
    }
    if v["locked"].as_bool().unwrap_or(false) {
        let _ = writeln!(
            out,
            "lock     on: new machines wait for goat2-pen approve ({} pending here)",
            v["pending"].as_i64().unwrap_or(0)
        );
    }
    if !str_of(v, "saveError").is_empty() {
        let _ = writeln!(
            out,
            "state    cannot be written ({}): records other members send are not kept and their syncs fail; free disk space or fix the folder's permissions",
            sanitize(str_of(v, "saveError"))
        );
    }
    if !str_of(v, "hostKeysError").is_empty() {
        let _ = writeln!(out, "ssh      {}", sanitize(str_of(v, "hostKeysError")));
    }
    let records = v["records"].as_u64().unwrap_or(0);
    if records >= MAX_ORDINARY as u64 {
        let _ = writeln!(
            out,
            "mesh     full: {records} records (new members, names, locks and bindings stop at {MAX_ORDINARY}, revokes at {MAX_RECORDS}); move to a new mesh"
        );
    }
    for u in v["unforgotten"].as_array().into_iter().flatten() {
        let name = str_of(u, "name");
        let _ = writeln!(
            out,
            "login    still offers removed {} ({}) to new machines; this machine is not registered with {}, so run goat2-pen login here: once registered it removes the machine there",
            if name.is_empty() { "-" } else { name },
            short(str_of(u, "nodeId")),
            str_of(u, "loginUrl")
        );
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use goat2_pen_store::ChannelTag;
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;
    #[test]
    fn account_requests_checked_daemon() {
        for (args, request, answer, expected) in [
            (
                vec![],
                "ls",
                "{}",
                "account  none (machines join by invite)\n",
            ),
            (
                vec!["unbind".into()],
                "account-unbind",
                "{\"results\":[]}",
                "the mesh is no longer bound to a Google account; machines join by invite only\nno other members to tell\n",
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let home =
                Home::open_dir_with(ChannelTag::Release, dir.path(), Some(dir.path())).unwrap();
            let listener = UnixListener::bind(home.path("control.sock")).unwrap();
            let worker = std::thread::spawn(move || {
                let (mut s, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert_eq!(
                    serde_json::from_str::<Value>(&line).unwrap(),
                    json!({"op":"status","continue":true})
                );
                s.write_all(b"{\"impl\":\"rust\"}\n").unwrap();
                line.clear();
                reader.read_line(&mut line).unwrap();
                assert_eq!(
                    serde_json::from_str::<Value>(&line).unwrap(),
                    json!({"op":request})
                );
                writeln!(s, "{answer}").unwrap();
            });
            let (mut out, mut err) = (Vec::new(), Vec::new());
            assert_eq!(run_with(&home, &args, &mut out, &mut err), 0);
            worker.join().unwrap();
            assert_eq!(out, expected.as_bytes());
            assert!(err.is_empty());
        }
    }
}
