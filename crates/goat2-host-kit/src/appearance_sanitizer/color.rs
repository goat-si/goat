//! CSS color parsing (hex, rgb, hsl, oklch, named) and WCAG luminance math.

/// sRGB color with channels in `0.0..=1.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

impl Rgba {
    pub(super) fn is_finite(self) -> bool {
        self.r.is_finite() && self.g.is_finite() && self.b.is_finite() && self.a.is_finite()
    }
}

pub(super) fn composite_over(fg: Rgba, bg: Rgba) -> Rgba {
    let a = fg.a.clamp(0.0, 1.0);
    Rgba {
        r: fg.r * a + bg.r * (1.0 - a),
        g: fg.g * a + bg.g * (1.0 - a),
        b: fg.b * a + bg.b * (1.0 - a),
        a: 1.0,
    }
}

pub(super) fn srgb_to_linear(channel: f64) -> f64 {
    let c = channel.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// WCAG 2.1 relative luminance.
pub fn relative_luminance(c: Rgba) -> f64 {
    0.2126 * srgb_to_linear(c.r) + 0.7152 * srgb_to_linear(c.g) + 0.0722 * srgb_to_linear(c.b)
}

/// WCAG 2.1 contrast ratio (`1.0..=21.0`).
pub fn contrast_ratio(a: Rgba, b: Rgba) -> f64 {
    let l1 = relative_luminance(a);
    let l2 = relative_luminance(b);
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

pub(super) fn parse_finite_f64(s: &str) -> Option<f64> {
    let v = s.trim().parse::<f64>().ok()?;
    v.is_finite().then_some(v)
}

/// Parses `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb()`, `rgba()`, `hsl()`, `hsla()`,
/// `oklch()`, and standard CSS named colors.
pub fn parse_css_color(raw: &str) -> Option<Rgba> {
    let s = raw.trim();
    if let Some(hex) = s.strip_prefix('#') {
        return parse_hex_color(hex);
    }
    let lower = s.to_ascii_lowercase();
    if let Some(inner) = lower.strip_prefix("rgb(").and_then(|x| x.strip_suffix(')')) {
        return parse_rgb_fn(inner);
    }
    if let Some(inner) = lower
        .strip_prefix("rgba(")
        .and_then(|x| x.strip_suffix(')'))
    {
        return parse_rgb_fn(inner);
    }
    if let Some(inner) = lower.strip_prefix("hsl(").and_then(|x| x.strip_suffix(')')) {
        return parse_hsl_fn(inner);
    }
    if let Some(inner) = lower
        .strip_prefix("hsla(")
        .and_then(|x| x.strip_suffix(')'))
    {
        return parse_hsl_fn(inner);
    }
    if let Some(inner) = lower
        .strip_prefix("oklch(")
        .and_then(|x| x.strip_suffix(')'))
    {
        return parse_oklch_fn(inner);
    }
    parse_named_color(&lower)
}

pub(super) fn parse_hex_color(hex: &str) -> Option<Rgba> {
    let bytes = hex.as_bytes();
    let nibble = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    match bytes.len() {
        3 | 4 => {
            let r = nibble(bytes[0])? * 17;
            let g = nibble(bytes[1])? * 17;
            let b = nibble(bytes[2])? * 17;
            let a = if bytes.len() == 4 {
                nibble(bytes[3])? * 17
            } else {
                255
            };
            Some(Rgba {
                r: f64::from(r) / 255.0,
                g: f64::from(g) / 255.0,
                b: f64::from(b) / 255.0,
                a: f64::from(a) / 255.0,
            })
        }
        6 | 8 => {
            let byte = |hi: u8, lo: u8| Some((nibble(hi)? << 4) | nibble(lo)?);
            let r = byte(bytes[0], bytes[1])?;
            let g = byte(bytes[2], bytes[3])?;
            let b = byte(bytes[4], bytes[5])?;
            let a = if bytes.len() == 8 {
                byte(bytes[6], bytes[7])?
            } else {
                255
            };
            Some(Rgba {
                r: f64::from(r) / 255.0,
                g: f64::from(g) / 255.0,
                b: f64::from(b) / 255.0,
                a: f64::from(a) / 255.0,
            })
        }
        _ => None,
    }
}

pub(super) fn split_color_components(inner: &str) -> Option<(Vec<&str>, Option<&str>)> {
    let (main, alpha) = if let Some((l, r)) = inner.split_once('/') {
        (l.trim(), Some(r.trim()))
    } else {
        (inner.trim(), None)
    };
    let parts: Vec<&str> = if main.contains(',') {
        main.split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect()
    } else {
        main.split_whitespace().collect()
    };
    if parts.len() == 4 && alpha.is_none() {
        Some((parts[..3].to_vec(), Some(parts[3])))
    } else if parts.len() == 3 {
        Some((parts, alpha))
    } else {
        None
    }
}

pub(super) fn parse_alpha(raw: Option<&str>) -> Option<f64> {
    let Some(a) = raw else {
        return Some(1.0);
    };
    if let Some(pct) = a.strip_suffix('%') {
        parse_finite_f64(pct).map(|v| (v / 100.0).clamp(0.0, 1.0))
    } else {
        parse_finite_f64(a).map(|v| v.clamp(0.0, 1.0))
    }
}

pub(super) fn parse_rgb_channel(s: &str) -> Option<f64> {
    if let Some(pct) = s.strip_suffix('%') {
        parse_finite_f64(pct).map(|v| (v / 100.0).clamp(0.0, 1.0))
    } else {
        parse_finite_f64(s).map(|v| (v / 255.0).clamp(0.0, 1.0))
    }
}

pub(super) fn parse_rgb_fn(inner: &str) -> Option<Rgba> {
    let (parts, alpha_raw) = split_color_components(inner)?;
    let rgba = Rgba {
        r: parse_rgb_channel(parts[0])?,
        g: parse_rgb_channel(parts[1])?,
        b: parse_rgb_channel(parts[2])?,
        a: parse_alpha(alpha_raw)?,
    };
    rgba.is_finite().then_some(rgba)
}

pub(super) fn parse_angle_degrees(s: &str) -> Option<f64> {
    let deg = if let Some(v) = s.strip_suffix("deg") {
        parse_finite_f64(v)?
    } else if let Some(v) = s.strip_suffix("rad") {
        parse_finite_f64(v)?.to_degrees()
    } else if let Some(v) = s.strip_suffix("turn") {
        parse_finite_f64(v)? * 360.0
    } else if let Some(v) = s.strip_suffix("grad") {
        parse_finite_f64(v)? * 0.9
    } else {
        parse_finite_f64(s)?
    };
    let normalized = deg.rem_euclid(360.0);
    normalized.is_finite().then_some(normalized)
}

pub(super) fn parse_percentage(s: &str) -> Option<f64> {
    parse_finite_f64(s.strip_suffix('%')?).map(|v| (v / 100.0).clamp(0.0, 1.0))
}

pub(super) fn parse_hsl_fn(inner: &str) -> Option<Rgba> {
    let (parts, alpha_raw) = split_color_components(inner)?;
    let h = parse_angle_degrees(parts[0])?;
    let s = parse_percentage(parts[1])?;
    let l = parse_percentage(parts[2])?;
    let a = parse_alpha(alpha_raw)?;

    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r1, g1, b1) = match h as u32 {
        0..=59 => (c, x, 0.0),
        60..=119 => (x, c, 0.0),
        120..=179 => (0.0, c, x),
        180..=239 => (0.0, x, c),
        240..=299 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let rgba = Rgba {
        r: (r1 + m).clamp(0.0, 1.0),
        g: (g1 + m).clamp(0.0, 1.0),
        b: (b1 + m).clamp(0.0, 1.0),
        a,
    };
    rgba.is_finite().then_some(rgba)
}

pub(super) fn linear_to_srgb(c: f64) -> f64 {
    let v = c.clamp(0.0, 1.0);
    if v <= 0.0031308 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

pub(super) fn parse_oklch_fn(inner: &str) -> Option<Rgba> {
    let (parts, alpha_raw) = split_color_components(inner)?;
    let l = if let Some(pct) = parts[0].strip_suffix('%') {
        parse_finite_f64(pct)? / 100.0
    } else {
        parse_finite_f64(parts[0])?
    };
    let c = if let Some(pct) = parts[1].strip_suffix('%') {
        parse_finite_f64(pct)? * 0.004
    } else {
        parse_finite_f64(parts[1])?
    };
    let h_deg = parse_angle_degrees(parts[2])?;
    let alpha = parse_alpha(alpha_raw)?;

    let h_rad = h_deg.to_radians();
    let ok_a = c * h_rad.cos();
    let ok_b = c * h_rad.sin();

    // OKLab -> LMS -> linear sRGB (Björn Ottosson standard matrices).
    let l_ = l + 0.3963377774 * ok_a + 0.2158037573 * ok_b;
    let m_ = l - 0.1055613458 * ok_a - 0.0638541728 * ok_b;
    let s_ = l - 0.0894841775 * ok_a - 1.2914855480 * ok_b;

    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;

    let lin_r = 4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3;
    let lin_g = -1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3;
    let lin_b = -0.0041960863 * l3 - 0.7034186147 * m3 + 1.7076147010 * s3;

    let rgba = Rgba {
        r: linear_to_srgb(lin_r),
        g: linear_to_srgb(lin_g),
        b: linear_to_srgb(lin_b),
        a: alpha,
    };
    rgba.is_finite().then_some(rgba)
}

pub(super) fn parse_named_color(name: &str) -> Option<Rgba> {
    let hex = match name {
        "transparent" => {
            return Some(Rgba {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            });
        }
        "black" => "000000",
        "white" => "ffffff",
        "gray" | "grey" => "808080",
        "silver" => "c0c0c0",
        "darkgray" | "darkgrey" => "a9a9a9",
        "lightgray" | "lightgrey" => "d3d3d3",
        "dimgray" | "dimgrey" => "696969",
        "slategray" | "slategrey" => "708090",
        "red" => "ff0000",
        "darkred" => "8b0000",
        "crimson" => "dc143c",
        "green" => "008000",
        "lime" => "00ff00",
        "darkgreen" => "006400",
        "blue" => "0000ff",
        "navy" => "000080",
        "darkblue" => "00008b",
        "royalblue" => "4169e1",
        "skyblue" => "87ceeb",
        "yellow" => "ffff00",
        "gold" => "ffd700",
        "orange" => "ffa500",
        "coral" => "ff7f50",
        "purple" => "800080",
        "indigo" => "4b0082",
        "violet" => "ee82ee",
        "pink" => "ffc0cb",
        "cyan" | "aqua" => "00ffff",
        "teal" => "008080",
        "magenta" | "fuchsia" => "ff00ff",
        "brown" => "a52a2a",
        "maroon" => "800000",
        "olive" => "808000",
        "beige" => "f5f5dc",
        "ivory" => "fffff0",
        "snow" => "fffafa",
        _ => return None,
    };
    parse_hex_color(hex)
}
