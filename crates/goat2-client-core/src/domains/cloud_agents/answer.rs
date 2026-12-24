//! What a phone may conclude from a refused step, and what a person typed as a cost limit.

/// Whether the computer said that the step did not happen. A step without that is sent again under the same request id, so it never
/// runs twice. A step that was refused needs a new id, because the computer answers a used one with the old refusal.
///
/// A phone gets the `code` of a command error and no `reason`. No code means that no answer came back.
pub fn cloud_refusal_is_definite(code: Option<&str>) -> bool {
    !matches!(
        code.map(str::trim).unwrap_or_default(),
        "" | "unknown_outcome"
            | "outcome_unknown"
            | "rpc_outcome_unknown"
            | "internal"
            | "timeout"
            | "cancelled"
    )
}

/// The highest limit a person can type, in cents.
const MAX_LIMIT_CENTS: u32 = 100_000_000;

/// Reads a typed amount of US dollars as cents. The decimal mark is a point or a comma, with one or two digits after it. `None` for
/// anything else, and for an amount that is not above `current_cents`.
pub fn cloud_cost_limit_cents(typed: &str, current_cents: Option<u32>) -> Option<u32> {
    let typed = typed.trim();
    let (dollars, rest) = typed.split_once(['.', ',']).unwrap_or((typed, "0"));
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(dollars) || !digits(rest) || rest.len() > 2 {
        return None;
    }
    let part: u32 = rest.parse().ok()?;
    let part = if rest.len() == 1 { part * 10 } else { part };
    let cents = (dollars.parse::<u32>().ok()?)
        .checked_mul(100)?
        .checked_add(part)?;
    (cents > current_cents.unwrap_or(0) && cents <= MAX_LIMIT_CENTS).then_some(cents)
}
