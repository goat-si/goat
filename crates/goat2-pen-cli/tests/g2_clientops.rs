//! Gate G2: process ports of `pen/internal/daemon/clientops_test.go` against a Rust daemon: the raw holder client of
//! `:25-65` (`opsOnce`, here `ops`), `:109` (`client_generation_resets_with_registration`), `:263`
//! (`other_service_names_refuse_client_and_invite_ops`), `:277` (`holder_line_limit_is_4096_including_newline`) and
//! `:289` (`holder_answers_over_64k_of_ops`).
#![cfg(unix)]
mod g2_support;
use g2_support::*;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;

fn ops(node: &Node, name: &str, lines: Vec<String>) -> Vec<Value> {
    let mut s = UnixStream::connect(node.sock()).unwrap();
    s.set_read_timeout(Some(WAIT)).unwrap();
    s.set_write_timeout(Some(WAIT)).unwrap();
    let mut r = BufReader::new(s.try_clone().unwrap());
    s.write_all(b"{\"op\":\"status\",\"continue\":true}\n")
        .unwrap();
    let mut status = String::new();
    r.read_line(&mut status).unwrap();
    assert!(status.starts_with("{\"impl\":\"rust\""), "{status}");
    let req = json!({"op":"service.register", "name":name, "port":1, "key":b64url(&[7;32])});
    let payload = format!("{req}\n{}\n", lines.join("\n"));
    let writer = std::thread::spawn(move || {
        s.write_all(payload.as_bytes()).unwrap();
        s.shutdown(Shutdown::Write).unwrap();
    });
    let mut result = Vec::new();
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).unwrap() == 0 {
            break;
        }
        result.push(serde_json::from_str::<Value>(&line).unwrap());
    }
    writer.join().unwrap();
    assert_eq!(result.remove(0)["t"], "registered");
    result
}
fn list(g: u64) -> String {
    json!({"op":"service.clients","gen":g,"clients":[]}).to_string()
}
fn check(got: Vec<Value>, expected: Vec<Value>) {
    let got: Vec<Value> = got
        .into_iter()
        .map(|mut v| {
            if v["t"] == "refused" {
                assert!(v["reason"].as_str().is_some_and(|s| !s.is_empty()), "{v}");
                v.as_object_mut().unwrap().remove("reason");
            }
            v
        })
        .collect();
    assert_eq!(got, expected);
}
#[test]
fn client_generation_resets_with_registration() {
    let relay = Relay::start();
    let mut a = Node::new(Impl::Rust, "a");
    a.up(&["--relay", &relay.url]);
    check(
        ops(&a, "goat2", vec![list(5), list(5), list(4), list(6)]),
        vec![
            json!({"t":"clients","gen":5}),
            json!({"t":"refused","op":"service.clients","gen":5}),
            json!({"t":"refused","op":"service.clients","gen":4}),
            json!({"t":"clients","gen":6}),
        ],
    );
    check(
        ops(&a, "goat2", vec![list(1)]),
        vec![json!({"t":"clients","gen":1})],
    );
    check(
        ops(&a, "goat2", vec![list(9007199254740991), list(2)]),
        vec![
            json!({"t":"clients","gen":9007199254740991u64}),
            json!({"t":"refused","op":"service.clients","gen":2}),
        ],
    );
}
#[test]
fn other_service_names_refuse_client_and_invite_ops() {
    let relay = Relay::start();
    let mut a = Node::new(Impl::Rust, "a");
    a.up(&["--relay", &relay.url]);
    for name in ["other", "goat"] {
        let id = "AAAAAAAAAAAAAAAA";
        let invite = json!({"op":"service.invite","id":id,"psk":b64url(&[3;32]),"expiresAt":4102444800000u64}).to_string();
        let cancel = json!({"op":"service.invite.cancel","id":id}).to_string();
        check(
            ops(&a, name, vec![list(1), invite, cancel]),
            vec![
                json!({"t":"refused","op":"service.clients","gen":1}),
                json!({"t":"refused","op":"service.invite","id":id}),
                json!({"t":"refused","op":"service.invite.cancel","id":id}),
            ],
        );
    }
}
#[test]
fn holder_line_limit_is_4096_including_newline() {
    let relay = Relay::start();
    let mut a = Node::new(Impl::Rust, "a");
    a.up(&["--relay", &relay.url]);
    let pad = |s: String, total: usize| {
        format!(
            "{}{}{}",
            &s[..s.len() - 1],
            " ".repeat(total - 1 - s.len()),
            "}"
        )
    };
    check(
        ops(
            &a,
            "goat2",
            vec![pad(list(1), 4096), pad(list(2), 4097), list(3)],
        ),
        vec![json!({"t":"clients","gen":1})],
    );
}
#[test]
fn holder_answers_over_64k_of_ops() {
    let relay = Relay::start();
    let mut a = Node::new(Impl::Rust, "a");
    a.up(&["--relay", &relay.url]);
    let mut lines = Vec::new();
    let mut want = Vec::new();
    let mut bytes = 0;
    for g in 1.. {
        let clients: Vec<Value> = (0..8).map(|i| json!({"id":format!("{}{}{}", "a".repeat(24), 'a', char::from(b'a'+i)),"noisePub":b64url(&[i+1;32])})).collect();
        let line = json!({"op":"service.clients","gen":g,"clients":clients}).to_string();
        bytes += line.len() + 1;
        lines.push(line);
        want.push(json!({"t":"clients","gen":g}));
        if bytes > 65536 {
            break;
        }
    }
    check(ops(&a, "goat2", lines), want);
}
