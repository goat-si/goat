use super::*;
use serde_json::json;

fn request(method: RemotePhoneMethod, device: Option<&str>, args: Value) -> RemotePhoneRequest {
    RemotePhoneRequest {
        method,
        device_id: device.map(str::to_owned),
        control_epoch: None,
        args: args.as_object().cloned().unwrap_or_default(),
        image_bytes: 1024,
        return_bytes: 1024,
        tree_bytes: 1024,
        timeout_ms: 1000,
    }
}

#[test]
fn no_fill_secret_or_wait_auth_method_decodes() {
    // INV-4: a fill-secret (or wait-auth) request cannot be expressed on the peer wire at all.
    for method in [
        "fill_secret",
        "phone_fill_secret",
        "fillSecret",
        "wait_auth",
        "phone_wait_auth",
    ] {
        let raw = json!({"method": method, "deviceId": "sim", "imageBytes": 0, "returnBytes": 0,
            "treeBytes": 0, "timeoutMs": 0});
        assert!(
            serde_json::from_value::<RemotePhoneRequest>(raw).is_err(),
            "{method} must not decode"
        );
    }
    for m in RemotePhoneMethod::ALL {
        assert!(!m.cell_wire_name().contains("secret"), "{m:?}");
        assert!(!m.cell_wire_name().contains("auth"), "{m:?}");
    }
}

#[test]
fn unknown_fields_and_secret_shaped_args_are_refused() {
    let raw = json!({"method": "type", "deviceId": "sim", "imageBytes": 0, "returnBytes": 0,
        "treeBytes": 0, "timeoutMs": 0, "secret": "hunter2"});
    assert!(serde_json::from_value::<RemotePhoneRequest>(raw).is_err());
    // A fill's handle (or any other key) rides no method's args.
    for (method, args) in [
        (
            RemotePhoneMethod::Type,
            json!({"ref": "@e1", "text": "x", "handle": {"ref": "secret:a"}}),
        ),
        (
            RemotePhoneMethod::Tap,
            json!({"ref": "@e1", "secretRef": "secret:a"}),
        ),
        (
            RemotePhoneMethod::Type,
            json!({"ref": "@e1", "mode": "keypad"}),
        ),
        (RemotePhoneMethod::Describe, json!({"x": 1})),
    ] {
        assert_eq!(
            request(method, Some("sim"), args).validate(),
            Err(RemotePhoneInvalid::UnknownArg),
            "{method:?}"
        );
    }
    for key in RemotePhoneMethod::ALL
        .iter()
        .flat_map(|m| m.arg_keys().iter())
    {
        let key = key.to_ascii_lowercase();
        assert!(
            !key.contains("secret") && key != "handle" && key != "mode",
            "{key}"
        );
    }
}

#[test]
fn device_id_and_limits_follow_the_method() {
    assert!(
        request(RemotePhoneMethod::Bind, None, json!({"deviceId": "auto"}))
            .validate()
            .is_ok()
    );
    assert_eq!(
        request(RemotePhoneMethod::Bind, Some("sim"), json!({})).validate(),
        Err(RemotePhoneInvalid::DeviceId)
    );
    assert_eq!(
        request(RemotePhoneMethod::Tap, None, json!({"x": 1, "y": 2})).validate(),
        Err(RemotePhoneInvalid::DeviceId)
    );
    assert_eq!(
        request(RemotePhoneMethod::Tap, Some(" "), json!({"x": 1, "y": 2})).validate(),
        Err(RemotePhoneInvalid::DeviceId)
    );
    // A remote stop names its phone and never stops all of the owner's phones.
    assert_eq!(
        request(RemotePhoneMethod::EmergencyStop, None, json!({})).validate(),
        Err(RemotePhoneInvalid::DeviceId)
    );
    assert_eq!(
        request(
            RemotePhoneMethod::EmergencyStop,
            Some("sim"),
            json!({"all": true})
        )
        .validate(),
        Err(RemotePhoneInvalid::UnknownArg)
    );
    assert!(
        request(RemotePhoneMethod::EmergencyStop, Some("sim"), json!({}))
            .validate()
            .is_ok()
    );
    let mut big = request(RemotePhoneMethod::Type, Some("sim"), json!({"ref": "@e1"}));
    big.args.insert(
        "text".into(),
        json!("x".repeat(REMOTE_PHONE_ARGS_MAX_BYTES)),
    );
    assert_eq!(big.validate(), Err(RemotePhoneInvalid::ArgsTooLarge));
    let mut limits = request(RemotePhoneMethod::Observe, Some("sim"), json!({}));
    limits.image_bytes = crate::screen_run::SCREEN_IMAGE_BYTES + 1;
    assert_eq!(limits.validate(), Err(RemotePhoneInvalid::Limits));
    limits.image_bytes = 0;
    limits.timeout_ms = REMOTE_PHONE_TIMEOUT_MAX_MS + 1;
    assert_eq!(limits.validate(), Err(RemotePhoneInvalid::Limits));
}

