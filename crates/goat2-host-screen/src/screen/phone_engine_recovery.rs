//! Screenshot-to-logical coordinate calibration, top-5 `@eN` candidate hints on
//! `ambiguous_selector` / `no_focused_field`, and a bounded secret-free `last_actions` ring.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::super::{Effect, PhoneCandidateHint, PhoneError, PhoneMethod};

/// Maximum entries retained per device in the secret-free `last_actions` ring buffer.
pub const MAX_LAST_PHONE_ACTIONS: usize = 10;

/// Maximum candidate `@eN` hints attached to `ambiguous_selector` / `no_focused_field` refusals.
pub const MAX_CANDIDATE_HINTS: usize = 5;

/// Maximum UTF-8 scalar characters preserved in a non-secret candidate hint label.
const MAX_HINT_LABEL_CHARS: usize = 48;

/// Secret-free summary of one executed phone engine action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LastPhoneAction {
    pub method: String,
    pub outcome: String,
    pub effect: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub redacted: bool,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ObserveCalibration {
    pub scale_x: f64,
    pub scale_y: f64,
}

#[derive(Debug, Clone)]
struct CachedElementHint {
    ref_id: String,
    role: String,
    label: String,
    enabled: bool,
    is_secure: bool,
}

#[derive(Debug, Default)]
pub(super) struct PhoneEngineDiagnostics {
    calibrations: Mutex<BTreeMap<String, ObserveCalibration>>,
    cached_hints: Mutex<BTreeMap<String, Vec<CachedElementHint>>>,
    last_actions: Mutex<BTreeMap<String, VecDeque<LastPhoneAction>>>,
}

