//! Turns a VS Code color theme into a GOAT theme, with the same result as the web client
//! (apps/web/src/vscodeThemeImport.ts and themeFileImport.ts). One difference: a surface on which the theme's text
//! would not be readable is replaced by a derived one, so every result passes the contrast check agents must pass.

use goat2_contracts::{
    AppearanceThemeColors, EnvironmentThemeRecord, EnvironmentThemeVariant,
    EnvironmentThemeVariants,
};
use serde_json::{Map, Value};

use super::theme_color::{Palette, Rgb, readable_color_on};

/// Largest theme file, as in the web client.
pub const MAX_THEME_FILE_BYTES: usize = 256 * 1024;
const MAX_NAME_UTF16: usize = 48;
const DEFAULT_NAME: &str = "VS Code theme";
/// Ids a custom theme cannot take (packages/shared/src/themePalettes.ts RESERVED_THEME_IDS).
const RESERVED_IDS: &[&str] = &[
    "system",
    "light",
    "dark",
    "goat-chat",
    "grove",
    "ocean",
    "ember",
    "iris",
    "t3-chat",
    "t3-chat-light",
    "t3-chat-dark",
    "t3-code",
    "t3-code-light",
    "t3-code-dark",
    "t3-grove",
    "t3-ocean",
    "t3-ember",
    "t3-iris",
    "goat-chat-light",
    "goat-chat-dark",
    "goat-code-light",
    "goat-code-dark",
];

/// Why a theme file was refused, in words for the person.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ThemeImportError {
    #[error("That theme file is larger than 256 KB.")]
    TooLarge,
    #[error("That theme file is not valid JSON.")]
    InvalidJson,
    #[error("That file is not a VS Code color theme.")]
    NotATheme,
    #[error(
        "That VS Code theme has no \"editor.background\" color, so there is nothing to build a palette from."
    )]
    NoBackground,
}

/// Converts one theme file. A file without a name of its own is named after the given one.
pub fn import_vscode_theme(
    source: &str,
    name: Option<&str>,
    now: &str,
) -> Result<EnvironmentThemeRecord, ThemeImportError> {
    if source.len() > MAX_THEME_FILE_BYTES {
        return Err(ThemeImportError::TooLarge);
    }
    let theme = parse_jsonc(source).ok_or(ThemeImportError::InvalidJson)?;
    import_theme_value(&theme, name, now)
}

pub fn import_theme_value(
    theme: &Value,
    name: Option<&str>,
    now: &str,
) -> Result<EnvironmentThemeRecord, ThemeImportError> {
    let theme = theme.as_object().ok_or(ThemeImportError::NotATheme)?;
    let converted = convert(theme, name)?;
    let mut id = theme_id_from_name(&converted.label);
    if RESERVED_IDS.contains(&id.as_str()) {
        id.push_str("-vscode");
    }
    Ok(converted.into_record(format!("custom-{id}"), now))
}

/// A converted theme without an id.
#[derive(Debug, Clone)]
pub(super) struct ConvertedTheme {
    pub label: String,
    pub dark: bool,
    pub colors: AppearanceThemeColors,
}

impl ConvertedTheme {
    pub(super) fn into_record(self, id: String, now: &str) -> EnvironmentThemeRecord {
        EnvironmentThemeRecord {
            id,
            label: self.label,
            appearance: if self.dark { "dark" } else { "light" }.into(),
            colors: self.colors,
            variants: None,
            css: None,
            marks: None,
            background_image: None,
            updated_at: now.into(),
        }
    }

    /// One theme that follows the person's light or dark mode.
    pub(super) fn pair(
        light: Self,
        dark: Self,
        label: String,
        id: String,
        now: &str,
    ) -> EnvironmentThemeRecord {
        EnvironmentThemeRecord {
            variants: Some(EnvironmentThemeVariants {
                light: None,
                dark: Some(EnvironmentThemeVariant {
                    marks: None,
                    colors: dark.colors,
                }),
            }),
            ..Self { label, ..light }.into_record(id, now)
        }
    }
}

struct Workbench<'a>(Option<&'a Map<String, Value>>);

