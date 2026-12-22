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
