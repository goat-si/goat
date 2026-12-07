//! Normalize a pull request head into a safe local branch-name fragment.

use unicode_normalization::UnicodeNormalization;

// v1 packages/shared/src/git.ts:27-43 and packages/shared/src/path.ts:118-155.
pub(super) fn sanitize_branch_fragment(head: &str) -> String {
    let folded: String = head
        .chars()
        .map(|c| match c {
            'Ŀ' | 'ŀ' | 'Ł' | 'ł' => "l".to_owned(),
            'ŉ' => "n".to_owned(),
            'Đ' | 'đ' | 'Ð' | 'ð' => "d".to_owned(),
            'ß' | 'ẞ' => "ss".to_owned(),
            'Ø' | 'ø' => "o".to_owned(),
            'Æ' | 'æ' => "ae".to_owned(),
            'Œ' | 'œ' => "oe".to_owned(),
            'Þ' | 'þ' => "th".to_owned(),
            'Ħ' | 'ħ' => "h".to_owned(),
            'ı' => "i".to_owned(),
            'ĸ' => "q".to_owned(),
            'Ŋ' | 'ŋ' => "n".to_owned(),
            'Ŧ' | 'ŧ' => "t".to_owned(),
            _ => c.to_string(),
        })
        .collect();
    let mut result = String::new();
    for ch in folded
        .nfkd()
        .filter(|c| !('\u{0300}'..='\u{036f}').contains(c))
        .flat_map(char::to_lowercase)
    {
        if matches!(ch, '\'' | '"' | '`') {
            continue;
        }
        let c = if ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '/' | '_' | '-') {
            ch
        } else {
            '-'
        };
        if (c == '-' || c == '/') && result.ends_with(c) {
            continue;
        }
        result.push(c);
    }
    let trimmed = result.trim_matches(['.', '/', '_', '-']);
    let capped = &trimmed[..trimmed.len().min(64)];
    let suffix = capped.trim_end_matches(['.', '/', '_', '-']);
    if suffix.is_empty() {
        "update".into()
    } else {
        suffix.to_owned()
    }
}
