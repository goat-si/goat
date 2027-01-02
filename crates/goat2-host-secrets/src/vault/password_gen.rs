//! Declarative zero-knowledge server-side password generation.
//!
//! Generates secrets inside the host using the OS CSPRNG (`ring::rand::SystemRandom`) according to
//! declarative rules (`password_rules`, `min_length`, `max_length`, `length`, `include`, `symbols`)
//! so generated plaintext is sealed directly into the Vault without ever entering agent transcripts.

use std::collections::BTreeSet;

use goat2_contracts::SecretPlaintext;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

const DEFAULT_PASSWORD_LENGTH: usize = 24;
const MIN_PASSWORD_LENGTH: usize = 4;
const MAX_PASSWORD_LENGTH: usize = 128;
const MAX_GENERATION_ATTEMPTS: usize = 1024;
const MAX_RULES_BYTES: usize = 2048;

const LOWER_CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
const UPPER_CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const DIGIT_CHARS: &[u8] = b"0123456789";
const DEFAULT_SYMBOL_CHARS: &[u8] = b"!@#$%^&*()-_=+[]{}.,:?";
const ASCII_PRINTABLE_CHARS: &[u8] =
    b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~";

/// Declarative password generation specification accepted on agent vault create/update calls.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PasswordGenerationSpec {
    /// Standard `passwordrules` string (e.g. `minlength: 16; maxlength: 32; required: upper; required: lower; required: digit; max-consecutive: 2;`).
    #[serde(
        default,
        alias = "password_rules",
        skip_serializing_if = "Option::is_none"
    )]
    pub password_rules: Option<String>,
    #[serde(default, alias = "min_length", skip_serializing_if = "Option::is_none")]
    pub min_length: Option<usize>,
    #[serde(default, alias = "max_length", skip_serializing_if = "Option::is_none")]
    pub max_length: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<usize>,
    /// Character classes to include (`lower`, `upper`, `digit`, `symbol`, `special`, `ascii-printable`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include: Option<Vec<String>>,
    /// Explicit symbol set to use when symbols are included or required.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbols: Option<String>,
}

/// Fixed-message errors from declarative password generation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PasswordGenError {
    #[error("Invalid password generation rules.")]
    InvalidRules,
    #[error("Requested password length bounds are invalid or conflicting.")]
    InvalidLength,
    #[error("Requested character classes or symbols are invalid or empty.")]
    InvalidCharset,
    #[error("Password generation constraints cannot be satisfied.")]
    Unsatisfiable,
    #[error("System random number generator failed.")]
    RngFailed,
}

impl PasswordGenError {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidRules => "invalid_password_rules",
            Self::InvalidLength => "invalid_password_length",
            Self::InvalidCharset => "invalid_password_charset",
            Self::Unsatisfiable => "unsatisfiable_password_rules",
            Self::RngFailed => "rng_failed",
        }
    }
}

#[derive(Default)]
struct ResolvedPolicy {
    length: usize,
    max_consecutive: Option<usize>,
    allowed: Vec<u8>,
    required_classes: Vec<Vec<u8>>,
}

/// Validates `spec` without generating a secret.
pub fn validate_generation_spec(spec: &PasswordGenerationSpec) -> Result<(), PasswordGenError> {
    resolve_policy(spec).map(|_| ())
}

/// Generates a new cryptographically random secret satisfying `spec`.
pub fn generate_password(
    spec: &PasswordGenerationSpec,
) -> Result<SecretPlaintext, PasswordGenError> {
    let policy = resolve_policy(spec)?;
    let rng = SystemRandom::new();

    for _ in 0..MAX_GENERATION_ATTEMPTS {
        let mut buf = Zeroizing::new(Vec::with_capacity(policy.length));
        for class in &policy.required_classes {
            buf.push(pick_byte(&rng, class)?);
        }
        while buf.len() < policy.length {
            buf.push(pick_byte(&rng, &policy.allowed)?);
        }
        fisher_yates_shuffle(&rng, &mut buf)?;
        if let Some(limit) = policy.max_consecutive
            && exceeds_max_consecutive(&buf, limit)
        {
            continue;
        }
        let text = String::from_utf8(std::mem::take(&mut *buf))
            .map_err(|_| PasswordGenError::InvalidCharset)?;
        return Ok(SecretPlaintext::new(text));
    }
    Err(PasswordGenError::Unsatisfiable)
}

