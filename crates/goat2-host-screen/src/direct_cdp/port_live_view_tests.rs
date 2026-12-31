//! A person in a live view of a headless tab: closing a tab they took control of, and opening an
//! address in it, against a real Chromium. Each test skips (NOT RUN) on a machine without a browser.

use super::*;
use crate::direct_cdp::test_support::*;
use goat2_contracts::screen_relay::ScreenTabOutcome;

/// Sets a cookie on /one and shows on every page which cookie the request carried.
async fn session_server() -> Server {
    Server::start(Arc::new(|path: &str| {
        let headers = if path == "/one" {
            vec![("Set-Cookie".to_owned(), "seen=person; Path=/".to_owned())]
        } else {
            Vec::new()
        };
        (
            "text/html".to_owned(),
            headers,
            format!("<html><head><title>{path}</title></head><body>page {path}</body></html>"),
        )
    }))
    .await
}

fn closed_ok(outcome: &ScreenTabOutcome) -> bool {
    matches!(outcome, ScreenTabOutcome::Ok { .. })
}

#[tokio::test]
async fn a_person_closes_a_headless_tab_they_took_control_of_and_an_agent_cannot() {
    let Some(port) = port_or_skip() else { return };
    let server = session_server().await;
    // Given back (the live view releases control before it closes), and still held.
    for give_back in [true, false] {
        let tab = open(&port, &server.url("/one")).await;
        ok_parts(send(&port, json!({"op": "human_take_control", "tabRef": tab})).await);
        if give_back {
            ok_parts(send(&port, json!({"op": "human_release_control", "tabRef": tab})).await);
        }
        for by_agent in [
            json!({"op": "close", "tabRef": tab}),
            json!({"op": "close", "tabRef": tab, "byPerson": false}),
        ] {
            assert_eq!(refusal(send(&port, by_agent).await), "user_in_control");
        }
        let closed = send(
            &port,
            json!({"op": "close", "tabRef": tab, "byPerson": true}),
        )
        .await;
        assert!(closed_ok(&closed), "give_back={give_back}: {closed:?}");
        assert_eq!(
            refusal(send(&port, json!({"op": "status", "tabRef": tab})).await),
            "tab_closed"
        );
    }
    port.shutdown().await;
}

#[tokio::test]
async fn a_person_navigates_the_tab_they_hold_and_keeps_its_session_and_control() {
    let Some(port) = port_or_skip() else { return };
    let server = session_server().await;
    let tab = open(&port, &server.url("/one")).await;
    let navigate = |url: String| json!({"op": "human_navigate", "tabRef": tab, "url": url});
    // Without control the address bar does nothing.
    assert_eq!(
        refusal(send(&port, navigate(server.url("/two"))).await),
        "not_in_control"
    );
    ok_parts(send(&port, json!({"op": "human_take_control", "tabRef": tab})).await);
    let (_, value) = ok_parts(send(&port, navigate(server.url("/two"))).await);
    let value = value.unwrap();
    assert_eq!(
        (&value["viewportWidth"], &value["viewportHeight"]),
        (&json!(1440), &json!(900))
    );
    // The same tab moved on, with the cookies its browser context holds.
    let hits = server.hits();
    let (_, cookie) = hits.iter().find(|(path, _)| path == "/two").unwrap();
    assert_eq!(cookie.as_deref(), Some("seen=person"));
    // The person still holds the tab: its lease lives on and the agent keeps waiting.
    let tab_id = tab["tabId"].as_str().unwrap();
    let lease = port
        .presence_leases()
        .active_lease_at(thread().as_str(), tab_id, std::time::Instant::now())
        .expect("the person's lease");
    assert_eq!(lease.owner_kind, LeaseOwnerKind::HumanRemote);
    assert_eq!(
        refusal(
            send(
                &port,
                json!({"op": "navigate", "tabRef": tab, "url": server.url("/agent")})
            )
            .await
        ),
        "user_in_control"
    );
    // The person's addresses pass the same checks as the agent's.
    for url in ["http://169.254.169.254/", "file:///etc/passwd"] {
        assert_eq!(
            refusal(send(&port, navigate(url.to_owned())).await),
            "params_not_allowed",
            "{url}"
        );
    }
    port.set_browser_policy(ScreenBrowserPolicy {
        generation: 1,
        agent_access: true,
        blocked_browser_hosts: vec!["blocked.example".to_owned()],
        capture_redaction: None,
    })
    .await;
    assert_eq!(
        refusal(send(&port, navigate("https://blocked.example/".to_owned())).await),
        "blocked_host"
    );
    // After the person gives the tab back, the agent has to look at the page they left it on.
    ok_parts(send(&port, json!({"op": "human_release_control", "tabRef": tab})).await);
    ok_parts(send(&port, json!({"op": "claim", "tabRef": tab})).await);
    assert!(read_until(&port, &tab, "page /two").await);
    port.shutdown().await;
}

