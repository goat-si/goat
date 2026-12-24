//! The color math of theme import, step for step as the web client does it (apps/web/src/themePalette.ts), so a
//! theme looks the same whichever side converted it. Colors travel between steps as OKLCH rounded to 6 decimals
//! (hue 3), as they do there.

use goat2_contracts::{AppearanceThemeColors, THEME_COLOR_ROLES};

/// sRGB, 0 to 255, not rounded.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Rgb {
    pub r: f64,
    pub g: f64,
    pub b: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Oklch {
    l: f64,
    c: f64,
    h: f64,
}

/// The luminance at which black and white text have the same contrast.
const MIDDLE_LUMINANCE: f64 = 0.179;

impl Rgb {
    pub(super) const BLACK: Self = Self::new(0.0, 0.0, 0.0);
    pub(super) const WHITE: Self = Self::new(255.0, 255.0, 255.0);

    pub(super) const fn new(r: f64, g: f64, b: f64) -> Self {
        Self { r, g, b }
    }

    fn map(self, f: impl Fn(f64) -> f64) -> Self {
        Self::new(f(self.r), f(self.g), f(self.b))
    }

    pub(super) fn mix(self, over: Self, amount: f64) -> Self {
        let mix = |a: f64, b: f64| a + (b - a) * amount;
        Self::new(
            mix(self.r, over.r),
            mix(self.g, over.g),
            mix(self.b, over.b),
        )
    }

    pub(super) fn rounded(self) -> Self {
        // As Math.round: halves go up.
        self.map(|c| (c + 0.5).floor().clamp(0.0, 255.0))
    }

    pub(super) fn hex(self) -> String {
        let c = self.rounded();
        format!("#{:02x}{:02x}{:02x}", c.r as u8, c.g as u8, c.b as u8)
    }

