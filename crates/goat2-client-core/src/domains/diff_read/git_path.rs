//! Git C-style quoted path decoding and unified diff header path tokenization.

use super::DiffReadError;

/// Parse `diff --git <old> <new>` supporting all combinations of quoted and unquoted sides.
pub(crate) fn parse_git_diff_header(
    line: &str,
) -> Result<(Option<String>, Option<String>), DiffReadError> {
    let rest = line
        .strip_prefix("diff --git ")
        .ok_or_else(|| DiffReadError::MalformedDiff {
            reason: "missing `diff --git ` prefix".into(),
        })?;
    let (raw_old, raw_new) = split_two_git_paths(rest)?;
    Ok((
        strip_diff_prefix(&raw_old, "a/"),
        strip_diff_prefix(&raw_new, "b/"),
    ))
}

/// Parse a `--- ` or `+++ ` path line, returning `Ok(None)` for `/dev/null`.
pub(crate) fn parse_minus_plus_path(
    rest: &str,
    preferred_prefix: &str,
) -> Result<Option<String>, DiffReadError> {
    if rest == "/dev/null" || rest.starts_with("/dev/null\t") {
        return Ok(None);
    }
    let decoded = if rest.starts_with('"') {
        let (path, rem) = decode_git_quoted(rest)?;
        // Optional tab-separated timestamp may follow the closing quote.
        if !rem.is_empty() && !rem.starts_with('\t') {
            return Err(DiffReadError::MalformedDiff {
                reason: format!("unexpected trailing bytes after quoted path: `{rem}`"),
            });
        }
        path
    } else {
        rest.split('\t').next().unwrap_or(rest).to_owned()
    };
    if decoded == "/dev/null" {
        return Ok(None);
    }
    Ok(strip_diff_prefix(&decoded, preferred_prefix))
}

/// Decode a `rename from ` or `rename to ` path without stripping meaningful whitespace.
pub(crate) fn decode_rename_path(rest: &str) -> Result<String, DiffReadError> {
    if rest.starts_with('"') {
        let (decoded, rem) = decode_git_quoted(rest)?;
        if !rem.is_empty() {
            return Err(DiffReadError::MalformedDiff {
                reason: format!("unexpected trailing bytes in rename path: `{rem}`"),
            });
        }
        Ok(decoded)
    } else {
        Ok(rest.to_owned())
    }
}

fn split_two_git_paths(rest: &str) -> Result<(String, String), DiffReadError> {
    if rest.starts_with('"') {
        let (first, rem) = decode_git_quoted(rest)?;
        let after_space = rem
            .strip_prefix(' ')
            .ok_or_else(|| DiffReadError::MalformedDiff {
                reason: "expected space separator between diff header paths".into(),
            })?;
        let second = if after_space.starts_with('"') {
            let (s, tail) = decode_git_quoted(after_space)?;
            if !tail.is_empty() {
                return Err(DiffReadError::MalformedDiff {
                    reason: format!("unexpected trailing bytes in diff header: `{tail}`"),
                });
            }
            s
        } else {
            after_space.to_owned()
        };
        return Ok((first, second));
    }

    // Unquoted first side + quoted second side (e.g. `a/plain.txt "b/caf\303\251.txt"`).
    if rest.ends_with('"')
        && let Some(idx) = find_quoted_second_start(rest)
    {
        let first = rest[..idx].to_owned();
        let (second, tail) = decode_git_quoted(&rest[idx + 1..])?;
        if !tail.is_empty() {
            return Err(DiffReadError::MalformedDiff {
                reason: format!("unexpected trailing bytes in diff header: `{tail}`"),
            });
        }
        return Ok((first, second));
    }

    // Both sides unquoted (`a/... b/...`).
    let idx = rest
        .find(" b/")
        .ok_or_else(|| DiffReadError::MalformedDiff {
            reason: format!("unable to split diff header paths: `{rest}`"),
        })?;
    Ok((rest[..idx].to_owned(), rest[idx + 1..].to_owned()))
}

fn find_quoted_second_start(rest: &str) -> Option<usize> {
    // Prefer ` "b/` boundary; fall back to ` "` for custom/no-prefix diffs.
    if let Some(idx) = rest.rfind(" \"b/") {
        return Some(idx);
    }
    rest.rfind(" \"")
}

/// Decode a Git C-style double-quoted path token as raw bytes (supporting `\OOO` UTF-8 octals).
pub(crate) fn decode_git_quoted(input: &str) -> Result<(String, &str), DiffReadError> {
    let bytes = input.as_bytes();
    if bytes.first() != Some(&b'"') {
        return Err(DiffReadError::MalformedDiff {
            reason: "quoted git path must start with `\"`".into(),
        });
    }

    let mut out: Vec<u8> = Vec::new();
    let mut i = 1usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            let decoded = String::from_utf8(out).map_err(|_| DiffReadError::MalformedDiff {
                reason: "quoted git path did not decode to valid UTF-8".into(),
            })?;
            return Ok((decoded, &input[i + 1..]));
        }
        if b != b'\\' {
            out.push(b);
            i += 1;
            continue;
        }

        i += 1;
        if i >= bytes.len() {
            return Err(DiffReadError::MalformedDiff {
                reason: "unterminated escape in quoted git path".into(),
            });
        }
        let esc = bytes[i];
        match esc {
            b'a' => {
                out.push(0x07);
                i += 1;
            }
            b'b' => {
                out.push(0x08);
                i += 1;
            }
            b'f' => {
                out.push(0x0c);
                i += 1;
            }
            b'n' => {
                out.push(b'\n');
                i += 1;
            }
            b'r' => {
                out.push(b'\r');
                i += 1;
            }
            b't' => {
                out.push(b'\t');
                i += 1;
            }
            b'v' => {
                out.push(0x0b);
                i += 1;
            }
            b'\\' => {
                out.push(b'\\');
                i += 1;
            }
            b'"' => {
                out.push(b'"');
                i += 1;
            }
            b'0'..=b'7' => {
                if i + 2 >= bytes.len() {
                    return Err(DiffReadError::MalformedDiff {
                        reason: "truncated octal escape in quoted git path".into(),
                    });
                }
                let d0 = octal_digit(bytes[i])?;
                let d1 = octal_digit(bytes[i + 1])?;
                let d2 = octal_digit(bytes[i + 2])?;
                let val = (d0 as u16) * 64 + (d1 as u16) * 8 + (d2 as u16);
                if val > 255 {
                    return Err(DiffReadError::MalformedDiff {
                        reason: "octal escape out of byte range in quoted git path".into(),
                    });
                }
                out.push(val as u8);
                i += 3;
            }
            _ => {
                return Err(DiffReadError::MalformedDiff {
                    reason: format!("unsupported escape `\\{}` in quoted git path", esc as char),
                });
            }
        }
    }

    Err(DiffReadError::MalformedDiff {
        reason: "unterminated quoted git path".into(),
    })
}

fn octal_digit(b: u8) -> Result<u8, DiffReadError> {
    if (b'0'..=b'7').contains(&b) {
        Ok(b - b'0')
    } else {
        Err(DiffReadError::MalformedDiff {
            reason: "invalid octal digit in quoted git path".into(),
        })
    }
}

fn strip_diff_prefix(path: &str, preferred_prefix: &str) -> Option<String> {
    if path.is_empty() || path == "/dev/null" {
        return None;
    }
    let stripped = path
        .strip_prefix(preferred_prefix)
        .or_else(|| path.strip_prefix("a/"))
        .or_else(|| path.strip_prefix("b/"))
        .unwrap_or(path);
    (!stripped.is_empty()).then(|| stripped.to_owned())
}
