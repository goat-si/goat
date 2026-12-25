//! The bridge carries GOAT's bearer, session id and request bodies: a redirect must not move them.

use goat2_acp_mcp_bridge::{ErrorKind, HttpRelay, HttpTimeouts};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const SECRET: &str = "bridge-secret-7731";

/// Reads one whole request: closing on unread bytes would reset the connection under the reply.
fn read_request(stream: &TcpStream) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut length = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap_or(0);
        }
    }
    reader.read_exact(&mut vec![0; length])
}

/// Answers every connection with `reply` and counts them.
fn serve(reply: String) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let hits = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&hits);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            seen.fetch_add(1, Ordering::SeqCst);
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let _ = read_request(&stream);
            let _ = stream.write_all(reply.as_bytes());
        }
    });
    (url, hits)
}

#[tokio::test]
async fn a_redirect_is_an_error_and_never_reaches_its_target() {
    for status in [301, 302, 303, 307, 308] {
        let body = r#"{"jsonrpc":"2.0","id":1,"result":{}}"#;
        let (target, target_hits) = serve(format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ));
        let (endpoint, endpoint_hits) = serve(format!(
            "HTTP/1.1 {status} Moved\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ));
        let relay = HttpRelay::with_timeouts(
            endpoint,
            format!("Bearer {SECRET}"),
            HttpTimeouts {
                connect: Duration::from_secs(5),
                request: Duration::from_secs(5),
            },
        );
        let result = relay
            .send_raw(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#, |_| {})
            .await;
        assert_eq!(endpoint_hits.load(Ordering::SeqCst), 1, "{status}");
        assert_eq!(
            target_hits.load(Ordering::SeqCst),
            0,
            "{status} was followed"
        );
        let error = result.expect_err("a redirect is not an answer");
        assert_eq!(error.kind, ErrorKind::Http);
        assert_eq!(error.status, Some(status));
        assert!(!error.message.contains(SECRET));
    }
}
