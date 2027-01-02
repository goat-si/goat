//! Permanent security tests for pre-paint isolated-world visual secret-field blanking:
//! password, OTP, cc-number/cc-csc, [data-sensitive], strict CSP (style-src 'none'),
//! open shadow DOM, cross-origin OOP iframe, ref-counted lease expiry, frames_known gating,
//! and mid-capture navigation fail-closed behavior.

use super::*;
use crate::direct_cdp::test_support::*;
use base64::Engine as _;
use serde_json::json;
use std::sync::Arc;

async fn tab_handle_for(
    port: &crate::direct_cdp::port::DirectCdpTabPort,
    tab: &Value,
) -> TabHandle {
    let browser = port.running_browser().await.expect("running browser");
    let tab_id = tab["tabId"].as_str().expect("tabId").to_owned();
    let (session_id, external_tab_id) = browser
        .with_tab(&tab_id, |t| (t.session_id.clone(), t.external_tab_id))
        .expect("tab entry");
    TabHandle {
        browser,
        tab_id,
        session_id,
        external_tab_id,
        request_id: "prepaint-test".to_owned(),
        deadline: Instant::now() + Duration::from_secs(20),
        frame: None,
    }
}

async fn raw_screenshot_rgb(handle: &TabHandle) -> image::RgbImage {
    let shot = handle
        .cdp(
            "Page.captureScreenshot",
            json!({"format": "png", "fromSurface": true}),
        )
        .await
        .expect("raw screenshot");
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(shot["data"].as_str().expect("png base64"))
        .expect("valid base64");
    image::load_from_memory(&bytes)
        .expect("valid png")
        .to_rgb8()
}

fn is_black(pixel: &image::Rgb<u8>) -> bool {
    pixel.0[0] <= 4 && pixel.0[1] <= 4 && pixel.0[2] <= 4
}

fn is_green(pixel: &image::Rgb<u8>) -> bool {
    pixel.0[0] <= 20 && pixel.0[1] >= 220 && pixel.0[2] <= 20
}

fn is_red(pixel: &image::Rgb<u8>) -> bool {
    pixel.0[0] >= 220 && pixel.0[1] <= 20 && pixel.0[2] <= 20
}

#[tokio::test]
async fn prepaint_blanks_password_otp_card_sensitive_and_open_shadow_dom_and_restores() {
    let Some(port) = port_or_skip() else { return };
    let page = r#"<!doctype html><html><body style="margin:0;background:#00ff00">
      <input id="pw" type="password" value="hunter2" style="position:fixed;left:20px;top:20px;width:120px;height:40px;border:0;background:#ff0000;color:#0000ff">
      <input id="otp" type="text" autocomplete="one-time-code" value="987654" style="position:fixed;left:160px;top:20px;width:120px;height:40px;border:0;background:#ff0000;color:#0000ff">
      <input id="cc" type="text" autocomplete="billing cc-number" value="4111111111111111" style="position:fixed;left:300px;top:20px;width:120px;height:40px;border:0;background:#ff0000;color:#0000ff">
      <input id="csc" type="text" autocomplete="cc-csc" value="731" style="position:fixed;left:440px;top:20px;width:120px;height:40px;border:0;background:#ff0000;color:#0000ff">
      <div id="ds" data-sensitive="true" style="position:fixed;left:20px;top:90px;width:120px;height:40px;background:#ff0000;color:#0000ff"><span>secret</span></div>
      <div id="optout" data-sensitive="false" style="position:fixed;left:160px;top:90px;width:120px;height:40px;background:#00ff00;color:#00ff00">ok</div>
      <div id="shadow-host" style="position:fixed;left:300px;top:90px;width:120px;height:40px"></div>
      <script>
        const sr = document.getElementById('shadow-host').attachShadow({ mode: 'open' });
        sr.innerHTML = '<input type="password" value="shadow-pw" style="width:120px;height:40px;border:0;background:#ff0000;color:#0000ff">';
      </script>
    </body></html>"#;
    let server = Server::start(html(page)).await;
    let tab = open(&port, &server.url("/")).await;
    let handle = tab_handle_for(&port, &tab).await;

    let guard1 = PrePaintBlankGuard::acquire(&handle, true, DEFAULT_LEASE_MS)
        .await
        .expect("acquire hold 1");
    let guard2 = PrePaintBlankGuard::acquire(&handle, true, DEFAULT_LEASE_MS)
        .await
        .expect("acquire overlapping hold 2");
    assert!(guard1.blank_since_secs() > 0.0);
    assert!(guard2.blank_since_secs() >= guard1.blank_since_secs());
    assert!(handle.with_tab(|t| t.live.blank_since).unwrap_or(0) > 0);

    let blanked = raw_screenshot_rgb(&handle).await;
    for (name, (x, y)) in [
        ("password", (80, 40)),
        ("otp", (220, 40)),
        ("cc-number", (360, 40)),
        ("cc-csc", (500, 40)),
        ("data-sensitive", (80, 110)),
        ("open-shadow-dom", (360, 110)),
    ] {
        let px = blanked.get_pixel(x, y);
        assert!(
            is_black(px),
            "{name} at ({x},{y}) must be black, got {px:?}"
        );
    }
    assert!(
        is_green(blanked.get_pixel(220, 110)),
        "[data-sensitive=false] must stay unblanked"
    );
    guard1.verify(&handle).await.expect("hold 1 verify");
    guard2.verify(&handle).await.expect("hold 2 verify");

    // Releasing hold 1 must keep blanking active while hold 2 is still held.
    guard1.release(&handle).await;
    let still_blanked = raw_screenshot_rgb(&handle).await;
    assert!(
        is_black(still_blanked.get_pixel(80, 40)),
        "ref-counted hold 2 must preserve blanking"
    );

    // Releasing final hold restores the original page styling.
    guard2.release(&handle).await;
    let restored = raw_screenshot_rgb(&handle).await;
    assert!(
        is_red(restored.get_pixel(80, 40)),
        "password input must restore after all holds release"
    );
    port.shutdown().await;
}

