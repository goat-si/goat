//! Secret and PII detection guard for memory writes.
//!
//! Uses `goat2-secret-redaction` plus explicit credential and PII pattern rules.
//! Never echoes matched secret or PII values in errors.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;

struct SecretPattern {
    id: &'static str,
    regex: Regex,
}

#[allow(
    clippy::expect_used,
    reason = "literal patterns; secrets::tests forces them to compile"
)]
static EXTRA_PATTERNS: LazyLock<Vec<SecretPattern>> = LazyLock::new(|| {
    vec![
        SecretPattern {
            id: "pem_private_key",
            regex: Regex::new(r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----")
                .expect("pem_private_key regex compiles"),
        },
        SecretPattern {
            id: "api_key_sk",
            regex: Regex::new(r"\bsk-(?:proj-|ant-|live-|test-)?[A-Za-z0-9_-]{20,}\b")
                .expect("api_key_sk regex compiles"),
        },
        SecretPattern {
            id: "github_token",
            regex: Regex::new(r"\b(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})\b")
                .expect("github_token regex compiles"),
        },
        SecretPattern {
            id: "aws_access_key",
            regex: Regex::new(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b")
                .expect("aws_access_key regex compiles"),
        },
        SecretPattern {
            id: "slack_token",
            regex: Regex::new(r"\bxox[baprs]-[0-9A-Za-z-]{10,}\b")
                .expect("slack_token regex compiles"),
        },
    ]
});

/// Korean Resident Registration Number (`YYMMDD-[1-8]XXXXXX`, MM `01..=12`, DD `01..=31`).
#[allow(
    clippy::expect_used,
    reason = "literal patterns; secrets::tests forces them to compile"
)]
static KOREAN_RRN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[0-9]{2}(?:0[1-9]|1[0-2])(?:0[1-9]|[12][0-9]|3[01])-[1-8][0-9]{6}")
        .expect("pii_korean_rrn regex compiles")
});

/// Korean Personal Customs Clearance Code (`P` + 12 digits).
#[allow(
    clippy::expect_used,
    reason = "literal patterns; secrets::tests forces them to compile"
)]
static KOREAN_PCCC_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"P[0-9]{12}").expect("pii_korean_pccc regex compiles"));

/// Korean passport number (`[MSRGD]` + 8 digits, or `[MSRGD]` + 3 digits + uppercase letter + 4 digits).
#[allow(
    clippy::expect_used,
    reason = "literal patterns; secrets::tests forces them to compile"
)]
static KOREAN_PASSPORT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[MSRGD](?:[0-9]{8}|[0-9]{3}[A-Z][0-9]{4})")
        .expect("pii_korean_passport regex compiles")
});

/// Labeled passport number (`passport [no.|number|#|id] [:|=|#] <7-9 alnum>`).
#[allow(
    clippy::expect_used,
    reason = "literal patterns; secrets::tests forces them to compile"
)]
static LABELED_PASSPORT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)passport(?:\s*(?:no\.?|number|#|id))?\s*[:=#]\s*([A-Z0-9]{7,9})")
        .expect("pii_labeled_passport regex compiles")
});

/// Maximal digit/space/hyphen runs of length >= 13 for payment card candidate extraction.
#[allow(
    clippy::expect_used,
    reason = "literal patterns; secrets::tests forces them to compile"
)]
static PAYMENT_CARD_RUN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[0-9][0-9 -]{11,}[0-9]").expect("pii_payment_card run regex compiles")
});

/// Scans `content` for secrets and sensitive PII. Returns `Ok(())` if clean, or
/// `Err(sorted_rule_ids)` if any secret or PII pattern matched. Matched values are never returned.
pub fn scan_for_secrets(content: &str) -> Result<(), Vec<String>> {
    let mut matched = BTreeSet::new();

    if goat2_secret_redaction::redact_text(content) != content {
        matched.insert("secret_redaction".to_owned());
    }

    for pat in EXTRA_PATTERNS.iter() {
        if pat.regex.is_match(content) {
            matched.insert(pat.id.to_owned());
        }
    }

    if contains_korean_rrn(content) {
        matched.insert("pii_korean_rrn".to_owned());
    }

    if contains_korean_pccc(content) {
        matched.insert("pii_korean_pccc".to_owned());
    }

    if contains_passport(content) {
        matched.insert("pii_passport".to_owned());
    }

    if contains_payment_card(content) {
        matched.insert("pii_payment_card".to_owned());
    }

    if matched.is_empty() {
        Ok(())
    } else {
        Err(matched.into_iter().collect())
    }
}

