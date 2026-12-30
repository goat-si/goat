//! Git patch path parsing, adapted from v1 `diffFileRevisions.ts` and `gitPatchPath.ts`.

/// Old and new paths named by each patch section; either side can be absent for add/delete.
pub(crate) fn paths(patch: &str) -> Vec<(Option<String>, Option<String>)> {
    crate::forge::native::providers::shared::patch_paths::parse_diff_file_paths(patch)
        .into_iter()
        .map(|entry| (entry.old_path, entry.new_path))
        .collect()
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
