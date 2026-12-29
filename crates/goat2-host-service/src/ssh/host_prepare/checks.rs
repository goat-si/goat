//! Input checks, quoting and redaction for host preparation.

use super::*;

/// Validates an SSH host alias or target (`alias`, `user@host`, IPv4, `[ipv6]`).
///
/// Rejects empty values, values exceeding 255 bytes, leading `-`, any whitespace, control
/// characters, and all shell metacharacters.
pub fn validate_ssh_host_alias(raw: &str) -> Result<String, String> {
    if raw.as_bytes().iter().any(u8::is_ascii_control) {
        return Err("SSH host contains disallowed control characters".into());
    }

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("SSH host must not be empty".into());
    }
    if trimmed.len() > MAX_HOST_ALIAS_BYTES {
        return Err(format!(
            "SSH host exceeds maximum length of {MAX_HOST_ALIAS_BYTES} bytes"
        ));
    }
    if trimmed.starts_with('-') {
        return Err("SSH host must not start with '-'".into());
    }
    if !trimmed.bytes().all(is_allowed_host_byte) {
        return Err("SSH host contains disallowed characters".into());
    }

    let host_part = match trimmed.split_once('@') {
        Some((user, rest)) => {
            if rest.contains('@') {
                return Err("SSH host must contain at most one '@'".into());
            }
            if user.is_empty() {
                return Err("SSH user before '@' must not be empty".into());
            }
            if user.starts_with('-') {
                return Err("SSH user must not start with '-'".into());
            }
            if !user
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            {
                return Err("SSH user contains disallowed characters".into());
            }
            rest
        }
        None => trimmed,
    };

    if host_part.is_empty() {
        return Err("SSH host part must not be empty".into());
    }
    if host_part.starts_with('-') {
        return Err("SSH host part must not start with '-'".into());
    }
    if matches!(host_part, "." | "..") {
        return Err("SSH host part must not be '.' or '..'".into());
    }

    if host_part.contains('[') || host_part.contains(']') {
        let Some(inner) = host_part
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
        else {
            return Err("bracketed SSH host must be a valid '[ipv6]' literal".into());
        };
        if inner.is_empty()
            || !inner.contains(':')
            || !inner
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || matches!(b, b':' | b'.'))
        {
            return Err("bracketed SSH host must contain a valid IPv6 address".into());
        }
    }

    Ok(trimmed.to_owned())
}

pub(super) fn is_allowed_host_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'@' | b'[' | b']' | b'-')
}

