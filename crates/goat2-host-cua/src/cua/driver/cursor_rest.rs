//! How long the helper keeps a resting agent cursor parked before it hides it (`--rest-ms`). An operator setting with no
//! switch in the app: without it, or with a value outside the helper's bounds, the helper keeps its own 2 seconds.

const REST_MS_ENV: &str = "GOAT2_CUA_CURSOR_REST_MS";
const REST_MS_FLAG: &str = "--rest-ms=";
/// The bounds of `OverlayRestDelay` in the helper's OverlayOrder.swift.
const REST_MS_RANGE: std::ops::RangeInclusive<u32> = 250..=10_000;

fn rest_arg(raw: Option<&str>) -> Option<String> {
    let ms = raw?.trim().parse::<u32>().ok()?;
    REST_MS_RANGE
        .contains(&ms)
        .then(|| format!("{REST_MS_FLAG}{ms}"))
}

/// The helper argument for this host's setting, if it has a valid one.
pub(super) fn rest_arg_from_env() -> Option<String> {
    rest_arg(std::env::var(REST_MS_ENV).ok().as_deref())
}

#[cfg(test)]
mod tests {
    use super::rest_arg;

    #[test]
    fn passes_a_bounded_delay_and_nothing_else() {
        assert_eq!(rest_arg(None), None);
        assert_eq!(rest_arg(Some("250")).as_deref(), Some("--rest-ms=250"));
        assert_eq!(rest_arg(Some(" 4000 ")).as_deref(), Some("--rest-ms=4000"));
        assert_eq!(rest_arg(Some("10000")).as_deref(), Some("--rest-ms=10000"));
        for bad in ["", "0", "249", "10001", "-500", "1.5", "2s", "99999999999"] {
            assert_eq!(rest_arg(Some(bad)), None, "{bad}");
        }
    }
}