impl Workbench<'_> {
    /// The first of the keys that holds a color, over an opaque base.
    fn over(&self, base: Rgb, keys: &[&str]) -> Option<Rgb> {
        let (color, alpha) = self.first(keys)?;
        Some(
            if alpha >= 1.0 {
                color
            } else {
                base.mix(color, alpha)
            }
            .rounded(),
        )
    }

    fn first(&self, keys: &[&str]) -> Option<(Rgb, f64)> {
        keys.iter()
            .find_map(|key| parse_color(self.0?.get(*key)?.as_str()?))
    }
}

pub(super) fn convert(
    theme: &Map<String, Value>,
    fallback_name: Option<&str>,
) -> Result<ConvertedTheme, ThemeImportError> {
    let colors = theme.get("colors").and_then(Value::as_object);
    let has_workbench_colors = colors.is_some_and(|c| c.keys().any(|key| key.contains('.')));
    if !has_workbench_colors && !theme.get("tokenColors").is_some_and(Value::is_array) {
        return Err(ThemeImportError::NotATheme);
    }
    let from = Workbench(colors);
    let canvas = from
        .first(&["editor.background", "editorPane.background"])
        .ok_or(ThemeImportError::NoBackground)?
        .0;
    let kind = theme
        .get("type")
        .and_then(Value::as_str)
        .map(str::to_ascii_lowercase);
    let dark = match kind.as_deref() {
        Some("light" | "hc-light") => false,
        Some("dark" | "hc-black") => true,
        _ => canvas.is_dark(),
    };
    Ok(ConvertedTheme {
        label: theme_name(theme, fallback_name),
        dark,
        colors: palette(&from, canvas, dark).into_colors(),
    })
}

/// Where a theme's accent comes from, best first.
const ACCENT_KEYS: &[&str] = &[
    "focusBorder",
    "button.background",
    "textLink.foreground",
    "activityBarBadge.background",
    "progressBar.background",
    "badge.background",
];

fn apart(a: Rgb, b: Rgb) -> bool {
    a.contrast(b) >= 1.1
}

fn accent_of(from: &Workbench<'_>, base: Rgb, raised: Option<Rgb>, dark: bool) -> Rgb {
    let canvas = base.rounded();
    let stands_out = |c: Rgb| apart(c, canvas) && raised.is_none_or(|raised| apart(c, raised));
    let standard = if dark {
        Rgb::new(131.0, 193.0, 255.0)
    } else {
        Rgb::new(17.0, 94.0, 166.0)
    };
    ACCENT_KEYS
        .iter()
        .filter_map(|key| from.over(base, &[key]))
        .chain([standard, Rgb::WHITE, Rgb::BLACK])
        .find(|c| stands_out(*c))
        .unwrap_or(standard)
}

