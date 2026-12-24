//! `deny <id|fingerprint>`, ported from pen/internal/cli/account.go.

use std::io::{self, Write};

use goat2_pen_store::Home;
use serde_json::{Value, json};

use super::Invocation;
use super::common::{Flags, open_state};
use super::revoke::{call, str_of};

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    let Ok(pos) = Flags::new("deny").parse(inv.args) else {
        return 2;
    };
    let mut out = io::stdout().lock();
    let mut err = io::stderr().lock();
    if pos.is_empty() {
        let _ = writeln!(err, "usage: goat2-pen deny <id|fingerprint>");
        return 2;
    }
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
    if pos.is_empty() {
        let _ = writeln!(err, "usage: goat2-pen deny <id|fingerprint>");
        return 2;
    }
    let result: Value = match call(home, &json!({"op": "deny", "subject": pos.join(" ")}), None) {
        Ok(v) => v,
        Err(e) => {
            let _ = writeln!(err, "pen: {}", e.text());
            return 1;
        }
    };
    let denied = &result["denied"];
    let _ = writeln!(
        out,
        "denied {} ({}); it is refused for 15 minutes, longer when it was denied before",
        str_of(denied, "name"),
        str_of(denied, "fingerprint")
    );
    0
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use goat2_pen_store::ChannelTag;
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;

    #[test]
    fn request_and_answer_on_checked_connection() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::open_dir_with(ChannelTag::Release, dir.path(), Some(dir.path())).unwrap();
        let listener = UnixListener::bind(home.path("control.sock")).unwrap();
        let worker = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&line).unwrap(),
                json!({"op":"status", "continue":true})
            );
            stream.write_all(b"{\"impl\":\"rust\"}\n").unwrap();
            line.clear();
            reader.read_line(&mut line).unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&line).unwrap(),
                json!({"op":"deny", "subject":"AB CD"})
            );
            stream
                .write_all(b"{\"denied\":{\"name\":\"node\",\"fingerprint\":\"AB CD\"}}\n")
                .unwrap();
        });
        let mut out = Vec::new();
        let mut err = Vec::new();
        assert_eq!(
            run_with(&home, &["AB".into(), "CD".into()], &mut out, &mut err),
            0
        );
        worker.join().unwrap();
        assert_eq!(out, b"denied node (AB CD); it is refused for 15 minutes, longer when it was denied before\n");
        assert!(err.is_empty());
    }

    #[test]
    fn go_daemon_is_refused_before_deny() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::open_dir_with(ChannelTag::Release, dir.path(), Some(dir.path())).unwrap();
        let listener = UnixListener::bind(home.path("control.sock")).unwrap();
        let worker = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            stream.write_all(b"{\"version\":\"go\"}\n").unwrap();
            line.clear();
            reader.read_line(&mut line).unwrap();
            assert!(line.is_empty(), "deny must not reach a Go daemon");
        });
        let mut out = Vec::new();
        let mut err = Vec::new();
        assert_eq!(run_with(&home, &["12345678".into()], &mut out, &mut err), 1);
        worker.join().unwrap();
        assert!(out.is_empty());
        assert!(
            String::from_utf8(err)
                .unwrap()
                .contains("drives only a Rust daemon")
        );
    }
}
