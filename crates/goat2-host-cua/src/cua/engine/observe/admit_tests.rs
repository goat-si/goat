use super::*;
use crate::cua::desktop::target_points::ScreenshotBasis;

struct SilentDesk;

#[async_trait]
impl ApprovalDesk for SilentDesk {
    async fn ask(&self, _: &ThreadId, _: &RunId, _: &str) -> Result<(), ()> {
        Err(())
    }
    async fn answer(&self, _: &ThreadId, _: &RunId, _: &str) -> Option<AppAnswer> {
        None
    }
    async fn person_started(&self, _: &ThreadId, _: &RunId) -> bool {
        false
    }
}

fn basis(region_id: &str) -> ScreenshotBasis {
    ScreenshotBasis {
        region_id: region_id.into(),
        basis: Rect {
            x: 0.0,
            y: 0.0,
            w: 100.0,
            h: 100.0,
        },
        pixel_width: 100.0,
        pixel_height: 100.0,
        scale: 1.0,
        capture_id: None,
        point_basis: None,
        point_basis_missing: None,
        delivered: None,
    }
}

/// Runs `end` on a picture nothing admitted yet. Answers whether its basis is still there, and
/// whether the capture was marked as cancelled.
async fn after(end: impl FnOnce(UnadmittedCapture<'_>)) -> (bool, bool) {
    let engine = CuaAppEngine::new(None, None, Arc::new(SilentDesk));
    let key = (ThreadId::from("t".to_owned()), "w".to_owned());
    let mut bound = BoundWindow::new(json!({"id": "w"}), 42, 7, "com.example.App".into());
    bound.screenshots.insert("r".into(), basis("r"));
    bound.latest_screenshot = Some(basis("r"));
    bound.snapshot_id = Some("s".into());
    let mut inner = engine.inner.lock().await;
    inner.bound.insert(key.clone(), bound);
    end(UnadmittedCapture {
        inner: &mut inner,
        key: &key,
        overlay: Some(CaptureOverlayGuard {
            bridge: engine.overlay_bridge.clone(),
            active_kill: engine.active_kill.clone(),
            capture_cancel_dirty: engine.capture_cancel_dirty.clone(),
            finished: false,
            hide_confirmed: true,
            capture_started: true,
        }),
        watch: None,
        cursor_session: None,
        cursor_synced: None,
        safety_generation: 0,
        stop_mark: engine.capture_stop_mark(),
        refused: None,
        admitted: false,
    });
    let bound = &inner.bound[&key];
    let kept = [
        bound.latest_screenshot.is_some(),
        bound.screenshots.contains_key("r"),
        bound.snapshot_id.is_some(),
    ];
    assert!(kept.iter().all(|k| *k == kept[0]), "half retired: {kept:?}");
    let dirty = engine
        .capture_cancel_dirty
        .load(std::sync::atomic::Ordering::SeqCst);
    (kept[0], dirty)
}

#[tokio::test]
async fn a_capture_that_ends_without_admission_is_retired() {
    assert_eq!(after(|_capture| {}).await, (false, true), "cancelled");
    let refused = after(|capture| capture.refuse("redaction_failed")).await;
    assert_eq!(refused, (false, false), "refused");
}

#[tokio::test]
async fn only_an_admitted_capture_keeps_its_basis() {
    let admitted = after(|mut capture| {
        capture.admit();
        if let Some(overlay) = capture.overlay.take() {
            overlay.disarm_without_restore();
        }
    })
    .await;
    assert_eq!(admitted, (true, false));
}
