//! Bounded per-thread non-secure phone element geometry cache for [`super`].

use super::*;

#[derive(Debug, Clone, Default)]
struct DeviceBindMeta {
    platform: Option<String>,
    scale_factor: Option<f64>,
    scale_estimated: bool,
}

#[derive(Debug, Clone)]
struct DeviceObserveEntry {
    snapshot_id: Option<String>,
    orientation: Option<String>,
    viewport: Option<(f64, f64)>,
    elements: HashMap<String, BoundingBox>,
}

/// Per-thread bounded cache of non-secure phone element geometry and viewport metadata.
/// Lives on `Bindings` and is cleared on every turn transition.
#[derive(Debug, Default)]
pub(crate) struct PhoneCursorCache {
    order: VecDeque<String>,
    meta: HashMap<String, DeviceBindMeta>,
    entries: HashMap<String, DeviceObserveEntry>,
}

fn normalize_device_key(device_id: &str) -> String {
    device_id.trim().to_ascii_uppercase()
}

fn valid_positive_pair(w: f64, h: f64) -> Option<(f64, f64)> {
    (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0).then_some((w, h))
}

fn extract_explicit_viewport(value: &Value) -> Option<(f64, f64)> {
    for (wk, hk) in [
        ("viewportWidth", "viewportHeight"),
        ("viewport_width", "viewport_height"),
        ("screenWidth", "screenHeight"),
        ("screen_width", "screen_height"),
        ("pointWidth", "pointHeight"),
        ("point_width", "point_height"),
    ] {
        if let (Some(w), Some(h)) = (
            value.get(wk).and_then(Value::as_f64),
            value.get(hk).and_then(Value::as_f64),
        ) && let Some(pair) = valid_positive_pair(w, h)
        {
            return Some(pair);
        }
    }
    for container in ["viewport", "screenSize", "screen_size", "geometry"] {
        let Some(obj) = value.get(container) else {
            continue;
        };
        for (wk, hk) in [
            ("pointWidth", "pointHeight"),
            ("point_width", "point_height"),
            ("width", "height"),
        ] {
            if let (Some(w), Some(h)) = (
                obj.get(wk).and_then(Value::as_f64),
                obj.get(hk).and_then(Value::as_f64),
            ) && let Some(pair) = valid_positive_pair(w, h)
            {
                return Some(pair);
            }
        }
    }
    None
}

fn parse_png_dimensions(bytes: &[u8]) -> Option<(f64, f64)> {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || &bytes[0..8] != PNG_SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    valid_positive_pair(f64::from(width), f64::from(height))
}

