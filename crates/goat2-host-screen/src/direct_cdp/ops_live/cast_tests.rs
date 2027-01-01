// discipline-allow: test-bloat-ratio integration test covering ops_live/cast.rs, events_transport.rs, and script_effect.rs
//! A cast against a scripted Chrome: pictures a real one sends too rarely to wait for.
use super::cast::{self, CastFeed, CastPicture};
use crate::direct_cdp::browser::{Browser, SessionRole};
use crate::direct_cdp::egress::AgentPolicy;
use crate::direct_cdp::events::{handle_transport_event, handle_with_target};
use crate::direct_cdp::guard::LoopbackGrants;
use crate::direct_cdp::lifecycle::HeadlessChromiumLifecycle;
use crate::direct_cdp::stability_transport_tests::attached_tab;
use crate::direct_cdp::tab::Context;
use crate::direct_cdp::transport::{CdpError, CdpEvent, CdpTarget, CdpTransport, TransportEvent};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use goat2_contracts::PreviewFrameMime;
use image::ImageFormat;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;

/// Noise, or one flat colour for seed 0.
fn picture(format: ImageFormat, (width, height): (u32, u32), mut seed: u32) -> String {
    let pixels = image::RgbImage::from_fn(width, height, |_, _| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        image::Rgb([seed as u8, (seed >> 8) as u8, (seed >> 16) as u8])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    pixels.write_to(&mut out, format).unwrap();
    STANDARD.encode(out.into_inner())
}

#[tokio::test]
async fn a_webp_within_the_limits_is_kept_and_a_larger_one_becomes_a_smaller_jpeg() {
    let small = picture(ImageFormat::WebP, (1440, 900), 0);
    let kept = cast::fitted(small.clone(), ImageFormat::WebP, (1440, 900), 1440);
    let kept = kept.await.expect("a picture");
    assert_eq!((kept.mime, kept.width), (PreviewFrameMime::ImageWebp, 1440));
    assert_eq!(kept.base64, small, "not one byte is encoded again");

    let noise = picture(ImageFormat::WebP, (1440, 900), 7);
    assert!(noise.len() > super::LIVE_FRAME_MAX_BYTES * 4 / 3);
    for (webp, width) in [(noise, 1440), (small.clone(), 960)] {
        let smaller = cast::fitted(webp, ImageFormat::WebP, (1440, 900), width);
        let smaller = smaller.await.expect("a picture");
        assert_eq!(smaller.mime, PreviewFrameMime::ImageJpeg);
        let jpeg = STANDARD.decode(smaller.base64).unwrap();
        assert!(jpeg.len() <= super::LIVE_FRAME_MAX_BYTES && smaller.width <= width);
        crate::screen::bounded_image::decode_as(&jpeg, ImageFormat::Jpeg).expect("decodes");
    }
    // Neither another page size nor broken bytes are shown.
    for (data, size) in [(small, (390, 844)), ("UklGRg==".to_owned(), (1440, 900))] {
        let refused = cast::fitted(data, ImageFormat::WebP, size, 1440).await;
        assert!(refused.is_none());
    }
}

/// Keeps the quality of each start of the screencast. The first start at a low one fails.
struct Chrome(watch::Sender<Vec<u64>>);

#[async_trait::async_trait]
impl CdpTransport for Chrome {
    async fn call(
        &self,
        _: &CdpTarget,
        method: &str,
        params: Value,
        _: Instant,
    ) -> Result<Value, CdpError> {
        if method == "Page.startScreencast" {
            self.0
                .send_modify(|starts| starts.push(params["quality"].as_u64().unwrap()));
            if *self.0.borrow() == [65, 65, 65, 65, 40] {
                return Err(CdpError::Closed);
            }
        }
        Ok(match method {
            "Page.captureScreenshot" => json!({"data": picture(ImageFormat::WebP, (1440, 900), 0)}),
            _ => json!({}),
        })
    }
    fn is_closed(&self) -> bool {
        false
    }
    async fn close(&self) {}
}

/// A frame Chrome numbers as of its start `run` and times at `at` microseconds.
fn send_frame(browser: &Arc<Browser>, (run, at): (i64, u64), size: (u32, u32), seed: u32) {
    let params = json!({
        "data": picture(ImageFormat::Jpeg, (144, 90), seed), "sessionId": run,
        "metadata": {"deviceWidth": size.0, "deviceHeight": size.1, "timestamp": at as f64 / 1_000_000.0},
    });
    let event = CdpEvent::new(
        Some("page".to_owned()),
        "Page.screencastFrame".to_owned(),
        params,
    );
    handle_with_target(browser, event, None);
}

async fn next(feed: &mut CastFeed) -> Option<Arc<CastPicture>> {
    let changed = tokio::time::timeout(Duration::from_millis(700), feed.changed()).await;
    changed.ok().filter(|lives| *lives)?;
    feed.picture()
}

#[tokio::test]
async fn a_cast_never_shows_a_picture_of_an_older_look_or_of_a_wrong_size() {
    let (starts, started) = watch::channel(Vec::new());
    let chrome = Arc::new(Chrome(starts));
    let (_events, events) = tokio::sync::mpsc::unbounded_channel();
    let lifecycle = Arc::new(HeadlessChromiumLifecycle::new(chrome.clone()));
    let browser = Browser::from_external_transport(
        chrome.clone(),
        lifecycle,
        events,
        Arc::new(|| AgentPolicy {
            agent_access: true,
            ..AgentPolicy::default()
        }),
        false,
        "test".to_owned(),
        (8, 32),
    );
    let context = Arc::new(Context {
        id: "context".to_owned(),
        thread_key: "t".to_owned(),
        ephemeral: false,
        grants: LoopbackGrants::default(),
        _proxy: None,
    });
    let tab = attached_tab(context, "page");
    let tab_ref = serde_json::from_value(tab.tab_ref()).unwrap();
    let id = tab.tab_id.clone();
    {
        let mut state = browser.state.lock().unwrap();
        state
            .sessions
            .insert("page".to_owned(), SessionRole::Tab(id.clone()));
        state.tabs.insert(id.clone(), tab);
    }
    let qualities = started.clone();
    let started = |times: usize| {
        let mut started = started.clone();
        async move {
            let starts = started.wait_for(|starts| starts.len() >= times);
            tokio::time::timeout(Duration::from_secs(10), starts)
                .await
                .map(drop)
        }
    };
    let page = (1440, 900);
    let mut feed = cast::open(&browser, &tab_ref, 1440).expect("a cast");
    let first = feed.look_again();
    started(1).await.unwrap();
    send_frame(&browser, (1, cast::now_micros()), page, 0);
    assert_eq!(next(&mut feed).await.expect("a picture").look, first);

    // The gate moved: what was drawn before stays unseen. Chrome numbers a frame when it is encoded, so a slow
    // one of the older start can carry the new number, and it times a frame a little ahead.
    let asked = cast::now_micros();
    let second = feed.look_again();
    started(2).await.unwrap();
    for (run, lead) in [(1, 0), (2, 0), (2, 10_000), (2, 30_000)] {
        send_frame(&browser, (run, asked + lead), page, 3);
        // Only the page as it was taken since then is shown.
        if let Some(settled) = next(&mut feed).await {
            assert_eq!(
                (settled.look, settled.image.mime),
                (second, PreviewFrameMime::ImageWebp)
            );
        }
    }
    send_frame(&browser, (2, cast::now_micros()), page, 5);
    send_frame(&browser, (2, asked), page, 3);
    let shown = next(&mut feed).await.expect("a picture");
    assert_eq!(
        (shown.look, shown.image.base64.clone()),
        (second, picture(ImageFormat::Jpeg, (144, 90), 5))
    );

    // A person held the tab while it was drawn, though they have given it back by now.
    browser.with_tab(&id, |tab| {
        tab.live.held_until = cast::now_micros() + 60_000_000
    });
    send_frame(&browser, (2, cast::now_micros()), page, 11);
    assert!(next(&mut feed).await.expect("a picture").held);

    // Chrome on macOS can forget the size it was given: that is not shown, the page as it is taken then is. The cast
    // ends when it lasts.
    feed.look_again();
    started(3).await.unwrap();
    send_frame(&browser, (3, cast::now_micros()), (1200, 800), 9);
    let sharp = next(&mut feed).await.expect("the page as it was taken");
    assert_eq!(sharp.image.mime, PreviewFrameMime::ImageWebp);
    while next(&mut feed).await.is_some() {}
    send_frame(&browser, (3, cast::now_micros()), (1200, 800), 9);
    assert!(!feed.changed().await, "the cast ended");

    // Nobody's line keeps up: the quality is lowered, and stays for two seconds after each try. A start that fails
    // brings the old quality back.
    let mut feed = cast::open(&browser, &tab_ref, 1440).expect("a cast again");
    feed.look_again();
    started(4).await.unwrap();
    let (began, mut seeds) = (Instant::now(), 30..);
    for (is_crowded, starts, least) in [(true, 6, 0), (true, 7, 2), (false, 8, 4)] {
        feed.set_crowded(is_crowded);
        while qualities.borrow().len() < starts && began.elapsed() < Duration::from_secs(20) {
            let now = cast::now_micros();
            send_frame(&browser, (4, now), page, seeds.next().unwrap());
            next(&mut feed).await.expect("a picture");
        }
        assert!(began.elapsed() >= Duration::from_secs(least));
    }
    assert_eq!(*qualities.borrow(), [65, 65, 65, 65, 40, 65, 40, 65]);

    // Another session took the tab over: what runs on the old one is over too.
    browser.with_tab(&id, |tab| tab.session_id = "other".to_owned());
    assert!(!feed.changed().await, "the cast ended");
}

#[tokio::test]
async fn external_tab_screencast_runs_for_local_owner_with_dynamic_viewport_and_stays_blocked_for_remote()
 {
    let (starts, mut started) = watch::channel(Vec::new());
    let (acks_tx, mut acks_rx) = watch::channel(0usize);
    struct ExtChrome {
        starts: watch::Sender<Vec<u64>>,
        acks: watch::Sender<usize>,
    }
    #[async_trait::async_trait]
    impl CdpTransport for ExtChrome {
        async fn call(
            &self,
            _: &CdpTarget,
            method: &str,
            params: Value,
            _: Instant,
        ) -> Result<Value, CdpError> {
            match method {
                "Page.startScreencast" => {
                    self.starts
                        .send_modify(|s| s.push(params["quality"].as_u64().unwrap_or(0)));
                    Ok(json!({}))
                }
                "Page.screencastFrameAck" => {
                    self.acks.send_modify(|n| *n += 1);
                    Ok(json!({}))
                }
                _ => Ok(json!({})),
            }
        }
        fn is_closed(&self) -> bool {
            false
        }
        async fn close(&self) {}
    }

    let chrome = Arc::new(ExtChrome {
        starts,
        acks: acks_tx,
    });
    let (_events, events) = tokio::sync::mpsc::unbounded_channel();
    let lifecycle = Arc::new(HeadlessChromiumLifecycle::new(chrome.clone()));
    let browser = Browser::from_external_transport(
        chrome,
        lifecycle,
        events,
        Arc::new(|| AgentPolicy {
            agent_access: true,
            ..AgentPolicy::default()
        }),
        false,
        "test".to_owned(),
        (8, 32),
    );
    let context = Arc::new(Context {
        id: "context".to_owned(),
        thread_key: "t".to_owned(),
        ephemeral: false,
        grants: LoopbackGrants::default(),
        _proxy: None,
    });
    let mut tab = attached_tab(context, "page");
    tab.external_tab_id = Some(7);
    let tab_ref = serde_json::from_value(tab.tab_ref()).unwrap();
    let id = tab.tab_id.clone();
    {
        let mut state = browser.state.lock().unwrap();
        state
            .sessions
            .insert("page".to_owned(), SessionRole::Tab(id.clone()));
        state.tabs.insert(id, tab);
    }

    // Remote / non-owner viewers keep redacted polling (no external screencast).
    assert!(cast::open_with_options(&browser, &tab_ref, 1440, false).is_none());

    // Local owner gets external Page.startScreencast and accepts dynamic non-1440x900 viewport frames.
    let mut feed =
        cast::open_with_options(&browser, &tab_ref, 1440, true).expect("local owner cast");
    let first = feed.look_again();
    tokio::time::timeout(Duration::from_secs(5), started.wait_for(|s| !s.is_empty()))
        .await
        .expect("startScreencast sent")
        .unwrap();

    // Send frame with dynamic viewport (1280x720) — would be rejected as stray on headless 1440x900!
    let dynamic_size = (1280, 720);
    let params = json!({
        "data": picture(ImageFormat::Jpeg, (128, 72), 42),
        "sessionId": 1,
        "metadata": {
            "deviceWidth": dynamic_size.0,
            "deviceHeight": dynamic_size.1,
            "timestamp": cast::now_micros() as f64 / 1_000_000.0
        },
    });
    let target = CdpTarget::chrome_tab(7, None);
    handle_transport_event(
        &browser,
        TransportEvent::Cdp {
            target,
            method: "Page.screencastFrame".to_owned(),
            params,
        },
    );
    let shown = next(&mut feed)
        .await
        .expect("dynamic external frame delivered");
    assert_eq!(shown.look, first);
    assert_eq!(shown.viewport, dynamic_size);

    tokio::time::timeout(Duration::from_secs(2), acks_rx.wait_for(|&n| n > 0))
        .await
        .expect("screencastFrameAck sent")
        .unwrap();
}