/// Safely single-quotes an arbitrary string for POSIX `/bin/sh`.
pub fn shell_quote(arg: &str) -> String {
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('\'');
    for ch in arg.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// Quotes a remote path for POSIX `/bin/sh`, expanding a leading `~` or `~/` to `"$HOME"`.
pub(super) fn shell_quote_remote_path(path: &str) -> String {
    if path == "~" {
        "\"$HOME\"".to_owned()
    } else if let Some(rest) = path.strip_prefix("~/") {
        format!("\"$HOME\"/{}", shell_quote(rest))
    } else {
        shell_quote(path)
    }
}

/// Lines the local OpenSSH client writes to stderr by itself, around any remote command: a configured key file that
/// is missing (user-provided identities only), the post-quantum key exchange warning (OpenSSH 10.1+ against an
/// older server, every connection), a host key added to known_hosts, and no terminal for a command. Matched at the
/// start of a line, as OpenSSH prints them, so a remote line that only mentions one is kept.
const SSH_CLIENT_NOTICES: [&str; 6] = [
    "no such identity: ",
    "** WARNING: connection is not using a post-quantum key exchange algorithm.",
    "** This session may be vulnerable to \"store now, decrypt later\" attacks.",
    "** The server may need to be upgraded. See https://openssh.com/pq.html",
    "Warning: Permanently added ",
    "Pseudo-terminal will not be allocated because stdin is not a terminal.",
];

/// Whether a stderr line is one of [SSH_CLIENT_NOTICES]: never the reason a command failed.
pub(crate) fn is_ssh_client_notice(line: &str) -> bool {
    let line = line.trim();
    SSH_CLIENT_NOTICES
        .iter()
        .any(|notice| line.starts_with(notice))
        // ssh -i <file> that does not exist (a configured IdentityFile says "no such identity" instead).
        || (line.starts_with("Warning: Identity file ")
            && line.ends_with(" not accessible: No such file or directory."))
}

/// ssh's stderr without [SSH_CLIENT_NOTICES] lines, for the text an error keeps (classification still reads it
/// whole).
pub(crate) fn without_ssh_client_notices(stderr: &str) -> String {
    stderr
        .lines()
        .filter(|line| !is_ssh_client_notice(line))
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_base64_body_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'+' || b == b'/'
}

/// Redacts long base64 runs (`[A-Za-z0-9+/]{80,}={0,2}`), such as PowerShell `-EncodedCommand`
/// payloads carrying a join code in reversible UTF-16LE (Windows slice review, P1).
fn redact_long_base64(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    let mut i = 0;
    while i < bytes.len() {
        if !is_base64_body_byte(bytes[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && is_base64_body_byte(bytes[i]) {
            i += 1;
        }
        if i - start >= 80 {
            let mut end = i;
            let mut pad = 0;
            while pad < 2 && end < bytes.len() && bytes[end] == b'=' {
                end += 1;
                pad += 1;
            }
            out.push_str(&text[cursor..start]);
            out.push_str(REDACTED_MARKER);
            cursor = end;
            i = end;
        }
    }
    if cursor == 0 {
        return text.to_owned();
    }
    out.push_str(&text[cursor..]);
    out
}

fn match_pem_marker(text: &str, from: usize, prefix: &str) -> Option<usize> {
    const SUFFIX: &str = "PRIVATE KEY-----";
    let rest = text.get(from..)?;
    let after_prefix = rest.strip_prefix(prefix)?;
    let bytes = after_prefix.as_bytes();
    let mut i = 0;
    let mut last_end = None;
    while i < bytes.len() {
        if after_prefix[i..].starts_with(SUFFIX) {
            last_end = Some(from + prefix.len() + i + SUFFIX.len());
        }
        let b = bytes[i];
        if !(b.is_ascii_uppercase() || b.is_ascii_digit() || b == b' ') {
            break;
        }
        i += 1;
    }
    last_end
}

/// Redacts PEM private key blocks (`-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----` through the matching
/// `-----END [A-Z0-9 ]*PRIVATE KEY-----`, or to EOF if truncated).
fn redact_pem_private_keys(text: &str) -> String {
    const BEGIN: &str = "-----BEGIN ";
    const END: &str = "-----END ";
    if !text.contains(BEGIN) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    let mut search = 0;
    while let Some(rel) = text[search..].find(BEGIN) {
        let begin_start = search + rel;
        let Some(begin_end) = match_pem_marker(text, begin_start, BEGIN) else {
            search = begin_start + BEGIN.len();
            continue;
        };
        let mut end_search = begin_end;
        let mut block_end = text.len();
        while let Some(end_rel) = text[end_search..].find(END) {
            let end_start = end_search + end_rel;
            if let Some(matched_end) = match_pem_marker(text, end_start, END) {
                block_end = matched_end;
                break;
            }
            end_search = end_start + END.len();
        }
        out.push_str(&text[cursor..begin_start]);
        out.push_str(REDACTED_MARKER);
        cursor = block_end;
        search = block_end;
    }
    if cursor == 0 {
        return text.to_owned();
    }
    out.push_str(&text[cursor..]);
    out
}

/// Redacts case-insensitive `--join=<val>` and `--join <val>` CLI arguments (single-quoted,
/// double-quoted, or unquoted non-whitespace values), preserving the `--join` flag and separator.
fn redact_join_args(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    let mut i = 0;
    while i + 6 < bytes.len() {
        if !(bytes[i] == b'-'
            && bytes[i + 1] == b'-'
            && bytes[i + 2..i + 6].eq_ignore_ascii_case(b"join"))
        {
            i += 1;
            continue;
        }
        let sep_start = i + 6;
        let val_start = if bytes[sep_start] == b'=' {
            sep_start + 1
        } else if bytes[sep_start] == b' ' || bytes[sep_start] == b'\t' {
            let mut j = sep_start + 1;
            while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
                j += 1;
            }
            j
        } else {
            i += 2;
            continue;
        };
        if val_start >= bytes.len() {
            break;
        }
        let val_end = if bytes[val_start] == b'\'' || bytes[val_start] == b'"' {
            let quote = bytes[val_start] as char;
            text[val_start + 1..]
                .find(quote)
                .map(|rel| val_start + 1 + rel + 1)
        } else {
            None
        }
        .or_else(|| {
            let rest = &text[val_start..];
            let end_rel = rest
                .char_indices()
                .find(|(_, ch)| ch.is_whitespace())
                .map_or(rest.len(), |(idx, _)| idx);
            (end_rel > 0).then_some(val_start + end_rel)
        });
        let Some(val_end) = val_end else {
            i = val_start;
            continue;
        };
        out.push_str(&text[cursor..val_start]);
        out.push_str(REDACTED_MARKER);
        cursor = val_end;
        i = val_end;
    }
    if cursor == 0 {
        return text.to_owned();
    }
    out.push_str(&text[cursor..]);
    out
}

/// Redacts `join_code`, `--join` CLI arguments, PEM private key blocks, and standard
/// credential/token patterns before storing diagnostic text in results or logs.
pub fn redact_sensitive(text: &str, join_code: Option<&str>) -> String {
    let mut out = if let Some(code) = join_code.filter(|s| !s.is_empty()) {
        let quoted = shell_quote(code);
        let ps_quoted = windows::ps_quote(code);
        let plain = redact_exact_needles(
            text,
            &[code, quoted.as_str(), ps_quoted.as_str()],
            REDACTED_MARKER,
        );
        redact_long_base64(&plain)
    } else {
        text.to_owned()
    };

    out = redact_pem_private_keys(&out);
    out = redact_join_args(&out);
    redact_text(&out)
}

/// The text of a command's output an error may keep (GOAT 1 #3262, P0-01.5: an error that kept a
/// remote command's raw stdout could carry a valid token). Secrets are removed from the whole
/// output first, then a long output loses its middle, so the start and the end (where commands
/// say what failed) stay and the result is at most [MAX_COMMAND_OUTPUT_DETAIL_BYTES].
pub(crate) fn command_output_detail(output: &str, join_code: Option<&str>) -> String {
    command_output_text(output, join_code, MAX_COMMAND_OUTPUT_DETAIL_BYTES)
}

/// [command_output_detail] with its own bound, for short values read from a command's output
/// (a version, a path) that a result keeps.
pub(crate) fn command_output_text(output: &str, join_code: Option<&str>, max: usize) -> String {
    let redacted = redact_sensitive(output.trim(), join_code);
    cut_middle(redacted.trim(), max)
}

/// `text` when it fits in `max` bytes, else its start and end around a marker, `max` bytes in all.
pub(super) fn cut_middle(text: &str, max: usize) -> String {
    const CUT: &str = "\n[... output cut ...]\n";
    if text.len() <= max {
        return text.to_owned();
    }
    if max < CUT.len() * 2 {
        let mut end = max;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        return text[..end].to_owned();
    }
    let keep = max - CUT.len();
    let mut head = keep / 2;
    while !text.is_char_boundary(head) {
        head -= 1;
    }
    let mut tail = text.len() - (keep - keep / 2);
    while !text.is_char_boundary(tail) {
        tail += 1;
    }
    format!("{}{CUT}{}", &text[..head], &text[tail..])
}

pub(super) async fn validate_request(
    request: &SshHostPrepareRequest,
) -> Result<ValidatedRequest, (SshHostPrepareStage, String)> {
    let host =
        validate_ssh_host_alias(&request.host).map_err(|e| (SshHostPrepareStage::Validate, e))?;

    let join_code = match request.join_code.as_deref() {
        Some(code) => {
            validate_join_code(code).map_err(|e| (SshHostPrepareStage::Validate, e))?;
            Some(code.to_owned())
        }
        None => None,
    };

    let data_dir = validate_data_dir(request.data_dir.as_deref().unwrap_or(DEFAULT_DATA_DIR))
        .map_err(|e| (SshHostPrepareStage::Validate, e))?;

    let port = request.port;
    if port == Some(0) {
        return Err((
            SshHostPrepareStage::Validate,
            "invalid port: must be between 1 and 65535".into(),
        ));
    }

    let version = match request.version.as_deref() {
        Some(v) => Some(validate_version(v).map_err(|e| (SshHostPrepareStage::Validate, e))?),
        None => None,
    };

    let sha256 = match request.sha256.as_deref() {
        Some(h) => Some(validate_sha256_hex(h).map_err(|e| (SshHostPrepareStage::Validate, e))?),
        None => None,
    };

    let mut version_feed = None;
    let base_url = match request.base_url.as_deref() {
        Some(raw) => {
            let normalized = crate::update::resolve_installer_base_url(raw)
                .map_err(|e| (SshHostPrepareStage::Validate, e))?;
            let source = crate::update::validate_release_base_url(raw)
                .map_err(|e| (SshHostPrepareStage::Validate, e))?;
            if crate::update::release_source::is_host_feed(&source)
                && !normalized.ends_with(".json")
                && matches!(version.as_deref(), None | Some("latest"))
            {
                version_feed = Some(source);
            }
            Some(normalized)
        }
        None => None,
    };

    if request.archive.is_some() && request.binary.is_some() {
        return Err((
            SshHostPrepareStage::Validate,
            "archive and binary are mutually exclusive".into(),
        ));
    }

    let artifact_spec = request
        .archive
        .as_ref()
        .map(|p| (ArtifactKind::Archive, p.clone()))
        .or_else(|| {
            request
                .binary
                .as_ref()
                .map(|p| (ArtifactKind::Binary, p.clone()))
        });

    let artifact = if let Some((kind, path)) = artifact_spec {
        let meta = fs::symlink_metadata(&path).map_err(|e| {
            (
                SshHostPrepareStage::Validate,
                format!("local artifact '{}' is not accessible: {e}", path.display()),
            )
        })?;
        if meta.file_type().is_symlink() {
            return Err((
                SshHostPrepareStage::Validate,
                "local artifact path must not be a symlink".into(),
            ));
        }
        if !meta.file_type().is_file() {
            return Err((
                SshHostPrepareStage::Validate,
                "local artifact path must be a regular file".into(),
            ));
        }

        let path_for_hash = path.clone();
        let local_sha = tokio::task::spawn_blocking(move || compute_file_sha256(&path_for_hash))
            .await
            .map_err(|e| {
                (
                    SshHostPrepareStage::Validate,
                    format!("failed to compute local artifact SHA-256: {e}"),
                )
            })?
            .map_err(|e| (SshHostPrepareStage::Validate, e))?;

        if let Some(expected) = sha256.as_deref()
            && local_sha != expected
        {
            return Err((
                SshHostPrepareStage::Verify,
                format!("local artifact SHA-256 mismatch: expected {expected}, got {local_sha}"),
            ));
        }

        Some(LocalArtifact {
            kind,
            path,
            sha256: local_sha,
        })
    } else {
        None
    };

    Ok(ValidatedRequest {
        host,
        artifact,
        sha256,
        base_url,
        version,
        version_feed,
        data_dir,
        join_code,
        port,
        force_upgrade: request.force_upgrade,
    })
}

pub(super) fn validate_data_dir(raw: &str) -> Result<String, String> {
    if raw.is_empty() || raw.trim().is_empty() {
        return Err("data_dir must not be empty".into());
    }
    if raw.len() > MAX_DATA_DIR_BYTES {
        return Err(format!(
            "data_dir exceeds maximum length of {MAX_DATA_DIR_BYTES} bytes"
        ));
    }
    if raw.as_bytes().iter().any(u8::is_ascii_control) {
        return Err("data_dir contains disallowed control characters".into());
    }
    if raw.split(['/', '\\']).any(|segment| segment == "..") {
        return Err("data_dir must not contain '..' path traversal components".into());
    }
    Ok(raw.to_owned())
}

pub(super) fn validate_version(raw: &str) -> Result<String, String> {
    if raw.is_empty()
        || raw.len() > MAX_VERSION_BYTES
        || matches!(raw, "." | "..")
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-'))
    {
        return Err("invalid version: must contain only ASCII [A-Za-z0-9._+-]".into());
    }
    Ok(raw.to_owned())
}

pub(super) fn validate_sha256_hex(raw: &str) -> Result<String, String> {
    if raw.len() != 64 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid sha256: must be exactly 64 ASCII hex characters".into());
    }
    Ok(raw.to_ascii_lowercase())
}

pub(super) fn validate_join_code(raw: &str) -> Result<(), String> {
    // Never include `raw` in any error message.
    if raw.is_empty() {
        return Err("invalid join_code: must not be empty".into());
    }
    if raw.len() > MAX_JOIN_CODE_BYTES {
        return Err(format!(
            "invalid join_code: exceeds maximum length of {MAX_JOIN_CODE_BYTES} bytes"
        ));
    }
    if raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("invalid join_code: must not contain whitespace or control characters".into());
    }
    Ok(())
}