fn viewport_from_png(
    value: &Value,
    image: Option<&AppImage>,
    meta: Option<&DeviceBindMeta>,
) -> Option<(f64, f64)> {
    let img = image?;
    if img.mime_type != "image/png" {
        return None;
    }
    if value.get("imageReencoded").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let (img_w, img_h) = parse_png_dimensions(&img.bytes)?;
    let platform = value
        .get("platform")
        .and_then(Value::as_str)
        .or_else(|| meta.and_then(|m| m.platform.as_deref()))
        .map(str::to_ascii_lowercase);
    let bounds_in_pixels = value
        .get("boundsInPixels")
        .or_else(|| value.get("bounds_in_pixels"))
        .and_then(Value::as_bool);
    match platform.as_deref() {
        Some("physical_ios" | "ios_simulator") => {
            let m = meta?;
            if m.scale_estimated {
                return None;
            }
            let scale = m.scale_factor?;
            if !scale.is_finite() || scale <= 1.0 {
                return None;
            }
            valid_positive_pair(img_w / scale, img_h / scale)
        }
        Some("physical_android" | "android_emulator") => {
            let scale_is_one = meta
                .and_then(|m| m.scale_factor)
                .is_some_and(|s| s.is_finite() && s > 0.0 && s <= 1.0);
            if bounds_in_pixels == Some(true) || scale_is_one {
                Some((img_w, img_h))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn extract_element_ref_id(item: &Value) -> Option<&str> {
    let nested = item.get("elementRef").or_else(|| item.get("element_ref"));
    nested
        .and_then(|n| {
            n.get("refId")
                .or_else(|| n.get("ref_id"))
                .or_else(|| n.get("ref"))
        })
        .or_else(|| item.get("refId"))
        .or_else(|| item.get("ref_id"))
        .or_else(|| item.get("ref"))
        .or_else(|| item.get("id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn extract_element_bounds(item: &Value) -> Option<BoundingBox> {
    let b = item.get("bounds")?;
    let x = b.get("x")?.as_f64()?;
    let y = b.get("y")?.as_f64()?;
    let width = b.get("width")?.as_f64()?;
    let height = b.get("height")?.as_f64()?;
    if [x, y, width, height].iter().all(|v| v.is_finite()) && width > 0.0 && height > 0.0 {
        Some(BoundingBox {
            x,
            y,
            width,
            height,
        })
    } else {
        None
    }
}

impl PhoneCursorCache {
    fn touch_device_key(&mut self, key: &str) {
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
        }
        self.order.push_back(key.to_owned());
        while self.order.len() > MAX_CACHED_DEVICES {
            if let Some(evicted) = self.order.pop_front() {
                self.meta.remove(&evicted);
                self.entries.remove(&evicted);
            }
        }
    }

    /// Captures device platform and scale factor metadata from a `PhoneBind` reply.
    pub(crate) fn record_bind(&mut self, device_id: &str, reply_value: &Value) {
        let key = normalize_device_key(device_id);
        if key.is_empty() {
            return;
        }
        let device = reply_value.get("device").unwrap_or(reply_value);
        let platform = device
            .get("platform")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let scale_factor = device
            .get("scaleFactor")
            .or_else(|| device.get("scale_factor"))
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v > 0.0);
        let scale_estimated = device
            .get("scaleFactorEstimated")
            .or_else(|| device.get("scale_factor_estimated"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        self.touch_device_key(&key);
        self.meta.insert(
            key,
            DeviceBindMeta {
                platform,
                scale_factor,
                scale_estimated,
            },
        );
    }

    /// Fail-closed ingestion of a `PhoneObserve` reply.
    /// Purges cached geometry on any locked, curtained, secure, or malformed observation.
    pub(crate) fn ingest_observe(
        &mut self,
        device_id: &str,
        reply_value: &Value,
        image: Option<&AppImage>,
    ) -> ObservePrivacyOutcome {
        let key = normalize_device_key(device_id);
        if key.is_empty() {
            return ObservePrivacyOutcome::Unclean;
        }
        let locked = reply_value.get("locked").and_then(Value::as_bool);
        let secure_screen = reply_value
            .get("secureScreenDetected")
            .and_then(Value::as_bool);
        let curtain = reply_value
            .get("privacyCurtainActive")
            .and_then(Value::as_bool);
        let malformed = reply_value
            .get("elementsMalformed")
            .and_then(Value::as_bool);

        if locked == Some(true) {
            self.entries.remove(&key);
            return ObservePrivacyOutcome::Hide(CursorHideReason::ScreenLocked);
        }
        if secure_screen == Some(true) || curtain == Some(true) {
            self.entries.remove(&key);
            return ObservePrivacyOutcome::Hide(CursorHideReason::Private);
        }
        if locked != Some(false)
            || secure_screen != Some(false)
            || curtain != Some(false)
            || malformed == Some(true)
        {
            self.entries.remove(&key);
            return ObservePrivacyOutcome::Unclean;
        }

        let orientation = reply_value
            .get("orientation")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let prior_viewport = self.entries.get(&key).and_then(|prev| {
            if prev.orientation == orientation {
                prev.viewport
            } else {
                None
            }
        });
        let meta = self.meta.get(&key);
        let viewport = extract_explicit_viewport(reply_value)
            .or_else(|| viewport_from_png(reply_value, image, meta))
            .or(prior_viewport);

        let snapshot_id = reply_value
            .get("snapshotId")
            .or_else(|| reply_value.get("snapshot_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let mut elements = HashMap::new();
        if let Some(items) = reply_value.get("elements").and_then(Value::as_array) {
            for item in items {
                if elements.len() >= MAX_CACHED_ELEMENTS {
                    break;
                }
                let is_secure = item
                    .get("isSecure")
                    .or_else(|| item.get("is_secure"))
                    .and_then(Value::as_bool);
                if is_secure != Some(false) {
                    continue;
                }
                if let (Some(ref_id), Some(bounds)) =
                    (extract_element_ref_id(item), extract_element_bounds(item))
                {
                    elements.insert(ref_id.to_owned(), bounds);
                }
            }
        }

        self.touch_device_key(&key);
        self.entries.insert(
            key,
            DeviceObserveEntry {
                snapshot_id,
                orientation,
                viewport,
                elements,
            },
        );
        ObservePrivacyOutcome::Clean
    }

    pub(crate) fn purge_device(&mut self, device_id: &str) {
        let key = normalize_device_key(device_id);
        self.entries.remove(&key);
    }

    pub(crate) fn clear(&mut self) {
        self.order.clear();
        self.meta.clear();
        self.entries.clear();
    }

    pub(crate) fn viewport(&self, device_id: &str) -> Option<(f64, f64)> {
        self.entries
            .get(&normalize_device_key(device_id))
            .and_then(|entry| entry.viewport)
    }

    pub(crate) fn lookup_element(
        &self,
        device_id: &str,
        ref_id: &str,
        requested_snapshot: Option<&str>,
    ) -> Option<(BoundingBox, (f64, f64))> {
        let entry = self.entries.get(&normalize_device_key(device_id))?;
        if let Some(req_snap) = requested_snapshot
            && entry.snapshot_id.as_deref() != Some(req_snap)
        {
            return None;
        }
        let viewport = entry.viewport?;
        let bounds = *entry.elements.get(ref_id.trim())?;
        Some((bounds, viewport))
    }
}
