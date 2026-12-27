//! screen.contactSheet(): several pictures a cell took, side by side in one labeled image.
//!
//! The tiles are copies of pictures the cell already holds, so nothing is captured here and every
//! redaction made at capture stays. The sheet is for looking: its pixels belong to no page.

use image::{DynamicImage, Rgb, RgbImage, imageops};
use serde_json::{Value, json};

use super::app_port::AppImage;
use super::image_ingest::{DEFAULT_LONG_EDGE, HIGH_DETAIL_LONG_EDGE, encode};

#[path = "contact_sheet_hangul.rs"]
mod hangul;

const MAX_TILES: usize = 16;
const GAP: u32 = 8;
/// Size of one font dot, and of the band a label sits in.
const DOT: u32 = 2;
const LABEL_BAND: u32 = 5 * DOT + 8;
const DEFAULT_TILE_WIDTH: u32 = 480;
const MIN_TILE_WIDTH: u32 = 64;
const MAX_LABEL_CHARS: usize = 80;
const PAPER: Rgb<u8> = Rgb([32, 32, 36]);
const INK: Rgb<u8> = Rgb([255, 255, 255]);

/// A 3x5 glyph, one row per entry. Letters have one case, Hangul is drawn apart, and anything else is a box.
fn glyph(ch: char) -> [u8; 5] {
    match ch.to_ascii_uppercase() {
        'A' => [0b010, 0b101, 0b111, 0b101, 0b101],
        'B' => [0b110, 0b101, 0b110, 0b101, 0b110],
        'C' => [0b011, 0b100, 0b100, 0b100, 0b011],
        'D' => [0b110, 0b101, 0b101, 0b101, 0b110],
        'E' => [0b111, 0b100, 0b110, 0b100, 0b111],
        'F' => [0b111, 0b100, 0b110, 0b100, 0b100],
        'G' => [0b011, 0b100, 0b101, 0b101, 0b011],
        'H' => [0b101, 0b101, 0b111, 0b101, 0b101],
        'I' => [0b111, 0b010, 0b010, 0b010, 0b111],
        'J' => [0b001, 0b001, 0b001, 0b101, 0b010],
        'K' => [0b101, 0b101, 0b110, 0b101, 0b101],
        'L' => [0b100, 0b100, 0b100, 0b100, 0b111],
        'M' => [0b101, 0b111, 0b111, 0b101, 0b101],
        'N' => [0b110, 0b101, 0b101, 0b101, 0b101],
        'O' => [0b010, 0b101, 0b101, 0b101, 0b010],
        'P' => [0b110, 0b101, 0b110, 0b100, 0b100],
        'Q' => [0b010, 0b101, 0b101, 0b110, 0b011],
        'R' => [0b110, 0b101, 0b110, 0b101, 0b101],
        'S' => [0b011, 0b100, 0b010, 0b001, 0b110],
        'T' => [0b111, 0b010, 0b010, 0b010, 0b010],
        'U' => [0b101, 0b101, 0b101, 0b101, 0b111],
        'V' => [0b101, 0b101, 0b101, 0b101, 0b010],
        'W' => [0b101, 0b101, 0b111, 0b111, 0b101],
        'X' => [0b101, 0b101, 0b010, 0b101, 0b101],
        'Y' => [0b101, 0b101, 0b010, 0b010, 0b010],
        'Z' => [0b111, 0b001, 0b010, 0b100, 0b111],
        '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        '2' => [0b111, 0b001, 0b111, 0b100, 0b111],
        '3' => [0b111, 0b001, 0b111, 0b001, 0b111],
        '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        '5' => [0b111, 0b100, 0b111, 0b001, 0b111],
        '6' => [0b111, 0b100, 0b111, 0b101, 0b111],
        '7' => [0b111, 0b001, 0b010, 0b010, 0b010],
        '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
        '9' => [0b111, 0b101, 0b111, 0b001, 0b111],
        '-' => [0b000, 0b000, 0b111, 0b000, 0b000],
        '_' => [0b000, 0b000, 0b000, 0b000, 0b111],
        '.' => [0b000, 0b000, 0b000, 0b000, 0b010],
        ':' => [0b000, 0b010, 0b000, 0b010, 0b000],
        '/' => [0b001, 0b001, 0b010, 0b100, 0b100],
        '(' => [0b001, 0b010, 0b010, 0b010, 0b001],
        ')' => [0b100, 0b010, 0b010, 0b010, 0b100],
        '%' => [0b101, 0b001, 0b010, 0b100, 0b101],
        '+' => [0b000, 0b010, 0b111, 0b010, 0b000],
        '=' => [0b000, 0b111, 0b000, 0b111, 0b000],
        ',' => [0b000, 0b000, 0b000, 0b010, 0b100],
        '#' => [0b101, 0b111, 0b101, 0b111, 0b101],
        '@' => [0b010, 0b101, 0b101, 0b100, 0b011],
        '&' => [0b010, 0b101, 0b010, 0b101, 0b110],
        '?' => [0b111, 0b001, 0b010, 0b000, 0b010],
        ' ' => [0; 5],
        _ => [0b111; 5],
    }
}

