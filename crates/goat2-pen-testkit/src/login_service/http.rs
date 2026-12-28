//! The few HTTP/1.1 parts the login service needs: one request with a `Content-Length` body, one JSON answer, close.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::TcpStream;

use serde_json::Value;

/// Go's `http.MaxBytesReader` limit; a longer body fails to decode.
const MAX_BODY: u64 = 16 << 10;

pub struct Request {
    pub method: String,
    pub path: String,
    pub authorization: String,
    pub body: Vec<u8>,
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_owned())
}

/// The request, or None for a connection closed before one.
pub fn read(conn: &mut TcpStream) -> io::Result<Option<Request>> {
    let mut r = BufReader::new(conn);
    let mut line = String::new();
    if r.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    let mut parts = line.split_whitespace();
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        return Err(invalid("no request line"));
    };
    let mut request = Request {
        method: method.to_owned(),
        path: target.split('?').next().unwrap_or_default().to_owned(),
        authorization: String::new(),
        body: Vec::new(),
    };
    let mut length = 0u64;
    loop {
        let mut line = String::new();
        r.read_line(&mut line)?;
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        let (name, value) = line.split_once(':').ok_or_else(|| invalid("no header"))?;
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "content-length" => length = value.parse().map_err(|_| invalid("content-length"))?,
            "transfer-encoding" => return Err(invalid("a chunked request body")),
            "authorization" => request.authorization = value.to_owned(),
            _ => {}
        }
    }
    r.take(length.min(MAX_BODY))
        .read_to_end(&mut request.body)?;
    if length > MAX_BODY {
        request.body.clear();
    }
    Ok(Some(request))
}

pub fn write(conn: &mut TcpStream, code: u16, body: &Value) -> io::Result<()> {
    let body = format!("{body}\n");
    // the reason phrase is not part of the contract
    let head = format!(
        "HTTP/1.1 {code} Status\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    conn.write_all(head.as_bytes())?;
    conn.write_all(body.as_bytes())?;
    conn.flush()
}