/// The whole path of a remote viewer: the live-frames hub, the desktop-first port and a real page.
#[tokio::test]
async fn a_remote_viewer_watches_in_hd_navigates_in_place_and_closes_the_tab() {
    use crate::screen::headless_browser::{
        FallbackTabPort, HeadlessBrowser, HeadlessBrowserConfig,
    };
    use crate::screen::live_control::{LiveCloseTabRequest, LiveTabClose};
    use crate::screen::live_frames::{BrowserLiveFramesHub, BrowserPreviewWatch, BrowserViewerAsk};
    use crate::screen::relay::{TabPort, TabRelay};
    use goat2_contracts::{
        LiveViewController, LiveViewRemoteViewer, PreviewFrameCap, PreviewFrameDpr,
        PreviewFrameEvent, ThreadId,
    };
    if process::resolve_browser(None, None).is_none() {
        eprintln!("NOT RUN: no Chromium on this machine");
        return;
    }
    let data = tempfile::tempdir().unwrap();
    let config = HeadlessBrowserConfig::from_vars(None, None, None, data.path()).expect("on");
    let relay = TabRelay::new().disabled();
    relay.set_environment("env".to_owned());
    let headless = Arc::new(HeadlessBrowser::new(config));
    let port = Arc::new(FallbackTabPort::new(Arc::new(relay), Some(headless)));
    let server = session_server().await;
    let thread = ThreadId::new("t1");
    let open = request(json!({"op": "open", "url": server.url("/one")}));
    let TabSend::Answered(ScreenTabOutcome::Ok {
        tab_ref: Some(tab), ..
    }) = TabPort::send(&*port, &thread, open, soon()).await
    else {
        panic!("open was not served");
    };
    let tab_id = tab.tab_id.as_str();
    let hub = BrowserLiveFramesHub::from_tabs(port.clone());

    // The page is 1440 CSS px wide, so an HD viewer sees all of its pixels, polled or cast.
    use goat2_contracts::PreviewFrameMime::{ImageJpeg, ImageWebp};
    for (max_fps, wanted) in [(None, ImageJpeg), (Some(60), ImageWebp)] {
        let cap = PreviewFrameCap {
            dpr: PreviewFrameDpr::new(2.0),
            max_fps,
            ..PreviewFrameCap::default()
        };
        let mut viewer = hub.subscribe(BrowserPreviewWatch {
            thread_id: thread.clone(),
            tab_id: None,
            ask: BrowserViewerAsk::negotiated(Some(1920), None, Some(cap)),
        });
        let size = tokio::time::timeout(Duration::from_secs(20), async {
            while let Some((event, ..)) = viewer.next_stamped().await {
                if let PreviewFrameEvent::Frame {
                    width,
                    viewport_width,
                    mime,
                    ..
                } = event
                    && mime == wanted
                {
                    return (width, viewport_width);
                }
            }
            panic!("the live view ended");
        });
        assert_eq!(
            size.await.expect("a frame"),
            (1440, Some(1440)),
            "{wanted:?}"
        );
    }

    let viewer_id = hub.alloc_control_conn_id();
    let alive = Arc::new(AtomicBool::new(true));
    hub.take_control_remote(
        viewer_id,
        alive.clone(),
        &thread,
        Some(tab_id),
        None,
        LiveViewRemoteViewer::Phone,
    )
    .await
    .expect("take control");
    let url = goat2_contracts::screen_relay::ScreenRelayUrl::new(server.url("/two")).unwrap();
    let state = hub
        .navigate_tab_as(viewer_id, alive, &thread, Some(tab_id), url, false, true)
        .await
        .expect("navigate");
    assert_eq!(state.controller, LiveViewController::You);
    assert_eq!(state.tab_id.as_ref().map(|id| id.as_str()), Some(tab_id));
    let cookies = server.hits();
    let two = cookies.iter().find(|(path, _)| path == "/two").unwrap();
    assert_eq!(two.1.as_deref(), Some("seen=person"));

    let closed = hub
        .close_tab_as(LiveCloseTabRequest {
            thread_id: &thread,
            tab_id,
            remote: true,
            still_allowed: Arc::new(|| true),
        })
        .await;
    assert_eq!(closed.expect("close"), LiveTabClose::Closed);
    assert_eq!(port.resolve_live_tab(&thread, None), None);
    port.shutdown().await;
}
/// Draws 150 moving pictures, then rests.
const MOVING: &str = "<body style='margin:0'><div id=box style='position:fixed;width:300px;height:300px;background:linear-gradient(red,blue)'></div><p>words</p><script>let left = 150; const step = () => { box.style.left = left * 7 + 'px'; if (left--) requestAnimationFrame(step); }; requestAnimationFrame(step);</script></body>";

