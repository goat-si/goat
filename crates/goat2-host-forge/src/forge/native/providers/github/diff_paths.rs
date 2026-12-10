//! Git patch path parsing, adapted from v1 `diffFileRevisions.ts` and `gitPatchPath.ts`.

fn unquote(path: &str) -> String {
    let body = path
        .strip_prefix('"')
        .and_then(|p| p.strip_suffix('"'))
        .unwrap_or(path);
    let bytes = body.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] != b'\\' || at + 1 == bytes.len() {
            out.push(bytes[at]);
            at += 1;
            continue;
        }
        let ch = bytes[at + 1];
        let escaped = match ch {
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
        if let Some(ch) = escaped {
            out.push(ch);
            at += 2;
        } else if at + 3 < bytes.len()
            && bytes[at + 1..=at + 3]
                .iter()
                .all(|b| (b'0'..=b'7').contains(b))
        {
            let n = (u16::from(bytes[at + 1] - b'0') * 64)
                + (u16::from(bytes[at + 2] - b'0') * 8)
                + u16::from(bytes[at + 3] - b'0');
            out.push(n as u8);
            at += 4;
        } else {
            out.push(ch);
            at += 2;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn side(token: &str, prefix: &str) -> Option<String> {
    let token = token.split('\t').next().unwrap_or("");
    if token == "/dev/null" {
        return None;
    }
    let path = unquote(token);
    Some(path.strip_prefix(prefix).unwrap_or(&path).to_owned())
}

fn header_side(token: &str, prefix: &str) -> Option<String> {
    unquote(token).strip_prefix(prefix).map(str::to_owned)
}

fn header(rest: &str) -> (Option<String>, Option<String>) {
    if let Some(rem) = rest.strip_prefix('"') {
        let mut escaped = false;
        for (i, ch) in rem.char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            if ch == '"' {
                let end = i + 2;
                if rest.as_bytes().get(end) != Some(&b' ') {
                    return (None, None);
                }
                return (
                    header_side(&rest[..end], "a/"),
                    header_side(&rest[end + 1..], "b/"),
                );
            }
        }
        return (None, None);
    }
    if rest.ends_with('"') {
        if let Some(at) = rest.find('"')
            && at > 0
            && rest.as_bytes()[at - 1] == b' '
        {
            return (
                header_side(&rest[..at - 1], "a/"),
                header_side(&rest[at..], "b/"),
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
        .find(|i| rest[2..*i] == rest[*i + 3..])
        .or_else(|| {
            if splits.len() == 1 {
                splits.first().copied()
            } else {
                None
            }
        });
    chosen.map_or((None, None), |i| {
        (Some(rest[2..i].into()), Some(rest[i + 3..].into()))
    })
}

/// Old and new paths named by each patch section; either side can be absent for add/delete.
pub(crate) fn paths(patch: &str) -> Vec<(Option<String>, Option<String>)> {
    let mut out = Vec::new();
    let mut current: Option<(Option<String>, Option<String>)> = None;
    let mut in_hunk = false;
    for line in patch.split('\n') {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if let Some(entry) = current.take()
                && (entry.0.is_some() || entry.1.is_some())
            {
                out.push(entry);
            }
            current = Some(header(rest));
            in_hunk = false;
            continue;
        }
        let Some(entry) = &mut current else { continue };
        if in_hunk {
            continue;
        }
        if line.starts_with("@@") {
            in_hunk = true;
        } else if let Some(path) = line.strip_prefix("rename from ") {
            entry.0 = Some(unquote(path));
        } else if let Some(path) = line.strip_prefix("rename to ") {
            entry.1 = Some(unquote(path));
        } else if let Some(path) = line.strip_prefix("--- ") {
            entry.0 = side(path, "a/");
        } else if let Some(path) = line.strip_prefix("+++ ") {
            entry.1 = side(path, "b/");
        }
    }
    if let Some(entry) = current
        && (entry.0.is_some() || entry.1.is_some())
    {
        out.push(entry);
    }
    out
}

/// Find one uniquely named section and limit hunk lines as the helper does.
pub(crate) fn file_section(patch: &str, wanted: &str) -> Option<String> {
    let mut starts: Vec<usize> = patch
        .match_indices("\ndiff --git ")
        .map(|(i, _)| i + 1)
        .collect();
    if patch.starts_with("diff --git ") {
        starts.insert(0, 0);
    }
    let mut found = None;
    for (index, &start) in starts.iter().enumerate() {
        let end = starts.get(index + 1).copied().unwrap_or(patch.len());
        let section = &patch[start..end];
        let header_end = section.find("\n@@").unwrap_or(section.len());
        if section[..header_end].encode_utf16().count() > 64 * 1024 {
            continue;
        }
        let Some((old, new)) = paths(&section[..header_end]).into_iter().next() else {
            continue;
        };
        if new.as_deref().or(old.as_deref()) != Some(wanted) {
            continue;
        }
        if found.is_some() {
            return None;
        }
        found = Some(section);
    }
    let mut result = String::new();
    let mut in_hunk = false;
    let mut rows = 0usize;
    let mut units = 0usize;
    for line in found?.split_inclusive('\n') {
        if line.starts_with("@@") {
            in_hunk = true;
        }
        let end = match line.strip_suffix('\n') {
            Some(text) => text.strip_suffix('\r').unwrap_or(text),
            None => line,
        };
        let end_units = end.encode_utf16().count();
        let cut =
            in_hunk && matches!(line.chars().next(), Some(' ' | '+' | '-')) && end_units > 1001;
        let rendered = if cut {
            let mut used = 0usize;
            let mut byte = 0usize;
            for (i, ch) in end.char_indices() {
                if used + ch.len_utf16() > 1001 {
                    break;
                }
                used += ch.len_utf16();
                byte = i + ch.len_utf8();
            }
            let omitted = end_units - used;
            let mut digits = omitted.to_string();
            let mut at = digits.len();
            while at > 3 {
                at -= 3;
                digits.insert(at, ',');
            }
            format!(
                "{} …[{} more characters]{}",
                &end[..byte],
                digits,
                &line[end.len()..]
            )
        } else {
            line.to_owned()
        };
        units += rendered.encode_utf16().count();
        rows += 1;
        if units > 2 * 1024 * 1024 || rows > 20_000 {
            return None;
        }
        result.push_str(&rendered);
    }
    Some(result)
}
