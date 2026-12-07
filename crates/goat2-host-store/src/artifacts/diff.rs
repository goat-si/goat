//! Exact-string patch: one `old_text -> new_text` replacement that must match exactly once.

/// Why a patch could not be applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PatchError {
    /// `old_text` does not occur.
    NotFound,
    /// `old_text` occurs more than once (overlapping matches count).
    Ambiguous,
}

/// Replaces the single occurrence of `old_text` in `base` with `new_text`. Pure: the caller
/// writes nothing unless this returns `Ok`.
pub(super) fn apply_patch(
    base: &str,
    old_text: &str,
    new_text: &str,
) -> Result<String, PatchError> {
    if old_text.is_empty() {
        // An empty needle matches everywhere.
        return Err(PatchError::Ambiguous);
    }
    let mut matches = base.match_indices(old_text);
    let Some((at, _)) = matches.next() else {
        return Err(PatchError::NotFound);
    };
    // match_indices skips overlapping matches; look for any second start after the first one
    // (from the next character boundary, so a multi-byte first character never splits).
    let next = at + base[at..].chars().next().map_or(1, char::len_utf8);
    if base[next..].contains(old_text) {
        return Err(PatchError::Ambiguous);
    }
    let mut out = String::with_capacity(base.len() - old_text.len() + new_text.len());
    out.push_str(&base[..at]);
    out.push_str(new_text);
    out.push_str(&base[at + old_text.len()..]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_exactly_one_match() {
        assert_eq!(apply_patch("a <b> c", "<b>", "B").unwrap(), "a B c");
        assert_eq!(apply_patch("héllo wörld", "wörld", "w").unwrap(), "héllo w");
    }

    #[test]
    fn refuses_missing_and_repeated_text() {
        assert_eq!(apply_patch("abc", "x", "y"), Err(PatchError::NotFound));
        assert_eq!(apply_patch("ab ab", "ab", "y"), Err(PatchError::Ambiguous));
        // Overlapping occurrences are ambiguous too.
        assert_eq!(apply_patch("aaa", "aa", "b"), Err(PatchError::Ambiguous));
    }
}
