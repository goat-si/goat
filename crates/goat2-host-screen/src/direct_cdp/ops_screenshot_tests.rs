use super::*;
use crate::direct_cdp::test_support::*;
use goat2_contracts::screen_relay::ScreenTabOutcome;

fn region(x: u32, y: u32, width: u32, height: u32) -> ScreenTabScreenshotRegion {
    ScreenTabScreenshotRegion {
        x,
        y,
        width,
        height,
    }
}

#[test]
fn a_region_covers_whole_pixels_and_stops_at_the_images_edge() {
    let cut = |r: ScreenTabScreenshotRegion, scale: f64, offset: (f64, f64)| {
        region_pixels(&r, (200, 100), (scale, scale), offset).map(|b| (b.x, b.y, b.width, b.height))
    };
    assert_eq!(
        cut(region(10, 20, 30, 40), 1.0, (0.0, 0.0)),
        Some((10, 20, 30, 40))
    );
    // Two image pixels per CSS pixel.
    assert_eq!(
        cut(region(10, 20, 30, 10), 0.5, (0.0, 0.0)),
        Some((20, 40, 60, 20))
    );
    // A zoomed page: the image starts at CSS (50, 10) and shows 2 pixels per CSS pixel.
    assert_eq!(
        cut(region(40, 0, 20, 20), 0.5, (50.0, 10.0)),
        Some((0, 0, 20, 20))
    );
    assert_eq!(
        cut(region(190, 90, 500, 500), 1.0, (0.0, 0.0)),
        Some((190, 90, 10, 10))
    );
    assert_eq!(cut(region(200, 0, 10, 10), 1.0, (0.0, 0.0)), None);
    assert_eq!(
        cut(region(0, 0, u32::MAX, u32::MAX), 1.0, (0.0, 0.0)),
        Some((0, 0, 200, 100))
    );
}

const PAGE: &str = r#"<html><body style="margin:0;background:#00ff00">
<input type="password" value="hunter2-field" style="position:absolute;left:100px;top:100px;width:200px;height:60px;box-sizing:border-box;border:0;background:#ff0000;color:#0000ff;font-size:40px">
</body></html>"#;

/// Near `wanted` in every channel (JPEG is lossy).
fn near(pixel: &image::Rgb<u8>, wanted: [u8; 3]) -> bool {
    pixel.0.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 24)
}

#[tokio::test]
async fn regions_and_jpegs_only_ever_hold_masked_pixels() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html(PAGE)).await;
    let tab = open(&port, &server.url("/")).await;
    let shoot = |mut request: Value| {
        request["op"] = json!("screenshot");
        request["tabRef"] = tab.clone();
        send(&port, request)
    };
    let image_of = |outcome: ScreenTabOutcome, mime: &str| {
        let value = ok_parts(outcome).1.unwrap();
        assert_eq!(value["mimeType"], mime);
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(value["base64"].as_str().unwrap())
            .unwrap();
        let image = image::load_from_memory(&bytes).unwrap().to_rgb8();
        assert_eq!(
            json!([image.width(), image.height()]),
            json!([value["pixelWidth"], value["pixelHeight"]])
        );
        image
    };
    // The whole field and a green border around it.
    let around = json!({"x": 80, "y": 80, "width": 240, "height": 100});
    let whole = json!({"region": around, "format": "jpeg", "quality": 90});
    for (request, mime) in [
        (whole, "image/jpeg"),
        (json!({"region": around}), "image/png"),
    ] {
        let image = image_of(shoot(request).await, mime);
        assert_eq!(image.dimensions(), (240, 100));
        assert!(near(image.get_pixel(2, 2), [0, 255, 0]), "the page shows");
        // No red or blue of the field anywhere, block edges included.
        let leaked = image
            .pixels()
            .filter(|p| !near(p, [0, 255, 0]))
            .filter(|p| p.0[0] > 170 || p.0[2] > 170)
            .count();
        assert_eq!(leaked, 0);
        assert!(
            near(image.get_pixel(120, 50), [128, 128, 128]),
            "the field is masked"
        );
    }
    let full = image_of(shoot(json!({"format": "jpeg"})).await, "image/jpeg");
    assert_eq!(full.dimensions(), (1440, 900));
    let edge = shoot(json!({"region": {"x": 1400, "y": 890, "width": 100, "height": 100}})).await;
    assert_eq!(image_of(edge, "image/png").dimensions(), (40, 10));

    let outside = shoot(json!({"region": {"x": 5000, "y": 0, "width": 10, "height": 10}})).await;
    assert_eq!(refusal(outside), "params_not_allowed");
    assert!(image_options(json!({"quality": 0}).as_object().unwrap()).is_none());
    assert!(image_options(json!({"format": "webp"}).as_object().unwrap()).is_none());
    assert!(
        image_options(
            json!({"region": {"x": 0, "y": 0, "width": 0, "height": 5}})
                .as_object()
                .unwrap()
        )
        .is_none()
    );
    port.shutdown().await;
}