fn is_ascii_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn has_ascii_word_boundaries(bytes: &[u8], start: usize, end: usize) -> bool {
    let prev_ok = start == 0 || !is_ascii_word_byte(bytes[start - 1]);
    let next_ok = end == bytes.len() || !is_ascii_word_byte(bytes[end]);
    prev_ok && next_ok
}

fn is_rrn_boundary_blocked(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

fn contains_korean_rrn(content: &str) -> bool {
    let bytes = content.as_bytes();
    for m in KOREAN_RRN_RE.find_iter(content) {
        let prev_ok = m.start() == 0 || !is_rrn_boundary_blocked(bytes[m.start() - 1]);
        let next_ok = m.end() == bytes.len() || !is_rrn_boundary_blocked(bytes[m.end()]);
        if prev_ok && next_ok {
            return true;
        }
    }
    false
}

fn contains_korean_pccc(content: &str) -> bool {
    let bytes = content.as_bytes();
    for m in KOREAN_PCCC_RE.find_iter(content) {
        if has_ascii_word_boundaries(bytes, m.start(), m.end()) {
            return true;
        }
    }
    false
}

/// Returns `true` if a `[MSRGD]\d{8}` candidate is actually a date-coded identifier
/// like `S20261202` (`19xx`/`20xx` + valid `MM` + valid `DD`).
fn is_date_coded_id(token: &str) -> bool {
    let bytes = token.as_bytes();
    if bytes.len() != 9 || !bytes[1..].iter().all(u8::is_ascii_digit) {
        return false;
    }
    let year: u32 = token[1..5].parse().unwrap_or(0);
    let month: u32 = token[5..7].parse().unwrap_or(0);
    let day: u32 = token[7..9].parse().unwrap_or(0);
    (1900..=2099).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day)
}

fn contains_passport(content: &str) -> bool {
    let bytes = content.as_bytes();
    for m in KOREAN_PASSPORT_RE.find_iter(content) {
        if has_ascii_word_boundaries(bytes, m.start(), m.end()) && !is_date_coded_id(m.as_str()) {
            return true;
        }
    }
    for cap in LABELED_PASSPORT_RE.captures_iter(content) {
        let Some(whole) = cap.get(0) else {
            continue;
        };
        let Some(value) = cap.get(1) else {
            continue;
        };
        if has_ascii_word_boundaries(bytes, whole.start(), whole.end())
            && value.as_str().bytes().any(|b| b.is_ascii_digit())
        {
            return true;
        }
    }
    false
}

fn contains_payment_card(content: &str) -> bool {
    let bytes = content.as_bytes();
    for m in PAYMENT_CARD_RUN_RE.find_iter(content) {
        if scan_payment_card_run(bytes, m.start(), m.end()) {
            return true;
        }
    }
    false
}

fn scan_payment_card_run(bytes: &[u8], run_start: usize, run_end: usize) -> bool {
    let mut groups: Vec<(usize, usize)> = Vec::new();
    let mut seps: Vec<u8> = Vec::new();

    let mut pos = run_start;
    while pos < run_end {
        if !bytes[pos].is_ascii_digit() {
            pos += 1;
            continue;
        }
        let g_start = pos;
        while pos < run_end && bytes[pos].is_ascii_digit() {
            pos += 1;
        }
        let g_end = pos;

        if let Some(&(_, prev_end)) = groups.last() {
            if g_start == prev_end + 1 && matches!(bytes[prev_end], b' ' | b'-') {
                seps.push(bytes[prev_end]);
                groups.push((g_start, g_end));
            } else {
                if check_payment_card_subrun(bytes, &groups, &seps) {
                    return true;
                }
                groups.clear();
                seps.clear();
                groups.push((g_start, g_end));
            }
        } else {
            groups.push((g_start, g_end));
        }
    }

    check_payment_card_subrun(bytes, &groups, &seps)
}

