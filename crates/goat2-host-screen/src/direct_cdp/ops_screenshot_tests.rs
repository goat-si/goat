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

#[test]
fn the_setting_and_the_parsed_host_decide_what_a_capture_hides() {
    use BrowserCaptureRedaction::{All, Off, SkipLocalhost};
    let local = [
        "http://localhost:3000/login",
        "http://127.0.0.1:5173",
        "http://[::1]:8080/",
        "https://app.localhost/",
    ];
    let other = [
        "https://localhost.evil.com/",
        "https://127.0.0.1.evil.com/",
        "https://example.com/?next=http://localhost",
        "https://localhost@example.com/",
        "null",
        "",
    ];
    for page in local {
        assert!(Screening::for_page(Some(SkipLocalhost), page) == Screening::ForeignFrames);
    }
    for page in other {
        assert!(
            Screening::for_page(Some(SkipLocalhost), page) == Screening::Full,
            "{page}"
        );
    }
    for page in local.into_iter().chain(other) {
        assert!(Screening::for_page(Some(All), page) == Screening::Full);
        assert!(
            Screening::for_page(None, page) == Screening::Full,
            "no policy yet"
        );
        assert!(Screening::for_page(Some(Off), page) == Screening::Off);
    }
}

#[test]
fn a_frame_of_another_process_is_not_read() {
    let page = |frame: Value| json!({"nodeType": 9, "children": [{"nodeType": 1, "nodeName": "HTML", "frameId": "top", "children": [frame]}]});
    let mut frame = json!({"nodeType": 1, "nodeName": "IFRAME", "frameId": "child"});
    assert!(has_unread_frame(&page(frame.clone())));
    frame["contentDocument"] = json!({"nodeType": 9});
    assert!(!has_unread_frame(&page(frame)));
    assert!(!has_unread_frame(&page(
        json!({"nodeType": 1, "nodeName": "P"})
    )));
}

/// A red password field, a red box with a token in a closed shadow root and a blue frame of another origin.
const SCREENED_PAGE: &str = r#"<html><body style="margin:0;background:#00ff00">
<input type="password" value="hunter2-field" style="position:absolute;left:100px;top:100px;width:200px;height:60px;box-sizing:border-box;border:0;background:#ff0000">
<div id="host" style="position:absolute;left:100px;top:200px;width:200px;height:60px"></div>
<iframe sandbox src="/frame" style="position:absolute;left:100px;top:300px;width:200px;height:60px;border:0"></iframe>
<script>document.getElementById("host").attachShadow({mode:"closed"}).innerHTML='<div style="height:60px;background:#ff0000"></div>';</script>
</body></html>"#;

async fn set_capture_redaction(
    port: &crate::direct_cdp::port::DirectCdpTabPort,
    mode: BrowserCaptureRedaction,
) {
    let mut policy = port.browser_policy();
    policy.generation += 1;
    policy.capture_redaction = Some(mode);
    port.set_browser_policy(policy).await;
}

