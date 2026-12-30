use super::*;
use crate::cua::driver::SizedImage;
use std::sync::Mutex;

#[derive(Default)]
struct Script {
    sent: Mutex<Vec<Value>>,
    metadata: Value,
    refusals: Vec<&'static str>,
    gone: Option<bool>,
}

#[async_trait]
impl ObserveDriver for Script {
    async fn read(
        &self,
        _: &mut BoundWindow,
        args: Value,
        _: i64,
    ) -> Result<EnvelopeReply, Box<ScreenRunError>> {
        let mut sent = self.sent.lock().unwrap();
        sent.push(args);
        if let Some(code) = self.refusals.get(sent.len() - 1) {
            let mut payload = json!({"code":code});
            if let Some(fields) = self.metadata.as_object() {
                payload.as_object_mut().unwrap().extend(fields.clone());
            }
            return Ok(EnvelopeReply {
                envelope: json!({"status":"settled","result":{"isError":true,"structuredContent":payload}}),
                images: vec![],
            });
        }
        Ok(EnvelopeReply {
            envelope: json!({"status":"settled","result":{"isError":false,"structuredContent":{
                "pid":42,"window_id":7,"screenshot_width":800,"screenshot_height":600,
                "window_bounds":{"x":-400,"y":50,"width":400,"height":300},"screenshot_scale":2
            }}}),
            images: vec![SizedImage {
                mime_type: "image/png".into(),
                data_base64: "QUJD".into(),
                width: 800,
                height: 600,
            }],
        })
    }
    async fn list_windows(&self, _: u64, _: i64) -> Result<EnvelopeReply, Box<ScreenRunError>> {
        Ok(EnvelopeReply {
            envelope: json!({"status":"settled","result":{"structuredContent":{"windows":[]}}}),
            images: vec![],
        })
    }
    fn now_ms(&self) -> i64 {
        1000
    }
    async fn sleep_ms(&self, _: i64) {}
    fn window_gone(&self, window_id: u64) -> Option<bool> {
        assert_eq!(window_id, 7);
        self.gone
    }
}

async fn read(
    script: &dyn ObserveDriver,
    bound: &mut BoundWindow,
    capture: bool,
    model_fit: bool,
) -> Result<ObserveOutcome, ObserveError> {
    run_observe(
        script,
        &mut ObserveDeps {
            observations: &mut ScreenObservations::default(),
            known_windows: None,
            epoch: &mut 1,
            secure_fields: &mut Default::default(),
        },
        bound,
        &ObserveCall {
            capture,
            call_id: 3,
            cell_id: "cell".into(),
            deadline_ms: 60000,
            tree_bytes: 131072,
            return_bytes: 65536,
            jpeg: true,
            model_fit,
            notifications_ok: true,
            person_inputs: 0,
        },
        &Map::new(),
    )
    .await
}

fn electron() -> BoundWindow {
    BoundWindow::new(
        json!({"id":"target_1","generation":1}),
        42,
        7,
        "electron.exe".into(),
    )
}

#[tokio::test]
async fn modern_capture_or_one_legacy_retry_preserves_scale_and_target() {
    for (refusals, fit) in [
        (vec![], true),
        (vec!["invalid_arguments"], true),
        (vec!["invalid_argument"], false),
    ] {
        let count = 1 + refusals.len();
        let script = Script {
            refusals,
            ..Default::default()
        };
        let mut bound = electron();
        let out = read(&script, &mut bound, true, fit).await.unwrap();
        assert_eq!(out.value["scale"], 2);
        assert_eq!(bound.window_bounds.unwrap().x, -400.);
        let sent = script.sent.lock().unwrap();
        assert_eq!(sent.len(), count);
        let mut expected = sent[0].clone();
        assert!(
            expected
                .as_object_mut()
                .unwrap()
                .remove(if fit {
                    "screenshot_fit"
                } else {
                    "screenshot_format"
                })
                .is_some()
        );
        if count == 2 {
            assert_eq!(sent[1], expected);
        }
    }
}

#[tokio::test]
async fn refusal_is_final_after_retry_and_non_schema_errors_never_retry() {
    for (codes, expected) in [
        (
            vec!["invalid_arguments", "invalid_arguments"],
            "invalid_argument",
        ),
        (
            vec!["invalid_arguments", "permission_denied"],
            "permission_denied",
        ),
        (vec!["point_outside_window"], "invalid_argument"),
        (vec!["permission_denied"], "permission_denied"),
    ] {
        let script = Script {
            refusals: codes,
            ..Default::default()
        };
        let error = read(&script, &mut electron(), true, true)
            .await
            .unwrap_err();
        assert_eq!(error.error.code, expected);
        assert_eq!(script.sent.lock().unwrap().len(), script.refusals.len());
    }
}

