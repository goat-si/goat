//! App lookup over the sidecar, observe options, and `phone.assert` reads.

use serde_json::{Value, json};

use crate::app_catalog::AppLookup;
use crate::test_sidecar::{DEVICE, Fake, frame, observed, status};
use crate::{
    AssertVerdict, CommandReceipt, CommandTarget, CommandVerdict, Goat2PhoneAdapter,
    ObserveOptions, PhoneCommand, PhoneError, ScreenAssertion,
};

fn error(code: &str) -> Value {
    json!({ "ok": false, "error": { "code": code, "message": "no" } })
}

fn since(base: &str) -> ObserveOptions {
    ObserveOptions {
        if_changed_since: Some(base.to_owned()),
        ..ObserveOptions::default()
    }
}

async fn observe(fake: &Fake, options: &ObserveOptions) -> CommandReceipt {
    fake.adapter
        .observe_with_options(CommandTarget::new(DEVICE), options)
        .await
}

fn row(extra: Value) -> Value {
    let mut row = json!({ "elementRef": { "snapshotId": "snap_1", "refId": "@e1" }, "role": "button",
        "label": "Continue", "value": null, "enabled": true, "isSecure": false,
        "bounds": { "x": 1.0, "y": 1.0, "width": 9.0, "height": 9.0 } });
    for (key, value) in extra.as_object().unwrap() {
        row[key] = value.clone();
    }
    row
}

#[tokio::test]
async fn a_name_is_found_in_the_list_and_only_an_unlisted_phone_asks_the_sidecar() {
    let fake = Fake::new(|method, _| match method {
        "list_apps" => json!({ "ok": true, "result": { "apps": [
            { "bundleId": "com.apple.Preferences", "name": "Settings" }
        ] } }),
        _ => error("method_not_found"),
    });
    let found = fake.adapter.lookup_app(DEVICE, "설정").await.unwrap();
    assert!(
        matches!(found, AppLookup::Match { app, .. } if app.bundle_id == "com.apple.Preferences")
    );
    assert_eq!(fake.count("resolve_app"), 0);
    assert_eq!(fake.params("list_apps"), [json!({ "deviceId": DEVICE })]);

    let old = Fake::new(|method, params| match method {
        "resolve_app" if params["name"] == "zzz" => error("app_not_found"),
        "resolve_app" => json!({ "ok": true, "result": { "app": {
            "bundleId": "com.apple.Preferences", "name": "Settings"
        } } }),
        _ => error("unimplemented"),
    });
    let lookup = |query: &'static str| old.adapter.lookup_app(DEVICE, query);
    assert!(matches!(
        lookup("settings").await,
        Ok(AppLookup::Match { .. })
    ));
    // The sidecar's own prefix match is a suggestion, not a choice.
    assert!(matches!(lookup("Set").await, Ok(AppLookup::NotFound(apps)) if apps.len() == 1));
    assert!(matches!(lookup("zzz").await, Ok(AppLookup::NotFound(apps)) if apps.is_empty()));

    let neither = Fake::new(|_, _| error("unimplemented"));
    let answer = neither.adapter.lookup_app(DEVICE, "Settings").await;
    assert!(
        matches!(answer, Err(PhoneError::Unimplemented(_))),
        "{answer:?}"
    );
}

#[tokio::test]
async fn new_observe_fields_are_sent_only_when_asked_for() {
    let fake = Fake::new(|method, _| match method {
        "observe" => observed(frame(json!({}))),
        _ => status(false),
    });
    fake.observe().await;
    let options = ObserveOptions {
        include_image: true,
        annotate: true,
        if_changed_since: Some("snap_1".to_owned()),
    };
    // A sidecar that ignores the fields answers a full observation.
    let receipt = observe(&fake, &options).await;
    assert!(receipt.detail["elements"].is_array());
    assert!(receipt.detail.get("unchanged").is_none());
    assert_eq!(
        fake.params("observe"),
        [
            json!({ "deviceId": DEVICE }),
            json!({ "deviceId": DEVICE, "includeImage": true, "includeScreenshot": true,
            "annotate": true, "ifChangedSince": "snap_1" }),
        ]
    );
}

/// A full first frame with `first` added, then `unchanged` with `later` added whenever asked.
fn unchanged_fake(first: Value, later: Value) -> Fake {
    Fake::new(move |method, params| match method {
        "observe" if params.get("ifChangedSince").is_some() => {
            let mut detail = frame(later.clone());
            detail["unchanged"] = json!(true);
            detail.as_object_mut().unwrap().remove("elements");
            let mut reply = observed(detail);
            reply["result"]["snapshotId"] = json!("snap_2");
            reply
        }
        "observe" => observed(frame(first.clone())),
        _ => status(false),
    })
}

#[tokio::test]
async fn an_unchanged_answer_keeps_the_held_snapshot() {
    let fake = unchanged_fake(json!({ "elements": [row(json!({}))] }), json!({}));
    fake.observe().await;
    let receipt = observe(&fake, &since("snap_1")).await;
    assert_eq!(receipt.verdict, CommandVerdict::Confirmed);
    assert_eq!(receipt.detail["unchanged"], json!(true));
    assert_eq!(receipt.detail["snapshotId"], json!("snap_1"));
    assert_eq!(
        receipt.snapshot_id, None,
        "it must not pass as an observation"
    );
    assert_eq!(fake.count("observe"), 2);
    let held = fake.adapter.cached_snapshot_id(DEVICE);
    assert_eq!(held.as_ref().map(|id| id.as_str()), Some("snap_1"));
}

