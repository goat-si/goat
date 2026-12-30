//! Pass the CLI's loopback ADB address via `--adb-addr` so `device.list`, `device.open` and
//! `screen.phone()` use the same server. Otherwise the sidecar uses `127.0.0.1:5037` (#5820).

use std::ffi::OsString;
use std::net::IpAddr;

/// Read `ADB_SERVER_SOCKET` or `ANDROID_ADB_SERVER_PORT`. Missing, invalid or non-loopback settings
/// return `None`, leaving the sidecar default.
pub fn resolve_adb_server_addr() -> Option<String> {
    resolve_adb_server_addr_from(|key| std::env::var_os(key))
}

pub fn resolve_adb_server_addr_from<F>(get: F) -> Option<String>
where
    F: Fn(&str) -> Option<OsString>,
{
    let resolved = if let Some(raw_socket) = get("ADB_SERVER_SOCKET")
        && let Some(text) = raw_socket.to_str()
        && !text.trim().is_empty()
    {
        // An invalid or remote socket must never fall through to the port override.
        parse_loopback_adb_server_socket(text)
    } else if let Some(raw_port) = get("ANDROID_ADB_SERVER_PORT")
        && let Some(text) = raw_port.to_str()
        && let Some(port) = parse_nonzero_port(text)
    {
        Some(format!("127.0.0.1:{port}"))
    } else {
        None
    };
    resolved.filter(|addr| addr != "127.0.0.1:5037")
}

fn parse_nonzero_port(raw: &str) -> Option<u16> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port = trimmed.parse::<u16>().ok()?;
    (port != 0).then_some(port)
}

/// Accept only loopback `tcp:<host>:<port>` or `tcp::<port>`.
fn parse_loopback_adb_server_socket(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("tcp:")
        .or_else(|| trimmed.strip_prefix("TCP:"))?;
    let (host, port_raw) = rest.rsplit_once(':')?;
    let port = parse_nonzero_port(port_raw)?;
    let host = host.trim();
    if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
        return Some(format!("127.0.0.1:{port}"));
    }
    let bare = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    let ip: IpAddr = bare.parse().ok()?;
    if !ip.is_loopback() {
        return None;
    }
    match ip {
        IpAddr::V4(v4) => Some(format!("{v4}:{port}")),
        IpAddr::V6(v6) => Some(format!("[{v6}]:{port}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        move |key| {
            pairs
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| OsString::from(v))
        }
    }

    #[test]
    fn resolves_android_adb_server_port_and_tcp_socket_to_loopback() {
        assert_eq!(resolve_adb_server_addr_from(lookup(&[])), None);
        assert_eq!(
            resolve_adb_server_addr_from(lookup(&[("ANDROID_ADB_SERVER_PORT", "5039")])),
            Some("127.0.0.1:5039".to_owned())
        );
        assert_eq!(
            resolve_adb_server_addr_from(lookup(&[
                ("ADB_SERVER_SOCKET", "tcp:localhost:5040"),
                ("ANDROID_ADB_SERVER_PORT", "5039"),
            ])),
            Some("127.0.0.1:5040".to_owned())
        );
        assert_eq!(
            resolve_adb_server_addr_from(lookup(&[("ADB_SERVER_SOCKET", "tcp::5041")])),
            Some("127.0.0.1:5041".to_owned())
        );
        assert_eq!(
            resolve_adb_server_addr_from(lookup(&[("ADB_SERVER_SOCKET", "tcp:[::1]:5042")])),
            Some("[::1]:5042".to_owned())
        );
        // Default 127.0.0.1:5037 needs no explicit --adb-addr flag.
        assert_eq!(
            resolve_adb_server_addr_from(lookup(&[("ANDROID_ADB_SERVER_PORT", "5037")])),
            None
        );
        assert_eq!(
            resolve_adb_server_addr_from(lookup(&[("ADB_SERVER_SOCKET", "tcp:127.0.0.1:5037")])),
            None
        );
        // Invalid non-empty ADB_SERVER_SOCKET fails closed and does not fall through to port.
        assert_eq!(
            resolve_adb_server_addr_from(lookup(&[
                ("ADB_SERVER_SOCKET", "tcp:10.0.0.5:5037"),
                ("ANDROID_ADB_SERVER_PORT", "5039"),
            ])),
            None
        );
    }

    #[test]
    fn rejects_non_loopback_and_invalid_adb_server_env_values() {
        for bad in [
            ("ADB_SERVER_SOCKET", "tcp:10.0.0.5:5037"),
            ("ADB_SERVER_SOCKET", "tcp:example.com:5037"),
            ("ADB_SERVER_SOCKET", "local:/tmp/adb.sock"),
            ("ADB_SERVER_SOCKET", "tcp:127.0.0.1:0"),
            ("ANDROID_ADB_SERVER_PORT", "0"),
            ("ANDROID_ADB_SERVER_PORT", "70000"),
            ("ANDROID_ADB_SERVER_PORT", "abc"),
            ("ANDROID_ADB_SERVER_PORT", ""),
        ] {
            assert_eq!(
                resolve_adb_server_addr_from(lookup(&[bad])),
                None,
                "expected None for {bad:?}"
            );
        }
    }
}