fn palette(from: &Workbench<'_>, base: Rgb, dark: bool) -> Palette {
    // Colors blend over the background as written; everything else sees it as stored.
    let canvas = base.rounded();
    let raised_choice = from.over(base, &["editorWidget.background", "dropdown.background"]);
    let accent = accent_of(from, base, raised_choice, dark);
    let accent_source = accent_source(from, base, raised_choice).unwrap_or(accent);
    let mut p = Palette::derive(canvas, base.mix(accent_source, 0.2).rounded());

    // The theme's own color when it reads on the surface, else the derived one, else black or white.
    let ink = |surface: Rgb, derived: Rgb, keys: &[&str]| {
        let reads = |c: &Rgb| c.contrast(surface) >= 4.5;
        from.over(surface, keys)
            .filter(reads)
            .or(Some(derived).filter(reads))
            .unwrap_or(if surface.is_dark() {
                Rgb::WHITE
            } else {
                Rgb::BLACK
            })
    };
    let status = |derived: Rgb, keys: &[&str]| {
        let color = from.over(base, keys).filter(|c| apart(*c, canvas));
        readable_color_on(color.unwrap_or(derived), canvas, 4.5)
    };
    let text = ink(canvas, p.get("text"), &["editor.foreground", "foreground"]);
    // The text is chosen for the canvas; a surface it does not read on gives way.
    let under_text = |color: Option<Rgb>| color.filter(|c| c.contrast(text) >= 4.5);

    let raised = raised_choice.unwrap_or(p.get("surfaceRaised"));
    let action = from
        .over(base, &["button.background"])
        .filter(|c| apart(*c, canvas) && apart(*c, raised))
        .unwrap_or(accent);
    let input_fits = |c: &Rgb| apart(*c, canvas) && apart(*c, action);
    let standard_input = if dark {
        Rgb::new(66.0, 70.0, 81.0)
    } else {
        Rgb::new(207.0, 212.0, 220.0)
    };
    let gray = Rgb::new(128.0, 128.0, 128.0);
    let input = ["input.background", "input.border"]
        .iter()
        .filter_map(|key| from.over(base, &[key]))
        .chain([
            p.get("input"),
            p.get("surfaceRaised"),
            standard_input,
            Rgb::BLACK,
            Rgb::WHITE,
            gray,
        ])
        .find(input_fits)
        .unwrap_or(gray);
    let found = from
        .over(base, &["editor.findMatchHighlightBackground"])
        .unwrap_or(p.get("searchMatchBackground"));
    let found_active = from
        .over(base, &["editor.findMatchBackground"])
        .unwrap_or(p.get("searchMatchActiveBackground"));
    let sidebar = from
        .over(base, &["sideBar.background", "activityBar.background"])
        .unwrap_or(p.get("sidebar"));
    let terminal = from
        .over(base, &["terminal.background", "panel.background"])
        .unwrap_or(p.get("terminalBackground"));

    let or = |p: &Palette, base: Rgb, role: &str, keys: &[&str]| {
        from.over(base, keys).unwrap_or(p.get(role))
    };
    let code = from
        .over(base, &["textCodeBlock.background"])
        .unwrap_or(p.get("codeBackground"));
    let changes = [
        ("canvas", canvas),
        ("text", text),
        (
            "textMuted",
            ink(
                canvas,
                p.get("textMuted"),
                &["descriptionForeground", "disabledForeground"],
            ),
        ),
        (
            "surface",
            under_text(from.over(base, &["editorWidget.background"]))
                .or(under_text(Some(p.get("surface"))))
                .unwrap_or(canvas),
        ),
        ("surfaceRaised", raised),
        (
            "surfaceOverlay",
            or(
                &p,
                base,
                "surfaceOverlay",
                &[
                    "menu.background",
                    "quickInput.background",
                    "dropdown.background",
                ],
            ),
        ),
        (
            "border",
            or(
                &p,
                base,
                "border",
                &["panel.border", "editorGroup.border", "contrastBorder"],
            ),
        ),
        ("input", input),
        (
            "placeholder",
            ink(
                raised,
                p.get("placeholder"),
                &["input.placeholderForeground"],
            ),
        ),
        (
            "error",
            status(
                p.get("error"),
                &["editorError.foreground", "errorForeground"],
            ),
        ),
        (
            "warning",
            status(p.get("warning"), &["editorWarning.foreground"]),
        ),
        (
            "accentSurface",
            or(
                &p,
                base,
                "accentSurface",
                &["list.activeSelectionBackground", "list.hoverBackground"],
            ),
        ),
        ("codeBackground", code),
        ("codeForeground", ink(code, p.get("codeForeground"), &[])),
        ("searchMatchBackground", found),
        (
            "searchMatchForeground",
            ink(
                found,
                p.get("searchMatchForeground"),
                &[
                    "editor.findMatchHighlightForeground",
                    "editor.foreground",
                    "foreground",
                ],
            ),
        ),
        ("searchMatchActiveBackground", found_active),
        (
            "searchMatchActiveForeground",
            ink(
                found_active,
                p.get("searchMatchActiveForeground"),
                &[
                    "editor.findMatchForeground",
                    "editor.foreground",
                    "foreground",
                ],
            ),
        ),
        ("sidebar", sidebar),
        (
            "sidebarForeground",
            ink(sidebar, p.get("sidebarForeground"), &["sideBar.foreground"]),
        ),
        (
            "sidebarBorder",
            or(&p, sidebar, "sidebarBorder", &["sideBar.border"]),
        ),
        (
            "sidebarRowHover",
            or(&p, sidebar, "sidebarRowHover", &["list.hoverBackground"]),
        ),
        (
            "sidebarRowActive",
            or(
                &p,
                sidebar,
                "sidebarRowActive",
                &["list.inactiveSelectionBackground", "list.hoverBackground"],
            ),
        ),
        (
            "sidebarRowSelected",
            or(
                &p,
                sidebar,
                "sidebarRowSelected",
                &["list.activeSelectionBackground"],
            ),
        ),
        ("terminalBackground", terminal),
        (
            "terminalForeground",
            ink(
                terminal,
                p.get("terminalForeground"),
                &["terminal.foreground"],
            ),
        ),
        (
            "terminalCursor",
            or(
                &p,
                terminal,
                "terminalCursor",
                &["terminalCursor.foreground", "editorCursor.foreground"],
            ),
        ),
        (
            "terminalSelection",
            or(
                &p,
                terminal,
                "terminalSelection",
                &["terminal.selectionBackground", "editor.selectionBackground"],
            ),
        ),
        (
            "terminalScrollbar",
            or(
                &p,
                terminal,
                "terminalScrollbar",
                &["scrollbarSlider.background"],
            ),
        ),
        (
            "messageForeground",
            ink(p.get("messageSurface"), p.get("messageForeground"), &[]),
        ),
        ("accent", accent),
        ("focus", accent),
        (
            "accentForeground",
            ink(accent, p.get("accentForeground"), &["button.foreground"]),
        ),
        ("messageAction", action),
        (
            "messageActionForeground",
            ink(
                action,
                p.get("messageActionForeground"),
                &["button.foreground"],
            ),
        ),
    ];
    for (role, color) in changes {
        p.set(role, color);
    }
    p
}

