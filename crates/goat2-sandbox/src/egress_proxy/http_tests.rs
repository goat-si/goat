use super::*;

fn request(raw: &str) -> Option<Request> {
    parse_head(raw.as_bytes())?.into_request()
}

fn forwarded(raw: &str) -> (Target, String, u64) {
    match request(raw) {
        Some(Request::Forward { target, head, body }) => {
            (target, String::from_utf8(head).unwrap(), body)
        }
        other => panic!("{raw:?}: {other:?}"),
    }
}

#[test]
fn a_plain_request_is_rebuilt_for_the_checked_host() {
    let (target, head, body) = forwarded(
        "POST http://Example.com/a?b=c HTTP/1.1\r\nHost: example.com:80\r\nProxy-Authorization: Basic x\r\n\
         Proxy-Connection: keep-alive\r\nConnection: keep-alive, X-Drop\r\nX-Drop: 1\r\nX-Keep: 2\r\nContent-Length: 5\r\n\r\n",
    );
    assert_eq!((target.to_string().as_str(), body), ("example.com:80", 5));
    assert_eq!(
        head,
        "POST /a?b=c HTTP/1.1\r\nHost: example.com\r\nx-keep: 2\r\ncontent-length: 5\r\nconnection: close\r\n\r\n"
    );
    assert!(
        forwarded("GET http://a.test:8080 HTTP/1.0\r\n\r\n")
            .1
            .starts_with("GET / HTTP/1.1\r\nHost: a.test:8080\r\n")
    );
    assert!(
        forwarded("GET http://a.test?q HTTP/1.1\r\nHost: a.test\r\n\r\n")
            .1
            .starts_with("GET /?q HTTP/1.1\r\n")
    );
}

#[test]
fn everything_with_two_readings_is_refused() {
    let get = |header: &str| format!("GET http://a.test/ HTTP/1.1\r\n{header}\r\n\r\n");
    for bad in [
        get("Transfer-Encoding: chunked"),
        get("transfer-encoding: identity"),
        get("Transfer-Encoding : chunked"),
        get("X: 1\r\n Transfer-Encoding: chunked"),
        get("X: 1\r\n\tfolded"),
        get("X: 1\nTransfer-Encoding: chunked"),
        get("X: 1\rY: 2"),
        get("X: \0"),
        get("Content-Length: 1\r\nContent-Length: 1"),
        get("Content-Length: 1, 1"),
        get("Content-Length: +1"),
        get("Content-Length: -1"),
        get("Content-Length: 0x1"),
        get("Content-Length: 99999999999999999999999"),
        get("Content-Length:"),
        get("Upgrade: websocket"),
        get("NoColon"),
        get(": empty"),
        "GET http://user@a.test/ HTTP/1.1\r\n\r\n".into(),
        "GET http://a.test/#x HTTP/1.1\r\n\r\n".into(),
        "GET http:///x HTTP/1.1\r\n\r\n".into(),
        "GET https://a.test/ HTTP/1.1\r\n\r\n".into(),
        "GET /x HTTP/1.1\r\nHost: a.test\r\n\r\n".into(),
        "GET  http://a.test/ HTTP/1.1\r\n\r\n".into(),
        "GET http://a.test/ HTTP/2.0\r\n\r\n".into(),
        "GET http://a.test/ x HTTP/1.1\r\n\r\n".into(),
        "CONNECT http://a.test:443 HTTP/1.1\r\n\r\n".into(),
        "CONNECT a.test HTTP/1.1\r\n\r\n".into(),
        "connect a.test:443 HTTP/1.1\r\n\r\n".into(),
        "\r\nGET http://a.test/ HTTP/1.1\r\n\r\n".into(),
        "GET http://a.test/ HTTP/1.1\r\n".into(),
    ] {
        assert_eq!(request(&bad), None, "{bad:?}");
    }
    let many = get(&vec!["X: 1"; 200].join("\r\n"));
    assert_eq!(request(&many), None);
}

#[test]
fn one_basic_credential_counts() {
    let credential = |headers: &str| {
        parse_head(format!("CONNECT a.test:443 HTTP/1.1\r\n{headers}\r\n\r\n").as_bytes())
            .and_then(|head| head.basic_credential().map(<[u8]>::to_vec))
    };
    assert_eq!(
        credential("Proxy-Authorization: basic abc="),
        Some(b"abc=".to_vec())
    );
    assert_eq!(credential("Proxy-Authorization: Bearer abc"), None);
    assert_eq!(
        credential("Proxy-Authorization: Basic a\r\nProxy-Authorization: Basic b"),
        None
    );
    assert_eq!(credential("Authorization: Basic abc"), None);
}

#[test]
fn rejects_conflicting_authorities_before_dial() {
    for target in ["GET http://a.test/", "CONNECT a.test:80"] {
        for host in ["other.test", "a.test:81", "a.test\r\nHost: a.test"] {
            assert!(request(&format!("{target} HTTP/1.1\r\nHost: {host}\r\n\r\n")).is_none());
        }
    }
}