impl PhoneEngineDiagnostics {
    pub(super) fn record_observe(
        &self,
        device_id: &str,
        value: &Value,
        image_bytes: Option<&[u8]>,
    ) {
        if let Some(cal) = compute_observe_calibration(value, image_bytes) {
            self.calibrations
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(device_id.to_owned(), cal);
        }
        if let Some(elements) = value.get("elements").and_then(Value::as_array) {
            let mut hints = Vec::with_capacity(elements.len().min(64));
            for el in elements {
                let Some(ref_id) = el
                    .get("elementRef")
                    .and_then(|r| r.get("refId"))
                    .or_else(|| el.get("refId"))
                    .or_else(|| el.get("ref"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| s.starts_with("@e"))
                else {
                    continue;
                };
                let is_secure = el
                    .get("isSecure")
                    .or_else(|| el.get("is_secure"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let role = el
                    .get("role")
                    .and_then(Value::as_str)
                    .unwrap_or("element")
                    .trim()
                    .to_owned();
                let enabled = el.get("enabled").and_then(Value::as_bool).unwrap_or(true);
                let label = if is_secure {
                    "[REDACTED:secure_field]".to_owned()
                } else {
                    truncate_label(
                        el.get("label")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .trim(),
                    )
                };
                hints.push(CachedElementHint {
                    ref_id: ref_id.to_owned(),
                    role,
                    label,
                    enabled,
                    is_secure,
                });
            }
            self.cached_hints
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(device_id.to_owned(), hints);
        }
    }

    /// Scales `(x, y)` from `"screenshot"` pixel space into logical device coordinates when
    /// `coordSpace` / `coord_space` is `"screenshot"`, or returns `(x, y)` unchanged for
    /// `"logical"` (default). Fails closed with `coord_space_uncalibrated` when `"screenshot"`
    /// is requested without a calibrated observation.
    pub(super) fn resolve_point(
        &self,
        device_id: &str,
        args: &Value,
        x: f64,
        y: f64,
    ) -> Result<(f64, f64), PhoneError> {
        let coord_space = args
            .get("coordSpace")
            .or_else(|| args.get("coord_space"))
            .and_then(Value::as_str)
            .map(str::trim);
        match coord_space {
            None | Some("logical") | Some("points") => Ok((x, y)),
            Some("screenshot") => {
                let cal = self
                    .calibrations
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(device_id)
                    .copied();
                let Some(cal) = cal else {
                    return Err(super::refusals::refusal("coord_space_uncalibrated"));
                };
                let lx = x / cal.scale_x;
                let ly = y / cal.scale_y;
                if !lx.is_finite() || !ly.is_finite() {
                    return Err(super::support::invalid_arg(
                        "Scaled screenshot coordinates must be finite.",
                    ));
                }
                Ok((lx, ly))
            }
            Some(_) => Err(super::support::invalid_arg(
                "coordSpace must be 'logical' or 'screenshot'.",
            )),
        }
    }

    /// Attaches up to top-5 `@eN` candidate hints onto `ambiguous_selector` or `no_focused_field`
    /// refusals without ever disclosing secret field values.
    pub(super) fn enrich_error_candidates(&self, device_id: &str, err: PhoneError) -> PhoneError {
        let raw_code = err
            .raw_code()
            .map(|c| c.as_str())
            .unwrap_or_else(|| err.code());
        let focus_inputs_only = match raw_code {
            "no_focused_field" => true,
            "ambiguous_selector" => false,
            _ => return err,
        };
        let hints = self
            .cached_hints
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(device_id)
            .cloned()
            .unwrap_or_default();
        if hints.is_empty() {
            return err;
        }
        let candidates = pick_top_candidates(&hints, focus_inputs_only);
        if candidates.is_empty() {
            err
        } else {
            err.with_candidates(candidates)
        }
    }

    /// Records one completed or refused action in the per-device secret-free ring (last 10).
    /// Secret fills (`phone_fill_secret`, `phone_fill_login`) are strictly redacted and never
    /// store handles, usernames, passwords, or typed text.
    pub(super) fn record_action(
        &self,
        device_id: &str,
        method: PhoneMethod,
        outcome: &str,
        effect: Effect,
        code: Option<&str>,
    ) {
        let redacted = matches!(
            method,
            PhoneMethod::PhoneFillSecret
                | PhoneMethod::PhoneFillLogin
                | PhoneMethod::PhoneType
                | PhoneMethod::PhoneClipboard
                | PhoneMethod::PhoneOpenUrl
                | PhoneMethod::PhoneFiles
        );
        let effect_str = match effect {
            Effect::NotSent => "not_sent",
            Effect::Started => "started",
            Effect::Unknown => "unknown",
        };
        let entry = LastPhoneAction {
            method: method.wire_name().to_owned(),
            outcome: outcome.to_owned(),
            effect: effect_str.to_owned(),
            code: code.map(str::to_owned),
            redacted,
        };
        let mut map = self.last_actions.lock().unwrap_or_else(|e| e.into_inner());
        let ring = map.entry(device_id.to_owned()).or_default();
        while ring.len() >= MAX_LAST_PHONE_ACTIONS {
            ring.pop_front();
        }
        ring.push_back(entry);
    }

    pub(super) fn last_actions_for(&self, device_id: &str) -> Vec<LastPhoneAction> {
        self.last_actions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(device_id)
            .map(|ring| ring.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub(super) fn attach_last_actions(&self, device_id: &str, value: &mut Value) {
        let actions = self.last_actions_for(device_id);
        if actions.is_empty() {
            return;
        }
        if let Some(obj) = value.as_object_mut() {
            obj.insert("lastActions".into(), json!(actions));
        }
    }
}

fn compute_observe_calibration(
    value: &Value,
    image_bytes: Option<&[u8]>,
) -> Option<ObserveCalibration> {
    let logical = super::super::observe_image::extract_logical_viewport(value);
    // A reply without a picture because nothing changed names the size of the picture the caller has.
    // Its points count in that one, whatever another caller's observation calibrated since.
    let kept_side = |key: &str| {
        let side = value.get(key)?.as_u64()?;
        u32::try_from(side).ok().filter(|side| *side > 0)
    };
    let image_dims = match image_bytes {
        Some(bytes) => super::super::observe_image::image_pixel_dimensions(bytes),
        None if value.get("unchanged") == Some(&Value::Bool(true)) => {
            kept_side("imageWidth").zip(kept_side("imageHeight"))
        }
        None => None,
    };
    if let (Some((lw, lh)), Some((iw, ih))) = (logical, image_dims) {
        let sx = f64::from(iw) / lw;
        let sy = f64::from(ih) / lh;
        if sx.is_finite() && sy.is_finite() && sx > 0.0 && sy > 0.0 {
            return Some(ObserveCalibration {
                scale_x: sx,
                scale_y: sy,
            });
        }
    }
    if let Some(sf) = value
        .get("scaleFactor")
        .or_else(|| value.get("scale_factor"))
        .and_then(Value::as_f64)
        .filter(|s| s.is_finite() && *s > 0.0)
    {
        let img_scale = value
            .get("imageScale")
            .and_then(Value::as_f64)
            .filter(|s| s.is_finite() && *s > 0.0)
            .unwrap_or(1.0);
        let eff = sf * img_scale;
        if eff.is_finite() && eff > 0.0 {
            return Some(ObserveCalibration {
                scale_x: eff,
                scale_y: eff,
            });
        }
    }
    None
}

fn is_input_role(role: &str) -> bool {
    let lower = role.to_ascii_lowercase();
    lower.contains("text_field")
        || lower.contains("textfield")
        || lower.contains("edit_text")
        || lower.contains("edittext")
        || lower.contains("search")
        || lower.contains("input")
        || lower.contains("secure")
}

fn is_interactive_hint_role(role: &str) -> bool {
    let lower = role.to_ascii_lowercase();
    is_input_role(&lower)
        || lower.contains("button")
        || lower.contains("link")
        || lower.contains("tab")
        || lower.contains("switch")
        || lower.contains("check")
        || lower.contains("cell")
}

fn pick_top_candidates(
    hints: &[CachedElementHint],
    focus_inputs_only: bool,
) -> Vec<PhoneCandidateHint> {
    let mut scored: Vec<(u8, usize, &CachedElementHint)> = hints
        .iter()
        .enumerate()
        .filter(|(_, h)| h.enabled)
        .filter_map(|(idx, h)| {
            let rank = if focus_inputs_only {
                if is_input_role(&h.role) {
                    if h.is_secure { 1 } else { 0 }
                } else {
                    return None;
                }
            } else if is_interactive_hint_role(&h.role) {
                0
            } else if !h.label.is_empty() {
                1
            } else {
                2
            };
            Some((rank, idx, h))
        })
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(MAX_CANDIDATE_HINTS)
        .map(|(_, _, h)| PhoneCandidateHint {
            ref_id: h.ref_id.clone(),
            role: h.role.clone(),
            label: h.label.clone(),
        })
        .collect()
}

fn truncate_label(raw: &str) -> String {
    if raw.chars().count() <= MAX_HINT_LABEL_CHARS {
        return raw.to_owned();
    }
    let mut out: String = raw.chars().take(MAX_HINT_LABEL_CHARS).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod unchanged_calibration_tests {
    use super::*;

    /// Two callers share a phone. The one whose screenshot did not change taps in the pixels of the
    /// picture it has, although the other one's larger picture was measured in between.
    #[test]
    fn an_unchanged_screenshot_measures_points_by_the_picture_the_caller_has() {
        let png = |width: u32, height: u32| {
            let mut out = Vec::new();
            image::RgbImage::new(width, height)
                .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
                .unwrap();
            out
        };
        let engine = PhoneEngineDiagnostics::default();
        let viewport = json!({"viewportWidth": 100.0, "viewportHeight": 200.0});
        let tap = || {
            engine
                .resolve_point("p", &json!({"coordSpace": "screenshot"}), 50.0, 100.0)
                .unwrap()
        };
        engine.record_observe("p", &viewport, Some(&png(50, 100)));
        assert_eq!(tap(), (100.0, 200.0));
        engine.record_observe("p", &viewport, Some(&png(200, 400)));
        assert_eq!(tap(), (25.0, 50.0));
        let mut unchanged = viewport.clone();
        unchanged["unchanged"] = json!(true);
        unchanged["imageWidth"] = json!(50);
        unchanged["imageHeight"] = json!(100);
        engine.record_observe("p", &unchanged, None);
        assert_eq!(tap(), (100.0, 200.0));
    }
}
