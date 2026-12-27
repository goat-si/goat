//! Recovery is local to a rejected wire request. Never reread attachments or change history.
//!
//! A refused request is sent again with smaller pictures. The pictures share a byte budget the way
//! water fills a vessel: every picture under one common level keeps its bytes and only the larger
//! ones are lowered to it. Each resend is a new form (an epoch) made from the original pictures, so
//! it never repeats refused bytes and never compresses an already compressed picture again.
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{
    DynamicImage, GenericImageView, ImageDecoder, ImageReader, Limits, codecs::jpeg::JpegEncoder,
};
use serde_json::{Value, json};
use std::{cmp::Reverse, io::Cursor};

/// Resends of one request, even if the provider keeps rejecting it.
const MAX_EPOCHS: u32 = 2;
/// Long side and JPEG quality, best first.
const LADDER: [(u32, u8); 7] = [
    (2048, 82),
    (1600, 78),
    (1280, 72),
    (960, 58),
    (640, 56),
    (448, 50),
    (320, 45),
];
/// Pixels decoded for one form, largest pictures first; a picture past it keeps its bytes.
const MAX_EPOCH_PIXELS: u64 = 128_000_000;
const MAX_PICTURE_PIXELS: u64 = 24_000_000;
const MAX_ENCODED_BYTES: usize = 32 * 1024 * 1024;
/// A smaller stated size is not a limit for a request with pictures.
const MIN_STATED_LIMIT: usize = 64 * 1024;
/// The last form lowers every picture above this size, whatever the level says.
const LAST_FORM_KEEPS: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum SizeError {
    #[error("payload_too_large: The request is too large. Send less content.")]
    Payload,
    #[error("compression_exhausted: The request is still too large. Send fewer or smaller images.")]
    Exhausted,
    #[error("Image processing failed. Try sending smaller images.")]
    Processing,
}

pub(crate) fn too_large(message: &str) -> bool {
    let text = message
        .chars()
        .take(512)
        .collect::<String>()
        .to_ascii_lowercase();
    let normalized = text.replace(['-', '_'], " ");
    let words = normalized.trim();
    words == "413"
        || [
            "http 413",
            "http/1.1 413",
            "http/2 413",
            "status 413",
            "status: 413",
            "payload too large",
            "request too large",
            "request entity too large",
            "request body too large",
            "content too large",
        ]
        .iter()
        .any(|pattern| {
            words.match_indices(pattern).any(|(i, matched)| {
                !words[..i].ends_with(char::is_alphanumeric)
                    && !words[i + matched.len()..].starts_with(char::is_alphanumeric)
            })
        })
}

/// The size limit a refusal states: the smallest size with a unit in it, because a refusal may name
/// both the limit and the size of the request. MB and KB are read as decimal, the smaller reading.
pub(crate) fn stated_limit(message: &str) -> Option<usize> {
    let text: String = message
        .chars()
        .take(512)
        .collect::<String>()
        .to_ascii_lowercase();
    let mut rest = text.as_str();
    let mut limit: Option<usize> = None;
    while let Some(start) = rest.find(|c: char| c.is_ascii_digit()) {
        let glued = rest[..start].ends_with(|c: char| c.is_alphanumeric());
        rest = &rest[start..];
        let end = rest
            .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | ',' | '_')))
            .unwrap_or(rest.len());
        let number = rest[..end].replace([',', '_'], "");
        rest = &rest[end..];
        let after = rest.strip_prefix([' ', '-']).unwrap_or(rest);
        let unit = &after[..after
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(after.len())];
        let scale = match unit {
            "b" | "byte" | "bytes" => 1.0,
            "kb" => 1e3,
            "kib" => 1024.0,
            "mb" => 1e6,
            "mib" => 1024.0 * 1024.0,
            _ => continue,
        };
        let Ok(number) = number.trim_end_matches('.').parse::<f64>() else {
            continue;
        };
        let bytes = (number * scale) as usize;
        if !glued && bytes >= MIN_STATED_LIMIT {
            limit = Some(limit.map_or(bytes, |known| known.min(bytes)));
        }
    }
    limit
}