fn resolve_policy(spec: &PasswordGenerationSpec) -> Result<ResolvedPolicy, PasswordGenError> {
    let symbol_bytes = parse_symbols(spec.symbols.as_deref())?;

    let mut min_len: Option<usize> = None;
    let mut max_len: Option<usize> = None;
    let mut max_consecutive: Option<usize> = None;
    let mut rule_allowed: Option<BTreeSet<u8>> = None;
    let mut required_sets: Vec<BTreeSet<u8>> = Vec::new();

    if let Some(raw_rules) = spec.password_rules.as_deref() {
        parse_password_rules(
            raw_rules,
            &symbol_bytes,
            &mut min_len,
            &mut max_len,
            &mut max_consecutive,
            &mut rule_allowed,
            &mut required_sets,
        )?;
    }

    if let Some(explicit_min) = spec.min_length {
        if !(MIN_PASSWORD_LENGTH..=MAX_PASSWORD_LENGTH).contains(&explicit_min) {
            return Err(PasswordGenError::InvalidLength);
        }
        min_len = Some(min_len.map_or(explicit_min, |cur| cur.max(explicit_min)));
    }
    if let Some(explicit_max) = spec.max_length {
        if !(MIN_PASSWORD_LENGTH..=MAX_PASSWORD_LENGTH).contains(&explicit_max) {
            return Err(PasswordGenError::InvalidLength);
        }
        max_len = Some(max_len.map_or(explicit_max, |cur| cur.min(explicit_max)));
    }

    let effective_min = min_len.unwrap_or(MIN_PASSWORD_LENGTH);
    let effective_max = max_len.unwrap_or(MAX_PASSWORD_LENGTH);
    if effective_min > effective_max {
        return Err(PasswordGenError::InvalidLength);
    }

    let length = match spec.length {
        Some(len) => {
            if len < effective_min || len > effective_max {
                return Err(PasswordGenError::InvalidLength);
            }
            len
        }
        None => DEFAULT_PASSWORD_LENGTH.clamp(effective_min, effective_max),
    };

    let mut explicit_pool: Option<BTreeSet<u8>> = None;
    if let Some(include) = &spec.include {
        if include.is_empty() {
            return Err(PasswordGenError::InvalidCharset);
        }
        let mut pool = BTreeSet::new();
        for token in include {
            let class = parse_class_token(token, &symbol_bytes)?;
            pool.extend(class.iter().copied());
            required_sets.push(class);
        }
        explicit_pool = Some(pool);
    } else if spec.symbols.is_some() && rule_allowed.is_none() && required_sets.is_empty() {
        let mut pool = default_pool(&symbol_bytes);
        pool.extend(symbol_bytes.iter().copied());
        explicit_pool = Some(pool);
        required_sets.push(LOWER_CHARS.iter().copied().collect());
        required_sets.push(UPPER_CHARS.iter().copied().collect());
        required_sets.push(DIGIT_CHARS.iter().copied().collect());
        required_sets.push(symbol_bytes.iter().copied().collect());
    }

    let allowed_set: BTreeSet<u8> = match (rule_allowed, explicit_pool) {
        (Some(r), Some(e)) => r.intersection(&e).copied().collect(),
        (Some(r), None) => r,
        (None, Some(e)) => e,
        (None, None) => {
            if required_sets.is_empty() {
                required_sets.push(LOWER_CHARS.iter().copied().collect());
                required_sets.push(UPPER_CHARS.iter().copied().collect());
                required_sets.push(DIGIT_CHARS.iter().copied().collect());
                required_sets.push(symbol_bytes.iter().copied().collect());
            }
            let mut pool = default_pool(&symbol_bytes);
            for req in &required_sets {
                pool.extend(req.iter().copied());
            }
            pool
        }
    };

    if allowed_set.is_empty() {
        return Err(PasswordGenError::Unsatisfiable);
    }

    let mut required_classes: Vec<Vec<u8>> = Vec::with_capacity(required_sets.len());
    for req in required_sets {
        let filtered: Vec<u8> = req.intersection(&allowed_set).copied().collect();
        if filtered.is_empty() {
            return Err(PasswordGenError::Unsatisfiable);
        }
        if !required_classes.contains(&filtered) {
            required_classes.push(filtered);
        }
    }

    if required_classes.len() > length {
        return Err(PasswordGenError::Unsatisfiable);
    }

    if let Some(limit) = max_consecutive
        && (limit == 0 || (allowed_set.len() == 1 && length > limit))
    {
        return Err(PasswordGenError::Unsatisfiable);
    }

    Ok(ResolvedPolicy {
        length,
        max_consecutive,
        allowed: allowed_set.into_iter().collect(),
        required_classes,
    })
}

fn default_pool(symbols: &[u8]) -> BTreeSet<u8> {
    let mut pool = BTreeSet::new();
    pool.extend(LOWER_CHARS);
    pool.extend(UPPER_CHARS);
    pool.extend(DIGIT_CHARS);
    pool.extend(symbols);
    pool
}

