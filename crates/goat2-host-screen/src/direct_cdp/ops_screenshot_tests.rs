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
                "<html><body style=\"margin:0;background:#0000ff\"></body></html>".to_owned(),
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
