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

/// The branch a pull request is checked out on: one that already carries its marker, else a new name.
pub(super) async fn checkout_branch(
    git: &super::Git,
    cwd: &std::path::Path,
    info: &super::CheckoutInfo,
) -> Result<String, super::ForgeHostError> {
    let number = info.number.get();
    let head = &info.head_branch;
    if info.is_cross_repository {
        let suffix = sanitize_branch_fragment(head);
        let flat = format!("goat-pr-{number}-{}", suffix.replace('/', "-"));
        let refs = git
            .stdout(
                "prCheckout.branches",
                cwd,
                &["for-each-ref", "--format=%(refname:lstrip=2)", "refs/heads"],
            )
            .await
            .map_err(|e| super::ForgeHostError::Failed(e.to_string()))?;
        // The current name, the one earlier builds used, then the numbered fallbacks.
        let rank = |name: &str| -> Option<u64> {
            if name == format!("goat2/pr-{number}/{suffix}") {
                return Some(0);
            }
            if name == format!("t3code/pr-{number}/{suffix}") {
                return Some(1);
            }
            match name.strip_prefix(flat.as_str())? {
                "" => Some(2),
                rest => rest
                    .strip_prefix('-')?
                    .parse::<u32>()
                    .ok()
                    .map(|n| u64::from(n) + 2),
            }
        };
        let mut known: Vec<(u64, &str)> = refs
            .lines()
            .filter_map(|name| rank(name).map(|r| (r, name)))
            .collect();
        known.sort_unstable();
        for (_, name) in known {
            if super::branch_matches_pr(git, cwd, name, info).await? {
                return Ok(name.to_owned());
            }
        }
    }
    super::choose_branch(git, cwd, number, head, info.is_cross_repository).await
}