pub(super) fn compute_file_sha256(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path)
        .map_err(|e| format!("failed to open '{}' for hashing: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("failed to read '{}' for hashing: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub(super) fn format_scp_target(host: &str, remote_path: &str) -> String {
    let formatted_host = match host.split_once('@') {
        Some((user, host_part))
            if host_part.contains(':')
                && !(host_part.starts_with('[') && host_part.ends_with(']')) =>
        {
            format!("{user}@[{host_part}]")
        }
        None if host.contains(':') && !(host.starts_with('[') && host.ends_with(']')) => {
            format!("[{host}]")
        }
        _ => host.to_owned(),
    };
    format!("{formatted_host}:{remote_path}")
}

pub(super) fn is_ssh_auth_failure(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("permission denied (publickey")
        || lower.contains("permission denied (")
        || lower.contains("authentication failed")
        || lower.contains("batchmode")
        || lower.contains("no more authentication methods")
        || lower.contains("host key verification failed")
}

pub(super) fn is_ssh_unreachable(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("could not resolve hostname")
        || lower.contains("connection refused")
        || lower.contains("connection timed out")
        || lower.contains("operation timed out")
        || lower.contains("no route to host")
        || lower.contains("network is unreachable")
        || lower.contains("connection reset by peer")
        || lower.contains("connection closed by")
        || lower.contains("kex_exchange_identification")
}

#[cfg(test)]
mod redaction_scanner_tests {
    use super::{redact_join_args, redact_long_base64, redact_pem_private_keys};

    #[test]
    fn redact_long_base64_matches_length_and_padding_boundaries() {
        let len79 = "A".repeat(79);
        assert_eq!(redact_long_base64(&len79), len79);

        let len80 = format!("cmd {}== tail", "A".repeat(80));
        assert_eq!(redact_long_base64(&len80), "cmd [REDACTED] tail");

        // At most two '=' padding chars are consumed; a third '=' remains outside the match.
        let pad3 = format!("{}===", "B".repeat(80));
        assert_eq!(redact_long_base64(&pad3), "[REDACTED]=");

        let utf8 = format!("한글 {}+/", "C".repeat(78));
        assert_eq!(redact_long_base64(&utf8), "한글 [REDACTED]");
    }

    #[test]
    fn redact_pem_private_keys_handles_complete_truncated_and_non_key_blocks() {
        let complete = "before\n-----BEGIN OPENSSH PRIVATE KEY-----\nsecret\n-----END OPENSSH PRIVATE KEY-----\nafter";
        assert_eq!(
            redact_pem_private_keys(complete),
            "before\n[REDACTED]\nafter"
        );

        let truncated = "before\n-----BEGIN PRIVATE KEY-----\nsecret_without_end";
        assert_eq!(redact_pem_private_keys(truncated), "before\n[REDACTED]");

        let cert = "-----BEGIN CERTIFICATE-----\npublic\n-----END CERTIFICATE-----";
        assert_eq!(redact_pem_private_keys(cert), cert);
    }

    #[test]
    fn redact_join_args_matches_case_quotes_and_unclosed_quote_fallback() {
        assert_eq!(
            redact_join_args("cmd --join=secret123 --JOIN   'two words' --Join \"a b\""),
            "cmd --join=[REDACTED] --JOIN   [REDACTED] --Join [REDACTED]"
        );
        // Unclosed quote falls back to non-whitespace redaction rather than leaking the secret.
        assert_eq!(
            redact_join_args("cmd --join 'unclosed_secret next"),
            "cmd --join [REDACTED] next"
        );
        // Empty quotes are redacted; newline right after separator is left untouched.
        assert_eq!(redact_join_args("--join ''"), "--join [REDACTED]");
        assert_eq!(redact_join_args("--join \nnext"), "--join \nnext");
    }
}