#[tokio::test]
async fn a_cast_moves_evenly_rests_sharp_and_ends_with_its_last_viewer() {
    use crate::direct_cdp::ops_live::cast::{CastFeed, CastPicture};
    async fn next(feed: &mut CastFeed, within: Duration) -> Option<Arc<CastPicture>> {
        let lives = tokio::time::timeout(within, feed.changed()).await.ok()?;
        assert!(lives, "the cast ended");
        feed.picture()
    }
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html(MOVING)).await;
    let tab = open(&port, &server.url("/")).await;
    let tab_id = tab["tabId"].as_str().unwrap().to_owned();
    let tab_ref = serde_json::from_value(tab).unwrap();
    // Long enough for a busy machine: how fast pictures come is measured, not asserted.
    let soon = Duration::from_secs(5);

    let mut feed = port.live_cast(&tab_ref, 1440).await.expect("a cast");
    assert!(
        port.live_cast(&tab_ref, 960).await.is_none(),
        "one width at a time"
    );
    let look = feed.look_again();
    next(&mut feed, soon).await.expect("a first picture");
    let from = Instant::now();
    for _ in 0..30 {
        next(&mut feed, soon).await.expect("the page moves");
    }
    eprintln!(
        "cast: {:.0} pictures a second",
        30.0 / from.elapsed().as_secs_f64()
    );

    // At rest one sharp picture stays, though taking it makes Chrome send the page once more.
    while next(&mut feed, Duration::from_secs(3)).await.is_some() {}
    let rested = feed.picture().expect("the last picture");
    assert_eq!(
        rested.image.mime,
        goat2_contracts::PreviewFrameMime::ImageWebp
    );

    // Whoever looks again gets the page drawn anew, also when nothing changed there.
    let later = feed.look_again();
    let anew = next(&mut feed, soon).await.expect("the page at once");
    assert!(rested.look == look && anew.look == later && later > look);
    assert_eq!((anew.image.width, anew.viewport), (1440, (1440, 900)));

    drop(feed);
    let browser = port.running_browser().await.unwrap();
    let is_cast = || browser.with_tab(&tab_id, |t| t.live.cast.is_some());
    assert!(eventually(|| async { is_cast() == Some(false) }).await);
    let mut back = port.live_cast(&tab_ref, 960).await.expect("a cast again");
    back.look_again();
    let narrow = next(&mut back, soon).await.expect("the page at once");
    assert_eq!(narrow.image.width, 960);
    port.shutdown().await;
}
