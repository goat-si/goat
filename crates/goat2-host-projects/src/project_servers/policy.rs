//! Which commands may start, and what makes two of them the same server.

use std::fmt::Write as _;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;

use sha2::{Digest, Sha256};

use super::{ProjectServerError, Result};

const MAX_COMMAND_BYTES: usize = 8 * 1024;
/// Options that name the address to listen on.
const HOST_OPTIONS: [&str; 10] = [
    "--host",
    "--hostname",
    "--bind",
    "--address",
    "--listen",
    "--ip",
    "--addr",
    "-H",
    "-b",
    "-l",
];

pub(super) fn dedup_key(cwd: &Path, command: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(cwd.as_os_str().as_encoded_bytes());
    hash.update([0]);
    hash.update(command.trim().as_bytes());
    let digest = hash.finalize();
    digest.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

pub(super) fn is_loopback(ip: IpAddr) -> bool {
    ip.to_canonical().is_loopback()
}

/// Refuses a command that asks for more than this machine's loopback address. What it cannot see, such as an address in a
/// configuration file, the looks at the running server find.
pub fn check_command(command: &str) -> Result<()> {
    if command.trim().is_empty() || command.len() > MAX_COMMAND_BYTES || command.contains('\0') {
        return Err(ProjectServerError::new(
            "invalid_params",
            "The command must have 1 to 8192 bytes.",
        ));
    }
    let separators =
        |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | ';' | '&' | '|' | '(' | ')');
    let words: Vec<&str> = command
        .split(separators)
        .filter(|word| !word.is_empty())
        .collect();
    let asks = |(index, word): (usize, &&str)| {
        if names_every_address(word) {
            return true;
        }
        let (option, value) = match word.split_once('=') {
            Some((option, value)) => (option, Some(value)),
            None => (*word, words.get(index + 1).copied()),
        };
        HOST_OPTIONS.contains(&option)
            && match value {
                Some(value) if !value.starts_with('-') && !value.is_empty() => is_external(value),
                // Without a value, --host means every address to common development servers.
                _ => option == "--host",
            }
    };
    match words.iter().enumerate().any(asks) {
        false => Ok(()),
        true => Err(ProjectServerError::new(
            "loopback_only_policy",
            "Project servers listen on 127.0.0.1 only. Remove the option that opens other addresses, and use the HOST and PORT variables GOAT sets.",
        )),
    }
}

/// 0.0.0.0 or [::] somewhere in the word, as in HOST=0.0.0.0 or tcp://0.0.0.0:80.
fn names_every_address(word: &str) -> bool {
    let part_of_number = |c: char| c.is_ascii_digit() || c == '.';
    let v4 = word.match_indices("0.0.0.0").any(|(at, found)| {
        !word[..at].ends_with(part_of_number)
            && !word[at + found.len()..].starts_with(part_of_number)
    });
    v4 || word.contains("[::]") || matches!(word.rsplit('=').next(), Some("::" | "::0"))
}

fn is_external(value: &str) -> bool {
    if matches!(value, "*" | "0" | "true") || value.starts_with("*:") {
        return true;
    }
    let ip = value
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>();
    let ip = ip.or_else(|_| value.parse::<SocketAddr>().map(|address| address.ip()));
    ip.is_ok_and(|ip| !is_loopback(ip))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_that_open_other_addresses_are_refused() {
        for command in [
            "vite --host 0.0.0.0",
            "vite --host=0.0.0.0",
            "vite --host",
            "vite --host --port 3000",
            "npm run dev -- --host",
            "next dev -H 0.0.0.0",
            "next dev -H '0.0.0.0'",
            "python3 -m http.server -b 0.0.0.0 8000",
            "vite --host ::",
            "vite --host '::'",
            "gunicorn -b [::]:8000 app",
            "gunicorn --bind 0.0.0.0:8000 app",
            "HOST=0.0.0.0 npm start",
            "HOST=:: npm start",
            "serve -l tcp://0.0.0.0:3000",
            "rails s -b 192.168.1.20",
            "rails s --bind=192.168.1.20:3000",
            "webpack serve --host *",
            "cd app && vite --host 0.0.0.0; true",
        ] {
            let refused = check_command(command).unwrap_err();
            assert_eq!(refused.code, "loopback_only_policy", "{command}");
        }
        for command in ["", "  ", "a\0b", &"x".repeat(MAX_COMMAND_BYTES + 1)] {
            assert_eq!(check_command(command).unwrap_err().code, "invalid_params");
        }
    }

    #[test]
    fn commands_for_loopback_and_unrelated_words_pass() {
        for command in [
            "npm run dev",
            "vite --host 127.0.0.1 --port $PORT",
            "vite --host localhost",
            "vite --host=::1",
            "next dev -H 127.0.0.1",
            "gunicorn -b 127.0.0.1:8000 app",
            "python3 -m http.server -b 127.0.0.1 $PORT",
            "echo 10.0.0.0.0",
            "echo version 10.0.0.0",
            "node a::b.js",
            "ls -l src",
        ] {
            assert_eq!(check_command(command), Ok(()), "{command}");
        }
    }

    #[test]
    fn the_key_is_folder_and_trimmed_command() {
        let key = dedup_key(Path::new("/a"), "npm run dev");
        assert_eq!(key.len(), 64);
        assert_eq!(key, dedup_key(Path::new("/a"), "  npm run dev\n"));
        assert_ne!(key, dedup_key(Path::new("/b"), "npm run dev"));
        assert_ne!(
            dedup_key(Path::new("/a"), "b"),
            dedup_key(Path::new("/a\0b"), "")
        );
    }

    #[test]
    fn mapped_and_other_loopback_addresses_count_as_loopback() {
        for (ip, loopback) in [
            ("127.0.0.1", true),
            ("127.8.0.1", true),
            ("::1", true),
            ("::ffff:127.0.0.1", true),
            ("0.0.0.0", false),
            ("::", false),
            ("::ffff:0.0.0.0", false),
            ("192.168.1.2", false),
        ] {
            assert_eq!(is_loopback(ip.parse().unwrap()), loopback, "{ip}");
        }
    }
}