#[tokio::test]
async fn the_setting_decides_what_real_captures_hide() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(std::sync::Arc::new(|path: &str| {
        let sandboxed = vec![(
            "Content-Security-Policy".to_owned(),
            "sandbox allow-scripts".to_owned(),
        )];
        match path {
            "/frame" => (
                "text/html".to_owned(),
                Vec::new(),
                "<html><body style=\"margin:0;background:#0000ff\">framed-90ce31</body></html>".to_owned(),
            ),
            "/same" => (
                "text/html".to_owned(),
                Vec::new(),
                SCREENED_PAGE.replace("<iframe sandbox", "<iframe"),
            ),
            "/generated" => (
                "text/html".to_owned(),
                Vec::new(),
                "<html><head><link rel=stylesheet href=/s.css></head><body><p>Plain</p></body></html>"
                    .to_owned(),
            ),
            "/s.css" => (
                "text/css".to_owned(),
                Vec::new(),
                "p::before { content: 'generated-77ab10' }".to_owned(),
            ),
            "/contents" => (
                "text/html".to_owned(),
                Vec::new(),
                "<style>p::after { display: contents; content: 'generated-77ab10' }</style><p>Plain</p>"
                    .to_owned(),
            ),
            "/icons" => (
                "text/html".to_owned(),
                Vec::new(),
                "<style>i::before { content: 'x' }</style>".to_owned() + &"<i>a</i>".repeat(3000),
            ),
            "/live" => (
                "text/html".to_owned(),
                Vec::new(),
                SCREENED_PAGE.replace(
                    "<script>",
                    "<p style=\"margin-top:500px\"><b>handed-</b><i>over-51f0c2</i></p><script>",
                ),
            ),
            "/sandboxed" => ("text/html".to_owned(), sandboxed, SCREENED_PAGE.to_owned()),
            _ => ("text/html".to_owned(), Vec::new(), SCREENED_PAGE.to_owned()),
        }
    }))
    .await;
    let local = open(&port, &server.url("/")).await;
    let sandboxed = open(&port, &server.url("/sandboxed")).await;
    // The field, the closed shadow root and the frame, as far as they show.
    let capture = |tab: Value, covered: bool| {
        let port = &port;
        async move {
            let request = json!({"op": "screenshot", "tabRef": tab, "region": {"x": 0, "y": 0, "width": 400, "height": 400}});
            let value = ok_parts(send(port, request).await).1.unwrap();
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(value["base64"].as_str().unwrap())
                .unwrap();
            let image = image::load_from_memory(&bytes).unwrap().to_rgb8();
            let plain = near(image.get_pixel(10, 10), [0, 255, 0]);
            assert_eq!(plain, !covered, "the page itself shows");
            (
                near(image.get_pixel(280, 150), [255, 0, 0]),
                near(image.get_pixel(280, 250), [255, 0, 0]),
                near(image.get_pixel(280, 350), [0, 0, 255]),
            )
        }
    };
    let shown = |tab: Value| capture(tab, false);
    use BrowserCaptureRedaction::{All, Off, SkipLocalhost};
    let hidden = (false, false, false);
    assert_eq!(shown(local.clone()).await, hidden, "no policy yet");
    set_capture_redaction(&port, All).await;
    assert_eq!(shown(local.clone()).await, hidden);
    set_capture_redaction(&port, SkipLocalhost).await;
    assert_eq!(
        shown(local.clone()).await,
        (true, true, false),
        "a frame that is not local stays covered in a local page"
    );
    assert_eq!(
        shown(sandboxed.clone()).await,
        hidden,
        "a document without the local origin is screened"
    );
    set_capture_redaction(&port, Off).await;
    assert_eq!(shown(local.clone()).await, (true, true, true));
    assert_eq!(shown(sandboxed).await, (true, true, true));
    // A secret GOAT has in use is hidden in every mode. Here it is split over two elements, which covers the picture.
    let live = open(&port, &server.url("/live")).await;
    for mode in [Off, SkipLocalhost] {
        set_capture_redaction(&port, mode).await;
        assert!(shown(live.clone()).await.0, "nothing is in use yet");
        let held =
            crate::secrets::redact::register_live_secret_variants("handed-over-51f0c2").unwrap();
        assert_eq!(capture(live.clone(), true).await, hidden);
        assert!(shown(local.clone()).await.0, "other pages are not");
        drop(held);
    }
    // Text that only a stylesheet adds has no box to cover, so there is no picture.
    let shoot = |tab: &Value| send(&port, json!({"op": "screenshot", "tabRef": tab.clone()}));
    for path in ["/generated", "/contents"] {
        let generated = open(&port, &server.url(path)).await;
        for mode in [Off, SkipLocalhost, All] {
            set_capture_redaction(&port, mode).await;
            ok_parts(shoot(&generated).await);
            let held =
                crate::secrets::redact::register_live_secret_variants("generated-77ab10").unwrap();
            assert_eq!(
                refusal(shoot(&generated).await),
                "redaction_refused",
                "{path} {mode:?}"
            );
            drop(held);
        }
    }
    // A page full of generated icons is still captured. A secret in a frame that can be read screens the whole page. A
    // sandboxed frame cannot be read once Chrome gives it a process of its own (157 does, older ones do not): then the
    // frame is covered and the page around it follows the setting.
    let icons = open(&port, &server.url("/icons")).await;
    let same = open(&port, &server.url("/same")).await;
    set_capture_redaction(&port, Off).await;
    assert_eq!(shown(same.clone()).await, (true, true, true));
    // Dark pixels of the frame's words on its blue ground.
    let text_in_frame = |tab: Value| {
        let port = &port;
        async move {
            let request = json!({"op": "screenshot", "tabRef": tab, "region": {"x": 100, "y": 300, "width": 200, "height": 60}});
            let value = ok_parts(send(port, request).await).1.unwrap();
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(value["base64"].as_str().unwrap())
                .unwrap();
            let image = image::load_from_memory(&bytes).unwrap().to_rgb8();
            image.pixels().filter(|p| p.0[2] < 100).count()
        }
    };
    assert!(text_in_frame(same.clone()).await > 20);
    let held = crate::secrets::redact::register_live_secret_variants("framed-90ce31").unwrap();
    for mode in [Off, SkipLocalhost, All] {
        set_capture_redaction(&port, mode).await;
        ok_parts(shoot(&icons).await);
        // Its background shows, its text does not.
        assert_eq!(shown(same.clone()).await, (false, false, true), "{mode:?}");
        assert_eq!(text_in_frame(same.clone()).await, 0, "{mode:?}");
        let (field, root, frame) = shown(local.clone()).await;
        assert!(!frame, "the secret stays covered: {mode:?}");
        assert_eq!(field, root, "{mode:?}");
        assert!(mode != All || !field, "{mode:?}");
    }
    drop(held);
    set_capture_redaction(&port, All).await;
    assert_eq!(shown(local).await, hidden, "and back");

    // The blocked hosts hold in every mode.
    let mut policy = port.browser_policy();
    policy.generation += 1;
    policy.capture_redaction = Some(Off);
    policy.blocked_browser_hosts = vec!["127.0.0.1".to_owned()];
    port.set_browser_policy(policy).await;
    let blocked = send(&port, json!({"op": "open", "url": server.url("/")})).await;
    assert_eq!(refusal(blocked), "blocked_host");
    port.shutdown().await;
}

