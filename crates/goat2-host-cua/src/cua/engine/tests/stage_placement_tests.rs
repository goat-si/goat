// Placing the held window beside GOAT and putting it back, against a fake helper that owns one window.

#[cfg(unix)]
const HOME_FRAME: StageFrame = StageFrame { x: 10.0, y: 20.0, w: 700.0, h: 500.0 };
#[cfg(unix)]
const BESIDE: StageFrame = StageFrame { x: 547.0, y: 25.0, w: 893.0, h: 875.0 };

#[cfg(unix)]
struct FakeStage {
    window: std::sync::Mutex<StageFrame>,
    calls: std::sync::Mutex<Vec<&'static str>>,
    /// The helper answers nothing to this call, though it did the work.
    lost: std::sync::Mutex<Option<&'static str>>,
    /// The helper refuses every call with this code.
    refuses: std::sync::Mutex<Option<&'static str>>,
    /// The helper is gone.
    dead: std::sync::atomic::AtomicBool,
    /// The first read waits for this.
    gate: Option<Arc<tokio::sync::Notify>>,
    reading: tokio::sync::Notify,
    holds: Arc<()>,
}

#[cfg(unix)]
impl FakeStage {
    fn frame(&self) -> StageFrame {
        *self.window.lock().unwrap()
    }

    fn moves(&self) -> usize {
        let calls = self.calls.lock().unwrap();
        calls.iter().filter(|call| **call == "placeWindow").count()
    }

    fn held(&self) -> usize {
        Arc::strong_count(&self.holds) - 1
    }
}

#[cfg(unix)]
#[async_trait]
impl stage_placement::StageRpc for FakeStage {
    fn helper(&self, _driver: &CuaDriver) -> Option<String> {
        Some("si.goat.test-helper".into())
    }

    async fn hold(&self, _helper: &str) -> Option<Box<dyn Send + Sync>> {
        Some(Box::new(self.holds.clone()))
    }

