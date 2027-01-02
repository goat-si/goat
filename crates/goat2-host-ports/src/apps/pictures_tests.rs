use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use super::*;
use crate::screen::image_ingest::ImageCodec;

/// 4 by 2 pixels.
const SMALL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAQAAAACCAIAAADwyuo0AAAAEElEQVR42mMQqYiCIwZkDgBbWgcx1DvrswAAAABJRU5ErkJggg==";
/// 4096 by 2 pixels.
const WIDE: &str = "iVBORw0KGgoAAAANSUhEUgAAEAAAAAACCAIAAABX146FAAAAOElEQVR42u3QMQ0AAAgDsIlAHUqQj40dTaqgmVsAAAAAAAAAAAAAAKBcFAAAAAAAAAAAAAAAQL8HQe3BpaD1VpIAAAAASUVORK5CYII=";
/// 4 by 2 lossless WebP (34 bytes -> 48 base64 chars, shorter than the 90-char PNG floor).
const WEBP_SMALL: &str = "UklGRhoAAABXRUJQVlA4TA0AAAAvA0AAAChZkSvT/wIAAA==";
/// 4 by 2 lossless WebP with alpha.
const WEBP_ALPHA: &str = "UklGRhoAAABXRUJQVlA4TA0AAAAvA0AAEChZkStTwAIAAA==";
/// 4096 by 2 lossless WebP.
const WEBP_WIDE: &str = "UklGRhoAAABXRUJQVlA4TA0AAAAv/08AAChZkSvT/wIAAA==";

fn url(base64: &str) -> String {
    format!("data:image/png;base64,{base64}")
}

fn omitted(why: &str) -> Value {
    json!({"type": "image_omitted", "reason": why})
}

#[test]
fn pictures_leave_the_text_wherever_they_are_and_their_bytes_say_what_they_are() {
    let as_jpeg = IngestOptions {
        codec: Some(ImageCodec::Jpeg),
        ..IngestOptions::default()
    };
    let small = STANDARD.decode(SMALL).unwrap();
    let mut jpeg = ingest(&small, &as_jpeg).unwrap().bytes;
    jpeg.extend(b"<script>");
    let structured = json!({"frame": "hero", "dataUrl": url(SMALL)});
    let mut answer = json!({
        "content": [
            {"type": "image", "mimeType": "image/webp", "data": STANDARD.encode(&jpeg)},
            {"type": "resource", "resource": {"uri": "app://hero", "mimeType": "image/png", "blob": WIDE}},
            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": WIDE}},
            {"type": "text", "text": structured.to_string()},
        ],
        "links": [{"mimeType": "image/png", "data": "https://example.com/hero.png"}, {"mimeType": "image/png", "data": "assets/hero"}],
        "structuredContent": structured,
    });
    let taken = take(&mut answer);
    // Each picture comes once, as GOAT drew it again, so nothing else in its file comes along.
    assert_eq!(taken.len(), 3);
    assert!(taken[0].bytes.starts_with(&[0xFF, 0xD8]));
    assert!(!taken[0].bytes.ends_with(b"<script>"));
    let line = |n: usize, mime: &str, width: u32, height: u32| {
        assert_eq!(taken[n].mime_type, mime);
        json!({"type": "image", "imageRef": taken[n].image_ref, "mimeType": mime, "width": width, "height": height})
    };
    let mut wide = line(1, "image/png", 2000, 1);
    wide["originalWidth"] = json!(4096);
    wide["originalHeight"] = json!(2);
    let structured = json!({"frame": "hero", "dataUrl": line(2, "image/png", 4, 2)});
    let expected = json!({
        "content": [
            {"type": "image", "mimeType": "image/webp", "data": line(0, "image/jpeg", 4, 2)},
            {"type": "resource", "resource": {"uri": "app://hero", "mimeType": "image/png", "blob": wide}},
            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": wide}},
            {"type": "text", "text": structured.to_string()},
        ],
        "links": [{"mimeType": "image/png", "data": "https://example.com/hero.png"}, {"mimeType": "image/png", "data": "assets/hero"}],
        "structuredContent": structured,
    });
    assert_eq!(answer, expected);
}

