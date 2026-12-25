use super::*;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};

struct Fake {
    now: AtomicI64,
    polls: AtomicUsize,
    window_at: usize,
}
#[async_trait::async_trait]
impl LaunchDriver for Fake {
    async fn current_control(&self) -> Result<Option<String>, Box<ScreenRunError>> {
        Ok(Some("control".into()))
    }
    async fn request(
        &self,
        tool: &str,
        _args: Value,
        generation: Option<u64>,
    ) -> Result<(crate::cua::driver::EnvelopeReply, u64), Box<ScreenRunError>> {
        let value = if tool == "launch_app" {
            json!({"pid":42,"windows":[]})
        } else {
            assert_eq!(generation, Some(1));
            let n = self.polls.fetch_add(1, Ordering::SeqCst) + 1;
            if n >= self.window_at {
                json!({"windows":[{"window_id":7,"pid":42}]})
            } else {
                json!({"windows":[]})
            }
        };
        Ok((
            crate::cua::driver::EnvelopeReply {
                envelope: json!({"status":"settled","result":{"structuredContent":value}}),
                images: vec![],
            },
            1,
        ))
    }
    fn now_ms(&self) -> i64 {
        self.now.load(Ordering::SeqCst)
    }
    async fn sleep_ms(&self, ms: i64) {
        self.now.fetch_add(ms, Ordering::SeqCst);
    }
}
fn fake(window_at: usize) -> Fake {
    Fake {
        now: AtomicI64::new(0),
        polls: AtomicUsize::new(0),
        window_at,
    }
}
struct TimedFake {
    now: AtomicI64,
    polls: AtomicUsize,
    cut: bool,
}
#[async_trait::async_trait]
impl LaunchDriver for TimedFake {
    async fn current_control(&self) -> Result<Option<String>, Box<ScreenRunError>> {
        Ok(Some("control".into()))
    }
    async fn request(
        &self,
        tool: &str,
        _: Value,
        _: Option<u64>,
    ) -> Result<(crate::cua::driver::EnvelopeReply, u64), Box<ScreenRunError>> {
        let value = if tool == "launch_app" {
            json!({"pid":42,"windows":[]})
        } else if self.cut {
            json!({"message":"Driver reply exceeded the primitive channel limit."})
        } else {
            self.now.fetch_add(1900, Ordering::SeqCst);
            let n = self.polls.fetch_add(1, Ordering::SeqCst) + 1;
            if n < 3 {
                json!({"windows":[]})
            } else {
                json!({"windows":[{"window_id":7,"pid":42}]})
            }
        };
        Ok((
            crate::cua::driver::EnvelopeReply {
                envelope: json!({"status":"settled","result":{"structuredContent":value}}),
                images: vec![],
            },
            1,
        ))
    }
    fn now_ms(&self) -> i64 {
        self.now.load(Ordering::SeqCst)
    }
    async fn sleep_ms(&self, ms: i64) {
        self.now.fetch_add(ms, Ordering::SeqCst);
    }
}
// v1 DesktopTargetHost.launch.test.ts:504 (5s wait on non-darwin).
#[tokio::test]
async fn slow_poll_started_within_wait_can_bind() {
    let driver = TimedFake {
        now: AtomicI64::new(0),
        polls: AtomicUsize::new(0),
        cut: false,
    };
    let result = make_launch(
        &driver,
        "linux",
        &json!({"name":"Editor","bind":true}),
        20000,
        |_| json!({}),
    )
    .await
    .unwrap();
    let value = result.value.unwrap();
    assert_eq!(value["windowId"], 7);
    assert_eq!(value["hasWindow"], true);
    assert_eq!(driver.polls.load(Ordering::SeqCst), 3);
}
// v1 DesktopTargetHost.launch.test.ts:536.
#[tokio::test]
async fn truncated_window_list_fails_verification() {
    let driver = TimedFake {
        now: AtomicI64::new(0),
        polls: AtomicUsize::new(0),
        cut: true,
    };
    let error = make_launch(
        &driver,
        "darwin",
        &json!({"name":"Editor","bind":true}),
        20000,
        |_| json!({}),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "target_missing");
    assert!(error.effect_started);
    assert!(error.next_step.contains("looking for its window failed"));
}
// v1 DesktopTargetHost.launch.test.ts:420.
#[tokio::test]
async fn launch_waits_for_first_window_on_same_driver() {
    let driver = fake(3);
    let result = make_launch(
        &driver,
        "darwin",
        &json!({"name":"Editor","bind":true}),
        20000,
        |_| json!({"id":"target"}),
    )
    .await
    .unwrap();
    let value = result.value.unwrap();
    assert_eq!(value["launched"], true);
    assert_eq!(value["windowId"], 7);
    assert_eq!(value["hasWindow"], true);
    assert_eq!(value["pid"], 42);
    assert_eq!(driver.polls.load(Ordering::SeqCst), 3);
}
// v1 DesktopTargetHost.launch.test.ts:437, 522 (non-darwin still fails after 5s wait).
#[tokio::test]
async fn no_window_fails_after_wait() {
    let driver = fake(usize::MAX);
    let error = make_launch(
        &driver,
        "linux",
        &json!({"name":"Editor","bind":true}),
        20000,
        |_| json!({}),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, "target_missing");
    assert!(error.effect_started);
    assert!(error.next_step.contains("in 5 s"));
    assert!(error.next_step.contains("menu bar"));
    assert_eq!(driver.polls.load(Ordering::SeqCst), 49);
}