fn check_payment_card_subrun(bytes: &[u8], groups: &[(usize, usize)], seps: &[u8]) -> bool {
    const MAX_CARD_GROUPS: usize = 5;

    for i in 0..groups.len() {
        let left_ok = if i == 0 {
            let start = groups[0].0;
            start == 0 || !bytes[start - 1].is_ascii_alphanumeric()
        } else {
            seps[i - 1] == b' '
        };
        if !left_ok {
            continue;
        }

        let mut digits = [0u8; 19];
        let mut len = 0usize;
        let max_j = (i + MAX_CARD_GROUPS).min(groups.len());

        for j in i..max_j {
            if j > i + 1 && seps[j - 1] != seps[i] {
                break;
            }
            let (g_start, g_end) = groups[j];
            let g_len = g_end - g_start;
            if len + g_len > 19 {
                break;
            }
            digits[len..len + g_len].copy_from_slice(&bytes[g_start..g_end]);
            len += g_len;

            if len < 13 {
                continue;
            }

            let right_ok = if j + 1 == groups.len() {
                g_end == bytes.len() || !bytes[g_end].is_ascii_alphanumeric()
            } else {
                seps[j] == b' '
            };
            if right_ok && has_payment_card_iin(&digits[..len]) && passes_luhn(&digits[..len]) {
                return true;
            }
        }
    }
    false
}

fn has_payment_card_iin(digits: &[u8]) -> bool {
    if digits.len() < 13 || digits.len() > 19 {
        return false;
    }
    let d1 = digits[0] - b'0';
    let d2 = u16::from(d1) * 10 + u16::from(digits[1] - b'0');
    let d3 = d2 * 10 + u16::from(digits[2] - b'0');
    let d4 = d3 * 10 + u16::from(digits[3] - b'0');

    // Visa: 4
    d1 == 4
        // Mastercard: 51..=55 or 2221..=2720
        || (51..=55).contains(&d2)
        || (2221..=2720).contains(&d4)
        // Amex: 34 or 37
        || d2 == 34
        || d2 == 37
        // Discover: 6011, 65, or 644..=649
        || d4 == 6011
        || d2 == 65
        || (644..=649).contains(&d3)
        // JCB: 3528..=3589
        || (3528..=3589).contains(&d4)
        // Diners Club: 300..=305, 36, or 38
        || (300..=305).contains(&d3)
        || d2 == 36
        || d2 == 38
        // UnionPay: 62
        || d2 == 62
}