#[test]
fn reads_need_view_input_needs_control_and_stops_need_nothing() {
    use LiveAccessMode::{Control, View};
    for m in RemotePhoneMethod::ALL {
        match m.need() {
            Some(View) => assert!(!m.is_input(), "{m:?}"),
            Some(Control) => assert!(m.is_input(), "{m:?}"),
            None => assert!(matches!(
                m,
                RemotePhoneMethod::ReleaseControl
                    | RemotePhoneMethod::ReleaseHid
                    | RemotePhoneMethod::EmergencyStop
            )),
            Some(LiveAccessMode::Off) => panic!("{m:?}"),
        }
    }
}

#[test]
fn request_and_outcome_round_trip() {
    let req = request(
        RemotePhoneMethod::Swipe,
        Some("emulator-5554"),
        json!({"startX": 1, "startY": 2, "endX": 3, "endY": 4}),
    );
    let wire = serde_json::to_value(&req).unwrap();
    assert_eq!(wire["method"], "swipe");
    assert_eq!(
        serde_json::from_value::<RemotePhoneRequest>(wire).unwrap(),
        req
    );
    let out = RemotePhoneOutcome::Refused {
        code: "live_access_off".into(),
        message: "m".into(),
        next_step: None,
        effect: RemotePhoneEffect::NotSent,
        raw_code: None,
        detail: None,
        recovery_action: None,
        retry_after_ms: None,
    };
    let wire = serde_json::to_value(&out).unwrap();
    assert_eq!(wire["outcome"], "refused");
    assert_eq!(
        serde_json::from_value::<RemotePhoneOutcome>(wire).unwrap(),
        out
    );
}

#[test]
fn remote_batch_validates_nested_steps_and_blocks_inv4_smuggling() {
    let ok = request(
        RemotePhoneMethod::Batch,
        Some("sim"),
        json!({
            "steps": [
                {"method": "tap", "args": {"x": 10, "y": 20}},
                {"method": "wait_for", "args": {"text": "Done", "timeoutMs": 1000}}
            ],
            "expectedForegroundBundle": "com.apple.Preferences"
        }),
    );
    assert!(ok.validate().is_ok());

    assert_eq!(
        request(RemotePhoneMethod::Batch, Some("sim"), json!({"steps": []})).validate(),
        Err(RemotePhoneInvalid::Limits)
    );
    let too_many: Vec<Value> = (0..=REMOTE_PHONE_BATCH_MAX_STEPS)
        .map(|_| json!({"method": "press", "args": {"button": "home"}}))
        .collect();
    assert_eq!(
        request(
            RemotePhoneMethod::Batch,
            Some("sim"),
            json!({"steps": too_many})
        )
        .validate(),
        Err(RemotePhoneInvalid::Limits)
    );

    for bad_method in [
        "fill_secret",
        "fill_login",
        "wait_auth",
        "batch",
        "bind",
        "claim_control",
        "release_control",
        "release_hid",
        "emergency_stop",
    ] {
        assert_eq!(
            request(
                RemotePhoneMethod::Batch,
                Some("sim"),
                json!({"steps": [{"method": bad_method, "args": {}}]})
            )
            .validate(),
            Err(RemotePhoneInvalid::UnknownArg),
            "batch must reject forbidden nested method {bad_method}"
        );
    }

    for bad_step in [
        json!({"method": "type", "args": {"ref": "@e1", "text": "x", "handle": "secret:1"}}),
        json!({"method": "tap", "args": {"x": 1, "y": 2, "secret": "hunter2"}}),
        json!({"method": "tap", "args": {"x": 1, "y": 2}, "stopOnFailure": false}),
    ] {
        assert_eq!(
            request(
                RemotePhoneMethod::Batch,
                Some("sim"),
                json!({"steps": [bad_step]})
            )
            .validate(),
            Err(RemotePhoneInvalid::UnknownArg)
        );
    }

    assert_eq!(
        request(
            RemotePhoneMethod::Batch,
            Some("sim"),
            json!({
                "steps": [
                    {"method": "wait_for", "args": {"text": "A", "timeoutMs": 40_000}},
                    {"method": "wait_for", "args": {"text": "B", "timeoutMs": 30_000}}
                ]
            })
        )
        .validate(),
        Err(RemotePhoneInvalid::Limits)
    );
}