#[test]
fn an_agent_hears_why_a_picture_is_missing() {
    let svg = "data:image/svg+xml;base64,PHN2Zy8+";
    let text = STANDARD.encode([b'x'; 70]);
    let mut answer = json!([url("UklGRg=="), {"mimeType": "image/png", "blob": text}, svg]);
    assert!(take(&mut answer).is_empty());
    let unreadable = omitted(UNREADABLE);
    let expected = json!([unreadable, {"mimeType": "image/png", "blob": unreadable}, svg]);
    assert_eq!(answer, expected);

    // One that cannot be read counts as well.
    let mut many: Vec<_> = (0..MOST).map(|n| url(&format!("{n}"))).collect();
    many.push(url(SMALL));
    let mut many = json!(many);
    assert!(take(&mut many).is_empty());
    assert_eq!(many[MOST], omitted(TOO_MANY));

    let size = take(&mut json!(url(SMALL)))[0].bytes.len();
    let mut two = json!([url(SMALL), url(WIDE)]);
    assert!(take_up_to(size - 1, usize::MAX, &mut two).is_empty());
    assert_eq!(two, json!([omitted(TOO_LARGE), omitted(TOO_LARGE)]));
    let mut two = json!([url(SMALL), url(WIDE)]);
    assert_eq!(take_up_to(usize::MAX, size, &mut two).len(), 1);
    assert_eq!(two[1], omitted(TOO_MANY));
}

#[test]
fn webp_pictures_decode_cleanly_and_reject_malformed_or_oversized() {
    let wurl = |b64: &str| format!("data:image/webp;base64,{b64}");
    let spaced_small = format!("{}\n{}", &WEBP_SMALL[..2], &WEBP_SMALL[2..]);
    let alpha_tail = [&STANDARD.decode(WEBP_ALPHA).unwrap()[..], b"<script>"].concat();
    let fake_path = "UklGR/not/a/webp/asset/path/long/enough/name";
    let mut answer = json!({
        "content": [
            {"type": "image", "mimeType": "image/webp", "data": spaced_small},
            wurl(&STANDARD.encode(&alpha_tail)),
            wurl(WEBP_WIDE),
        ],
        "links": [
            {"mimeType": "image/webp", "data": "https://example.com/a.webp"},
            {"mimeType": "image/webp", "data": fake_path},
        ],
    });
    let taken = take(&mut answer);
    assert_eq!(taken.len(), 3);
    assert!(!taken[1].bytes.ends_with(b"<script>"));
    let first = &answer["content"][0]["data"];
    assert_eq!(
        (&first["width"], &first["height"], &first["mimeType"]),
        (&json!(4), &json!(2), &json!("image/png"))
    );
    let wide = &answer["content"][2];
    assert_eq!(
        (&wide["width"], &wide["height"], &wide["originalWidth"]),
        (&json!(2000), &json!(1), &json!(4096))
    );
    assert_eq!(answer["links"][0]["data"], "https://example.com/a.webp");
    assert_eq!(answer["links"][1]["data"], fake_path);

    let bad_raw: [&[u8]; 5] = [
        &STANDARD.decode(WEBP_SMALL).unwrap()[..18],
        b"RIFF\x10\0\0\0WEBPVP8L\x04\0\0\0\x2f\xff\xff\xff",
        b"RIFF\x04\0\0\0WAVE1234",
        b"RIFF\x16\0\0\0WEBPVP8X\x0a\0\0\0\0\0\0\0\x00\x40\x00\x00\x00\x00",
        b"RIFF\x14\0\0\0WEBPVP8L\x08\0\0\0\x2f\xff\xff\xff\x0f\0\0\0",
    ];
    let mut bad = json!(bad_raw.map(|b| wurl(&STANDARD.encode(b))));
    assert!(take(&mut bad).is_empty() && UNREADABLE.contains("WebP"));
    assert_eq!(bad, json!(vec![omitted(UNREADABLE); 5]));
}
