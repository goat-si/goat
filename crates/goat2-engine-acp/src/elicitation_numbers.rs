//! Strict decimal integer and number parsing for ACP `elicitation/create` forms.

use serde_json::{Number, Value};

/// Parse a strict decimal number or integer string (no hex/octal/binary prefixes, no
/// non-ASCII/underscore separators, and no fractional notation or lossy rounding for integers).
pub(super) fn parse_strict_decimal_str(raw: &str, integer: bool) -> Option<Number> {
    let text = raw.trim();
    let unsigned_part = text.strip_prefix('-').unwrap_or(text);
    if unsigned_part.is_empty()
        || unsigned_part.starts_with('+')
        || matches!(
            unsigned_part.get(..2),
            Some("0x" | "0X" | "0o" | "0O" | "0b" | "0B")
        )
    {
        return None;
    }
    if integer {
        if unsigned_part.bytes().all(|b| b.is_ascii_digit()) {
            return text
                .parse::<i64>()
                .map(Number::from)
                .ok()
                .or_else(|| text.parse::<u64>().map(Number::from).ok());
        }
        let (mantissa, exp) = unsigned_part.split_once(['e', 'E'])?;
        let exp = exp.strip_prefix('+').unwrap_or(exp);
        if mantissa.is_empty()
            || exp.is_empty()
            || !mantissa.bytes().all(|b| b.is_ascii_digit())
            || !exp.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let exp_u32: u32 = exp.parse().ok()?;
        let trimmed = mantissa.trim_start_matches('0');
        if trimmed.is_empty() {
            return Some(Number::from(0));
        }
        if exp_u32 == 0 {
            let signed = if text.starts_with('-') {
                format!("-{trimmed}")
            } else {
                trimmed.to_owned()
            };
            return signed.parse::<i64>().map(Number::from).ok().or_else(|| {
                (!text.starts_with('-'))
                    .then(|| trimmed.parse::<u64>().map(Number::from).ok())
                    .flatten()
            });
        }
        if trimmed.trim_end_matches('0').parse::<u64>().ok()? > 9_007_199_254_740_991 {
            return None;
        }
        let parsed = text.parse::<f64>().ok()?;
        if !parsed.is_finite() || parsed.fract() != 0.0 {
            return None;
        }
        return if parsed >= i64::MIN as f64 && parsed < i64::MAX as f64 {
            Some(Number::from(parsed as i64))
        } else {
            Number::from_f64(parsed)
        };
    }

    // Strict decimal floating-point grammar: `^-?[0-9]+(\.[0-9]+)?([eE][+-]?[0-9]+)?$`.
    let (mantissa, exp_part) = match unsigned_part
        .find(['e', 'E'])
        .map(|idx| (&unsigned_part[..idx], Some(&unsigned_part[idx + 1..])))
    {
        Some((m, e)) => (m, e),
        None => (unsigned_part, None),
    };
    let mantissa_ok = match mantissa.split_once('.') {
        Some((whole, frac)) => {
            !whole.is_empty()
                && !frac.is_empty()
                && whole.bytes().all(|b| b.is_ascii_digit())
                && frac.bytes().all(|b| b.is_ascii_digit())
        }
        None => !mantissa.is_empty() && mantissa.bytes().all(|b| b.is_ascii_digit()),
    };
    if !mantissa_ok {
        return None;
    }
    if let Some(exp) = exp_part {
        let exp_digits = exp
            .strip_prefix('+')
            .or_else(|| exp.strip_prefix('-'))
            .unwrap_or(exp);
        if exp_digits.is_empty() || !exp_digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    if !text.contains(['.', 'e', 'E']) {
        if let Ok(value) = text.parse::<i64>() {
            return Some(Number::from(value));
        }
        if let Ok(value) = text.parse::<u64>() {
            return Some(Number::from(value));
        }
    }
    let parsed = text.parse::<f64>().ok()?;
    parsed
        .is_finite()
        .then(|| Number::from_f64(parsed))
        .flatten()
}

/// Strict decimal finite number answer for ACP elicitation forms; integer fields require an exact
/// whole integer with no hex/octal/binary prefixes or fractional rounding.
pub(super) fn number_answer(answer: &Value, integer: bool) -> Option<Number> {
    match answer {
        Value::Number(number) => {
            if number.is_i64() || number.is_u64() {
                return Some(number.clone());
            }
            let parsed = number.as_f64()?;
            if !parsed.is_finite() {
                return None;
            }
            if integer {
                // Only accept whole scientific-magnitude floats outside 64-bit integer range
                // (e.g. `1e20`); reject fractional JSON floats like `1.5` or `1.0`.
                if parsed.fract() == 0.0 && (parsed > u64::MAX as f64 || parsed < i64::MIN as f64) {
                    return Number::from_f64(parsed);
                }
                return None;
            }
            Number::from_f64(parsed)
        }
        Value::String(text) => parse_strict_decimal_str(text, integer),
        _ => None,
    }
}