/// The level that brings `sizes` under `budget` when everything above it is lowered to it;
/// `usize::MAX` when they fit as they are.
fn water_level(sizes: &[usize], budget: usize) -> usize {
    let mut sorted = sizes.to_vec();
    sorted.sort_unstable();
    let mut left = budget;
    for (index, size) in sorted.iter().enumerate() {
        let share = left / (sorted.len() - index);
        if *size > share {
            return share;
        }
        left -= size;
    }
    usize::MAX
}

/// The wire names of the two dialects: Pi's `images` and Muse's `input`.
#[derive(Clone, Copy)]
struct Names {
    parts: &'static str,
    data: &'static str,
    mime: &'static str,
}

impl Names {
    fn of(request: &Value) -> Self {
        if request.get("images").is_some() {
            Self {
                parts: "images",
                data: "data",
                mime: "mimeType",
            }
        } else {
            Self {
                parts: "input",
                data: "base64Data",
                mime: "mediaType",
            }
        }
    }
}

/// One picture as the caller sent it.
struct Original {
    /// Its place in the request's parts.
    index: usize,
    data: String,
    /// The rest of the part, with what it says of the picture.
    part: Value,
    /// It can be decoded within the limits.
    movable: bool,
}

/// How far one form may go.
#[derive(Clone, Copy)]
struct Bounds {
    edge: u32,
    /// Longest side as a fraction of the original's.
    side: (u32, u32),
}

#[derive(Default)]
pub(crate) struct Recovery {
    /// Which form of the request was sent last; 0 is the request as the caller made it.
    epoch: u32,
    originals: Vec<Original>,
    /// The budget of the last form.
    budget: usize,
}

impl Recovery {
    /// The next, smaller form of a refused `request`. `refusal` is the provider's message, read only
    /// for the limit it may state.
    pub(crate) async fn shrink(
        &mut self,
        request: Value,
        refusal: &str,
    ) -> Result<Value, SizeError> {
        if self.epoch >= MAX_EPOCHS {
            return Err(SizeError::Exhausted);
        }
        let limit = stated_limit(refusal);
        let mut last = std::mem::take(self);
        // An attempt that fails is the last one.
        self.epoch = MAX_EPOCHS;
        let (next, request) = tokio::task::spawn_blocking(move || {
            let request = last.next_form(request, limit)?;
            Ok((last, request))
        })
        .await
        .map_err(|_| SizeError::Processing)??;
        *self = next;
        Ok(request)
    }

    fn next_form(&mut self, mut request: Value, limit: Option<usize>) -> Result<Value, SizeError> {
        let names = Names::of(&request);
        let mut refused = take_pictures(&mut request, names);
        if refused.is_empty() {
            return Err(SizeError::Payload);
        }
        // What is left is everything but the picture data.
        let text_bytes = request.to_string().len();
        let refused_total: usize = refused.iter().map(|p| p.data.len()).sum();
        if self.epoch == 0 {
            mark_movable(&mut refused);
            self.originals = std::mem::take(&mut refused);
        } else {
            for picture in &mut refused {
                picture.movable = self
                    .originals
                    .iter()
                    .any(|o| o.index == picture.index && o.movable);
            }
        }
        let refused_movable: usize = if self.epoch == 0 {
            movable_bytes(&self.originals)
        } else {
            movable_bytes(&refused)
        };
        let fixed = refused_total - refused_movable;
        if refused_movable == 0 {
            return Err(SizeError::Exhausted);
        }
        // A limit the pictures cannot be lowered to (long text, unreadable pictures) says nothing
        // about them.
        let stated = limit
            .filter(|limit| *limit < text_bytes + refused_total)
            .and_then(|limit| (limit / 100 * 95).checked_sub(text_bytes + fixed))
            .filter(|budget| *budget > 0);
        let last_form = self.epoch + 1 == MAX_EPOCHS;
        let mut budget = stated.unwrap_or(refused_movable / 4);
        if last_form {
            budget = budget.min(self.budget.min(refused_movable) / 2);
        }
        let bounds = match (last_form, stated) {
            (true, _) => Bounds {
                edge: 960,
                side: (9, 16),
            },
            (false, None) => Bounds {
                edge: 1600,
                side: (3, 4),
            },
            (false, Some(_)) => Bounds {
                edge: LADDER[0].0,
                side: (1, 1),
            },
        };
        let sizes: Vec<usize> = self
            .originals
            .iter()
            .filter(|p| p.movable)
            .map(|p| p.data.len())
            .collect();
        let level = water_level(&sizes, budget);
        let mut sent = 0;
        let mut forms = Vec::with_capacity(self.originals.len());
        for picture in &self.originals {
            let size = picture.data.len();
            let lower = picture.movable && (size > level || last_form && size > LAST_FORM_KEEPS);
            let form = lower
                .then(|| rendition(&picture.data, level, bounds))
                .flatten()
                .filter(|form| form.jpeg.len() * 100 <= size * 95);
            if picture.movable {
                sent += form.as_ref().map_or(size, |form| form.jpeg.len());
            }
            forms.push(form);
        }
        if sent * 100 > refused_movable * 95 {
            return Err(SizeError::Exhausted);
        }
        for (picture, form) in self.originals.iter_mut().zip(forms) {
            // From the original part each time, so what it says never describes a form that was refused.
            let mut part = picture.part.clone();
            part[names.data] = Value::String(match form {
                Some(form) => {
                    part[names.mime] = Value::String("image/jpeg".into());
                    form.describe(&mut part);
                    if let Some(metadata) = part.get_mut("imageMetadata") {
                        form.describe(metadata);
                    }
                    form.jpeg
                }
                // The last form needs no original after it.
                None if last_form => std::mem::take(&mut picture.data),
                None => picture.data.clone(),
            });
            request[names.parts][picture.index] = part;
        }
        self.epoch += 1;
        self.budget = budget;
        if last_form {
            self.originals.clear();
        }
        Ok(request)
    }
}

