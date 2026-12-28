//! TLS record framing for CONNECT. Buffer a complete ClientHello before
//! forwarding anything. Only whole TLS records can follow it. Application
//! data remains encrypted end to end and the proxy never handles TLS keys.

use std::io::{self, Read, Write};
const INVALID: io::ErrorKind = io::ErrorKind::InvalidData;

fn vector<'a>(data: &mut &'a [u8], width: usize) -> Option<&'a [u8]> {
    let (length, rest) = data.split_at_checked(width)?;
    let size = length.iter().fold(0usize, |n, b| n * 256 + usize::from(*b));
    let (bytes, rest) = rest.split_at_checked(size)?;
    *data = rest;
    Some(bytes)
}

// TLS 1.2 and 1.3 use the same legacy ClientHello framing (RFC 8446 §4.1.2).
fn client_hello(data: &[u8]) -> Option<()> {
    if !data.starts_with(&[3, 3]) {
        return None;
    }
    let mut fields = data.get(34..)?;
    if vector(&mut fields, 1)?.len() > 32 {
        return None;
    }
    let suites = vector(&mut fields, 2)?;
    if suites.is_empty() || !suites.len().is_multiple_of(2) {
        return None;
    }
    if !vector(&mut fields, 1)?.contains(&0) {
        return None;
    }
    if !fields.is_empty() {
        let mut extensions = vector(&mut fields, 2)?;
        if !fields.is_empty() {
            return None;
        }
        while !extensions.is_empty() {
            extensions = extensions.get(2..)?;
            vector(&mut extensions, 2)?;
        }
    }
    Some(())
}

pub(super) fn forward(
    mut input: impl Read,
    mut output: impl Write,
    allowed: impl Fn() -> bool,
    mut note: impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    let mut hello = Vec::new();
    let mut records = Vec::new();
    let mut established = false;
    let mut header = [0u8; 5];
    let mut payload = [0; 18432];
    loop {
        if input.read(&mut header[..1])? == 0 {
            return if established {
                Ok(())
            } else {
                Err(INVALID.into())
            };
        }
        input.read_exact(&mut header[1..])?;
        let [kind, major, minor, hi, lo] = header;
        let length = usize::from(u16::from_be_bytes([hi, lo]));
        if !matches!(kind, 20..=23)
            || major != 3
            || !(1..=3).contains(&minor)
            || length > payload.len()
            || (!established && (kind != 22 || length == 0 || length > 16384))
        {
            return Err(INVALID.into());
        }
        let fragment = &mut payload[..length];
        input.read_exact(fragment)?;
        if !allowed() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if !established {
            if records.len() + 5 + length > 128 * 1024 {
                return Err(INVALID.into());
            }
            records.extend(header);
            records.extend_from_slice(fragment);
            hello.extend_from_slice(fragment);
            if hello[0] != 1 {
                return Err(INVALID.into());
            }
            if hello.len() < 4 {
                continue;
            }
            let size = u32::from_be_bytes([0, hello[1], hello[2], hello[3]]) as usize;
            if hello.len() < size + 4 {
                continue;
            }
            if hello.len() != size + 4 || client_hello(&hello[4..]).is_none() {
                return Err(INVALID.into());
            }
            established = true;
            output.write_all(&records)?;
            records = Vec::new();
            hello = Vec::new();
        } else {
            output.write_all(&header)?;
            output.write_all(fragment)?;
        }
        note()?;
    }
}
