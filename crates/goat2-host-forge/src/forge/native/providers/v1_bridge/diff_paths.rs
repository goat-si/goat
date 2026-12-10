//! File paths in unified patches, ported from `diffFileRevisions.ts:4-107,122-127`.

/// `gitPatchPath.ts:44-99`: decode Git's C escapes as bytes before decoding UTF-8.
fn unquote(token: &str) -> String {
    let body = token
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(token);
    let mut bytes = Vec::with_capacity(body.len());
    let input = body.as_bytes();
    let mut i = 0;
    while i < input.len() {
        if input[i] != b'\\' || i + 1 == input.len() {
            bytes.push(input[i]);
            i += 1;
            continue;
        }
        let escaped = input[i + 1];
        let named = match escaped {
            b'"' => Some(b'"'),
            b'\\' => Some(b'\\'),
            b'a' => Some(7),
            b'b' => Some(8),
            b'f' => Some(12),
            b'n' => Some(b'\n'),
            b'r' => Some(b'\r'),
            b't' => Some(b'\t'),
            b'v' => Some(11),
            _ => None,
        };
        if let Some(byte) = named {
            bytes.push(byte);
            i += 2;
        } else if i + 3 < input.len()
            && input[i + 1..=i + 3]
                .iter()
                .all(|b| (b'0'..=b'7').contains(b))
        {
            let value = (u16::from(input[i + 1] - b'0') << 6)
                | (u16::from(input[i + 2] - b'0') << 3)
                | u16::from(input[i + 3] - b'0');
            bytes.push(value as u8);
            i += 4;
        } else {
            bytes.push(escaped);
            i += 2;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// `diffFileRevisions.ts:18-39`: the side named by a `---` or `+++` header.
fn side_path(rest: &str, prefix: &str) -> Option<String> {
    let token = rest.split('\t').next().unwrap_or(rest);
    if token == "/dev/null" {
        return None;
    }
    let path = unquote(token);
    Some(path.strip_prefix(prefix).unwrap_or(&path).to_owned())
}

fn header_side(token: &str, prefix: &str) -> Option<String> {
    unquote(token).strip_prefix(prefix).map(str::to_owned)
}

/// `diffFileRevisions.ts:41-62`: identify both sides, including ambiguous spaces.
fn header_paths(rest: &str) -> (Option<String>, Option<String>) {
    if rest.starts_with('"') {
        let mut escaped = false;
        for (index, ch) in rest.char_indices().skip(1) {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            if ch == '"' {
                let after = index + 1;
                return match rest.get(after..).and_then(|s| s.strip_prefix(' ')) {
                    Some(right) => (header_side(&rest[..after], "a/"), header_side(right, "b/")),
                    None => (None, None),
                };
            }
        }
        return (None, None);
    }
    if rest.ends_with('"') {
        if let Some(index) = rest
            .find('"')
            .filter(|&i| i > 0 && rest.as_bytes()[i - 1] == b' ')
        {
            return (
                header_side(&rest[..index - 1], "a/"),
                header_side(&rest[index..], "b/"),
            );
        }
        return (None, None);
    }
    if !rest.starts_with("a/") {
        return (None, None);
    }
    let splits: Vec<usize> = rest.match_indices(" b/").map(|(i, _)| i).collect();
    let chosen = splits
        .iter()
        .copied()
        .find(|&i| rest[2..i] == rest[i + 3..])
        .or_else(|| (splits.len() == 1).then(|| splits[0]));
    match chosen {
        Some(i) => (Some(rest[2..i].to_owned()), Some(rest[i + 3..].to_owned())),
        None => (None, None),
    }
}

/// `diffFileRevisions.ts:74-107,122-127`: collect paths only before the first hunk.
pub(crate) fn parse_diff_file_paths(patch: &str) -> Vec<(Option<String>, Option<String>)> {
    let mut result = Vec::new();
    let mut entry: Option<(Option<String>, Option<String>, bool)> = None;
    let close = |entry: &mut Option<(Option<String>, Option<String>, bool)>,
                 result: &mut Vec<_>| {
        if let Some((old, new, _)) = entry.take() {
            if old.is_some() || new.is_some() {
                result.push((old, new));
            }
        }
    };
    for line in patch.split('\n') {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            close(&mut entry, &mut result);
            let (old, new) = header_paths(rest);
            entry = Some((old, new, false));
            continue;
        }
        let Some((old, new, in_body)) = entry.as_mut() else {
            continue;
        };
        if *in_body {
            continue;
        }
        if line.starts_with("@@") {
            *in_body = true;
        } else if let Some(rest) = line.strip_prefix("rename from ") {
            *old = Some(unquote(rest));
        } else if let Some(rest) = line.strip_prefix("rename to ") {
            *new = Some(unquote(rest));
        } else if let Some(rest) = line.strip_prefix("--- ") {
            *old = side_path(rest, "a/");
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            *new = side_path(rest, "b/");
        }
    }
    close(&mut entry, &mut result);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_renames_deletions_and_quoted_utf8_without_reading_hunks() {
        let patch = "diff --git a/old b/new\nrename from old\nrename to new\n@@ -1 +1 @@\n--- a/not-a-header\ndiff --git \"a/caf\\303\\251\" \"b/caf\\303\\251\"\n--- \"a/caf\\303\\251\"\n+++ /dev/null\n";
        assert_eq!(
            parse_diff_file_paths(patch),
            vec![
                (Some("old".into()), Some("new".into())),
                (Some("café".into()), None)
            ]
        );
    }

    #[test]
    fn resolves_ambiguous_spaces_only_for_equal_sides() {
        assert_eq!(
            header_paths("a/x b/y b/x b/y"),
            (Some("x b/y".into()), Some("x b/y".into()))
        );
        assert_eq!(header_paths("a/x b/y b/z"), (None, None));
    }
}