    /// WCAG relative luminance, with the 0.03928 threshold the web client uses.
    pub(super) fn luminance(self) -> f64 {
        let c = self.map(|c| {
            let c = c / 255.0;
            if c <= 0.03928 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b
    }

    pub(super) fn is_dark(self) -> bool {
        self.luminance() < MIDDLE_LUMINANCE
    }

    pub(super) fn contrast(self, other: Self) -> f64 {
        let (a, b) = (self.luminance(), other.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    fn oklch(self) -> Oklch {
        let c = self.map(|c| {
            let c = c / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        });
        let l = (0.4122214708 * c.r + 0.5363325363 * c.g + 0.0514459929 * c.b).cbrt();
        let m = (0.2119034982 * c.r + 0.6806995451 * c.g + 0.1073969566 * c.b).cbrt();
        let s = (0.0883024619 * c.r + 0.2817188376 * c.g + 0.6299787005 * c.b).cbrt();
        let a = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s;
        let b = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s;
        Oklch {
            l: 0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
            c: a.hypot(b),
            h: b.atan2(a).to_degrees(),
        }
    }

    /// The color after it was written down as OKLCH and read back, as every derived color is.
    fn stored(self) -> Self {
        self.oklch().stored()
    }
}

impl Oklch {
    fn linear(self) -> Rgb {
        let (a, b) = {
            let h = self.h.to_radians();
            (self.c * h.cos(), self.c * h.sin())
        };
        let l = (self.l + 0.3963377774 * a + 0.2158037573 * b).powi(3);
        let m = (self.l - 0.1055613458 * a - 0.0638541728 * b).powi(3);
        let s = (self.l - 0.0894841775 * a - 1.291485548 * b).powi(3);
        Rgb::new(
            4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
            -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
            -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
        )
    }

    /// The same color with as much chroma as sRGB can show.
    fn in_gamut(self) -> Self {
        let fits = |c: f64| {
            let rgb = Self { c, ..self }.linear();
            [rgb.r, rgb.g, rgb.b]
                .iter()
                .all(|v| (-0.0001..=1.0001).contains(v))
        };
        if fits(self.c) {
            return self;
        }
        let (mut low, mut high) = (0.0, self.c);
        let resolution = 0.000001f64;
        let steps = (self.c.max(resolution).log2() - resolution.log2())
            .ceil()
            .max(1.0) as u32;
        for _ in 0..steps {
            let mid = (low + high) / 2.0;
            if fits(mid) {
                low = mid;
            } else {
                high = mid;
            }
        }
        Self { c: low, ..self }
    }

    fn rgb(self) -> Rgb {
        self.in_gamut()
            .linear()
            .map(|c| {
                let c = if c <= 0.0031308 {
                    c * 12.92
                } else {
                    1.055 * c.powf(1.0 / 2.4) - 0.055
                };
                c.clamp(0.0, 1.0) * 255.0
            })
            .rounded()
    }

    fn stored(self) -> Rgb {
        let color = self.in_gamut();
        let round = |v: f64, scale: f64| (v * scale).round() / scale;
        Self {
            l: round(color.l, 1e6),
            c: round(color.c, 1e6),
            h: if color.c < 0.0000005 {
                0.0
            } else {
                round(color.h.rem_euclid(360.0), 1e3)
            },
        }
        .rgb()
    }

    /// The nearest lightness at which the color has the asked contrast; the hue stays.
    fn readable_on(self, surface: Rgb, min: f64, lighter: bool) -> Self {
        if self.rgb().contrast(surface) >= min {
            return self;
        }
        let (mut low, mut high) = if lighter {
            (self.l, 1.0)
        } else {
            (0.0, self.l)
        };
        for _ in 0..18 {
            let mid = (low + high) / 2.0;
            let enough = Self { l: mid, ..self }.rgb().contrast(surface) >= min;
            if enough == lighter {
                high = mid;
            } else {
                low = mid;
            }
        }
        Self {
            l: if lighter { high } else { low },
            ..self
        }
    }
}

/// The color itself when it reads on the surface, else a lighter or darker one of the same hue.
pub(super) fn readable_color_on(color: Rgb, surface: Rgb, min: f64) -> Rgb {
    if color.contrast(surface) >= min {
        return color;
    }
    color
        .oklch()
        .readable_on(surface, min, surface.is_dark())
        .rgb()
}

/// White or black tinted ink, or plain white or black where the tint is not readable.
fn readable_ink(background: Rgb) -> Rgb {
    let light = Rgb::new(255.0, 250.0, 255.0);
    let dark = Rgb::new(36.0, 21.0, 35.0);
    let pick = |a: Rgb, b: Rgb| {
        if background.contrast(a) >= background.contrast(b) {
            a
        } else {
            b
        }
    };
    let tinted = pick(light, dark);
    if background.contrast(tinted) >= 4.5 {
        tinted
    } else {
        pick(Rgb::WHITE, Rgb::BLACK)
    }
}

/// The text moved as far towards the background as the contrast allows.
fn softened_text(background: Rgb, text: Rgb, min: f64) -> Rgb {
    let mut readable = text;
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..12 {
        let amount = (low + high) / 2.0;
        let candidate = text.mix(background, amount);
        if candidate.contrast(background) >= min {
            readable = candidate;
            low = amount;
        } else {
            high = amount;
        }
    }
    readable
}

fn muted_text(background: Rgb, text: Rgb) -> Rgb {
    softened_text(
        background,
        text,
        if background.is_dark() { 5.082 } else { 4.705 },
    )
}

/// Every role, derived from a background and an accent (createVividThemeColors).
pub(super) struct Palette {
    colors: Vec<(&'static str, Rgb)>,
}

impl Palette {
    pub(super) fn derive(canvas: Rgb, accent: Rgb) -> Self {
        let base = canvas.oklch();
        let tone = accent.oklch();
        let dark = canvas.is_dark();
        let either = |on_dark: f64, on_light: f64| if dark { on_dark } else { on_light };
        let hue = if tone.c < 0.02 { base.h } else { tone.h };
        let tint = (tone.c * 0.22).clamp(0.008, 0.045);
        let step = |delta: f64, c: f64| Oklch {
            l: (base.l + either(delta, -delta)).clamp(0.05, 0.98),
            c,
            h: hue,
        };
        let vivid = |max: f64, share: f64| (tone.c * share).min(max);

        let text_tone = Oklch {
            l: either(0.95, 0.2),
            c: vivid(0.035, 0.25),
            h: hue,
        };
        let text = text_tone.readable_on(canvas, 7.0, dark).rgb();
        let ink_on = |surface: Oklch| text_tone.readable_on(surface.rgb(), 4.6, dark).stored();
        let muted_ink = muted_text(canvas, text).stored();

        let action = Oklch {
            l: (tone.l + either(0.06, -0.02)).clamp(0.35, 0.85),
            c: (tone.c * 0.9).max(0.06),
            h: (hue + 50.0).rem_euclid(360.0),
        };
        let action_hover = Oklch {
            l: action.l + either(0.06, -0.06),
            ..action
        };
        let sidebar = step(0.045, tint * 1.4);
        let raised = step(0.05, tint);
        let secondary = step(either(0.1, 0.06), vivid(0.09, 0.5));
        let muted = step(either(0.06, 0.04), vivid(0.06, 0.35));
        let accent_surface = step(either(0.13, 0.08), vivid(0.11, 0.55));
        let message = step(either(0.16, 0.1), vivid(0.13, 0.6));
        let update = step(either(0.14, 0.09), vivid(0.12, 0.55));
        let found = step(0.22, tone.c.min(0.12)).rgb();
        let found_active = step(0.4, tone.c.min(0.18)).rgb();
        let status = StatusColors::on(canvas);

        let (canvas_role, text_role, accent_role) =
            (canvas.stored(), text.stored(), accent.stored());
        Self {
            colors: vec![
                ("canvas", canvas_role),
                ("chrome", canvas_role),
                ("toolbar", canvas_role),
                ("toolbarForeground", text_role),
                (
                    "toolbarBorder",
                    step(either(0.14, 0.1), vivid(0.08, 0.4)).stored(),
                ),
                (
                    "toolbarControl",
                    step(either(0.09, 0.05), tint * 1.3).stored(),
                ),
                ("toolbarControlForeground", text_role),
                (
                    "toolbarControlHover",
                    step(either(0.14, 0.09), tint * 1.6).stored(),
                ),
                ("surface", step(0.015, tint).stored()),
                ("surfaceRaised", raised.stored()),
                ("surfaceOverlay", step(0.075, tint).stored()),
                ("text", text_role),
                ("textMuted", muted_ink),
                (
                    "border",
                    step(either(0.16, 0.12), vivid(0.07, 0.35)).stored(),
                ),
                ("input", step(either(0.21, 0.16), vivid(0.08, 0.4)).stored()),
                ("focus", accent_role),
                ("accent", accent_role),
                ("accentForeground", readable_ink(accent).stored()),
                ("secondary", secondary.stored()),
                ("secondaryForeground", ink_on(secondary)),
                ("muted", muted.stored()),
                (
                    "mutedForeground",
                    softened_text(muted.rgb(), text, 4.6).stored(),
                ),
                (
                    "placeholder",
                    softened_text(raised.rgb(), text, 4.6).stored(),
                ),
                ("secondaryLabel", muted_ink),
                ("iconMuted", muted_ink),
                ("error", status.error.0),
                ("errorForeground", status.error.1),
                ("errorSurface", status.error.2),
                ("warning", status.warning.0),
                ("warningForeground", status.warning.1),
                ("warningSurface", status.warning.2),
                ("update", accent_role),
                ("updateForeground", ink_on(update)),
                ("updateSurface", update.stored()),
                ("accentSurface", accent_surface.stored()),
                ("accentSurfaceForeground", ink_on(accent_surface)),
                ("messageSurface", message.stored()),
                ("messageForeground", ink_on(message)),
                ("messageAction", action.rgb().stored()),
                (
                    "messageActionForeground",
                    readable_ink(action.rgb()).stored(),
                ),
                ("messageActionHover", action_hover.stored()),
                ("codeBackground", step(0.035, tint * 0.8).stored()),
                ("codeForeground", text_role),
                ("searchMatchBackground", found.stored()),
                ("searchMatchForeground", readable_ink(found).stored()),
                ("searchMatchActiveBackground", found_active.stored()),
                (
                    "searchMatchActiveForeground",
                    readable_ink(found_active).stored(),
                ),
                ("sidebar", sidebar.stored()),
                ("sidebarForeground", ink_on(sidebar)),
                (
                    "sidebarMutedForeground",
                    muted_text(sidebar.rgb(), text).stored(),
                ),
                (
                    "sidebarControlSurface",
                    step(either(0.1, 0.07), tint * 1.5).stored(),
                ),
                (
                    "sidebarRowHover",
                    step(either(0.08, 0.06), vivid(0.08, 0.45)).stored(),
                ),
                (
                    "sidebarRowActive",
                    step(either(0.12, 0.09), vivid(0.1, 0.55)).stored(),
                ),
                (
                    "sidebarRowSelected",
                    step(either(0.14, 0.1), vivid(0.11, 0.6)).stored(),
                ),
                (
                    "sidebarBorder",
                    step(either(0.17, 0.12), vivid(0.08, 0.4)).stored(),
                ),
                ("terminalBackground", canvas_role),
                ("terminalForeground", text_role),
                ("terminalCursor", accent_role),
                (
                    "terminalSelection",
                    step(either(0.18, 0.12), vivid(0.12, 0.55)).stored(),
                ),
                ("terminalScrollbar", step(either(0.22, 0.16), tint).stored()),
                (
                    "terminalScrollbarHover",
                    step(either(0.3, 0.22), tint).stored(),
                ),
            ],
        }
    }

    pub(super) fn get(&self, role: &str) -> Rgb {
        self.colors
            .iter()
            .find(|(name, _)| *name == role)
            .map_or(Rgb::BLACK, |(_, color)| *color)
    }

    /// Replaces a role. An unknown role is a bug here, caught by the golden vectors.
    pub(super) fn set(&mut self, role: &str, color: Rgb) {
        debug_assert!(THEME_COLOR_ROLES.contains(&role), "{role}");
        if let Some(slot) = self.colors.iter_mut().find(|(name, _)| *name == role) {
            slot.1 = color.stored();
        }
    }

    pub(super) fn into_colors(self) -> AppearanceThemeColors {
        self.colors
            .into_iter()
            .map(|(role, color)| (role.to_owned(), color.hex()))
            .collect()
    }
}

/// Fill, text and surface.
type Status = (Rgb, Rgb, Rgb);

struct StatusColors {
    error: Status,
    warning: Status,
}

impl StatusColors {
    fn on(canvas: Rgb) -> Self {
        let dark = canvas.is_dark();
        let status = |fill: Rgb, ink: Rgb| {
            let surface = canvas.mix(fill, if dark { 0.16 } else { 0.08 });
            (
                fill.stored(),
                ink.oklch().readable_on(surface, 4.6, dark).stored(),
                surface.stored(),
            )
        };
        let warning = Rgb::new(254.0, 154.0, 0.0);
        if dark {
            Self {
                error: status(Rgb::new(251.0, 65.0, 74.0), Rgb::new(255.0, 100.0, 103.0)),
                warning: status(warning, Rgb::new(255.0, 185.0, 0.0)),
            }
        } else {
            Self {
                error: status(Rgb::new(251.0, 44.0, 54.0), Rgb::new(193.0, 0.0, 7.0)),
                warning: status(warning, Rgb::new(187.0, 77.0, 0.0)),
            }
        }
    }
}