    async fn call(
        &self,
        _helper: &str,
        method: &'static str,
        params: Value,
        may_send: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<Value, crate::cua::helper::ServiceCallError> {
        use crate::cua::helper::ServiceCallError;
        let first = self.calls.lock().unwrap().is_empty();
        if self.dead.load(std::sync::atomic::Ordering::SeqCst) || !may_send() {
            return Err(ServiceCallError::NotSent("no helper".into()));
        }
        self.calls.lock().unwrap().push(method);
        if let Some(code) = *self.refuses.lock().unwrap() {
            return Err(ServiceCallError::Refused {
                code: code.into(),
                message: String::new(),
            });
        }
        assert_eq!(params["apps"], json!(["com.apple.TextEdit"]));
        if first && let Some(gate) = &self.gate {
            self.reading.notify_one();
            gate.notified().await;
        }
        if method == "placeWindow" {
            *self.window.lock().unwrap() = serde_json::from_value(params["frame"].clone()).unwrap();
        }
        if *self.lost.lock().unwrap() == Some(method) {
            return Err(ServiceCallError::NoAnswer("lost".into()));
        }
        Ok(json!({"frame": self.frame()}))
    }
}

#[cfg(unix)]
async fn stage_rig(gate: Option<Arc<tokio::sync::Notify>>) -> (FreezeRig, Arc<FakeStage>) {
    let mut rig = staged_rig().await;
    let stage = Arc::new(FakeStage {
        window: std::sync::Mutex::new(HOME_FRAME),
        calls: std::sync::Mutex::default(),
        lost: std::sync::Mutex::default(),
        refuses: std::sync::Mutex::default(),
        dead: std::sync::atomic::AtomicBool::new(false),
        gate,
        reading: tokio::sync::Notify::new(),
        holds: Arc::new(()),
    });
    rig.engine.stage_rpc = stage.clone();
    (rig, stage)
}

#[cfg(unix)]
const BESIDE_GOAT: StageRequest = StageRequest { pid: 42, window_id: 7, frame: BESIDE };

#[cfg(unix)]
#[tokio::test]
async fn the_held_window_is_placed_and_put_back() {
    let (rig, stage) = stage_rig(None).await;
    raise(&rig, "run-1").await.expect("raised");
    assert_eq!(rig.engine.stage_place(BESIDE_GOAT).await, StageAnswer::Placed { frame: BESIDE });
    assert_eq!((stage.frame(), stage.held()), (BESIDE, 1));
    assert_eq!(
        rig.engine.stage_place(BESIDE_GOAT).await,
        StageAnswer::Refused { code: "already_staged" }
    );
    // The way back needs neither the lease nor a running engine.
    rig.engine.emergency_stop_all("test").await;
    assert_eq!(rig.engine.stage_restore().await, StageAnswer::Restored);
    assert_eq!((stage.frame(), stage.held()), (HOME_FRAME, 0));
    assert_eq!(rig.engine.stage_restore().await, StageAnswer::None);
}

#[cfg(unix)]
#[tokio::test]
async fn only_the_held_window_of_a_running_engine_is_placed() {
    let (rig, stage) = stage_rig(None).await;
    let refused = |code| StageAnswer::Refused { code };
    assert_eq!(rig.engine.stage_place(BESIDE_GOAT).await, refused("not_held"));
    raise(&rig, "run-1").await.expect("raised");
    for request in [
        StageRequest { window_id: 8, ..BESIDE_GOAT },
        StageRequest { pid: 43, ..BESIDE_GOAT },
    ] {
        assert_eq!(rig.engine.stage_place(request).await, refused("not_held"));
    }
    let endless = StageRequest { frame: StageFrame { w: f64::NAN, ..BESIDE }, ..BESIDE_GOAT };
    assert_eq!(rig.engine.stage_place(endless).await, refused("bad_request"));
    let own = StageRequest { pid: std::process::id(), ..BESIDE_GOAT };
    assert_eq!(rig.engine.stage_place(own).await, refused("app_excluded"));
    rig.engine.finish_cursor_run("run-1");
    assert_eq!(rig.engine.stage_place(BESIDE_GOAT).await, refused("not_held"));
    rig.engine.emergency_stop_all("test").await;
    assert_eq!(rig.engine.stage_place(BESIDE_GOAT).await, refused("computer_use_stopped"));
    assert_eq!(stage.moves(), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn a_window_the_person_moved_stays_where_it_is() {
    let (rig, stage) = stage_rig(None).await;
    raise(&rig, "run-1").await.expect("raised");
    rig.engine.stage_place(BESIDE_GOAT).await;
    let theirs = StageFrame { x: 300.0, ..BESIDE };
    *stage.window.lock().unwrap() = theirs;
    assert_eq!(rig.engine.stage_restore().await, StageAnswer::Left);
    assert_eq!((stage.frame(), stage.held()), (theirs, 0));
}

#[cfg(unix)]
#[tokio::test]
async fn a_move_without_an_answer_is_undone_and_a_missing_helper_is_tried_again() {
    let (rig, stage) = stage_rig(None).await;
    raise(&rig, "run-1").await.expect("raised");
    *stage.lost.lock().unwrap() = Some("placeWindow");
    assert_eq!(rig.engine.stage_place(BESIDE_GOAT).await, StageAnswer::Unknown);
    assert_eq!(stage.frame(), BESIDE);
    *stage.lost.lock().unwrap() = None;
    stage.dead.store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(rig.engine.stage_restore().await, StageAnswer::Pending);
    stage.dead.store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(rig.engine.stage_restore().await, StageAnswer::Restored);
    assert_eq!(stage.frame(), HOME_FRAME);
}

#[cfg(unix)]
#[tokio::test]
async fn a_restore_during_a_placement_wins() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let (rig, stage) = stage_rig(Some(gate.clone())).await;
    raise(&rig, "run-1").await.expect("raised");
    let mut placing = std::pin::pin!(rig.engine.stage_place(BESIDE_GOAT));
    // A placement that ends before its first read never signals it: fail then, do not wait forever.
    tokio::select! {
        biased;
        early = &mut placing => panic!("the placement ended before its first read: {early:?}"),
        () = stage.reading.notified() => {}
    }
    let (placed, restored) = tokio::join!(placing, async {
        let (restored, ()) = tokio::join!(rig.engine.stage_restore(), async {
            tokio::task::yield_now().await;
            gate.notify_one();
        });
        restored
    });
    assert_eq!(placed, StageAnswer::Refused { code: "withdrawn" });
    assert_eq!(restored, StageAnswer::None);
    assert_eq!((stage.moves(), stage.frame(), stage.held()), (0, HOME_FRAME, 0));
}

#[cfg(unix)]
#[tokio::test]
async fn turning_computer_use_off_puts_the_window_back_first() {
    let (rig, stage) = stage_rig(None).await;
    raise(&rig, "run-1").await.expect("raised");
    assert_eq!(rig.engine.stage_place(BESIDE_GOAT).await, StageAnswer::Placed { frame: BESIDE });
    rig.engine.stop_for_disabled().await;
    assert_eq!((stage.frame(), stage.held()), (HOME_FRAME, 0));
}

#[cfg(unix)]
#[tokio::test]
async fn only_a_window_that_is_gone_ends_the_record() {
    let (rig, stage) = stage_rig(None).await;
    raise(&rig, "run-1").await.expect("raised");
    rig.engine.stage_place(BESIDE_GOAT).await;
    for code in ["internal", "window_minimized", "window_fullscreen", "ax_timeout"] {
        *stage.refuses.lock().unwrap() = Some(code);
        assert_eq!(rig.engine.stage_restore().await, StageAnswer::Pending, "{code}");
    }
    *stage.refuses.lock().unwrap() = None;
    assert_eq!(rig.engine.stage_restore().await, StageAnswer::Restored);
    rig.engine.stage_place(BESIDE_GOAT).await;
    *stage.refuses.lock().unwrap() = Some("window_gone");
    assert_eq!(rig.engine.stage_restore().await, StageAnswer::Left);
    assert_eq!(stage.held(), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn half_a_move_is_undone_too() {
    let (rig, stage) = stage_rig(None).await;
    raise(&rig, "run-1").await.expect("raised");
    *stage.lost.lock().unwrap() = Some("placeWindow");
    assert_eq!(rig.engine.stage_place(BESIDE_GOAT).await, StageAnswer::Unknown);
    // The size changed, the place did not.
    *stage.window.lock().unwrap() = StageFrame { w: BESIDE.w, h: BESIDE.h, ..HOME_FRAME };
    assert_eq!(rig.engine.stage_restore().await, StageAnswer::Pending);
    *stage.lost.lock().unwrap() = None;
    assert_eq!(rig.engine.stage_restore().await, StageAnswer::Restored);
    assert_eq!(stage.frame(), HOME_FRAME);
}

#[cfg(unix)]
#[tokio::test]
async fn a_restore_beside_a_running_call_retires_what_that_call_read() {
    let (rig, _stage) = stage_rig(None).await;
    raise(&rig, "run-1").await.expect("raised");
    rig.engine.stage_place(BESIDE_GOAT).await;
    rig.engine
        .call(startup_ctx_from(bound_ctx()), AppMethod::GetWindowState, json!({}))
        .await
        .expect("read");
    let read = |inner: &Inner| inner.bound.values().any(|b| b.elements_by_token.is_some());
    let inner = rig.engine.inner.lock().await;
    assert!(read(&inner));
    assert_eq!(rig.engine.stage_restore().await, StageAnswer::Restored);
    assert!(read(&inner), "the running call still holds the engine");
    drop(inner);
    // Selecting text does not go through the shared input path, and starts without the old positions too.
    let _ = rig
        .engine
        .call(
            startup_ctx_from(bound_ctx()),
            AppMethod::SelectText,
            json!({"elementRef": rig.button, "text": "Save"}),
        )
        .await;
    assert!(!read(&*rig.engine.inner.lock().await));
}