fn draw_label(sheet: &mut RgbImage, text: &str, x: u32, y: u32, width: u32) {
    let mut at = 0;
    for ch in hangul::composed(text).chars() {
        if let Some(ink) = hangul::coverage(ch) {
            if at + hangul::ADVANCE > width {
                break;
            }
            // Taller than the other characters, on the same middle line.
            let top = y.saturating_sub((hangul::SIZE - 5 * DOT) / 2);
            for (n, part) in (0u32..).zip(ink) {
                let (px, py) = (x + at + n % hangul::SIZE, top + n / hangul::SIZE);
                if part > 0.0 && px < sheet.width() && py < sheet.height() {
                    let mix = |from: u8, to: u8| {
                        (f32::from(from) + (f32::from(to) - f32::from(from)) * part).round() as u8
                    };
                    let under = *sheet.get_pixel(px, py);
                    let shade = std::array::from_fn(|c| mix(under.0[c], INK.0[c]));
                    sheet.put_pixel(px, py, Rgb(shade));
                }
            }
            at += hangul::ADVANCE;
            continue;
        }
        if at + 4 * DOT > width {
            break;
        }
        for (row, bits) in glyph(ch).into_iter().enumerate() {
            for col in 0..3 {
                if bits & (0b100 >> col) == 0 {
                    continue;
                }
                let (left, top) = (x + at + col * DOT, y + row as u32 * DOT);
                for (px, py) in (0..DOT * DOT).map(|n| (left + n % DOT, top + n / DOT)) {
                    if px < sheet.width() && py < sheet.height() {
                        sheet.put_pixel(px, py, INK);
                    }
                }
            }
        }
        at += 4 * DOT;
    }
}

#[derive(Debug, Clone, Copy)]
struct Layout {
    columns: u32,
    tile_width: u32,
    max_width: u32,
}

/// Where a tile's picture sits on the sheet.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Spot {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

/// Each picture's place, and the sheet's size. A picture is never enlarged, and at most twice as
/// tall as its tile is wide.
fn place(sizes: &[(u32, u32)], layout: Layout, tile_width: u32) -> (Vec<Spot>, (u32, u32)) {
    let mut spots = Vec::with_capacity(sizes.len());
    let mut top = GAP;
    for row in sizes.chunks(layout.columns as usize) {
        let mut tallest = 0;
        for (column, (width, height)) in row.iter().enumerate() {
            let factor = (f64::from(tile_width) / f64::from(*width))
                .min(f64::from(tile_width * 2) / f64::from(*height))
                .min(1.0);
            let side = |n: u32| ((f64::from(n) * factor).round() as u32).max(1);
            let spot = Spot {
                x: GAP + column as u32 * (tile_width + GAP),
                y: top + LABEL_BAND,
                width: side(*width),
                height: side(*height),
            };
            tallest = tallest.max(spot.height);
            spots.push(spot);
        }
        top += LABEL_BAND + tallest + GAP;
    }
    let columns = layout.columns.min(sizes.len() as u32);
    (spots, (GAP + columns * (tile_width + GAP), top))
}

fn render(tiles: &[(String, DynamicImage)], layout: Layout) -> (RgbImage, Vec<Spot>) {
    let sizes: Vec<(u32, u32)> = tiles.iter().map(|(_, i)| (i.width(), i.height())).collect();
    let room = layout.max_width.saturating_sub(GAP * (layout.columns + 1)) / layout.columns;
    let mut tile_width = layout.tile_width.min(room).max(MIN_TILE_WIDTH);
    let (mut spots, mut size) = place(&sizes, layout, tile_width);
    while size.1 > HIGH_DETAIL_LONG_EDGE && tile_width > MIN_TILE_WIDTH {
        tile_width = (tile_width * 9 / 10).max(MIN_TILE_WIDTH);
        (spots, size) = place(&sizes, layout, tile_width);
    }
    let mut sheet = RgbImage::from_pixel(size.0, size.1, PAPER);
    for (at, ((label, picture), spot)) in tiles.iter().zip(&spots).enumerate() {
        let small = picture
            .resize_exact(spot.width, spot.height, imageops::FilterType::Triangle)
            .to_rgb8();
        imageops::replace(&mut sheet, &small, i64::from(spot.x), i64::from(spot.y));
        let text = format!("{} {label}", at + 1);
        draw_label(
            &mut sheet,
            &text,
            spot.x,
            spot.y - LABEL_BAND + 4,
            tile_width,
        );
    }
    (sheet, spots)
}