/// Moves the data of every picture out of the request.
fn take_pictures(request: &mut Value, names: Names) -> Vec<Original> {
    let Some(parts) = request.get_mut(names.parts).and_then(Value::as_array_mut) else {
        return Vec::new();
    };
    parts
        .iter_mut()
        .enumerate()
        .filter(|(_, part)| part["type"] == "image")
        .filter_map(|(index, part)| {
            let data = match part.get_mut(names.data)? {
                Value::String(data) if !data.is_empty() => std::mem::take(data),
                _ => return None,
            };
            Some(Original {
                index,
                data,
                part: part.clone(),
                movable: false,
            })
        })
        .collect()
}

fn movable_bytes(pictures: &[Original]) -> usize {
    pictures
        .iter()
        .filter(|p| p.movable)
        .map(|p| p.data.len())
        .sum()
}

/// Decides, largest first, which pictures can be lowered within the pixel budget.
fn mark_movable(pictures: &mut [Original]) {
    let mut order: Vec<usize> = (0..pictures.len()).collect();
    order.sort_by_key(|&at| Reverse(pictures[at].data.len()));
    let mut left = MAX_EPOCH_PIXELS;
    for at in order {
        let Some(pixels) = decoder(&pictures[at].data).map(|decoder| {
            let (width, height) = decoder.dimensions();
            u64::from(width) * u64::from(height)
        }) else {
            continue;
        };
        if pixels <= left {
            left -= pixels;
            pictures[at].movable = true;
        }
    }
}

/// A decoder for a picture whose header is within the limits.
fn decoder(encoded: &str) -> Option<impl ImageDecoder> {
    if encoded.len() > MAX_ENCODED_BYTES {
        return None;
    }
    let bytes = STANDARD.decode(encoded).ok()?;
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let decoder = reader.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    let fits = u64::from(width) * u64::from(height) <= MAX_PICTURE_PIXELS
        && decoder.total_bytes() <= 96 * 1024 * 1024;
    fits.then_some(decoder)
}

/// A smaller JPEG of a picture.
struct Rendition {
    jpeg: String,
    width: u32,
    height: u32,
}