fn passes_luhn(digits: &[u8]) -> bool {
    if digits.is_empty() {
        return false;
    }
    let mut sum: u32 = 0;
    for (idx, &b) in digits.iter().rev().enumerate() {
        let mut d = u32::from(b - b'0');
        if idx % 2 == 1 {
            d *= 2;
            if d > 9 {
                d -= 9;
            }
        }
        sum += d;
    }
    sum.is_multiple_of(10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_patterns_compile() {
        assert_eq!(EXTRA_PATTERNS.len(), 5);
        LazyLock::force(&KOREAN_RRN_RE);
        LazyLock::force(&KOREAN_PCCC_RE);
        LazyLock::force(&KOREAN_PASSPORT_RE);
        LazyLock::force(&LABELED_PASSPORT_RE);
        LazyLock::force(&PAYMENT_CARD_RUN_RE);
    }

    /// Dynamically builds a synthetic Luhn-valid digit string with the given prefix and total length.
    fn synthetic_luhn_digits(prefix: &str, total_len: usize) -> String {
        assert!(total_len > prefix.len());
        let mut digits: Vec<u8> = prefix.bytes().collect();
        while digits.len() + 1 < total_len {
            let next = b'0' + ((digits.len() * 3 + 1) % 10) as u8;
            digits.push(next);
        }
        digits.push(b'0');
        for check in b'0'..=b'9' {
            *digits.last_mut().expect("non-empty") = check;
            if passes_luhn(&digits) {
                return String::from_utf8(digits).expect("ascii digits");
            }
        }
        unreachable!("every prefix has a valid Luhn check digit");
    }

    fn invalidate_luhn(valid: &str) -> String {
        let mut bytes = valid.as_bytes().to_vec();
        let last = bytes.last_mut().expect("non-empty");
        *last = b'0' + ((*last - b'0' + 1) % 10);
        String::from_utf8(bytes).expect("ascii digits")
    }

    fn group_by_4(digits: &str, sep: &str) -> String {
        digits
            .as_bytes()
            .chunks(4)
            .map(|c| std::str::from_utf8(c).expect("ascii"))
            .collect::<Vec<_>>()
            .join(sep)
    }

    #[test]
    fn detects_korean_rrn_without_date_or_uuid_false_positives() {
        let rrn1 = ["90", "01", "01", "-", "1", "234567"].concat();
        let rrn2 = ["02", "12", "31", "-", "4", "765432"].concat();

        let err1 = scan_for_secrets(&format!("주민번호 {rrn1}입니다")).unwrap_err();
        assert!(err1.contains(&"pii_korean_rrn".to_owned()));
        assert!(!err1.iter().any(|r| r.contains(&rrn1)));

        let err2 = scan_for_secrets(&format!("- {rrn2}")).unwrap_err();
        assert!(err2.contains(&"pii_korean_rrn".to_owned()));

        // False-positive checks: ISO dates, UUIDs, invalid month/day/gender, and longer sequences.
        for clean in [
            "Updated on 2026-12-01 at 09:00 UTC.".to_owned(),
            "UUID 550e8400-e29b-41d4-a716-446655440000 and 2026-01-01.".to_owned(),
            ["90", "13", "01", "-", "1", "234567"].concat(),
            ["90", "00", "01", "-", "1", "234567"].concat(),
            ["90", "01", "32", "-", "1", "234567"].concat(),
            ["90", "01", "01", "-", "0", "234567"].concat(),
            ["90", "01", "01", "-", "9", "234567"].concat(),
            ["19", "90", "01", "01", "-", "1", "234567"].concat(),
            ["90", "01", "01", "-", "1", "234567", "8"].concat(),
            ["2026-", "90", "01", "01", "-", "1", "234567"].concat(),
            ["90", "01", "01", "-", "1", "234567", "-99"].concat(),
        ] {
            assert_eq!(
                scan_for_secrets(&clean),
                Ok(()),
                "unexpected match on clean input: {clean}"
            );
        }
    }

    #[test]
    fn detects_korean_pccc_with_strict_token_boundaries() {
        let pccc = ["P", "1234", "5678", "9012"].concat();
        let err = scan_for_secrets(&format!("개인통관고유부호 {pccc}입니다")).unwrap_err();
        assert!(err.contains(&"pii_korean_pccc".to_owned()));
        assert!(!err.iter().any(|r| r.contains(&pccc)));

        for clean in [
            ["P", "12345678901"].concat(),
            ["P", "1234567890123"].concat(),
            ["p", "123456789012"].concat(),
            ["XP", "123456789012"].concat(),
            ["P", "123456789012", "X"].concat(),
            ["id_", "P", "123456789012"].concat(),
        ] {
            assert_eq!(
                scan_for_secrets(&clean),
                Ok(()),
                "unexpected match on clean input: {clean}"
            );
        }
    }

    #[test]
    fn detects_korean_and_labeled_passport_numbers() {
        let kr_classic = ["M", "1234", "5678"].concat();
        let kr_nextgen = ["M", "123", "A", "4567"].concat();
        let labeled_1 = ["Passport: ", "AB", "1234567"].concat();
        let labeled_2 = ["passport no.: ", "9876", "54321"].concat();
        let labeled_3 = ["Passport Number = ", "X98", "76543"].concat();
        let labeled_4 = ["passport#", "C123", "4567"].concat();

        for sample in [
            format!("여권 {kr_classic}입니다"),
            format!("신여권 {kr_nextgen}"),
            labeled_1,
            labeled_2,
            labeled_3,
            labeled_4,
        ] {
            let err = scan_for_secrets(&sample).unwrap_err();
            assert!(
                err.contains(&"pii_passport".to_owned()),
                "expected pii_passport for sample, got {err:?}"
            );
            assert!(!err.iter().any(|r| r.contains(&kr_classic)));
            assert!(!err.iter().any(|r| r.contains(&kr_nextgen)));
        }

        for clean in [
            "Bring your passport to the airport.".to_owned(),
            "passport: required for international travel".to_owned(),
            "passport: expired last month".to_owned(),
            ["XM", "1234", "5678"].concat(),
            ["M", "1234", "5678", "9"].concat(),
            ["M", "123", "A", "4567", "8"].concat(),
            ["Passport: ", "AB1234567890"].concat(),
        ] {
            assert_eq!(
                scan_for_secrets(&clean),
                Ok(()),
                "unexpected match on clean input: {clean}"
            );
        }
    }

    #[test]
    fn detects_luhn_valid_payment_cards_across_issuers_and_avoids_false_positives() {
        let visa = synthetic_luhn_digits("4", 16);
        let mc_52 = synthetic_luhn_digits("52", 16);
        let mc_2221 = synthetic_luhn_digits("2221", 16);
        let amex = synthetic_luhn_digits("37", 15);
        let discover_6011 = synthetic_luhn_digits("6011", 16);
        let discover_644 = synthetic_luhn_digits("644", 16);
        let discover_65 = synthetic_luhn_digits("65", 16);
        let jcb = synthetic_luhn_digits("3528", 16);
        let diners_300 = synthetic_luhn_digits("300", 14);
        let diners_36 = synthetic_luhn_digits("36", 14);
        let unionpay = synthetic_luhn_digits("62", 19);

        let amex_spaced = format!("{} {} {}", &amex[..4], &amex[4..10], &amex[10..]);
        let visa_after_date = format!("2026-12-02 {}", group_by_4(&visa, "-"));
        let visa_with_exp = format!("{} 1228", group_by_4(&visa, " "));

        for sample in [
            visa.clone(),
            group_by_4(&visa, "-"),
            group_by_4(&visa, " "),
            visa_after_date,
            visa_with_exp,
            mc_52,
            mc_2221,
            amex_spaced,
            discover_6011,
            discover_644,
            discover_65,
            jcb,
            diners_300,
            diners_36,
            unionpay,
        ] {
            let err = scan_for_secrets(&sample).unwrap_err();
            assert!(
                err.contains(&"pii_payment_card".to_owned()),
                "expected pii_payment_card, got {err:?}"
            );
            assert!(!err.iter().any(|r| r.contains(&visa)));
        }

        // Non-Luhn numbers, unsupported IINs, timestamps, hex hashes, and >19-digit numbers must pass.
        let bad_luhn_visa = invalidate_luhn(&visa);
        let non_issuer_luhn = synthetic_luhn_digits("1234", 16);
        let out_of_range_mc = synthetic_luhn_digits("2220", 16);
        let out_of_range_jcb = synthetic_luhn_digits("3527", 16);
        let twenty_digits = format!("{visa}0000");
        let hex_embedded = format!("sha256:a{visa}f");

        assert!(!contains_payment_card(&out_of_range_mc));
        assert!(!contains_payment_card(&hex_embedded));

        for clean in [
            bad_luhn_visa,
            group_by_4(&invalidate_luhn(&visa), "-"),
            non_issuer_luhn,
            out_of_range_jcb,
            twenty_digits,
            "Timestamp 1733126400123 and commit 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08".to_owned(),
            "Project GOAT 2 uses Rust 1.95 on 2026-12-02.".to_owned(),
        ] {
            assert_eq!(
                scan_for_secrets(&clean),
                Ok(()),
                "unexpected match on clean input: {clean}"
            );
        }
    }
}