// C2: macOS app launched with zero windows polls for a bounded 2s and binds a windowless handle.
#[tokio::test]
async fn darwin_launch_without_window_binds_windowless_handle_after_2s_poll() {
    let driver = fake(usize::MAX);
    let mut bound_window_id = None;
    let result = make_launch(
        &driver,
        "darwin",
        &json!({"bundle_id":"com.apple.TextEdit","name":"TextEdit","bind":true}),
        20000,
        |binding| {
            bound_window_id = Some(binding.window_id);
            json!({"pid": binding.pid, "windowId": binding.window_id})
        },
    )
    .await
    .expect("darwin launch without window should return windowless handle");
    let value = result.value.unwrap();
    assert_eq!(bound_window_id, Some(0));
    assert_eq!(value["launched"], true);
    assert_eq!(value["windowId"], 0);
    assert_eq!(value["hasWindow"], false);
    assert_eq!(value["pid"], 42);
    assert_eq!(driver.now_ms(), DARWIN_WINDOW_POLL_MS);
    assert_eq!(driver.polls.load(Ordering::SeqCst), 19);
}

/// A launch whose reply already names its windows, as the pinned macOS driver's launch_app does.
struct Listed(Value);
#[async_trait::async_trait]
impl LaunchDriver for Listed {
    async fn current_control(&self) -> Result<Option<String>, Box<ScreenRunError>> {
        Ok(Some("control".into()))
    }
    async fn request(
        &self,
        tool: &str,
        _: Value,
        _: Option<u64>,
    ) -> Result<(crate::cua::driver::EnvelopeReply, u64), Box<ScreenRunError>> {
        assert_eq!(tool, "launch_app", "the reply named a window: no poll");
        Ok((
            crate::cua::driver::EnvelopeReply {
                envelope: json!({"status":"settled","result":{"structuredContent":self.0}}),
                images: vec![],
            },
            1,
        ))
    }
    fn now_ms(&self) -> i64 {
        0
    }
    async fn sleep_ms(&self, _: i64) {}
}
async fn launched_window(windows: Value) -> Value {
    let driver = Listed(json!({"pid": 42, "windows": windows}));
    make_launch(
        &driver,
        "darwin",
        &json!({"bundle_id":"com.example.Maps","bind":true}),
        20000,
        |_| json!({}),
    )
    .await
    .unwrap()
    .value
    .unwrap()["windowId"]
        .clone()
}

// The pinned driver's launch_app ranks titled windows first, so an untitled window in front
// (an app's modal) comes second in the array; its z_index says it is the front one.
#[tokio::test]
async fn launch_binds_the_front_window_by_z_index_not_array_order() {
    let windows = json!([
        {"window_id": 7, "pid": 42, "title": "Maps", "layer": 0, "z_index": 0, "is_on_screen": true,
         "bounds": {"x": 0, "y": 0, "width": 1000, "height": 700}},
        {"window_id": 55, "pid": 42, "title": "", "layer": 0, "z_index": 1, "is_on_screen": true,
         "bounds": {"x": 300, "y": 200, "width": 420, "height": 180}}
    ]);
    assert_eq!(launched_window(windows).await, 55);
    // Without stacking (other platforms' drivers), the array order still decides.
    let unknown = json!([
        {"window_id": 7, "pid": 42, "title": "Maps", "z_index": null},
        {"window_id": 55, "pid": 42, "title": "", "z_index": null}
    ]);
    assert_eq!(launched_window(unknown).await, 7);
}

// An app that opens straight into an alert has only a layer-8 modal panel; it is the window.
#[tokio::test]
async fn launch_binds_a_lone_modal_panel() {
    let windows = json!([
        {"window_id": 55, "pid": 42, "title": "", "layer": 8, "z_index": 0, "is_on_screen": true,
         "bounds": {"x": 300, "y": 200, "width": 420, "height": 180}}
    ]);
    assert_eq!(launched_window(windows).await, 55);
}