/// Labels and names the headless rules did not know, on fields in plain type, in a real page.
#[tokio::test]
async fn one_time_code_and_passcode_fields_are_masked() {
    const FIELD: &str = "value=482913 style='display:block;width:300px;height:60px;border:0;background:#ff0000;color:#ff0000'>";
    for (name, field, masked) in [
        ("a name", "<input name=oneTimeCode ", true),
        ("an id", "<input id=one_time_code ", true),
        ("autocomplete", "<input autocomplete=one-time-code ", true),
        ("a placeholder", "<input placeholder=패스코드 ", true),
        ("a label", "<label for=x>패스코드</label><input id=x ", true),
        ("a plain field", "<input name=postcode ", false),
    ] {
        let Some((_, red, _)) = colours(format!("<meta charset=utf-8>{field}{FIELD}"), "").await
        else {
            return;
        };
        // The field is 18,000 pixels. The edges of a label's letters have a few reddish ones.
        assert_eq!(red < 500, masked, "{name}: {red}");
    }
}

/// Text the page draws as dots is hidden where it is drawn, also outside the box of the element that asks for it.
#[tokio::test]
async fn text_drawn_as_dots_is_masked_outside_fields_too() {
    let line = |style: &str| {
        format!(
            "<div style='font:40px/50px sans-serif;color:#ff0000'><div style='{style}'>plain words</div></div>"
        )
    };
    let dots = "-webkit-text-security:disc";
    for (name, body, shows) in [
        ("plain", line(""), true),
        ("dots", line(dots), false),
        ("no box", line(&format!("{dots};display:contents")), false),
        ("beyond its box", line(&format!("{dots};height:0")), false),
        (
            "a card number right in a shadow root",
            "<div id=h style='font:40px/50px sans-serif;color:#ff0000'></div><script>h.attachShadow({mode:'open'}).textContent='4111 1111 1111 1111'</script>".to_owned(),
            false,
        ),
    ] {
        let Some((_, red, grey)) = colours(body, "").await else {
            return;
        };
        assert_eq!(
            (red > 100, grey > 1000),
            (shows, !shows),
            "{name}: {red} red, {grey} grey"
        );
    }
}

