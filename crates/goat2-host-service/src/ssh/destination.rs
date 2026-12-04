//! What a person or agent types as an SSH destination: an `~/.ssh/config` alias, `user@host`, `host:port` or
//! `[v6]:port`, with separate user and port fields winning over inline ones.
//!
//! Adapted from GOAT 1 `packages/shared/src/sshDestination.ts:1-81` @ 916b5ccc1b2 (same rules and copy), plus a
//! character floor: everything here reaches `ssh` as one argument, so no space, quote, shell or control character.

/// A parsed destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SshDestination {
    pub user: Option<String>,
    pub hostname: String,
    pub port: Option<u16>,
}

impl SshDestination {
    /// Only a name: ssh resolves it through `~/.ssh/config` (an alias, or a bare host name).
    pub fn is_plain_name(&self) -> bool {
        self.user.is_none() && self.port.is_none()
    }

    /// `user@host` (IPv6 in brackets), the form ssh and scp take as one argument; the port goes in `-p`.
    pub fn ssh_argument(&self) -> String {
        let host = if self.hostname.contains(':') {
            format!("[{}]", self.hostname)
        } else {
            self.hostname.clone()
        };
        match &self.user {
            Some(user) => format!("{user}@{host}"),
            None => host,
        }
    }
}

fn parse_port(raw: &str) -> Result<Option<u16>, ()> {
    if raw.is_empty() {
        return Ok(None);
    }
    if raw.len() > 5 || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(());
    }
    match raw.parse::<u32>() {
        Ok(p @ 1..=65_535) => Ok(Some(p as u16)),
        _ => Err(()),
    }
}

const PORT_RANGE: &str = "SSH port must be between 1 and 65535.";

fn host_char_ok(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':' | b'%')
}

fn user_char_ok(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'$')
}

/// Parses a destination; the error is the sentence to show the person.
pub fn parse_ssh_destination(
    host: &str,
    user: Option<&str>,
    port: Option<u16>,
) -> Result<SshDestination, String> {
    let mut hostname = host.trim().to_owned();
    if hostname.is_empty() {
        return Err("Enter an SSH host or alias.".into());
    }
    let mut inline_user = None;
    if let Some(at) = hostname.rfind('@') {
        if at == 0 {
            return Err("Put the user name before @, as in jun@devbox.".into());
        }
        inline_user = Some(hostname[..at].trim().to_owned());
        hostname = hostname[at + 1..].trim().to_owned();
    }
    let mut inline_port = None;
    if let Some(rest) = hostname.strip_prefix('[') {
        let Some((inner, after)) = rest.split_once(']') else {
            return Err("Close an IPv6 address with ], as in [fe80::1]:22.".into());
        };
        let inner = inner.trim().to_owned();
        if !after.is_empty() {
            let Some(raw) = after.strip_prefix(':') else {
                return Err("Close an IPv6 address with ], as in [fe80::1]:22.".into());
            };
            inline_port = Some(
                parse_port(raw)
                    .ok()
                    .flatten()
                    .ok_or_else(|| PORT_RANGE.to_owned())?,
            );
        }
        hostname = inner;
    } else {
        let parts: Vec<&str> = hostname.split(':').collect();
        if parts.len() == 2 {
            inline_port = Some(
                parse_port(parts[1])
                    .ok()
                    .flatten()
                    .ok_or_else(|| PORT_RANGE.to_owned())?,
            );
            hostname = parts[0].trim().to_owned();
        }
    }
    if hostname.is_empty() {
        return Err("Enter an SSH host or alias.".into());
    }
    if hostname.starts_with('-') || hostname.chars().any(char::is_whitespace) {
        return Err("SSH host names cannot start with - or contain spaces.".into());
    }
    if hostname.len() > 253 || !hostname.bytes().all(host_char_ok) {
        return Err(
            "SSH host names use letters, digits, dots, dashes and underscores only.".into(),
        );
    }
    let field_user = user.map(str::trim).filter(|u| !u.is_empty());
    let effective_user = field_user.map(str::to_owned).or(inline_user);
    if let Some(u) = &effective_user
        && (u.is_empty() || u.starts_with('-') || u.len() > 64 || !u.bytes().all(user_char_ok))
    {
        return Err("SSH user names cannot be empty, start with - or contain spaces or @.".into());
    }
    if port == Some(0) {
        return Err(PORT_RANGE.into());
    }
    Ok(SshDestination {
        user: effective_user,
        hostname,
        port: port.or(inline_port),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(
        host: &str,
        user: Option<&str>,
        port: Option<u16>,
    ) -> (Option<String>, String, Option<u16>) {
        let d = parse_ssh_destination(host, user, port).unwrap();
        (d.user, d.hostname, d.port)
    }

    #[test]
    fn parses_aliases_users_ports_and_ipv6_like_goat_1() {
        assert_eq!(ok("devbox", None, None), (None, "devbox".into(), None));
        assert_eq!(
            ok(" jun@devbox ", None, None),
            (Some("jun".into()), "devbox".into(), None)
        );
        assert_eq!(
            ok("jun@devbox:2222", None, None),
            (Some("jun".into()), "devbox".into(), Some(2222))
        );
        assert_eq!(
            ok("[fe80::1]:2200", None, None),
            (None, "fe80::1".into(), Some(2200))
        );
        assert_eq!(ok("fe80::1", None, None), (None, "fe80::1".into(), None));
        assert_eq!(
            ok("root@[::1]", None, None),
            (Some("root".into()), "::1".into(), None)
        );
        // Separate fields win.
        assert_eq!(
            ok("jun@devbox:2222", Some("ops"), Some(22)),
            (Some("ops".into()), "devbox".into(), Some(22))
        );
        assert!(
            parse_ssh_destination("devbox", None, None)
                .unwrap()
                .is_plain_name()
        );
        assert_eq!(
            parse_ssh_destination("ops@[::1]:22", None, None)
                .unwrap()
                .ssh_argument(),
            "ops@[::1]"
        );
    }

    #[test]
    fn refuses_what_goat_1_refuses_and_anything_ssh_would_read_as_an_option() {
        for (host, user, port, message) in [
            ("", None, None, "Enter an SSH host or alias."),
            (
                "@devbox",
                None,
                None,
                "Put the user name before @, as in jun@devbox.",
            ),
            (
                "devbox:0",
                None,
                None,
                "SSH port must be between 1 and 65535.",
            ),
            (
                "devbox:70000",
                None,
                None,
                "SSH port must be between 1 and 65535.",
            ),
            (
                "devbox:x",
                None,
                None,
                "SSH port must be between 1 and 65535.",
            ),
            (
                "-oProxyCommand=x",
                None,
                None,
                "SSH host names cannot start with - or contain spaces.",
            ),
            (
                "dev box",
                None,
                None,
                "SSH host names cannot start with - or contain spaces.",
            ),
            (
                "dev;box",
                None,
                None,
                "SSH host names use letters, digits, dots, dashes and underscores only.",
            ),
            (
                "devbox",
                Some("-l"),
                None,
                "SSH user names cannot be empty, start with - or contain spaces or @.",
            ),
            (
                "j un@devbox",
                None,
                None,
                "SSH user names cannot be empty, start with - or contain spaces or @.",
            ),
            (
                "devbox",
                None,
                Some(0),
                "SSH port must be between 1 and 65535.",
            ),
        ] {
            assert_eq!(
                parse_ssh_destination(host, user, port).unwrap_err(),
                message,
                "{host:?}"
            );
        }
    }
}