fn refused(code: &str, message: &str) -> Value {
    json!({"error": {"code": code, "message": message, "effectStarted": false, "nothingSent": true}})
}

fn whole(
    args: &Value,
    key: &str,
    range: std::ops::RangeInclusive<u32>,
) -> Result<Option<u32>, Value> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| range.contains(n))
            .map(Some)
            .ok_or_else(|| {
                refused(
                    "invalid_argument",
                    &format!(
                        "contactSheet {key} must be a whole number from {} to {}.",
                        range.start(),
                        range.end()
                    ),
                )
            }),
    }
}

/// Answers the cell's contact_sheet call and holds the sheet beside the cell's other pictures.
pub(super) fn call(args: Option<&Value>, held: &mut Vec<AppImage>, image_bytes: usize) -> Value {
    sheet_of(args.unwrap_or(&Value::Null), held, image_bytes).unwrap_or_else(|refusal| refusal)
}

/// The pixels held once one more picture is decoded, while a sheet may still hold them all.
fn add_pixels(held: u64, more: u64) -> Option<u64> {
    let total = held.saturating_add(more);
    (total <= 2 * super::bounded_image::MAX_PIXELS).then_some(total)
}

fn sheet_of(args: &Value, held: &mut Vec<AppImage>, image_bytes: usize) -> Result<Value, Value> {
    let asked = args.get("captures").and_then(Value::as_array);
    let Some(asked) = asked.filter(|list| (1..=MAX_TILES).contains(&list.len())) else {
        return Err(refused(
            "invalid_argument",
            "contactSheet takes 1 to 16 screenshots of this cell.",
        ));
    };
    let mut tiles = Vec::with_capacity(asked.len());
    let mut pixels = 0;
    for capture in asked {
        let image_ref = capture.get("imageRef").and_then(Value::as_str);
        let Some(image) = held
            .iter()
            .find(|i| Some(i.image_ref.as_str()) == image_ref)
        else {
            return Err(refused(
                "stale_reference",
                "contactSheet takes screenshots this cell took and still holds; take them again in this cell, without dedupe.",
            ));
        };
        let Ok(picture) = super::bounded_image::decode(&image.bytes) else {
            return Err(refused("invalid_image", "A screenshot could not be read."));
        };
        pixels = add_pixels(
            pixels,
            u64::from(picture.width()) * u64::from(picture.height()),
        )
        .ok_or_else(|| {
            refused(
                "image_too_large",
                "These screenshots are too large for one sheet; take them with scale: 0.5.",
            )
        })?;
        let label = capture.get("label").and_then(Value::as_str).unwrap_or("");
        let label: String = label
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(MAX_LABEL_CHARS)
            .collect();
        tiles.push((label, picture));
    }
    let count = tiles.len() as u32;
    let columns = whole(args, "columns", 1..=8)?
        .unwrap_or_else(|| f64::from(count).sqrt().ceil() as u32)
        .clamp(1, count);
    let layout = Layout {
        columns,
        tile_width: whole(args, "cellWidth", MIN_TILE_WIDTH..=HIGH_DETAIL_LONG_EDGE)?
            .unwrap_or(DEFAULT_TILE_WIDTH),
        max_width: whole(args, "maxWidth", 320..=HIGH_DETAIL_LONG_EDGE)?
            .unwrap_or(DEFAULT_LONG_EDGE),
    };
    let (sheet, spots) = render(&tiles, layout);
    let (width, height) = sheet.dimensions();
    let (bytes, mime_type) = encode(&DynamicImage::ImageRgb8(sheet), None, None)
        .map_err(|_| refused("invalid_image", "The contact sheet could not be encoded."))?;
    let total: usize = held.iter().map(|i| i.bytes.len()).sum();
    if total.saturating_add(bytes.len()) > image_bytes {
        return Err(refused(
            "image_too_large",
            "The contact sheet exceeded the cell's image limit; take its screenshots with scale: 0.5.",
        ));
    }
    let image_ref = crate::util::new_id("img");
    // No tile names its picture's imageRef: a returned sheet attaches the sheet alone.
    let cells: Vec<Value> = tiles
        .iter()
        .zip(&spots)
        .enumerate()
        .map(|(at, ((label, _), s))| {
            json!({"n": at + 1, "label": label, "x": s.x, "y": s.y, "width": s.width, "height": s.height})
        })
        .collect();
    held.push(AppImage {
        image_ref: image_ref.clone(),
        mime_type,
        bytes,
    });
    Ok(json!({"result": {"v": {
        "imageRef": image_ref,
        "mimeType": mime_type,
        "width": width,
        "height": height,
        "clickable": false,
        "cells": cells,
    }}}))
}

#[cfg(test)]
#[path = "contact_sheet_tests.rs"]
mod tests;
