//! tab.annotatedScreenshot(): numbered boxes over the elements of one observation (Set-of-Mark).
//!
//! The image is the desktop's ordinary redacted capture (the same CaptureRedaction path as every
//! tab screenshot, never the raw debugger); the boxes are drawn here on the host after capture, so
//! nothing reaches the page and the numbers are exactly that observation's `[N]` numbers.

use super::observation::repeated_children;
use base64::Engine as _;
use image::{Rgba, RgbaImage};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

/// Most boxes drawn on one image.
const MAX_MARKS: usize = 300;
/// 3x5 digit glyphs, one row per u8 (low three bits, left to right = bit 2..0).
const DIGITS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b010, 0b010, 0b010],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];
const PALETTE: [[u8; 3]; 6] = [
    [230, 25, 75],
    [0, 130, 200],
    [245, 130, 48],
    [145, 30, 180],
    [60, 180, 75],
    [240, 50, 230],
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct CssBox {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

fn finite(object: Option<&Value>, key: &str) -> Option<f64> {
    object?.get(key)?.as_f64().filter(|n| n.is_finite())
}

/// The part of the page the picture shows, in the coordinates of the observation's bounds.
fn shown_area(shot: &Value, raw: &Value, css_width: f64, css_height: f64) -> CssBox {
    // The scroll offset the bounds include: none when they already count from the viewport.
    let scroll = raw.get("scroll");
    let visual = shot.get("visualViewport");
    let size = |key: &str, whole: f64| positive(visual, key).unwrap_or(whole);
    let offset = |axis: &str, visual_axis: &str| {
        finite(scroll, axis).unwrap_or(0.0) + finite(visual, visual_axis).unwrap_or(0.0)
    };
    CssBox {
        x: offset("x", "offsetX"),
        y: offset("y", "offsetY"),
        width: size("width", css_width),
        height: size("height", css_height),
    }
}

fn has_state(element: &Value, wanted: &str) -> bool {
    let states = element["states"].as_array();
    states.is_some_and(|states| states.iter().any(|state| state == wanted))
}

/// The layout viewport in the coordinates of the bounds: the backends judge what is off screen by it. None when a
/// zoomed capture gives only the visual viewport's size, as the direct browser's does.
fn layout_viewport(shot: &Value, raw: &Value, css_width: f64, css_height: f64) -> Option<CssBox> {
    let scroll = raw.get("scroll");
    let (width, height) = match zoomed_width(shot) {
        None => (css_width, css_height),
        Some(visual_width) => (
            positive(Some(shot), "cssWidth").filter(|width| *width > visual_width + 1.0)?,
            positive(Some(shot), "cssHeight")?,
        ),
    };
    Some(CssBox {
        x: finite(scroll, "x").unwrap_or(0.0),
        y: finite(scroll, "y").unwrap_or(0.0),
        width,
        height,
    })
}

/// Whether the boxes cannot be placed on the picture. The backends name the elements that are off screen from the real
/// scroll position; a box that says otherwise counts from another corner than `picture`. Only the main frame is
/// judged, whose elements only the viewport hides.
fn contradicts_picture(raw: &Value, picture: CssBox, layout: Option<CssBox>) -> bool {
    // A scrollbar may count as part of the picture, and boxes are rounded.
    const SCROLLBAR: f64 = 20.0;
    const ROUNDING: f64 = 2.0;
    let frames = raw["frames"].as_array().into_iter().flatten();
    let mut roots = frames.filter(|frame| frame["parentFrameId"].is_null());
    let Some(main) = roots.next().and_then(|frame| frame["frameId"].as_str()) else {
        return false;
    };
    let mut names_offscreen = false;
    let mut visible_outside = false;
    for element in raw["elements"].as_array().into_iter().flatten() {
        if element["frameId"] != main || !element["omitted"].is_null() {
            continue;
        }
        let Some(b) = bounds_of(element).filter(|b| b.width > 0.0 && b.height > 0.0) else {
            continue;
        };
        if has_state(element, "offscreen") {
            names_offscreen = true;
            if b.x + b.width > picture.x + ROUNDING
                && b.y + b.height > picture.y + ROUNDING
                && b.x < picture.x + picture.width - SCROLLBAR
                && b.y < picture.y + picture.height - SCROLLBAR
            {
                return true;
            }
        } else if let Some(layout) = layout {
            visible_outside |= b.x + b.width < layout.x - ROUNDING
                || b.y + b.height < layout.y - ROUNDING
                || b.x > layout.x + layout.width + SCROLLBAR
                || b.y > layout.y + layout.height + SCROLLBAR;
        }
    }
    // A backend that names no element off screen may not have judged at all.
    visible_outside && names_offscreen
}

fn bounds_of(element: &Value) -> Option<CssBox> {
    let bounds = element.get("bounds");
    Some(CssBox {
        x: finite(bounds, "x")?,
        y: finite(bounds, "y")?,
        width: finite(bounds, "width")?,
        height: finite(bounds, "height")?,
    })
}

/// The common part of two boxes; one side is not positive when there is none.
fn overlap(a: CssBox, b: CssBox) -> CssBox {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    CssBox {
        x,
        y,
        width: (a.x + a.width).min(b.x + b.width) - x,
        height: (a.y + a.height).min(b.y + b.height) - y,
    }
}

/// The boxes of a raw desktop observation's elements inside `area`, counted from its corner and numbered as a
/// full observation numbers them (element i is [i + 1]). Omitted and unbounded elements, those off screen or covered,
/// and children the observation leaves out get no box. A box is cut to its frame where the frame's box is known.
fn marks_of(raw: &Value, area: CssBox) -> Vec<(usize, CssBox)> {
    let mut marks = Vec::new();
    let elements = raw["elements"].as_array().map_or(&[][..], Vec::as_slice);
    let repeated = repeated_children(elements);
    let frames: HashMap<&str, CssBox> = raw["frames"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|frame| Some((frame["frameId"].as_str()?, bounds_of(frame)?)))
        .collect();
    for (i, element) in elements.iter().enumerate() {
        if repeated[i]
            || element.get("omitted").is_some()
            || has_state(element, "offscreen")
            || has_state(element, "occluded")
        {
            continue;
        }
        let Some(bounds) = bounds_of(element) else {
            continue;
        };
        // The part of the box on the picture.
        let frame = element["frameId"].as_str().and_then(|id| frames.get(id));
        let part = frame.map_or(bounds, |frame| overlap(bounds, *frame));
        let CssBox {
            x,
            y,
            width,
            height,
        } = overlap(part, area);
        let (x, y) = (x - area.x, y - area.y);
        if width < 2.0 || height < 2.0 {
            continue;
        }
        marks.push((
            i + 1,
            CssBox {
                x,
                y,
                width,
                height,
            },
        ));
        if marks.len() == MAX_MARKS {
            break;
        }
    }
    marks
}

fn fill(img: &mut RgbaImage, x0: i64, y0: i64, x1: i64, y1: i64, color: Rgba<u8>) {
    let (w, h) = (i64::from(img.width()), i64::from(img.height()));
    for y in y0.max(0)..y1.min(h) {
        for x in x0.max(0)..x1.min(w) {
            img.put_pixel(x as u32, y as u32, color);
        }
    }
}

fn draw_number(img: &mut RgbaImage, n: usize, x: i64, y: i64, cell: i64, ink: Rgba<u8>) {
    for (pos, ch) in n.to_string().bytes().enumerate() {
        let glyph = DIGITS[usize::from(ch - b'0')];
        let left = x + pos as i64 * 4 * cell;
        for (row, bits) in glyph.iter().enumerate() {
            for col in 0..3 {
                if bits & (0b100 >> col) != 0 {
                    let px = left + col * cell;
                    let py = y + row as i64 * cell;
                    fill(img, px, py, px + cell, py + cell, ink);
                }
            }
        }
    }
}

/// Draws the marks on a decoded image whose CSS-to-pixel factor is `scale`.
pub(super) fn draw_marks(img: &mut RgbaImage, marks: &[(usize, CssBox)], scale: f64) {
    let line = (2.0 * scale).round().max(2.0) as i64;
    let cell = (2.0 * scale).round().max(2.0) as i64;
    for &(n, b) in marks {
        let [r, g, bl] = PALETTE[n % PALETTE.len()];
        let color = Rgba([r, g, bl, 255]);
        let x0 = (b.x * scale).floor() as i64;
        let y0 = (b.y * scale).floor() as i64;
        let x1 = ((b.x + b.width) * scale).ceil() as i64;
        let y1 = ((b.y + b.height) * scale).ceil() as i64;
        fill(img, x0, y0, x1, y0 + line, color);
        fill(img, x0, y1 - line, x1, y1, color);
        fill(img, x0, y0, x0 + line, y1, color);
        fill(img, x1 - line, y0, x1, y1, color);
        let digits = n.to_string().len() as i64;
        let label_w = digits * 4 * cell + cell;
        let label_h = 7 * cell;
        let lx = x0.max(0);
        let ly = if y0 - label_h >= 0 {
            y0 - label_h
        } else {
            y0.max(0)
        };
        fill(img, lx, ly, lx + label_w, ly + label_h, color);
        draw_number(
            img,
            n,
            lx + cell,
            ly + cell,
            cell,
            Rgba([255, 255, 255, 255]),
        );
    }
}

fn positive(object: Option<&Value>, key: &str) -> Option<f64> {
    finite(object, key).filter(|n| *n > 0.0)
}

/// The visual viewport's width when the page is zoomed.
fn zoomed_width(shot: &Value) -> Option<f64> {
    let visual = shot.get("visualViewport");
    positive(visual, "scale")
        .filter(|scale| *scale != 1.0)
        .and_then(|_| positive(visual, "width"))
}

/// The CSS-to-pixel factor of a capture. A zoomed page's picture shows only the visual viewport, and the desktop's
/// `cssWidth` stays the layout viewport's width then.
fn pixels_per_css(shot: &Value, pixel_width: f64) -> f64 {
    let css_width = zoomed_width(shot).or_else(|| positive(Some(shot), "cssWidth"));
    css_width.map_or(1.0, |css_width| pixel_width / css_width)
}

/// A capture and the numbered boxes to draw on it.
pub(super) struct Annotation {
    img: RgbaImage,
    scale: f64,
    marks: Vec<(usize, CssBox)>,
}

impl Annotation {
    /// None when the image cannot be read or the boxes cannot be placed on it (the caller refuses; nothing un-annotated or
    /// wrongly numbered is passed off as marked).
    pub(super) fn new(shot: &Value, raw_observation: &Value) -> Option<Self> {
        let encoded = shot.get("base64").and_then(Value::as_str)?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .ok()?;
        let img = crate::screen::bounded_image::decode(&bytes)
            .ok()?
            .into_rgba8();
        let scale = pixels_per_css(shot, f64::from(img.width()));
        let css_width = f64::from(img.width()) / scale;
        let css_height =
            positive(Some(shot), "cssHeight").unwrap_or(f64::from(img.height()) / scale);
        let area = shown_area(shot, raw_observation, css_width, css_height);
        let layout = layout_viewport(shot, raw_observation, css_width, css_height);
        if contradicts_picture(raw_observation, area, layout) {
            return None;
        }
        let marks = marks_of(raw_observation, area);
        Some(Self { img, scale, marks })
    }

    pub(super) fn numbers(&self) -> HashSet<usize> {
        self.marks.iter().map(|(n, _)| *n).collect()
    }

    pub(super) fn keep(&mut self, numbers: &HashSet<usize>) {
        self.marks.retain(|(n, _)| numbers.contains(n));
    }

    /// The screenshot reply with the marks drawn (always PNG) and the marks list for the cell.
    pub(super) fn draw(mut self, shot: &Value) -> Option<(Value, Value)> {
        draw_marks(&mut self.img, &self.marks, self.scale);
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(self.img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .ok()?;
        let mut out = shot.clone();
        out["base64"] = json!(base64::engine::general_purpose::STANDARD.encode(&png));
        out["mimeType"] = json!("image/png");
        let list: Vec<Value> = self
            .marks
            .iter()
            .map(|(n, b)| json!({"n": n, "box": {"x": b.x.round(), "y": b.y.round(), "width": b.width.round(), "height": b.height.round()}}))
            .collect();
        Some((out, Value::Array(list)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn annotate_shot(shot: &Value, raw_observation: &Value) -> Option<(Value, Value)> {
        Annotation::new(shot, raw_observation)?.draw(shot)
    }

    fn png(width: u32, height: u32) -> String {
        let img = RgbaImage::from_pixel(width, height, Rgba([255, 255, 255, 255]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        base64::engine::general_purpose::STANDARD.encode(out)
    }

    #[test]
    fn marks_follow_observation_numbers_and_skip_hidden_elements() {
        let raw = json!({"elements": [
            {"role": "button", "bounds": {"x": 10, "y": 20, "width": 80, "height": 30}},
            {"role": "text"},
            {"role": "link", "omitted": "cross_origin", "bounds": {"x": 0, "y": 0, "width": 50, "height": 50}},
            {"role": "textbox", "bounds": {"x": 100, "y": 900, "width": 80, "height": 30}},
            {"role": "link", "bounds": {"x": 200, "y": 100, "width": 60, "height": 20}},
        ]});
        let viewport = CssBox {
            x: 0.0,
            y: 0.0,
            width: 400.0,
            height: 300.0,
        };
        let marks = marks_of(&raw, viewport);
        let numbers: Vec<usize> = marks.iter().map(|(n, _)| *n).collect();
        assert_eq!(
            numbers,
            vec![1, 5],
            "[N] of the observation; omitted, unbounded and off-screen skipped"
        );
    }

    #[test]
    fn annotate_draws_on_the_capture_at_device_scale_and_keeps_its_size() {
        let shot = json!({"base64": png(800, 600), "mimeType": "image/png", "cssWidth": 400, "cssHeight": 300});
        let raw = json!({"elements": [{"role": "button", "bounds": {"x": 10, "y": 20, "width": 80, "height": 30}}]});
        let (out, marks) = annotate_shot(&shot, &raw).expect("annotated");
        assert_eq!(
            marks,
            json!([{"n": 1, "box": {"x": 10.0, "y": 20.0, "width": 80.0, "height": 30.0}}])
        );
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(out["base64"].as_str().unwrap())
            .unwrap();
        let img = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!((img.width(), img.height()), (800, 600));
        // The box edge at 2x: x = 20 px, y = 40..100 px, painted in the palette color of [1].
        let [r, g, b] = PALETTE[1];
        assert_eq!(img.get_pixel(20, 70), &Rgba([r, g, b, 255]));
        // Inside the box the capture is untouched.
        assert_eq!(img.get_pixel(100, 70), &Rgba([255, 255, 255, 255]));
    }

    fn boxes(shot: &Value, raw: &Value) -> Value {
        annotate_shot(shot, raw).expect("annotated").1
    }

    /// The desktop's boxes count from the top of the document, the picture from the top of what is on screen.
    #[test]
    fn marks_on_a_scrolled_page_land_where_the_picture_shows_the_element() {
        let shot = json!({"base64": png(400, 300), "mimeType": "image/png", "cssWidth": 400, "cssHeight": 300});
        let elements = json!([
            {"role": "link", "bounds": {"x": 10, "y": 20, "width": 80, "height": 30}},
            {"role": "button", "bounds": {"x": 60, "y": 1020, "width": 80, "height": 30}},
            {"role": "button", "bounds": {"x": 60, "y": 1400, "width": 80, "height": 30}},
        ]);
        let scrolled = json!({"scroll": {"x": 50, "y": 1000}, "elements": elements});
        assert_eq!(
            boxes(&shot, &scrolled),
            json!([{"n": 2, "box": {"x": 10.0, "y": 20.0, "width": 80.0, "height": 30.0}}])
        );
        // Boxes that already count from the viewport come with no scroll, or with 0, 0.
        for raw in [
            json!({"elements": elements}),
            json!({"scroll": {"x": 0, "y": 0}, "elements": elements}),
            json!({"scroll": {"x": null, "y": "1000"}, "elements": elements}),
        ] {
            assert_eq!(
                boxes(&shot, &raw),
                json!([{"n": 1, "box": {"x": 10.0, "y": 20.0, "width": 80.0, "height": 30.0}}])
            );
        }
    }

    /// A pinch-zoomed capture shows only the visual viewport.
    #[test]
    fn marks_on_a_zoomed_page_count_from_the_visual_viewport() {
        let shot = json!({
            "base64": png(800, 600), "mimeType": "image/png", "cssWidth": 200, "cssHeight": 150,
            "visualViewport": {"offsetX": 100, "offsetY": 50, "width": 200, "height": 150, "scale": 2},
        });
        let raw = json!({"scroll": {"x": 0, "y": 1000}, "elements": [
            {"role": "link", "bounds": {"x": 10, "y": 1010, "width": 40, "height": 20}},
            {"role": "button", "bounds": {"x": 110, "y": 1060, "width": 40, "height": 20}},
            {"role": "button", "bounds": {"x": 310, "y": 1060, "width": 40, "height": 20}},
            {"role": "button", "bounds": {"x": 110, "y": 1205, "width": 40, "height": 20}},
        ]});
        let (out, marks) = annotate_shot(&shot, &raw).expect("annotated");
        assert_eq!(
            marks,
            json!([{"n": 2, "box": {"x": 10.0, "y": 10.0, "width": 40.0, "height": 20.0}}])
        );
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(out["base64"].as_str().unwrap())
            .unwrap();
        let img = image::load_from_memory(&bytes).unwrap().to_rgba8();
        // Four pixels per CSS pixel: the left edge is at x = 40, the box runs from y = 40 to 120.
        let [r, g, b] = PALETTE[2];
        assert_eq!(img.get_pixel(40, 100), &Rgba([r, g, b, 255]));
        assert_eq!(img.get_pixel(120, 80), &Rgba([255, 255, 255, 255]));
    }

    /// The desktop gives the layout viewport's width in cssWidth when the page is zoomed in, the direct browser the
    /// visual viewport's. The picture shows the visual viewport either way.
    #[test]
    fn a_zoomed_capture_is_scaled_by_the_visual_viewport_whatever_css_width_says() {
        let raw = json!({"elements": [{"role": "button", "bounds": {"x": 150, "y": 60, "width": 40, "height": 20}}]});
        for css_width in [400, 200] {
            let shot = json!({
                "base64": png(800, 600), "mimeType": "image/png", "cssWidth": css_width, "cssHeight": css_width * 3 / 4,
                "visualViewport": {"offsetX": 100, "offsetY": 50, "width": 200, "height": 150, "scale": 2},
            });
            let (out, marks) = annotate_shot(&shot, &raw).expect("annotated");
            assert_eq!(
                marks,
                json!([{"n": 1, "box": {"x": 50.0, "y": 10.0, "width": 40.0, "height": 20.0}}])
            );
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(out["base64"].as_str().unwrap())
                .unwrap();
            let img = image::load_from_memory(&bytes).unwrap().to_rgba8();
            let [r, g, b] = PALETTE[1];
            assert_eq!(
                img.get_pixel(200, 100),
                &Rgba([r, g, b, 255]),
                "{css_width}"
            );
            assert_eq!(
                img.get_pixel(100, 100),
                &Rgba([255, 255, 255, 255]),
                "{css_width}"
            );
        }
        // Not zoomed: the picture includes the scrollbar the visual viewport leaves out.
        let shot = json!({
            "base64": png(400, 300), "mimeType": "image/png", "cssWidth": 400, "cssHeight": 300,
            "visualViewport": {"offsetX": 0, "offsetY": 0, "width": 385, "height": 300, "scale": 1},
        });
        let (out, _) = annotate_shot(&shot, &raw).expect("annotated");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(out["base64"].as_str().unwrap())
            .unwrap();
        let img = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(img.get_pixel(149, 75), &Rgba([255, 255, 255, 255]));
        assert_ne!(img.get_pixel(150, 75), &Rgba([255, 255, 255, 255]));
    }

    #[test]
    fn a_box_partly_off_the_picture_is_cut_to_what_shows() {
        let shot = json!({"base64": png(400, 300), "mimeType": "image/png", "cssWidth": 400, "cssHeight": 200});
        let raw = json!({"elements": [
            {"role": "button", "bounds": {"x": -10, "y": 20, "width": 30, "height": 20}},
            {"role": "button", "bounds": {"x": 380, "y": 190, "width": 50, "height": 50}},
            {"role": "button", "bounds": {"x": -29, "y": 20, "width": 30, "height": 20}},
            {"role": "button", "bounds": {"x": 10, "y": 210, "width": 30, "height": 20}},
        ]});
        assert_eq!(
            boxes(&shot, &raw),
            json!([
                {"n": 1, "box": {"x": 0.0, "y": 20.0, "width": 20.0, "height": 20.0}},
                {"n": 2, "box": {"x": 380.0, "y": 190.0, "width": 20.0, "height": 10.0}}
            ])
        );
    }

    /// The backends say which elements are off screen from the real scroll position, so such an element gets no number
    /// wherever its box seems to be.
    #[test]
    fn an_element_the_backend_calls_offscreen_gets_no_box() {
        let shot = json!({"base64": png(400, 300), "mimeType": "image/png", "cssWidth": 400, "cssHeight": 300});
        // An iframe's own clip can hide an element the picture's edges would let through.
        let raw = json!({
            "frames": [{"frameId": "f", "parentFrameId": null}, {"frameId": "g", "parentFrameId": "f"}],
            "elements": [
                {"frameId": "g", "role": "button", "states": ["offscreen"], "bounds": {"x": 10, "y": 20, "width": 80, "height": 30}},
                {"frameId": "f", "role": "button", "bounds": {"x": 10, "y": 60, "width": 80, "height": 30}},
                {"frameId": "f", "role": "button", "states": ["offscreen"], "bounds": {"x": 10, "y": 900, "width": 80, "height": 30}},
            ]
        });
        assert_eq!(
            boxes(&shot, &raw),
            json!([{"n": 2, "box": {"x": 10.0, "y": 60.0, "width": 80.0, "height": 30.0}}])
        );
    }

    /// Boxes counted from the top of the document and no scroll offset: a number would sit on another element. The page
    /// is scrolled down 500 pixels in each case.
    #[test]
    fn boxes_that_contradict_what_is_on_screen_are_refused() {
        let shot = json!({"base64": png(400, 300), "mimeType": "image/png", "cssWidth": 400, "cssHeight": 300});
        let page = |scroll: Value, elements: Value| json!({"scroll": scroll, "frames": [{"frameId": "f", "parentFrameId": null}], "elements": elements});
        let header = json!({"frameId": "f", "role": "button", "name": "Home", "states": ["offscreen"], "bounds": {"x": 10, "y": 20, "width": 80, "height": 30}});
        let shown = json!({"frameId": "f", "role": "button", "name": "Pay", "bounds": {"x": 10, "y": 520, "width": 80, "height": 30}});
        let below = json!({"frameId": "f", "role": "button", "name": "Help", "states": ["offscreen"], "bounds": {"x": 10, "y": 2000, "width": 80, "height": 30}});
        for elements in [
            json!([header, shown]),
            json!([header]),
            json!([shown, below]),
        ] {
            assert!(
                annotate_shot(&shot, &page(json!(null), elements.clone())).is_none(),
                "{elements}"
            );
        }
        let placed = page(json!({"x": 0, "y": 500}), json!([header, shown, below]));
        assert_eq!(
            boxes(&shot, &placed),
            json!([{"n": 2, "box": {"x": 10.0, "y": 20.0, "width": 80.0, "height": 30.0}}])
        );
        // An offset added to boxes that already count from the viewport contradicts it too.
        let twice = json!([
            {"frameId": "f", "role": "button", "bounds": {"x": 10, "y": 20, "width": 80, "height": 30}},
            {"frameId": "f", "role": "button", "states": ["offscreen"], "bounds": {"x": 10, "y": 700, "width": 80, "height": 30}},
        ]);
        assert!(annotate_shot(&shot, &page(json!({"x": 0, "y": 500}), twice)).is_none());
        // A scrollbar's width and rounding are no contradiction, and a backend that names nothing off screen is not judged.
        for elements in [
            json!([
                {"frameId": "f", "role": "button", "states": ["offscreen"], "bounds": {"x": 386, "y": 20, "width": 80, "height": 30}},
                {"frameId": "f", "role": "button", "bounds": {"x": 10, "y": 301, "width": 80, "height": 30}},
                {"frameId": "f", "role": "button", "states": ["offscreen"], "bounds": {"x": 10, "y": -29, "width": 80, "height": 30}},
                {"frameId": "f", "role": "generic", "states": ["offscreen"], "bounds": {"x": 10, "y": 20, "width": 0, "height": 0}},
            ]),
            json!([shown]),
        ] {
            assert!(
                annotate_shot(&shot, &page(json!(null), elements.clone())).is_some(),
                "{elements}"
            );
        }
    }

    /// The desktop also gives the layout viewport's size when the page is zoomed, and the backend judged by that one.
    #[test]
    fn a_zoomed_desktop_page_is_judged_by_its_layout_viewport() {
        let shot = |css_width: u32, css_height: u32| {
            json!({
                "base64": png(800, 600), "mimeType": "image/png", "cssWidth": css_width, "cssHeight": css_height,
                "visualViewport": {"offsetX": 0, "offsetY": 0, "width": 200, "height": 150, "scale": 2},
            })
        };
        let page = |visible_y: u32| {
            json!({"frames": [{"frameId": "f", "parentFrameId": null}], "elements": [
                {"frameId": "f", "role": "button", "bounds": {"x": 10, "y": 20, "width": 80, "height": 30}},
                {"frameId": "f", "role": "button", "bounds": {"x": 10, "y": visible_y, "width": 80, "height": 30}},
                {"frameId": "f", "role": "button", "states": ["offscreen"], "bounds": {"x": 10, "y": 2000, "width": 80, "height": 30}},
            ]})
        };
        // On screen, yet below the 300 pixels of the layout viewport: the page is scrolled.
        assert!(annotate_shot(&shot(400, 300), &page(340)).is_none());
        // Below the picture but inside the layout viewport: only zoomed.
        assert!(annotate_shot(&shot(400, 300), &page(240)).is_some());
        // The direct browser gives the visual viewport's size only, so there is nothing to judge by.
        assert!(annotate_shot(&shot(200, 150), &page(240)).is_some());
    }

    /// What the picture shows at a covered element, or outside the frame an element belongs to, is something else.
    #[test]
    fn covered_elements_and_parts_outside_their_frame_get_no_box() {
        let shot = json!({"base64": png(400, 300), "mimeType": "image/png", "cssWidth": 400, "cssHeight": 300});
        let raw = json!({
            "scroll": {"x": 0, "y": 1000},
            "frames": [
                {"frameId": "f", "parentFrameId": null},
                {"frameId": "g", "parentFrameId": "f", "bounds": {"x": 100, "y": 1050, "width": 200, "height": 100}},
            ],
            "elements": [
                {"frameId": "f", "role": "button", "states": ["occluded"], "bounds": {"x": 10, "y": 1020, "width": 80, "height": 30}},
                {"frameId": "g", "role": "button", "bounds": {"x": 110, "y": 1060, "width": 80, "height": 30}},
                {"frameId": "g", "role": "button", "bounds": {"x": 110, "y": 1130, "width": 80, "height": 50}},
                {"frameId": "g", "role": "button", "bounds": {"x": 110, "y": 1200, "width": 80, "height": 30}},
            ]
        });
        assert_eq!(
            boxes(&shot, &raw),
            json!([
                {"n": 2, "box": {"x": 110.0, "y": 60.0, "width": 80.0, "height": 30.0}},
                {"n": 3, "box": {"x": 110.0, "y": 130.0, "width": 80.0, "height": 20.0}}
            ])
        );
    }

    /// A child the observation leaves out has no number to click, so it gets no box either.
    #[test]
    fn a_child_left_out_of_the_observation_gets_no_box() {
        let shot = json!({"base64": png(400, 300), "mimeType": "image/png", "cssWidth": 400, "cssHeight": 300});
        let raw = json!({"elements": [
            {"frameId": "f", "backendNodeId": 1, "role": "button", "name": "Save", "bounds": {"x": 10, "y": 20, "width": 80, "height": 30}},
            {"frameId": "f", "backendNodeId": 2, "parentBackendNodeId": 1, "role": "text", "text": "Save", "bounds": {"x": 20, "y": 25, "width": 40, "height": 20}},
            {"frameId": "f", "backendNodeId": 3, "role": "link", "name": "Help", "bounds": {"x": 200, "y": 20, "width": 40, "height": 20}},
        ]});
        let numbers: Vec<Value> = boxes(&shot, &raw)
            .as_array()
            .unwrap()
            .iter()
            .map(|mark| mark["n"].clone())
            .collect();
        assert_eq!(numbers, [json!(1), json!(3)]);
    }

    #[test]
    fn annotate_refuses_an_unreadable_image() {
        let shot = json!({"base64": "bm90IGFuIGltYWdl", "cssWidth": 400});
        assert!(annotate_shot(&shot, &json!({"elements": []})).is_none());
    }

    #[test]
    fn annotate_refuses_a_picture_over_the_decode_limit() {
        let shot = json!({"base64": png(16_385, 1), "mimeType": "image/png", "cssWidth": 400});
        assert!(annotate_shot(&shot, &json!({"elements": []})).is_none());
    }
}