#[tokio::test]
async fn prepaint_blanks_under_strict_csp_style_src_none() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|_path: &str| {
        let headers = vec![(
            "Content-Security-Policy".to_owned(),
            "style-src 'none'".to_owned(),
        )];
        let body = r#"<!doctype html><html><body>
          <input type="password" value="csp-secret" width="200" height="80">
          <div data-sensitive>csp-sensitive</div>
        </body></html>"#;
        ("text/html".to_owned(), headers, body.to_owned())
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    let handle = tab_handle_for(&port, &tab).await;

    let guard = PrePaintBlankGuard::acquire(&handle, true, DEFAULT_LEASE_MS)
        .await
        .expect("adoptedStyleSheets must succeed under style-src 'none'");
    guard
        .verify(&handle)
        .await
        .expect("computed filter brightness(0) verified under strict CSP");

    // Verify computed filter directly on the password input in the page.
    let computed = handle
        .call_world(
            "(function () { var el = document.querySelector('input[type=password]'); return getComputedStyle(el).filter; })",
            &[],
        )
        .await
        .expect("computed style read");
    assert!(
        computed
            .as_str()
            .is_some_and(|f| f.contains("brightness(0)")),
        "expected brightness(0) under style-src 'none', got {computed:?}"
    );
    guard.release(&handle).await;
    port.shutdown().await;
}

#[tokio::test]
async fn prepaint_blanks_cross_origin_oop_iframe_and_fails_closed_on_mid_capture_navigation() {
    let Some(port) = port_or_skip() else { return };
    // Second loopback server on a distinct port creates a real cross-origin OOP iframe.
    let child_server = Server::start(html(
        r#"<!doctype html><html><body style="margin:0;background:#00ff00">
          <input id="oop-pw" type="password" value="oop-secret" style="position:fixed;left:20px;top:20px;width:160px;height:60px;border:0;background:#ff0000;color:#0000ff">
        </body></html>"#,
    ))
    .await;
    let child_url = child_server.url("/").replace("127.0.0.1", "localhost");
    let parent_html: &'static str = Box::leak(
        format!(
            r#"<!doctype html><html><body style="margin:0;background:#00ff00">
              <iframe src="{child_url}" style="position:fixed;left:40px;top:40px;width:240px;height:120px;border:0"></iframe>
            </body></html>"#
        )
        .into_boxed_str(),
    );
    let parent_server = Server::start(Arc::new(move |path: &str| {
        if path == "/next" {
            return html("<html><body><p>navigated</p></body></html>")(path);
        }
        html(parent_html)(path)
    }))
    .await;
    let tab = open(&port, &parent_server.url("/")).await;
    let handle = tab_handle_for(&port, &tab).await;

    // Wait until Chromium attaches the cross-origin OOP iframe session.
    assert!(
        eventually(|| async {
            frames_known(&handle)
                .await
                .is_some_and(|k| k.targets.iter().any(|t| !t.is_main))
        })
        .await,
        "cross-origin OOP iframe must attach and be reported by frames_known()"
    );

    let guard = PrePaintBlankGuard::acquire(&handle, true, DEFAULT_LEASE_MS)
        .await
        .expect("acquire across main + cross-origin OOP iframe");
    let blanked = raw_screenshot_rgb(&handle).await;
    // OOP iframe sits at (40,40), password input inside at (20,20) => (60..220, 60..120).
    let oop_px = blanked.get_pixel(120, 90);
    assert!(
        is_black(oop_px),
        "cross-origin OOP iframe password input must be blacked out, got {oop_px:?}"
    );
    guard
        .verify(&handle)
        .await
        .expect("verify before navigation");

    // Mid-capture navigation must fail closed as NavigationRace (timeOrigin / context invalidated).
    let next_url = parent_server.url("/next");
    let _ = handle.cdp("Page.navigate", json!({"url": next_url})).await;
    assert!(
        eventually(|| async {
            matches!(guard.verify(&handle).await, Err(BlankError::NavigationRace))
        })
        .await,
        "mid-capture navigation must fail closed with BlankError::NavigationRace"
    );
    guard.release(&handle).await;
    port.shutdown().await;
}

#[tokio::test]
async fn frames_known_fails_closed_when_auto_attach_is_unready() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html("<html><body><p>ok</p></body></html>")).await;
    let tab = open(&port, &server.url("/")).await;
    let handle = tab_handle_for(&port, &tab).await;

    assert!(frames_known(&handle).await.is_some());
    handle.with_tab(|t| t.oopif.set_auto_attach_ready(false));
    assert!(frames_known(&handle).await.is_none());
    assert_eq!(
        PrePaintBlankGuard::acquire(&handle, true, DEFAULT_LEASE_MS)
            .await
            .unwrap_err(),
        BlankError::Refused
    );
    handle.with_tab(|t| t.oopif.set_auto_attach_ready(true));
    let guard = PrePaintBlankGuard::acquire(&handle, true, DEFAULT_LEASE_MS)
        .await
        .expect("recovers once auto-attach is ready");
    guard.release(&handle).await;
    port.shutdown().await;
}