fn parse_symbols(raw: Option<&str>) -> Result<Vec<u8>, PasswordGenError> {
    let Some(raw) = raw else {
        return Ok(DEFAULT_SYMBOL_CHARS.to_vec());
    };
    if raw.is_empty() || raw.len() > 128 {
        return Err(PasswordGenError::InvalidCharset);
    }
    let mut set = BTreeSet::new();
    for b in raw.bytes() {
        if !(0x21..=0x7e).contains(&b) {
            return Err(PasswordGenError::InvalidCharset);
        }
        set.insert(b);
    }
    if set.is_empty() {
        return Err(PasswordGenError::InvalidCharset);
    }
    Ok(set.into_iter().collect())
}

fn parse_password_rules(
    raw: &str,
    symbols: &[u8],
    min_len: &mut Option<usize>,
    max_len: &mut Option<usize>,
    max_consecutive: &mut Option<usize>,
    allowed: &mut Option<BTreeSet<u8>>,
    required: &mut Vec<BTreeSet<u8>>,
) -> Result<(), PasswordGenError> {
    if raw.len() > MAX_RULES_BYTES {
        return Err(PasswordGenError::InvalidRules);
    }
    for directive in raw.split(';') {
        let directive = directive.trim();
        if directive.is_empty() {
            continue;
        }
        let Some((key, value)) = directive.split_once(':') else {
            return Err(PasswordGenError::InvalidRules);
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        if value.is_empty() {
            return Err(PasswordGenError::InvalidRules);
        }
        match key.as_str() {
            "minlength" => {
                let n: usize = value.parse().map_err(|_| PasswordGenError::InvalidRules)?;
                if !(MIN_PASSWORD_LENGTH..=MAX_PASSWORD_LENGTH).contains(&n) {
                    return Err(PasswordGenError::InvalidLength);
                }
                *min_len = Some(min_len.map_or(n, |cur| cur.max(n)));
            }
            "maxlength" => {
                let n: usize = value.parse().map_err(|_| PasswordGenError::InvalidRules)?;
                if !(MIN_PASSWORD_LENGTH..=MAX_PASSWORD_LENGTH).contains(&n) {
                    return Err(PasswordGenError::InvalidLength);
                }
                *max_len = Some(max_len.map_or(n, |cur| cur.min(n)));
            }
            "max-consecutive" => {
                let n: usize = value.parse().map_err(|_| PasswordGenError::InvalidRules)?;
                if n == 0 || n > MAX_PASSWORD_LENGTH {
                    return Err(PasswordGenError::InvalidRules);
                }
                *max_consecutive = Some(max_consecutive.map_or(n, |cur| cur.min(n)));
            }
            "required" => {
                let set = parse_rule_class_list(value, symbols)?;
                required.push(set);
            }
            "allowed" => {
                let set = parse_rule_class_list(value, symbols)?;
                match allowed {
                    Some(existing) => existing.extend(set),
                    None => *allowed = Some(set),
                }
            }
            _ => return Err(PasswordGenError::InvalidRules),
        }
    }
    Ok(())
}

fn parse_rule_class_list(raw: &str, symbols: &[u8]) -> Result<BTreeSet<u8>, PasswordGenError> {
    let mut set = BTreeSet::new();
    let mut rest = raw.trim();
    while !rest.is_empty() {
        if rest.starts_with('[') {
            let Some(end) = rest[1..].find(']') else {
                return Err(PasswordGenError::InvalidRules);
            };
            let custom = &rest[1..1 + end];
            if custom.is_empty() {
                return Err(PasswordGenError::InvalidCharset);
            }
            for b in custom.bytes() {
                if !(0x21..=0x7e).contains(&b) {
                    return Err(PasswordGenError::InvalidCharset);
                }
                set.insert(b);
            }
            rest = rest[end + 2..].trim_start();
            if let Some(after_comma) = rest.strip_prefix(',') {
                rest = after_comma.trim_start();
            } else if !rest.is_empty() {
                return Err(PasswordGenError::InvalidRules);
            }
        } else {
            let (token, next) = match rest.split_once(',') {
                Some((t, n)) => (t.trim(), n.trim_start()),
                None => (rest.trim(), ""),
            };
            set.extend(parse_class_token(token, symbols)?);
            rest = next;
        }
    }
    if set.is_empty() {
        return Err(PasswordGenError::InvalidCharset);
    }
    Ok(set)
}

fn parse_class_token(token: &str, symbols: &[u8]) -> Result<BTreeSet<u8>, PasswordGenError> {
    let trimmed = token.trim();
    if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 3 {
        return parse_rule_class_list(trimmed, symbols);
    }
    let slice: &[u8] = match trimmed.to_ascii_lowercase().as_str() {
        "lower" | "lowercase" => LOWER_CHARS,
        "upper" | "uppercase" => UPPER_CHARS,
        "digit" | "digits" | "number" | "numbers" => DIGIT_CHARS,
        "symbol" | "symbols" | "special" => symbols,
        "ascii-printable" | "unicode" => ASCII_PRINTABLE_CHARS,
        _ => return Err(PasswordGenError::InvalidCharset),
    };
    Ok(slice.iter().copied().collect())
}

fn random_index(rng: &SystemRandom, bound: usize) -> Result<usize, PasswordGenError> {
    if bound == 0 {
        return Err(PasswordGenError::Unsatisfiable);
    }
    if bound == 1 {
        return Ok(0);
    }
    let bound_u64 = u64::try_from(bound).map_err(|_| PasswordGenError::InvalidLength)?;
    let threshold = u64::MAX - (u64::MAX % bound_u64);
    loop {
        let mut bytes = [0u8; 8];
        rng.fill(&mut bytes)
            .map_err(|_| PasswordGenError::RngFailed)?;
        let n = u64::from_le_bytes(bytes);
        if n < threshold {
            return usize::try_from(n % bound_u64).map_err(|_| PasswordGenError::InvalidLength);
        }
    }
}

fn pick_byte(rng: &SystemRandom, pool: &[u8]) -> Result<u8, PasswordGenError> {
    let idx = random_index(rng, pool.len())?;
    pool.get(idx)
        .copied()
        .ok_or(PasswordGenError::Unsatisfiable)
}

fn fisher_yates_shuffle(rng: &SystemRandom, buf: &mut [u8]) -> Result<(), PasswordGenError> {
    for i in (1..buf.len()).rev() {
        let j = random_index(rng, i + 1)?;
        buf.swap(i, j);
    }
    Ok(())
}

fn exceeds_max_consecutive(buf: &[u8], limit: usize) -> bool {
    let mut run = 0usize;
    let mut prev: Option<u8> = None;
    for &b in buf {
        if prev == Some(b) {
            run += 1;
        } else {
            prev = Some(b);
            run = 1;
        }
        if run > limit {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_default_password_covering_all_four_classes() {
        let pw = generate_password(&PasswordGenerationSpec::default()).unwrap();
        let s = pw.as_str();
        assert_eq!(s.len(), DEFAULT_PASSWORD_LENGTH);
        assert!(s.bytes().any(|b| LOWER_CHARS.contains(&b)));
        assert!(s.bytes().any(|b| UPPER_CHARS.contains(&b)));
        assert!(s.bytes().any(|b| DIGIT_CHARS.contains(&b)));
        assert!(s.bytes().any(|b| DEFAULT_SYMBOL_CHARS.contains(&b)));
    }

    #[test]
    fn honors_password_rules_custom_symbols_and_max_consecutive() {
        let spec: PasswordGenerationSpec = serde_json::from_value(serde_json::json!({
            "password_rules": "minlength: 16; maxlength: 20; required: upper; required: lower; required: digit; required: [-_!]; max-consecutive: 1;",
            "length": 18,
            "symbols": "-_!"
        }))
        .unwrap();
        for _ in 0..20 {
            let pw = generate_password(&spec).unwrap();
            let s = pw.as_str();
            assert_eq!(s.len(), 18);
            assert!(s.bytes().any(|b| b.is_ascii_uppercase()));
            assert!(s.bytes().any(|b| b.is_ascii_lowercase()));
            assert!(s.bytes().any(|b| b.is_ascii_digit()));
            assert!(s.bytes().any(|b| b"-_!".contains(&b)));
            assert!(!exceeds_max_consecutive(s.as_bytes(), 1));
        }
    }

    #[test]
    fn supports_numeric_pin_generation_and_rejects_conflicting_rules() {
        let pin_spec: PasswordGenerationSpec = serde_json::from_value(serde_json::json!({
            "length": 6,
            "include": ["digit"]
        }))
        .unwrap();
        let pin = generate_password(&pin_spec).unwrap();
        assert_eq!(pin.as_str().len(), 6);
        assert!(pin.as_str().bytes().all(|b| b.is_ascii_digit()));

        let bad_bounds = PasswordGenerationSpec {
            min_length: Some(20),
            max_length: Some(12),
            ..Default::default()
        };
        assert_eq!(
            generate_password(&bad_bounds).unwrap_err(),
            PasswordGenError::InvalidLength
        );

        let impossible = PasswordGenerationSpec {
            password_rules: Some("allowed: digit; required: upper;".into()),
            ..Default::default()
        };
        assert_eq!(
            generate_password(&impossible).unwrap_err(),
            PasswordGenError::Unsatisfiable
        );
    }
}