/// The page of a same-site iframe: green, with a red password field.
const FRAMED: &str = r#"<body style="margin:0;background:#00ff00"><input type=password value=hunter2-field style="position:absolute;left:200px;top:80px;width:200px;height:60px;box-sizing:border-box;border:0;background:#ff0000;color:#ff0000"></body>"#;
/// The same page with two canvases that are drawn at every frame and nothing to hide.
const CANVASES: &str = r#"<body style="margin:0;background:#00ff00"><canvas id=a width=200 height=100></canvas><canvas id=b width=200 height=100></canvas><script>let n=0;(function f(){n+=1;for(const c of [a,b]){const x=c.getContext('2d');x.fillStyle='#0000ff';x.fillRect(n%200,0,20,100)}requestAnimationFrame(f)})()</script></body>"#;

/// Counts the pixels of a screenshot of a page with body, whose iframe loads inside: green, red and mask grey.
async fn colours(body: String, inside: &'static str) -> Option<(usize, usize, usize)> {
    let port = port_or_skip()?;
    let page: &'static str =
        Box::leak(format!("<html><body style='margin:0'>{body}</body></html>").into_boxed_str());
    let server = Server::start(std::sync::Arc::new(move |path: &str| {
        html(if path == "/inside" { inside } else { page })(path)
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    let shot = send(&port, json!({"op": "screenshot", "tabRef": tab})).await;
    let value = ok_parts(shot).1.unwrap();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(value["base64"].as_str().unwrap())
        .unwrap();
    let image = image::load_from_memory(&bytes).unwrap().to_rgb8();
    port.shutdown().await;
    let count = |is: &dyn Fn([u8; 3]) -> bool| image.pixels().filter(|p| is(p.0)).count();
    Some((
        count(&|p| p == [0, 255, 0]),
        count(&|p| i32::from(p[0]) > i32::from(p[1]) + 40),
        count(&|p| p == [128; 3]),
    ))
}

fn framed(style: &str) -> String {
    format!(
        "<iframe src='/inside' style='border:0;padding:5px;width:600px;height:200px;transform-origin:0 0;{style}'></iframe>"
    )
}

#[tokio::test]
async fn a_scaled_iframe_shows_all_but_its_password_field() {
    for (name, body, scale) in [
        ("half size", framed("transform:scale(.5)"), 0.25),
        ("wider than high", framed("transform:scale(1.4,.6)"), 0.84),
        (
            "the scale property",
            framed("scale:.75;translate:40px 30px"),
            0.5625,
        ),
        ("zoom", framed("zoom:.8"), 0.64),
        ("not scaled", framed(""), 1.0),
        (
            "a scaled parent",
            format!(
                "<div style='transform:scale(.7);transform-origin:0 0;padding:30px'>{}</div>",
                framed("transform:scale(1.2)")
            ),
            0.7056,
        ),
    ] {
        let Some((green, red, grey)) = colours(body.clone(), FRAMED).await else {
            return;
        };
        assert_eq!(red, 0, "{name}: a part of the field shows");
        let (field, page) = (200.0 * 60.0 * scale, 600.0 * 200.0 * scale);
        assert!(grey as f64 >= field * 0.98, "{name}: {grey} of {field}");
        assert!(
            grey as f64 <= field * 1.15 + 200.0,
            "{name}: {grey} of {field}"
        );
        assert!(
            green as f64 >= (page - field) * 0.95,
            "{name}: {green} of {page}"
        );
        let (_, _, grey) = colours(body, CANVASES).await.unwrap();
        assert_eq!(
            grey, 0,
            "{name}: nothing is hidden on a page without secrets"
        );
    }
}

/// Where the boxes of such a frame are drawn is not known, so all of it stays hidden.
#[tokio::test]
async fn an_iframe_that_is_turned_mirrored_or_in_3d_stays_hidden_whole() {
    for style in [
        "transform:rotate(12deg)",
        "rotate:12deg",
        "transform:scaleX(-1);margin-left:620px",
        "transform:skewX(20deg)",
        "transform:perspective(500px) rotateY(30deg)",
    ]
    .map(framed)
    .into_iter()
    // Turned by a closed shadow root, and hanging out of the boxes that are masked for it.
    .chain([("rotate(180deg) scale(1.2)", ""), ("rotate(1deg)", "height:600px"), ("rotate(.08deg)", "")].map(|(turn, size)| format!(
        "<div id=host><section style='width:0;height:0'>{}</section></div><script>host.attachShadow({{mode:'closed'}}).innerHTML = '<div style=\"margin:300px 0 0 800px;width:0;height:0;transform-origin:0 0;transform:{turn}\"><slot></slot></div>'</script>",
        framed(size)
    ))) {
        let Some((green, red, grey)) = colours(style.clone(), FRAMED).await else {
            return;
        };
        assert_eq!((green, red), (0, 0), "{style}");
        assert!(grey > 20_000, "{style}: {grey}");
    }
}

#[test]
fn a_refusal_names_what_kind_of_thing_was_hidden_and_none_of_it() {
    let secret = "hunter2-zebra";
    let collection = |fields: Value| {
        let raw = json!({"ok": true, "dpr": 1.0, "viewportWidth": 100.0, "viewportHeight": 100.0, "scrollX": 0.0, "scrollY": 0.0, "docWidth": 100.0, "docHeight": 100.0,
            "fields": fields, "texts": [], "opaque": [], "overflow": false});
        let collection = scripts::parse_redaction_collection(&raw).unwrap();
        let decision = redact::decide_screenshot_frame(
            &scripts::to_collected_frame(&collection),
            &DynamicSecrets::default(),
        );
        Collected {
            collection,
            decision,
        }
    };
    let field = json!([{"index": 0, "type": "password", "autocomplete": null, "name": secret, "id": null, "ariaLabel": secret, "placeholder": null, "title": null,
        "labelTexts": [secret], "value": secret, "maskedByCss": false, "rects": [{"x": 1.0, "y": 1.0, "width": 5.0, "height": 5.0}]}]);
    let refusal = unredactable("page_unreadable", "verify", Some(&collection(field)));
    assert!(!refusal.to_string().contains(secret));
    assert_eq!(
        refusal["diagnostic"],
        json!({"rule": "page_unreadable", "category": "sensitive_field", "phase": "verify", "elementRole": "field", "frameKind": "top"})
    );
    // It passes the contract as it is: a word outside the lists would make the whole answer unreadable.
    let outcome = crate::direct_cdp::outcome::to_outcome(refusal, false);
    let ScreenTabOutcome::Refused {
        diagnostic: Some(told),
        ..
    } = outcome
    else {
        panic!("{outcome:?}");
    };
    assert_eq!(
        told.rule,
        goat2_contracts::screen_relay::ScreenTabDiagnosticRule::PageUnreadable
    );
    let clean = unredactable("image_masking", "mask", Some(&collection(json!([]))));
    assert_eq!(clean["diagnostic"]["category"], "none");
}