fn batch(args: Value) -> Result<(), RemotePhoneInvalid> {
    request(RemotePhoneMethod::Batch, Some("sim"), args).validate()
}

#[test]
fn listing_and_asserting_only_need_view_access() {
    for method in [RemotePhoneMethod::ListApps, RemotePhoneMethod::Assert] {
        assert_eq!(method.need(), Some(LiveAccessMode::View));
        assert!(!method.is_input());
    }
    let list = json!({"query": "settings", "filter": "user"});
    assert!(
        request(RemotePhoneMethod::ListApps, Some("sim"), list)
            .validate()
            .is_ok()
    );
    assert_eq!(
        request(
            RemotePhoneMethod::Assert,
            Some("sim"),
            json!({"ref": "@e1"})
        )
        .validate(),
        Err(RemotePhoneInvalid::UnknownArg)
    );
}

#[test]
fn sleep_is_a_batch_step_and_never_a_call() {
    assert!(serde_json::from_value::<RemotePhoneMethod>(json!("sleep")).is_err());
    let step = |args: Value| batch(json!({"steps": [{"method": "sleep", "args": args}]}));
    assert!(step(json!({"ms": 5000})).is_ok());
    for args in [
        json!({}),
        json!({"ms": 0}),
        json!({"ms": 5001}),
        json!({"ms": "1"}),
        json!({"ms": 1.5}),
    ] {
        assert_eq!(
            step(args.clone()),
            Err(RemotePhoneInvalid::Limits),
            "{args}"
        );
    }
    assert_eq!(
        step(json!({"ms": 1, "text": "x"})),
        Err(RemotePhoneInvalid::UnknownArg)
    );
    // Sleeps and waits share the longest time a remote call may run.
    let steps = |wait: u32| {
        let mut steps = vec![json!({"method": "sleep", "args": {"ms": 5000}}); 2];
        steps.push(json!({"method": "wait_for", "args": {"text": "x", "timeoutMs": wait}}));
        batch(json!({ "steps": steps }))
    };
    assert!(steps(50_000).is_ok());
    assert_eq!(steps(50_001), Err(RemotePhoneInvalid::Limits));
}

#[test]
fn final_observe_takes_only_observe_options() {
    let with = |last: Value| {
        batch(
            json!({"steps": [{"method": "assert", "args": {"text": "Done"}}], "finalObserve": last}),
        )
    };
    for last in [
        json!(true),
        json!({}),
        json!({"screenshot": true, "annotate": true}),
    ] {
        assert!(with(last.clone()).is_ok(), "{last}");
    }
    for last in [
        json!("yes"),
        json!(null),
        json!({"handle": "secret:a"}),
        json!({"steps": []}),
    ] {
        assert_eq!(
            with(last.clone()),
            Err(RemotePhoneInvalid::UnknownArg),
            "{last}"
        );
    }
}

#[test]
fn an_observe_may_ask_for_no_picture_of_an_unchanged_screen() {
    let observe = RemotePhoneMethod::Observe.arg_keys();
    for key in SKIP_UNCHANGED_KEYS {
        assert!(observe.contains(&key), "{key}");
        assert!(!RemotePhoneMethod::Tap.arg_keys().contains(&key), "{key}");
    }
}

#[test]
fn logs_and_settings_of_another_machine_need_control() {
    for method in [
        RemotePhoneMethod::Syslog,
        RemotePhoneMethod::Dnd,
        RemotePhoneMethod::Voiceover,
    ] {
        assert_eq!(method.need(), Some(LiveAccessMode::Control), "{method:?}");
        assert!(method.is_input(), "{method:?}");
    }
}