#[tokio::test]
async fn an_unchanged_answer_that_proves_too_little_costs_one_full_read() {
    let secure = json!({ "elements": [row(json!({ "isSecure": true }))] });
    for (name, first, later) in [
        ("unattested", json!({}), json!({ "surfaceAttested": null })),
        ("lock unknown", json!({}), json!({ "locked": null })),
        (
            "curtain",
            json!({}),
            json!({ "privacyCurtainActive": true }),
        ),
        ("password", json!({}), json!({ "hasPasswordField": true })),
        ("masked", json!({}), json!({ "maskedRegions": [{}] })),
        (
            "another app",
            json!({}),
            json!({ "foregroundBundle": "com.example.other" }),
        ),
        ("no app", json!({}), json!({ "foregroundBundle": null })),
        ("secure base", secure, json!({})),
    ] {
        let fake = unchanged_fake(first, later);
        fake.observe().await;
        let receipt = observe(&fake, &since("snap_1")).await;
        assert!(receipt.detail["elements"].is_array(), "{name}: {receipt:?}");
        assert!(receipt.detail.get("unchanged").is_none(), "{name}");
        let last = fake.params("observe").pop().unwrap();
        assert!(last.get("ifChangedSince").is_none(), "{name}");
    }
}

#[tokio::test]
async fn a_base_the_host_does_not_hold_is_never_sent() {
    let unheld = unchanged_fake(json!({}), json!({}));
    observe(&unheld, &since("snap_1")).await;
    observe(&unheld, &since("snap_0")).await;

    // A tainted session needs a real observation.
    let tainted = Fake::new(|method, _| match method {
        "observe" => observed(frame(json!({}))),
        "act" => json!({ "ok": false, "error": { "code": "io", "message": "dropped" } }),
        _ => status(false),
    });
    tainted.observe().await;
    tainted.press("volume_up").await;
    assert_eq!(tainted.adapter.is_tainted(DEVICE).await.ok(), Some(true));
    observe(&tainted, &since("snap_1")).await;

    for fake in [unheld, tainted] {
        let sent = fake.params("observe");
        assert!(
            sent.iter().all(|p| p.get("ifChangedSince").is_none()),
            "{sent:?}"
        );
    }
}

fn wants(spec: Value) -> ScreenAssertion {
    ScreenAssertion::parse(&spec).unwrap()
}

#[tokio::test]
async fn an_assert_reads_in_the_background_and_keeps_the_callers_snapshot() {
    let fake = Fake::new(|method, params| match method {
        "observe" => {
            let mut reply = observed(frame(json!({ "elements": [row(json!({}))] })));
            if params["background"] == json!(true) {
                reply["result"]["snapshotId"] = json!("snap_bg");
            }
            reply
        }
        _ => status(false),
    });
    fake.observe().await;
    let spec = wants(json!({ "text": "continue" }));
    let judged = fake
        .adapter
        .assert_screen(CommandTarget::new(DEVICE), &spec)
        .await;
    assert_eq!(judged, AssertVerdict::Passed);
    let held = fake.adapter.cached_snapshot_id(DEVICE);
    assert_eq!(held.as_ref().map(|id| id.as_str()), Some("snap_1"));
}

#[tokio::test]
async fn an_assert_refuses_a_read_it_cannot_trust() {
    for (name, extra, code) in [
        (
            "unattested",
            json!({ "surfaceAttested": null }),
            "surface_metadata_invalid",
        ),
        ("locked", json!({ "locked": true }), "device_locked"),
        (
            "ddi",
            json!({ "surfaceAttested": false, "ddiNotMounted": true }),
            "ddi_not_mounted",
        ),
        (
            "denied app",
            json!({ "foregroundBundle": "com.1password.1password" }),
            "hard_denied_app",
        ),
    ] {
        let fake = Fake::new(move |method, _| match method {
            "observe" => observed(frame(extra.clone())),
            _ => status(false),
        });
        let spec = wants(json!({ "foregroundBundle": "com.1password.1password" }));
        let judged = fake
            .adapter
            .assert_screen(CommandTarget::new(DEVICE), &spec)
            .await;
        assert_eq!(judged, AssertVerdict::Refused(code.to_owned()), "{name}");
    }
}

#[tokio::test]
async fn an_assert_stops_at_the_host_curtain() {
    let fake = Fake::new(|method, _| match method {
        "observe" => observed(frame(json!({}))),
        _ => status(false),
    });
    let hold = fake.adapter.privacy_curtain().acquire_device_hold(DEVICE);
    let spec = wants(json!({ "foregroundBundle": "com.example.notes" }));
    let judged = fake
        .adapter
        .assert_screen(CommandTarget::new(DEVICE), &spec)
        .await;
    assert_eq!(
        judged,
        AssertVerdict::Refused("privacy_curtain_active".to_owned())
    );
    assert_eq!(fake.count("observe"), 0);
    drop(hold);
}

#[tokio::test]
async fn refs_survive_an_assert_on_an_in_process_device() {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    let device = "mock-ios-01";
    let lease = adapter.claim_control(device, "test").await.unwrap();
    let target = CommandTarget::with_epoch(device, lease.control_epoch);
    let seen = adapter.observe(target.clone()).await;
    let element = seen.detail["elements"]
        .as_array()
        .and_then(|els| els.iter().find(|el| el["isSecure"] == json!(false)))
        .cloned()
        .expect("a plain element");
    let _ = adapter
        .assert_screen(target.clone(), &wants(json!({ "text": "zzz" })))
        .await;
    let tap = adapter
        .act(
            target,
            PhoneCommand::Tap {
                ref_id: element["elementRef"]["refId"].as_str().unwrap().to_owned(),
                snapshot_id: seen.snapshot_id.clone(),
            },
        )
        .await;
    assert_eq!(tap.verdict, CommandVerdict::Confirmed, "{tap:?}");
}