use super::super::observe_tests::{Fixture, runs, scripted};

/// A page whose paragraph has three generated texts: one with a box and two without, and a menu that is not displayed
/// and holds icons without boxes.
async fn generated_page(contents: &'static str, fails: bool) -> Fixture {
    let pseudo = |id: i64| json!({"nodeType": 1, "nodeId": id, "backendNodeId": id + 100, "pseudoType": "before", "nodeName": "::before"});
    let element = |id: i64, name: &str, children: Vec<Value>, pseudos: Vec<Value>| json!({"nodeType": 1, "nodeId": id, "backendNodeId": id + 100, "nodeName": name, "children": children, "pseudoElements": pseudos});
    let icons = (30..60).map(|id| element(id + 100, "I", vec![], vec![pseudo(id)]));
    let menu = element(
        10,
        "DIV",
        vec![element(11, "UL", icons.collect(), vec![])],
        vec![],
    );
    let text = element(4, "P", vec![], vec![pseudo(5), pseudo(6), pseudo(7)]);
    let body = element(3, "BODY", vec![text, menu], vec![]);
    let root = json!({"nodeType": 9, "nodeId": 1, "backendNodeId": 101, "children": [element(2, "HTML", vec![body], vec![])]});
    let snapshot = json!({
        "strings": ["normal", "\"boxed\""],
        "documents": [{
            "nodes": {"backendNodeId": [101, 102, 103, 104, 105, 110]},
            "layout": {"nodeIndex": [0, 1, 2, 3, 4], "styles": [[0], [0], [0], [0], [1]]},
        }],
    });
    scripted("https://app.example/", move |method, params| match method {
        "DOM.getDocument" => Some(Ok(json!({"root": root.clone()}))),
        "DOMSnapshot.captureSnapshot" => Some(Ok(snapshot.clone())),
        "CSS.getComputedStyleForNode" if fails => {
            Some(Err(crate::direct_cdp::transport::CdpError::Protocol {
                code: -32000,
                message: "gone".to_owned(),
            }))
        }
        "CSS.getComputedStyleForNode" => {
            let display = if params["nodeId"] == 10 {
                "none"
            } else {
                "contents"
            };
            Some(Ok(json!({"computedStyle": [
                {"name": "display", "value": display}, {"name": "content", "value": contents},
            ]})))
        }
        _ => None,
    })
    .await
}

#[tokio::test]
async fn generated_text_without_boxes_is_read_in_one_go() {
    let held = crate::secrets::redact::register_live_secret_variants("dotted-line-6be1").unwrap();
    for (contents, fails, expected) in [
        ("\"plain\"", false, Screening::Full),
        ("\"dotted-line-6be1\"", false, Screening::Refused),
        ("\"plain\"", true, Screening::Full),
    ] {
        let fixture = generated_page(contents, fails).await;
        assert!(
            Screening::of(&fixture.handle).await == expected,
            "{contents} {fails}"
        );
        let transport = &fixture.transport;
        assert_eq!(transport.sent("CSS.enable"), 1, "{contents} {fails}");
        assert_eq!(transport.sent("CSS.disable"), 1, "{contents} {fails}");
        // Nothing of the menu is drawn, so none of its icons is read.
        let icons = transport.count(|method, params| {
            method == "CSS.getComputedStyleForNode"
                && params["nodeId"]
                    .as_i64()
                    .is_some_and(|id| (30..60).contains(&id))
        });
        assert_eq!(icons, 0, "{contents} {fails}");
        // A fully screened capture collects its boxes itself.
        let collected = transport.count(|_, params| runs(params, scripts::COLLECT_REDACTION_FN));
        assert_eq!(collected, 0, "{contents} {fails}");
    }
    drop(held);
}
