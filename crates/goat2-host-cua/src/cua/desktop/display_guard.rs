//! Strictly public macOS Stage Manager and `<1280pt` logical display width guard.
//!
//! Uses only public CoreFoundation (`CFPreferencesCopyAppValue("GloballyEnabled",
//! "com.apple.WindowManager")`) and public CoreGraphics (`CGGetActiveDisplayList` +
//! `CGDisplayBounds`) APIs on macOS, behind an injectable [DisplayLayoutProbe] trait so unit
//! tests and CI runs stay 100% deterministic.

use super::frames::Rect;
use crate::cua::screen_error::{ScreenRunError, fail};
use serde_json::{Value, json};

/// Minimum recommended logical display width in points for reliable desktop CUA layout.
pub const MIN_RECOMMENDED_WIDTH_PT: f64 = 1280.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayBoundsInfo {
    pub display_id: u32,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub is_main: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayLayoutAssessment {
    pub stage_manager_enabled: bool,
    pub display_width_pt: u32,
    pub display_height_pt: u32,
    pub below_min_width_1280: bool,
    pub warnings: Vec<String>,
}

impl DisplayLayoutAssessment {
    pub fn is_ok(&self) -> bool {
        self.warnings.is_empty()
    }

    /// Returns a fail-closed pre-dispatch refusal when strict layout enforcement is opted in.
    pub fn strict_refusal(&self) -> Option<ScreenRunError> {
        if self.stage_manager_enabled {
            return Some(fail(
                "stage_manager_active",
                "macOS Stage Manager is enabled, which shrinks and repositions background windows. Turn off Stage Manager in System Settings > Desktop & Dock to continue reliably.",
            ));
        }
        if self.below_min_width_1280 {
            return Some(fail(
                "display_too_narrow",
                "Target display logical width is below 1280pt, where desktop apps collapse controls. Increase display resolution to at least 1280pt wide or move the window to a wider display.",
            ));
        }
        None
    }

    pub fn to_json(&self) -> Value {
        json!({
            "stageManagerEnabled": self.stage_manager_enabled,
            "displayWidthPt": self.display_width_pt,
            "displayHeightPt": self.display_height_pt,
            "belowMinWidth1280": self.below_min_width_1280,
            "status": if self.is_ok() { "ok" } else { "warn" },
            "warnings": self.warnings,
        })
    }
}

/// Injectable probe for reading Stage Manager status and active display logical bounds.
pub trait DisplayLayoutProbe: Send + Sync {
    fn stage_manager_enabled(&self) -> bool;
    fn active_displays(&self) -> Vec<DisplayBoundsInfo>;
}

/// Selects the display intersecting `window_bounds` by largest overlap area, falling back to main.
pub fn display_for_window(
    window_bounds: Option<Rect>,
    displays: &[DisplayBoundsInfo],
) -> Option<DisplayBoundsInfo> {
    if displays.is_empty() {
        return None;
    }
    if let Some(win) = window_bounds
        && win.w.is_finite()
        && win.h.is_finite()
        && win.w > 0.0
        && win.h > 0.0
    {
        let mut best: Option<(DisplayBoundsInfo, f64)> = None;
        for &d in displays {
            let ix1 = win.x.max(d.x);
            let iy1 = win.y.max(d.y);
            let ix2 = (win.x + win.w).min(d.x + d.width);
            let iy2 = (win.y + win.h).min(d.y + d.height);
            let area = (ix2 - ix1).max(0.0) * (iy2 - iy1).max(0.0);
            if area > 0.0 && best.is_none_or(|(_, best_area)| area > best_area) {
                best = Some((d, area));
            }
        }
        if let Some((d, _)) = best {
            return Some(d);
        }
    }
    displays
        .iter()
        .copied()
        .find(|d| d.is_main)
        .or_else(|| displays.first().copied())
}

/// Pure evaluation of Stage Manager and `<1280pt` logical display width guards.
pub fn assess_display_layout(
    stage_manager_enabled: bool,
    displays: &[DisplayBoundsInfo],
    window_bounds: Option<Rect>,
) -> DisplayLayoutAssessment {
    let target = display_for_window(window_bounds, displays);
    let display_width_pt = target.map_or(0, |d| d.width.floor().max(0.0) as u32);
    let display_height_pt = target.map_or(0, |d| d.height.floor().max(0.0) as u32);
    let below_min_width_1280 = target.is_some_and(|d| d.width < MIN_RECOMMENDED_WIDTH_PT);

    let mut warnings = Vec::new();
    if stage_manager_enabled {
        warnings.push(
            "Stage Manager is active on macOS; background windows may shift or collapse into thumbnails."
                .to_owned(),
        );
    }
    if below_min_width_1280 {
        warnings.push(format!(
            "Target display logical width ({display_width_pt}pt) is below 1280pt; app toolbars and layouts may collapse."
        ));
    }

    DisplayLayoutAssessment {
        stage_manager_enabled,
        display_width_pt,
        display_height_pt,
        below_min_width_1280,
        warnings,
    }
}

/// Evaluates the display layout using `probe`.
pub fn probe_display_layout(
    probe: &dyn DisplayLayoutProbe,
    window_bounds: Option<Rect>,
) -> DisplayLayoutAssessment {
    assess_display_layout(
        probe.stage_manager_enabled(),
        &probe.active_displays(),
        window_bounds,
    )
}

/// Safe no-op probe used in tests or non-macOS hosts.
#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultOkDisplayProbe;

impl DisplayLayoutProbe for DefaultOkDisplayProbe {
    fn stage_manager_enabled(&self) -> bool {
        false
    }

    fn active_displays(&self) -> Vec<DisplayBoundsInfo> {
        vec![DisplayBoundsInfo {
            display_id: 1,
            x: 0.0,
            y: 0.0,
            width: 1440.0,
            height: 900.0,
            is_main: true,
        }]
    }
}

/// Live OS probe: public CoreFoundation + CoreGraphics on macOS; non-blocking ok default elsewhere.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemDisplayLayoutProbe;

#[cfg(target_os = "macos")]
impl DisplayLayoutProbe for SystemDisplayLayoutProbe {
    fn stage_manager_enabled(&self) -> bool {
        macos::read_stage_manager_enabled()
    }

    fn active_displays(&self) -> Vec<DisplayBoundsInfo> {
        macos::read_active_displays()
    }
}

#[cfg(not(target_os = "macos"))]
impl DisplayLayoutProbe for SystemDisplayLayoutProbe {
    fn stage_manager_enabled(&self) -> bool {
        false
    }

    fn active_displays(&self) -> Vec<DisplayBoundsInfo> {
        Vec::new()
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::DisplayBoundsInfo;
    use std::ffi::{c_char, c_void};

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGSize {
        width: f64,
        height: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFPreferencesCopyAppValue(
            key: *const c_void,
            application_id: *const c_void,
        ) -> *const c_void;
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            c_str: *const c_char,
            encoding: u32,
        ) -> *const c_void;
        fn CFGetTypeID(cf: *const c_void) -> usize;
        fn CFBooleanGetTypeID() -> usize;
        fn CFBooleanGetValue(boolean: *const c_void) -> bool;
        fn CFNumberGetTypeID() -> usize;
        fn CFNumberGetValue(number: *const c_void, the_type: isize, value_ptr: *mut c_void)
        -> bool;
        fn CFRelease(cf: *const c_void);
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGGetActiveDisplayList(
            max_displays: u32,
            active_displays: *mut u32,
            display_count: *mut u32,
        ) -> i32;
        fn CGMainDisplayID() -> u32;
        fn CGDisplayBounds(display: u32) -> CGRect;
    }

    pub(super) fn read_stage_manager_enabled() -> bool {
        // SAFETY: public CoreFoundation preference lookup with balanced CFRelease.
        unsafe {
            let key = CFStringCreateWithCString(
                std::ptr::null(),
                c"GloballyEnabled".as_ptr(),
                K_CF_STRING_ENCODING_UTF8,
            );
            let app = CFStringCreateWithCString(
                std::ptr::null(),
                c"com.apple.WindowManager".as_ptr(),
                K_CF_STRING_ENCODING_UTF8,
            );
            if key.is_null() || app.is_null() {
                if !key.is_null() {
                    CFRelease(key);
                }
                if !app.is_null() {
                    CFRelease(app);
                }
                return false;
            }
            let val = CFPreferencesCopyAppValue(key, app);
            CFRelease(key);
            CFRelease(app);
            if val.is_null() {
                return false;
            }
            let tid = CFGetTypeID(val);
            let enabled = if tid == CFBooleanGetTypeID() {
                CFBooleanGetValue(val)
            } else if tid == CFNumberGetTypeID() {
                let mut n: i64 = 0;
                // kCFNumberSInt64Type = 4
                CFNumberGetValue(val, 4, (&raw mut n).cast()) && n != 0
            } else {
                false
            };
            CFRelease(val);
            enabled
        }
    }

    pub(super) fn read_active_displays() -> Vec<DisplayBoundsInfo> {
        // SAFETY: public CoreGraphics display list and bounds APIs.
        unsafe {
            let mut ids = [0u32; 32];
            let mut count: u32 = 0;
            if CGGetActiveDisplayList(32, ids.as_mut_ptr(), &raw mut count) != 0 || count == 0 {
                return Vec::new();
            }
            let main_id = CGMainDisplayID();
            ids.iter()
                .take((count as usize).min(32))
                .filter_map(|&id| {
                    let r = CGDisplayBounds(id);
                    (r.size.width.is_finite()
                        && r.size.height.is_finite()
                        && r.size.width > 0.0
                        && r.size.height > 0.0)
                        .then_some(DisplayBoundsInfo {
                            display_id: id,
                            x: r.origin.x,
                            y: r.origin.y,
                            width: r.size.width,
                            height: r.size.height,
                            is_main: id == main_id,
                        })
                })
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_target_window_display_and_stage_manager() {
        let displays = vec![
            DisplayBoundsInfo {
                display_id: 1,
                x: 0.0,
                y: 0.0,
                width: 1728.0,
                height: 1117.0,
                is_main: true,
            },
            DisplayBoundsInfo {
                display_id: 2,
                x: 1728.0,
                y: 0.0,
                width: 1024.0,
                height: 768.0,
                is_main: false,
            },
        ];

        // Window on wide main display: ok even though secondary is <1280pt.
        let on_main = assess_display_layout(
            false,
            &displays,
            Some(Rect {
                x: 100.0,
                y: 100.0,
                w: 800.0,
                h: 600.0,
            }),
        );
        assert!(on_main.is_ok());
        assert!(!on_main.below_min_width_1280);
        assert_eq!(on_main.display_width_pt, 1728);
        assert!(on_main.strict_refusal().is_none());

        // Window on narrow secondary display: warns & strict refuses.
        let on_narrow = assess_display_layout(
            false,
            &displays,
            Some(Rect {
                x: 1800.0,
                y: 50.0,
                w: 600.0,
                h: 400.0,
            }),
        );
        assert!(on_narrow.below_min_width_1280);
        assert_eq!(
            on_narrow.strict_refusal().unwrap().code,
            "display_too_narrow"
        );

        // Stage Manager enabled: warns & strict refuses.
        let stage = assess_display_layout(true, &displays, None);
        assert!(stage.stage_manager_enabled);
        assert_eq!(stage.strict_refusal().unwrap().code, "stage_manager_active");
    }
}
