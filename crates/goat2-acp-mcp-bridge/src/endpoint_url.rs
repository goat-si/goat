//! The one reading of an MCP server's address.
//!
//! URL parsers repair what they are given: they drop an empty port, encode a host name in other letters, take a
//! backslash for a slash. A person or a check that reads the same text can then see another host than the one that is
//! called. Such an address is refused, and nothing of it is repeated, since it may hold a password.

use reqwest::Url;

/// Why an address was refused. Holds nothing of the address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlRefusal {
    /// Not `http` or `https`, no host, or no URL at all.
    Shape,
    /// A user name or password.
    Credentials,
    /// A colon without a port.
    EmptyPort,
    /// A host name with letters outside ASCII.
    HostName,
    /// Control characters, whitespace or backslashes.
    Characters,
    /// An unresolved `${...}` secret placeholder.
    UnresolvedPlaceholder,
}

impl UrlRefusal {
    pub fn message(self) -> &'static str {
        match self {
            Self::Shape => "The MCP server address must be an http or https URL with a host.",
            Self::Credentials => {
                "The MCP server address must not hold a user name or password. Use a header instead."
            }
            Self::EmptyPort => "The MCP server address has a colon without a port.",
            Self::HostName => {
                "The host name of the MCP server address must be ASCII. Use its xn-- form."
            }
            Self::Characters => {
                "The MCP server address holds spaces, backslashes or control characters."
            }
            Self::UnresolvedPlaceholder => {
                "The MCP server address holds an unresolved secret placeholder."
            }
        }
    }
}

/// Returns `true` when `value` contains an unresolved `${...}` secret placeholder (raw or
/// percent-encoded `$%7B...%7D` / `%24%7B...%7D`).
pub fn has_unresolved_secret_placeholder(value: &str) -> bool {
    let bytes = value.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        let open_end = if i + 1 < len && bytes[i] == b'$' && bytes[i + 1] == b'{' {
            Some((i + 2, false))
        } else if i + 3 < len
            && bytes[i] == b'$'
            && bytes[i + 1] == b'%'
            && bytes[i + 2] == b'7'
            && bytes[i + 3].eq_ignore_ascii_case(&b'b')
        {
            Some((i + 4, true))
        } else if i + 5 < len
            && bytes[i] == b'%'
            && bytes[i + 1] == b'2'
            && bytes[i + 2] == b'4'
            && bytes[i + 3] == b'%'
            && bytes[i + 4] == b'7'
            && bytes[i + 5].eq_ignore_ascii_case(&b'b')
        {
            Some((i + 6, true))
        } else {
            None
        };
        if let Some((start, encoded)) = open_end {
            let mut j = start;
            let mut saw_ident = false;
            while j < len {
                let b = bytes[j];
                if !encoded && b == b'}' {
                    if saw_ident {
                        return true;
                    }
                    break;
                }
                if encoded
                    && j + 2 < len
                    && b == b'%'
                    && bytes[j + 1] == b'7'
                    && bytes[j + 2].eq_ignore_ascii_case(&b'd')
                {
                    if saw_ident {
                        return true;
                    }
                    break;
                }
                if b == b'{' || b == b'\r' || b == b'\n' {
                    break;
                }
                if !b.is_ascii_whitespace() {
                    saw_ident = true;
                }
                j += 1;
            }
        }
        i += 1;
    }
    false
}

/// Parses raw when every reader sees the same server in it.
pub fn canonical_http_url(raw: &str) -> Result<Url, UrlRefusal> {
    if raw
        .chars()
        .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return Err(UrlRefusal::Characters);
    }
    if has_unresolved_secret_placeholder(raw) {
        return Err(UrlRefusal::UnresolvedPlaceholder);
    }
    let (scheme, rest) = raw.split_once("://").ok_or(UrlRefusal::Shape)?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return Err(UrlRefusal::Shape);
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return Err(UrlRefusal::Credentials);
    }
    if authority.is_empty() {
        return Err(UrlRefusal::Shape);
    }
    if !authority.is_ascii() || authority.contains('%') {
        return Err(UrlRefusal::HostName);
    }
    if authority.ends_with(':') {
        return Err(UrlRefusal::EmptyPort);
    }
    let url = Url::parse(raw).map_err(|_| UrlRefusal::Shape)?;
    if url.host_str().is_none_or(str::is_empty) {
        return Err(UrlRefusal::Shape);
    }
    Ok(url)
}

/// Path of the host's gateway to other MCP servers.
const GATEWAY_PATH: &str = "/mcp/gateway/";

/// Who holds a call against the schema of its tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Checks {
    /// The host's gateway, for every rule: it knows the schemas whole, and this bridge the short ones.
    Gateway,
    /// GOAT's own endpoint. It also takes older names that its schemas do not list, which a check here would refuse.
    Goat,
    /// This bridge, for any other server.
    Bridge,
}

impl Checks {
    pub(crate) fn of(endpoint: &str) -> Self {
        let Ok(url) = reqwest::Url::parse(endpoint) else {
            return Self::Bridge;
        };
        let host = url.host_str().unwrap_or("");
        let address = host.trim_start_matches('[').trim_end_matches(']');
        let local = host == "localhost"
            || address
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback());
        match url.path() {
            path if local && path.starts_with(GATEWAY_PATH) => Self::Gateway,
            "/mcp" if local => Self::Goat,
            _ => Self::Bridge,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_with_one_reading_pass() {
        for raw in [
            "https://mcp.example",
            "HTTPS://mcp.example/mcp?x=a@b:",
            "http://127.0.0.1:8080/mcp",
            "http://[::1]:9/mcp",
            "http://[::1]/mcp",
            "https://xn--bcher-kva.example/b\u{fc}cher",
        ] {
            assert!(canonical_http_url(raw).is_ok(), "{raw}");
        }
    }

    #[test]
    fn addresses_with_two_readings_are_refused_without_repeating_them() {
        for (raw, why) in [
            ("https://user:pw@mcp.example/", UrlRefusal::Credentials),
            ("https://@mcp.example/", UrlRefusal::Credentials),
            ("https://mcp.example:/mcp", UrlRefusal::EmptyPort),
            ("http://[::1]:", UrlRefusal::EmptyPort),
            ("https://b\u{fc}cher.example/", UrlRefusal::HostName),
            ("https://mcp\u{3002}example/", UrlRefusal::HostName),
            ("https://ex%61mple.com/", UrlRefusal::HostName),
            (
                "https://mcp.example\\@evil.example/",
                UrlRefusal::Characters,
            ),
            ("https://mcp.exa\tmple/", UrlRefusal::Characters),
            (" https://mcp.example/", UrlRefusal::Characters),
            ("https:///mcp", UrlRefusal::Shape),
            ("https:mcp.example", UrlRefusal::Shape),
            ("ftp://mcp.example/", UrlRefusal::Shape),
            ("https://mcp.example:99999/", UrlRefusal::Shape),
            ("", UrlRefusal::Shape),
            (
                "https://mcp.example/${API_TOKEN}/mcp",
                UrlRefusal::UnresolvedPlaceholder,
            ),
            (
                "https://mcp.example/%24%7BAPI_TOKEN%7D/mcp",
                UrlRefusal::UnresolvedPlaceholder,
            ),
        ] {
            let refused = canonical_http_url(raw).unwrap_err();
            assert_eq!(refused, why, "{raw}");
            assert!(!refused.message().contains("example"));
        }
    }
}
