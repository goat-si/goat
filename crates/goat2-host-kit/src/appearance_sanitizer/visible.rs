//! What a value may hide: text and icon colors must be visible, and no variable may stand where a length has a limit.
//! The web client refuses the same CSS (apps/web/src/lib/themeCssSanitizer.ts isVisibleInk, hidesLength).

use goat2_contracts::{CssSanitizerErrorCode, CssSanitizerRejection};

use super::color::parse_css_color;
use super::lexical::{find_closing_quote, find_matching_paren};
use super::properties::split_number_and_unit;

const MIN_INK_ALPHA: f64 = 0.2;
const COLOR_FUNCTIONS: &[&str] = &[
    "rgb", "rgba", "hsl", "hsla", "hwb", "lab", "lch", "oklab", "oklch", "color",
];

/// The pieces of a value outside any bracket: words, strings and whole function calls, and "," and "/" alone.
fn parts(value: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut at = 0;
    while let Some(c) = value[at..].chars().next() {
        let end = match c {
            '(' => find_matching_paren(value, at).map_or(value.len(), |close| close + 1),
            '"' | '\'' => find_closing_quote(value, at).map_or(value.len(), |close| close + 1),
            _ => at + c.len_utf8(),
        };
        let is_mark = c == ',' || c == '/';
        if is_mark || c.is_ascii_whitespace() {
            if start < at {
                out.push(&value[start..at]);
            }
            if is_mark {
                out.push(&value[at..end]);
            }
            start = end;
        } else if matches!(c, '(' | '"' | '\'') {
            // A call or a string ends its piece, also with no space after it.
            out.push(&value[start..end]);
            start = end;
        }
        at = end;
    }
    if start < value.len() {
        out.push(&value[start..]);
    }
    out
}

/// The name and the arguments of a function call.
fn call(part: &str) -> Option<(&str, &str)> {
    part.strip_suffix(')')?.split_once('(')
}

fn is_variable(part: &str) -> bool {
    call(part).is_some_and(|(name, _)| name == "var")
}

fn is_length(part: &str) -> bool {
    split_number_and_unit(part).is_some_and(|(_, unit)| unit != "%")
}

/// A number, or a percentage as a share of one.
fn amount(part: &str) -> Option<f64> {
    let (number, unit) = split_number_and_unit(part)?;
    match unit {
        "" => Some(number),
        "%" => Some(number / 100.0),
        _ => None,
    }
}

/// Whether a color is certain to be seen: opaque enough itself, or mixed only from colors that are.
fn is_visible(color: &str) -> bool {
    if let Some((name, inner)) = call(color) {
        let inner = parts(inner);
        if name == "var" {
            return inner.len() == 1 && !color.contains("transparent");
        }
        if name == "color-mix" {
            let mixed = inner.iter().skip_while(|part| **part != ",");
            let (shares, colors): (Vec<&str>, Vec<&str>) = mixed
                .filter(|part| **part != ",")
                .partition(|part| part.ends_with('%'));
            // Two shares that add up to less than the whole make the mix translucent.
            let whole = shares.len() < 2
                || shares.iter().filter_map(|share| amount(share)).sum::<f64>() >= 0.5;
            return whole && colors.len() == 2 && colors.into_iter().all(is_visible);
        }
        if let Some(rgba) = parse_css_color(color) {
            return rgba.a >= MIN_INK_ALPHA;
        }
        // A relative color, rgb(from <color> r g b), is as visible as the color it starts from.
        if inner.first() == Some(&"from") && !inner.get(1).is_some_and(|from| is_visible(from)) {
            return false;
        }
        let alpha = inner
            .iter()
            .position(|part| *part == "/")
            // rgba(r, g, b, alpha)
            .or_else(|| {
                let commas = inner.iter().enumerate().filter(|(_, part)| **part == ",");
                commas.map(|(at, _)| at).nth(2)
            })
            .map(|at| {
                inner
                    .get(at + 1)
                    .and_then(|part| amount(part))
                    .unwrap_or(0.0)
            });
        return COLOR_FUNCTIONS.contains(&name) && alpha.is_none_or(|a| a >= MIN_INK_ALPHA);
    }
    match parse_css_color(color) {
        Some(rgba) => rgba.a >= MIN_INK_ALPHA,
        None => {
            color != "transparent"
                && color != "none"
                && color.starts_with(|c: char| c.is_ascii_alphabetic())
        }
    }
}

fn hidden(why: String, value: &str) -> CssSanitizerRejection {
    CssSanitizerRejection::new(
        CssSanitizerErrorCode::ProtectedUiHidden,
        why,
        Some(value.chars().take(120).collect()),
    )
}

/// Refuses a text or icon color nobody could see. The value is in lower case.
pub(super) fn check_ink(prop: &str, value: &str) -> Result<(), CssSanitizerRejection> {
    // An icon drawn with strokes has no fill.
    if prop == "fill" && value == "none" {
        return Ok(());
    }
    match parts(value)[..] {
        [color] if is_visible(color) => Ok(()),
        _ => Err(hidden(
            format!("Property `{prop}` needs one color that is certain to be visible."),
            value,
        )),
    }
}

/// Whether a custom property is the color of text or icons.
pub(super) fn is_ink_variable(prop: &str) -> bool {
    prop.ends_with("text")
        || prop.ends_with("foreground")
        || prop.ends_with("placeholder")
        || prop == "--app-theme-accent"
}

/// Refuses a variable where it could be the length: nothing here can see how long it is. The value is in lower case.
pub(super) fn check_no_hidden_length(prop: &str, value: &str) -> Result<(), CssSanitizerRejection> {
    let parts = parts(value);
    let variables = |parts: &[&str]| parts.iter().filter(|part| is_variable(part)).count();
    let lengths = |parts: &[&str]| parts.iter().filter(|part| is_length(part)).count();
    let is_hidden = match (prop, variables(&parts)) {
        (_, 0) => false,
        // Next to a written width a variable is the style or the color, or the browser drops the declaration.
        ("border" | "outline", count) => {
            let has_width = lengths(&parts) > 0
                || parts
                    .iter()
                    .any(|part| matches!(*part, "thin" | "medium" | "thick"));
            count > 1 || !has_width
        }
        // One variable alone is a whole shadow. Otherwise each shadow writes every length it can have.
        ("box-shadow" | "text-shadow", _) => {
            let needed = if prop == "box-shadow" { 4 } else { 3 };
            parts.len() > 1
                && parts.split(|part| *part == ",").any(|shadow| {
                    let count = variables(shadow);
                    count > 1 || (count == 1 && lengths(shadow) < needed)
                })
        }
        _ => true,
    };
    if is_hidden {
        return Err(hidden(
            format!("A variable in `{prop}` could be a length; write the length itself."),
            value,
        ));
    }
    Ok(())
}
