//! `parseDiffFilePaths` from source-control-core's `diffFileRevisions.ts`.
fn unquote(token: &str) -> String {
    let token = token
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(token);
    let b = token.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' {
            out.push(b[i]);
            i += 1;
            continue;
        }
        if i + 1 == b.len() {
            out.push(b'\\');
            break;
        }
        let c = b[i + 1];
        let named = match c {
            b'a' => Some(7),
            b'b' => Some(8),
            b'f' => Some(12),
            b'n' => Some(10),
            b'r' => Some(13),
            b't' => Some(9),
            b'v' => Some(11),
            b'"' => Some(b'"'),
            b'\\' => Some(b'\\'),
            _ => None,
        };
        if let Some(c) = named {
            out.push(c);
            i += 2;
        } else if i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
            let n = (u16::from(b[i + 1] - b'0') * 64
                + u16::from(b[i + 2] - b'0') * 8
                + u16::from(b[i + 3] - b'0')) as u8;
            out.push(n);
            i += 4;
        } else {
            out.push(c);
            i += 2;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}
fn side(s: &str, prefix: &str) -> Option<String> {
    let token = s.split('\t').next().unwrap_or(s);
    if token == "/dev/null" {
        return None;
    }
    let path = unquote(token);
    Some(path.strip_prefix(prefix).unwrap_or(&path).to_owned())
}
fn header_side(s: &str, prefix: &str) -> Option<String> {
    unquote(s).strip_prefix(prefix).map(str::to_owned)
}
fn header(s: &str) -> (Option<String>, Option<String>) {
    if s.starts_with('"') {
        let mut escaped = false;
        for (i, c) in s.char_indices().skip(1) {
            if escaped {
                escaped = false;
                continue;
            }
            if c == '\\' {
                escaped = true;
                continue;
            }
            if c == '"' {
                return if s.as_bytes().get(i + 1) == Some(&b' ') {
                    (header_side(&s[..=i], "a/"), header_side(&s[i + 2..], "b/"))
                } else {
                    (None, None)
                };
            }
        }
        return (None, None);
    }
    if s.ends_with('"') {
        if let Some(i) = s
            .find('"')
            .filter(|i| *i > 0 && s.as_bytes()[i - 1] == b' ')
        {
            return (header_side(&s[..i - 1], "a/"), header_side(&s[i..], "b/"));
        }
        return (None, None);
    }
    if !s.starts_with("a/") {
        return (None, None);
    }
    let splits: Vec<_> = s.match_indices(" b/").map(|(i, _)| i).collect();
    let chosen = splits
        .iter()
        .copied()
        .find(|i| s[2..*i] == s[*i + 3..])
        .or_else(|| (splits.len() == 1).then(|| splits[0]));
    chosen
        .map(|i| (Some(s[2..i].to_owned()), Some(s[i + 3..].to_owned())))
        .unwrap_or((None, None))
}
pub(super) fn parse(patch: &str) -> Vec<(String, String)> {
    let mut result = Vec::new();
    let mut entry: Option<(Option<String>, Option<String>, bool)> = None;
    let close = |entry: &mut Option<(Option<String>, Option<String>, bool)>,
                 result: &mut Vec<(String, String)>| {
        if let Some((old, new, _)) = entry.take()
            && let Some(old) = old.or_else(|| new.clone())
        {
            let new = new.unwrap_or_else(|| old.clone());
            result.push((old, new));
        }
    };
    for line in patch.split('\n') {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            close(&mut entry, &mut result);
            let (old, new) = header(rest);
            entry = Some((old, new, false));
            continue;
        }
        let Some((old, new, body)) = entry.as_mut() else {
            continue;
        };
        if *body {
            continue;
        }
        if line.starts_with("@@") {
            *body = true
        } else if let Some(s) = line.strip_prefix("rename from ") {
            *old = Some(unquote(s));
        } else if let Some(s) = line.strip_prefix("rename to ") {
            *new = Some(unquote(s));
        } else if let Some(s) = line.strip_prefix("--- ") {
            *old = side(s, "a/");
        } else if let Some(s) = line.strip_prefix("+++ ") {
            *new = side(s, "b/");
        }
    }
    close(&mut entry, &mut result);
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_quoted_renames_and_ignores_hunk_headers() {
        let patch = "diff --git \"a/a\\tb\" \"b/new\\nname\"\nrename from \"a\\tb\"\nrename to \"new\\nname\"\n--- \"a/a\\tb\"\n+++ \"b/new\\nname\"\n@@ -1 +1 @@\n--- a/fake\n+++ b/fake\n";
        assert_eq!(parse(patch), vec![("a\tb".into(), "new\nname".into())]);
        assert_eq!(
            parse("diff --git a/new b/new\n--- /dev/null\n+++ b/new\n"),
            vec![("new".into(), "new".into())]
        );
    }
}
