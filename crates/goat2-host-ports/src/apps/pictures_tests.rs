use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use super::*;
use crate::screen::image_ingest::ImageCodec;

/// 4 by 2 pixels.
const SMALL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAQAAAACCAIAAADwyuo0AAAAEElEQVR42mMQqYiCIwZkDgBbWgcx1DvrswAAAABJRU5ErkJggg==";
/// 4096 by 2 pixels.
const WIDE: &str = "iVBORw0KGgoAAAANSUhEUgAAEAAAAAACCAIAAABX146FAAAAOElEQVR42u3QMQ0AAAgDsIlAHUqQj40dTaqgmVsAAAAAAAAAAAAAAKBcFAAAAAAAAAAAAAAAQL8HQe3BpaD1VpIAAAAASUVORK5CYII=";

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
    assert!(!taken[0].bytes.ends_with(b"<script>"));
    let line = |n: usize, width: u32, height: u32| {
        assert_eq!(taken[n].mime_type, "image/png");
        json!({"type": "image", "imageRef": taken[n].image_ref, "mimeType": "image/png", "width": width, "height": height})
    };
    let mut wide = line(1, 2000, 1);
    wide["originalWidth"] = json!(4096);
    wide["originalHeight"] = json!(2);
    let structured = json!({"frame": "hero", "dataUrl": line(2, 4, 2)});
    let expected = json!({
        "content": [
            {"type": "image", "mimeType": "image/webp", "data": line(0, 4, 2)},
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