impl Rendition {
    /// Rewrites what `about` already says of the picture's size and type. It gains no field.
    fn describe(&self, about: &mut Value) {
        let css_width = about["cssWidth"].as_f64().filter(|css| *css > 0.0);
        let padding = self.jpeg.bytes().rev().take_while(|b| *b == b'=').count();
        let facts = [
            ("width", json!(self.width)),
            ("height", json!(self.height)),
            ("pixelWidth", json!(self.width)),
            ("pixelHeight", json!(self.height)),
            ("mimeType", json!("image/jpeg")),
            ("mediaType", json!("image/jpeg")),
            ("byteLen", json!(self.jpeg.len() / 4 * 3 - padding)),
        ];
        let ratio = css_width.map(|css| (f64::from(self.width) / css * 1000.0).round() / 1000.0);
        for (key, fact) in facts.into_iter().chain(ratio.map(|r| ("dpr", json!(r)))) {
            if let Some(said) = about.get_mut(key) {
                *said = fact;
            }
        }
    }
}

/// The best JPEG of a picture that fits `level` within `bounds`, else the smallest one.
fn rendition(encoded: &str, level: usize, bounds: Bounds) -> Option<Rendition> {
    let mut decoder = decoder(encoded)?;
    let orientation = decoder.orientation().ok()?;
    let mut image = DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(orientation);
    let (width, height) = image.dimensions();
    let (part, whole) = bounds.side;
    let longest = (width.max(height) * part / whole).max(1);
    let mut rgb = image.into_rgba8();
    // JPEG has no alpha. Composite on white instead of exposing hidden RGB values.
    for pixel in rgb.pixels_mut() {
        let a = u16::from(pixel[3]);
        for channel in &mut pixel.0[..3] {
            *channel = (255 - (255 - u16::from(*channel)) * a / 255) as u8;
        }
    }
    let image = DynamicImage::ImageRgba8(rgb);
    let mut best: Option<Rendition> = None;
    for (edge, quality) in LADDER.into_iter().filter(|(edge, _)| *edge <= bounds.edge) {
        let side = edge.min(longest);
        let resized = if side < width.max(height) {
            image.thumbnail(side, side).into_rgb8()
        } else {
            image.to_rgb8()
        };
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, quality)
            .encode_image(&resized)
            .ok()?;
        let jpeg = STANDARD.encode(jpeg);
        let fits = jpeg.len() <= level;
        if best
            .as_ref()
            .is_none_or(|known| jpeg.len() < known.jpeg.len())
        {
            best = Some(Rendition {
                jpeg,
                width: resized.width(),
                height: resized.height(),
            });
        }
        if fits {
            break;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_recognizes_size_errors() {
        for message in [
            "413",
            "HTTP 413",
            "Request Entity Too Large",
            "payload_too_large",
            "request-too-large",
        ] {
            assert!(too_large(message));
        }
        for message in [
            "HTTP 4130",
            "model-413",
            "input has 413 tokens",
            "413 tokens remaining",
            "HTTP 429",
            "context length exceeded",
        ] {
            assert!(!too_large(message));
        }
    }

    #[tokio::test]
    async fn larger_pictures_are_lowered_without_reordering_parts() {
        let mut images = Vec::new();
        for edge in [64, 128, 160, 192, 224] {
            let image = image::RgbImage::from_fn(edge, edge, |x, y| {
                image::Rgb([(x * y) as u8, (x ^ y) as u8, (x + 7 * y) as u8])
            });
            let mut png = Cursor::new(Vec::new());
            image.write_to(&mut png, image::ImageFormat::Png).unwrap();
            images.push(json!({"type":"image","mimeType":"image/png","data":STANDARD.encode(png.into_inner()),"edge":edge}));
        }
        let mut recovery = Recovery::default();
        let resized = recovery
            .shrink(json!({"images":images}), "HTTP 413")
            .await
            .unwrap();
        assert_eq!(resized["images"][0], images[0]);
        for (index, original) in images.iter().enumerate().skip(1) {
            assert_eq!(resized["images"][index]["edge"], original["edge"]);
            assert_eq!(resized["images"][index]["mimeType"], "image/jpeg");
        }
    }

    #[tokio::test]
    async fn unusable_images_never_retry_or_disappear() {
        let mut recovery = Recovery::default();
        assert_eq!(
            recovery.shrink(json!({"images":[]}), "HTTP 413").await,
            Err(SizeError::Payload)
        );
        let empty = json!({"type":"image","mimeType":"image/png","data":""});
        let untyped = json!({"type":"image","data":"AAAA"});
        let sent = Recovery::default()
            .shrink(
                json!({"images":[empty, picture(200, 200), untyped]}),
                "HTTP 413",
            )
            .await
            .unwrap();
        assert_eq!(sent["images"][0], empty);
        assert_eq!(sent["images"][2], untyped);
        assert_eq!(
            recovery
                .shrink(
                    json!({"images":[{"type":"image","data":"invalid"}]}),
                    "HTTP 413"
                )
                .await,
            Err(SizeError::Exhausted)
        );
    }

    /// A picture with noise, so its size follows its pixel count.
    fn picture(width: u32, height: u32) -> Value {
        let mut seed = 7_u32;
        let image = image::RgbImage::from_fn(width, height, |x, y| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let n = (seed >> 27) as u8;
            image::Rgb([
                (x / 4) as u8 ^ n,
                (y / 4) as u8 ^ n,
                ((x + y) / 8) as u8 ^ n,
            ])
        });
        let mut png = Cursor::new(Vec::new());
        image.write_to(&mut png, image::ImageFormat::Png).unwrap();
        json!({"type":"image","mimeType":"image/png","data":STANDARD.encode(png.into_inner())})
    }

    fn size(part: &Value) -> usize {
        part["data"].as_str().unwrap().len()
    }

    fn dimensions(part: &Value) -> (u32, u32) {
        let bytes = STANDARD.decode(part["data"].as_str().unwrap()).unwrap();
        image::load_from_memory(&bytes).unwrap().dimensions()
    }

    #[tokio::test]
    async fn a_declared_size_follows_the_picture_that_is_sent() {
        let mut declared = picture(900, 600);
        for (key, value) in [
            ("width", 900),
            ("height", 600),
            ("cssWidth", 450),
            ("cssHeight", 300),
            ("dpr", 2),
        ] {
            declared[key] = json!(value);
        }
        declared["imageMetadata"] = json!({"width": 900, "height": 600, "mimeType": "image/png", "byteLen": size(&declared)});
        let small = {
            let mut small = picture(40, 40);
            small["width"] = json!(40);
            small
        };
        let request = json!({"images": [declared, small, picture(700, 500)]});
        let mut recovery = Recovery::default();
        let mut sent = request.clone();
        for _ in 0..MAX_EPOCHS {
            sent = recovery.shrink(sent, "HTTP 413").await.unwrap();
            let part = &sent["images"][0];
            let (width, height) = dimensions(part);
            assert!(width < 900);
            assert_eq!(
                (&part["width"], &part["height"]),
                (&json!(width), &json!(height))
            );
            assert_eq!(
                (&part["cssWidth"], &part["cssHeight"]),
                (&json!(450), &json!(300))
            );
            let ratio = part["dpr"].as_f64().unwrap();
            assert!((ratio - f64::from(width) / 450.0).abs() < 0.001, "{ratio}");
            let bytes = STANDARD
                .decode(part["data"].as_str().unwrap())
                .unwrap()
                .len();
            assert_eq!(
                part["imageMetadata"],
                json!({"width": width, "height": height, "mimeType": "image/jpeg", "byteLen": bytes})
            );
            assert_eq!(sent["images"][1], request["images"][1]);
            assert!(sent["images"][2].get("width").is_none(), "nothing is added");
        }
    }

    #[tokio::test]
    async fn a_muse_part_keeps_its_own_names_for_the_new_picture() {
        let source = picture(900, 600);
        let request = json!({"input": [{
            "type": "image", "mediaType": "image/png", "base64Data": source["data"],
            "imageMetadata": {"mediaType": "image/png", "pixelWidth": 900, "pixelHeight": 600},
        }]});
        let mut recovery = Recovery::default();
        let mut sent = request;
        for _ in 0..MAX_EPOCHS {
            sent = recovery.shrink(sent, "HTTP 413").await.unwrap();
            let part = &sent["input"][0];
            let (width, height) = dimensions(&json!({"data": part["base64Data"]}));
            assert!(width < 900);
            assert_eq!(part["mediaType"], "image/jpeg");
            assert_eq!(
                part["imageMetadata"],
                json!({"mediaType": "image/jpeg", "pixelWidth": width, "pixelHeight": height})
            );
        }
    }

    #[test]
    fn reads_the_limit_a_refusal_states() {
        for (message, limit) in [
            (
                "request exceeds the maximum of 20971520 bytes",
                Some(20_971_520),
            ),
            ("413: 31.5 MB is over the 20 MB limit", Some(20_000_000)),
            ("maximum allowed size is 8 MiB", Some(8 * 1024 * 1024)),
            ("body limit 10,485,760 bytes", Some(10_485_760)),
            ("limit 512kb", Some(512_000)),
            ("HTTP 413 Request Entity Too Large", None),
            ("request too large, retry in 30 seconds", None),
            ("too large: 12 bytes", None),
            ("413 model b2 mbps 5 mbit", None),
        ] {
            assert_eq!(stated_limit(message), limit, "{message}");
        }
    }

    #[test]
    fn water_level_lowers_only_the_largest() {
        assert_eq!(water_level(&[100, 900, 300], 1300), usize::MAX);
        assert_eq!(water_level(&[100, 900, 300], 1000), 600);
        assert_eq!(water_level(&[900, 300, 100], 1000), 600);
        assert_eq!(water_level(&[100, 900, 800], 700), 300);
        assert_eq!(water_level(&[10, 10], 0), 0);
    }

    #[tokio::test]
    async fn every_large_picture_is_lowered_to_fit_the_stated_limit() {
        let mut parts: Vec<Value> = (0..7).map(|_| picture(640, 480)).collect();
        parts.insert(3, picture(48, 32));
        let request = json!({"message":"compare","images":parts});
        let whole = request.to_string().len();
        let limit = whole / 3;
        let refusal = format!("HTTP 413: the maximum is {limit} bytes");
        let sent = Recovery::default()
            .shrink(request.clone(), &refusal)
            .await
            .unwrap();
        assert!(
            sent.to_string().len() <= limit,
            "{}",
            sent.to_string().len()
        );
        assert_eq!(sent["message"], "compare");
        assert_eq!(
            sent["images"][3], request["images"][3],
            "a small picture keeps its bytes"
        );
        for index in [0, 1, 2, 4, 5, 6, 7] {
            let (width, height) = dimensions(&sent["images"][index]);
            assert_eq!(width * 3, height * 4, "aspect ratio of picture {index}");
            assert!(width >= 320, "no smaller than needed: {width}");
        }
        let again = Recovery::default().shrink(request, &refusal).await.unwrap();
        assert_eq!(sent, again, "the same request gives the same bytes");
    }

    #[tokio::test]
    async fn a_second_form_is_made_from_the_original_pictures() {
        let request = json!({"images":[picture(900, 600), picture(40, 40)]});
        let mut recovery = Recovery::default();
        let first = recovery.shrink(request.clone(), "HTTP 413").await.unwrap();
        assert_eq!(recovery.epoch, 1);
        // Whatever the caller hands back, the next form does not build on the refused one.
        let mut stale = first.clone();
        stale["images"][0]["data"] = Value::String("A".repeat(size(&first["images"][0])));
        let second = recovery.shrink(stale, "HTTP 413").await.unwrap();
        assert_eq!(recovery.epoch, 2);
        assert!(size(&second["images"][0]) * 100 <= size(&first["images"][0]) * 95);
        let (width, height) = dimensions(&second["images"][0]);
        assert!(width <= 900 * 9 / 16, "{width}x{height}");
        assert!((width * 2).abs_diff(height * 3) <= 3, "{width}x{height}");
        assert_eq!(second["images"][1], request["images"][1]);
        assert_eq!(
            recovery.shrink(second, "HTTP 413").await,
            Err(SizeError::Exhausted),
            "two resends at most"
        );
    }

    #[tokio::test]
    async fn a_picture_that_cannot_be_read_does_not_ruin_the_others() {
        let unreadable = json!({"type":"image","mimeType":"image/webp","data":"A".repeat(400_000)});
        let request = json!({"images":[unreadable, picture(800, 600)]});
        let sent = Recovery::default()
            .shrink(request.clone(), "maximum is 300000 bytes")
            .await
            .unwrap();
        assert_eq!(sent["images"][0], request["images"][0]);
        assert!(size(&sent["images"][1]) < size(&request["images"][1]));
        assert!(dimensions(&sent["images"][1]).0 >= 448);
    }
}