#[cfg(windows)]
#[tokio::test]
async fn unsupported_tree_preserves_bounds_without_capturing_or_reusing_refs() {
    for metadata in [
        Value::Null,
        json!({"pid":42,"window_id":7,"window_bounds":{"x":0,"y":0,"width":1,"height":1}}),
    ] {
        let mut bound = electron();
        let bounds = Some(super::super::frames::Rect {
            x: -400.,
            y: 50.,
            w: 400.,
            h: 300.,
        });
        bound.window_bounds = bounds;
        bound.observation_id = Some("old".into());
        let script = Script {
            refusals: vec!["unsupported"],
            metadata,
            ..Default::default()
        };
        let err = read(&script, &mut bound, false, false).await.unwrap_err();
        let public = crate::cua::engine::app_error(&err.error);
        assert_eq!(public.code(), "unsupported");
        assert!(public.next_step().unwrap().contains("app.screenshot()"));
        assert_eq!(bound.window_bounds, bounds);
        assert!(bound.observation_id.is_none());
        assert!(!err.evict_target);
        assert_eq!(script.sent.lock().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn possible_commit_marker_prevents_schema_retry() {
    let script = Script {
        refusals: vec!["invalid_arguments"],
        metadata: json!({"effect":"refused","safety":{"possibleCommit":true}}),
        ..Default::default()
    };
    assert!(read(&script, &mut electron(), true, true).await.is_err());
    assert_eq!(script.sent.lock().unwrap().len(), 1);
}

#[test]
fn encoding_downgrade_removes_all_three_options_once() {
    let mut args = json!({"pid":42,"window_id":7,"screenshot_format":"jpeg","screenshot_fit":"model","screenshot_quality":80});
    assert!(super::super::bound::strip_screenshot_options(&mut args));
    assert_eq!(args, json!({"pid":42,"window_id":7}));
    assert!(!super::super::bound::strip_screenshot_options(&mut args));
}

#[cfg(windows)]
#[tokio::test]
async fn unsupported_manifest_denial_requests_admission_instead_of_a_capture() {
    let script = Script {
        refusals: vec!["bounded_resource_outside_manifest"],
        ..Default::default()
    };
    let err = read(&script, &mut electron(), false, false)
        .await
        .unwrap_err();
    let public = crate::cua::engine::app_error(&err.error);
    assert_eq!(public.code(), "unsupported");
    assert!(public.next_step().unwrap().contains("admission"));
    assert_eq!(script.sent.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn background_tree_refusal_gives_recovery_without_reusing_refs_or_capturing() {
    for metadata in [
        json!({"effect":"refused"}),
        json!({"effect":"refused","pid":42,"window_id":7}),
    ] {
        let script = Script {
            refusals: vec!["background_unavailable"],
            metadata,
            ..Default::default()
        };
        let mut bound = electron();
        bound.observation_id = Some("old".into());
        let err = read(&script, &mut bound, false, false).await.unwrap_err();
        let public = crate::cua::engine::app_error(&err.error);
        assert_eq!(public.code(), "unsupported");
        assert!(public.message().contains("background"), "{public:?}");
        assert!(public.next_step().unwrap().contains("app.screenshot()"));
        assert!(bound.observation_id.is_none());
        assert!(!err.evict_target);
        let sent = script.sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["include_screenshot"], false);
    }
}

#[tokio::test]
async fn background_tree_guidance_does_not_override_identity_or_lock_errors() {
    for (metadata, expected) in [
        (
            json!({"effect":"refused","pid":42,"window_id":8}),
            "stale_reference",
        ),
        (
            json!({"effect":"refused","session_locked":true}),
            "screen_locked",
        ),
    ] {
        let script = Script {
            refusals: vec!["background_unavailable"],
            metadata,
            ..Default::default()
        };
        let err = read(&script, &mut electron(), false, false)
            .await
            .unwrap_err();
        assert_eq!(err.error.code, expected);
        assert_eq!(script.sent.lock().unwrap().len(), 1);
    }
}

#[tokio::test]
async fn background_tree_refusal_with_matching_ids_preserves_locked_session() {
    let script = Script {
        refusals: vec!["background_unavailable"],
        metadata: json!({"effect":"refused","session_locked":true,"pid":42,"window_id":7}),
        ..Default::default()
    };
    let mut bound = electron();
    bound.observation_id = Some("old".into());
    let err = read(&script, &mut bound, false, false).await.unwrap_err();
    assert_eq!(err.error.code, "screen_locked");
    assert!(bound.observation_id.is_none());
    assert!(!err.evict_target);
    assert_eq!(script.sent.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn background_tree_refusal_keeps_automation_guidance() {
    for detail in ["automation_pending", "automation_not_allowed"] {
        let script = Script {
            refusals: vec!["background_unavailable"],
            metadata: json!({"status":"refused","detail":detail}),
            ..Default::default()
        };
        let err = read(&script, &mut electron(), false, false)
            .await
            .unwrap_err();
        assert_eq!(err.error.detail.as_deref(), Some(detail));
        let public = crate::cua::engine::app_error(&err.error);
        assert!(public.next_step().unwrap().contains("Automation"));
        assert_eq!(
            err.error.effective_recovery_action(),
            crate::cua::refusal_routing::RecoveryAction::AskUser
        );
        assert_eq!(script.sent.lock().unwrap().len(), 1);
    }
}

/// #5973. The pinned Windows driver answers a tree read of a closed window with a manifest
/// denial (the window's process exited) or an untyped tool failure (the window closed while its
/// process stayed). Once the OS proves the window gone, observe reports a closed window and drops
/// the binding instead of asking for admission or another control.
#[tokio::test]
async fn closed_window_read_reports_the_window_gone() {
    for (refusal, metadata) in [
        (
            "bounded_resource_outside_manifest",
            json!({"effect":"refused"}),
        ),
        (
            "tool_invocation_failed",
            json!({"disposition":{"delivery":"not_delivered","retry":"safe"}}),
        ),
    ] {
        for capture in [false, true] {
            let script = Script {
                refusals: vec![refusal],
                metadata: metadata.clone(),
                gone: Some(true),
                ..Default::default()
            };
            let mut bound = electron();
            bound.observation_id = Some("old".into());
            let err = read(&script, &mut bound, capture, false).await.unwrap_err();
            assert_eq!(err.error.code, "target_missing", "{refusal} {capture}");
            assert_eq!(err.error.detail.as_deref(), Some("window_gone"));
            assert!(err.evict_target, "{refusal} {capture}");
            assert!(bound.observation_id.is_none());
            let public = crate::cua::engine::app_error(&err.error);
            assert_eq!(public.code(), "target_missing");
            assert!(public.next_step().unwrap().contains("screen.discover()"));
            assert_eq!(script.sent.lock().unwrap().len(), 1);
        }
    }
}

/// #5973. A window the OS still shows (or a host that cannot tell) keeps the driver's own answer:
/// a manifest denial still asks for admission and nothing reads as closed.
#[tokio::test]
async fn open_window_read_keeps_the_driver_refusal() {
    for gone in [Some(false), None] {
        let script = Script {
            refusals: vec!["bounded_resource_outside_manifest"],
            metadata: json!({"effect":"refused"}),
            gone,
            ..Default::default()
        };
        let err = read(&script, &mut electron(), false, false)
            .await
            .unwrap_err();
        assert_eq!(err.error.code, "unsupported", "{gone:?}");
        assert!(!err.evict_target);
        let script = Script {
            refusals: vec!["tool_invocation_failed"],
            gone,
            ..Default::default()
        };
        let err = read(&script, &mut electron(), false, false)
            .await
            .unwrap_err();
        assert_ne!(err.error.code, "target_missing", "{gone:?}");
        assert!(!err.evict_target);
    }
}

/// #5973. A locked screen outranks a closed-window answer.
#[tokio::test]
async fn closed_window_never_hides_a_locked_screen() {
    let script = Script {
        refusals: vec!["background_unavailable"],
        metadata: json!({"effect":"refused","session_locked":true}),
        gone: Some(true),
        ..Default::default()
    };
    let err = read(&script, &mut electron(), false, false)
        .await
        .unwrap_err();
    assert_eq!(err.error.code, "screen_locked");
}

/// #5973 review. A capture refusal that echoes the bound IDs still reports the closed window.
#[tokio::test]
async fn closed_window_capture_refusal_with_matching_ids_reports_the_window_gone() {
    let script = Script {
        refusals: vec!["tool_invocation_failed"],
        metadata: json!({"pid":42,"window_id":7}),
        gone: Some(true),
        ..Default::default()
    };
    let mut bound = electron();
    bound.observation_id = Some("old".into());
    let err = read(&script, &mut bound, true, false).await.unwrap_err();
    assert_eq!(err.error.code, "target_missing");
    assert_eq!(err.error.detail.as_deref(), Some("window_gone"));
    assert!(err.evict_target);
    assert!(bound.observation_id.is_none());
    assert_eq!(script.sent.lock().unwrap().len(), 1);
}

/// #5973 review. A reply that marks a possible commit never reads as a closed window.
#[tokio::test]
async fn closed_window_never_hides_a_possible_commit() {
    for capture in [false, true] {
        let script = Script {
            refusals: vec!["bounded_resource_outside_manifest"],
            metadata: json!({"effect":"refused","safety":{"possibleCommit":true}}),
            gone: Some(true),
            ..Default::default()
        };
        let err = read(&script, &mut electron(), capture, false)
            .await
            .unwrap_err();
        assert_ne!(err.error.code, "target_missing", "{capture}");
        assert!(!err.evict_target, "{capture}");
    }
}