/// The accent before it was laid over the background: what the derived tones start from.
fn accent_source(from: &Workbench<'_>, base: Rgb, raised: Option<Rgb>) -> Option<Rgb> {
    let canvas = base.rounded();
    ACCENT_KEYS
        .iter()
        .find(|key| {
            from.over(base, &[key])
                .is_some_and(|c| apart(c, canvas) && raised.is_none_or(|raised| apart(c, raised)))
        })
        .and_then(|key| from.first(&[key]))
        .map(|(color, _)| color)
}

/// #rgb, #rgba, #rrggbb or #rrggbbaa (the # may be missing), or color(srgb ...) and color(display-p3 ...).
fn parse_color(raw: &str) -> Option<(Rgb, f64)> {
    let raw = raw.trim();
    if raw.starts_with("color(") {
        return parse_color_function(raw);
    }
    let hex = raw.strip_prefix('#').unwrap_or(raw);
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let digit = |i: usize| u8::from_str_radix(hex.get(i..=i)?, 16).ok().map(|v| v * 17);
    let byte = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
    let (r, g, b, a) = match hex.len() {
        3 => (digit(0)?, digit(1)?, digit(2)?, 255),
        4 => (digit(0)?, digit(1)?, digit(2)?, digit(3)?),
        6 => (byte(0)?, byte(2)?, byte(4)?, 255),
        8 => (byte(0)?, byte(2)?, byte(4)?, byte(6)?),
        _ => return None,
    };
    Some((Rgb::new(r.into(), g.into(), b.into()), f64::from(a) / 255.0))
}

fn parse_color_function(raw: &str) -> Option<(Rgb, f64)> {
    let body = raw.strip_prefix("color(")?.strip_suffix(')')?.trim();
    let (space, rest) = body.split_once(char::is_whitespace)?;
    let number = |s: &str| {
        let v = match s.strip_suffix('%') {
            Some(percent) => percent.parse::<f64>().ok()? / 100.0,
            None => s.parse::<f64>().ok()?,
        };
        // Far beyond any color; larger numbers would overflow in the math below.
        (v.abs() <= 1_000.0).then_some(v)
    };
    let (channels, alpha) = match rest.split_once('/') {
        Some((channels, alpha)) => (channels, number(alpha.trim())?.clamp(0.0, 1.0)),
        None => (rest, 1.0),
    };
    let channels: Vec<f64> = channels
        .split_whitespace()
        .map(number)
        .collect::<Option<_>>()?;
    let [r, g, b] = channels[..] else {
        return None;
    };
    let color = if space.eq_ignore_ascii_case("srgb") {
        Rgb::new(r * 255.0, g * 255.0, b * 255.0)
    } else if space.eq_ignore_ascii_case("display-p3") {
        let linear = |v: f64| {
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        let gamma = |v: f64| {
            let v = v.clamp(0.0, 1.0);
            255.0
                * if v <= 0.0031308 {
                    v * 12.92
                } else {
                    1.055 * v.powf(1.0 / 2.4) - 0.055
                }
        };
        let (r, g, b) = (linear(r), linear(g), linear(b));
        Rgb::new(
            gamma(1.2249401762805 * r - 0.2249401762805 * g),
            gamma(-0.042056961239 * r + 1.042056961239 * g),
            gamma(-0.0196375547643 * r - 0.0786360655012 * g + 1.0982736202656 * b),
        )
    } else {
        return None;
    };
    Some((color, alpha))
}

fn theme_name(theme: &Map<String, Value>, fallback: Option<&str>) -> String {
    let own = ["displayName", "name"]
        .iter()
        .filter_map(|key| theme.get(*key)?.as_str());
    // The name of a file, without its extension.
    let fallback = fallback.map(|name| name.rsplit_once('.').map_or(name, |(stem, _)| stem));
    own.chain(fallback)
        .map(humanize)
        .find(|name| !name.is_empty())
        .map_or_else(
            || DEFAULT_NAME.to_owned(),
            |name| cut_utf16(&name, MAX_NAME_UTF16),
        )
}

/// "night-owl_light" becomes "Night Owl Light"; a name with spaces stays as it is.
pub(super) fn humanize(raw: &str) -> String {
    let name: String = raw.trim().chars().filter(|c| !c.is_control()).collect();
    if name.contains(char::is_whitespace) || !name.contains(['-', '_', '.']) {
        return name;
    }
    name.split(['-', '_', '.'])
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect::<String>())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn cut_utf16(text: &str, max: usize) -> String {
    let mut units = 0;
    text.chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= max
        })
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// apps/web/src/themeIdFromName.ts.
fn theme_id_from_name(name: &str) -> String {
    let label = name.trim().to_lowercase();
    let mut id = String::new();
    for c in label.chars() {
        if c.is_ascii_alphanumeric() {
            id.push(c);
        } else if !id.is_empty() && !id.ends_with('-') {
            id.push('-');
        }
    }
    let id = id.trim_end_matches('-');
    let id = &id[..id.len().min(48)];
    if !id.is_empty() {
        return id.to_owned();
    }
    // Names without ASCII letters or digits still get their own stable id (FNV-1a over UTF-16).
    let mut hash = 2_166_136_261u32;
    for unit in label.encode_utf16() {
        hash = (hash ^ u32::from(unit)).wrapping_mul(16_777_619);
    }
    let mut digits = Vec::new();
    loop {
        digits.push(char::from_digit(hash % 36, 36).unwrap_or('0'));
        hash /= 36;
        if hash == 0 {
            break;
        }
    }
    format!("theme-{}", digits.iter().rev().collect::<String>())
}

/// JSON with comments and trailing commas, as VS Code writes theme files.
pub(super) fn parse_jsonc(source: &str) -> Option<Value> {
    let source = source.strip_prefix('\u{FEFF}').unwrap_or(source);
    let mut out = String::with_capacity(source.len());
    let mut chars = source.chars().peekable();
    // A comma waits here until something other than a closing bracket follows it.
    let mut comma = false;
    while let Some(c) = chars.next() {
        match c {
            '/' if chars.peek() == Some(&'/') => {
                chars.by_ref().find(|c| *c == '\n');
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut last = ' ';
                loop {
                    let next = chars.next()?;
                    if last == '*' && next == '/' {
                        break;
                    }
                    last = next;
                }
            }
            c if c.is_ascii_whitespace() => {}
            ',' if !comma => comma = true,
            _ => {
                if comma && !matches!(c, '}' | ']') {
                    out.push(',');
                } else if comma && out.ends_with(['{', '[']) {
                    return None;
                }
                comma = false;
                out.push(c);
                if c == '"' {
                    loop {
                        let next = chars.next()?;
                        out.push(next);
                        match next {
                            '"' => break,
                            '\\' => out.push(chars.next()?),
                            _ => {}
                        }
                    }
                } else if !matches!(c, '{' | '}' | '[' | ']' | ':' | ',') {
                    // A number or word ends at white space too: "1 2" must not become 12.
                    while let Some(next) =
                        chars.next_if(|c| !c.is_ascii_whitespace() && !"{}[]:,/\"".contains(*c))
                    {
                        out.push(next);
                    }
                    out.push(' ');
                }
            }
        }
    }
    if comma {
        return None;
    }
    serde_json::from_str(&out).ok()
}

#[cfg(test)]
#[path = "vscode_import_tests.rs"]
mod tests;
