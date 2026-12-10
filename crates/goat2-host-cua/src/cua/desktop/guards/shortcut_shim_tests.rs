use super::*;
use serde_json::json;

fn admission(method: &str, args: &Map<String, Value>, bundle: Option<&str>) -> Admission {
    admit_desktop_input(&GuardInput {
        method,
        args,
        app_id: "Editor",
        bundle_id: bundle,
        element_token: None,
        element: None,
        placed: None,
        window_bounds: None,
        last_clicked_table_cell: None,
        drag_endpoints: None,
        strict: Some(false),
        clipboard_owned_by_cell: false,
    })
}

#[test]
fn destructive_shortcut_refused_even_without_strict_guards() {
    let args = json!({"key":"command+q", "modifiers":["fn"]});
    let error = admission("press_key", args.as_object().unwrap(), None)
        .refused
        .expect("quit must be refused");
    assert_eq!(
        error.detail.as_deref(),
        Some("destructive_shortcut_requires_flag")
    );
}

#[test]
fn webapp_shim_input_refused() {
    let args = Map::new();
    let error = admission("click", &args, Some("com.apple.Safari.WebApp.ABC"))
        .refused
        .expect("web app must be refused");
    assert_eq!(error.detail.as_deref(), Some("webapp_shim_unsupported"));
    assert!(
        admission("click", &args, Some("com.apple.Safari"))
            .refused
            .is_none()
    );
}

#[test]
fn destructive_shortcuts_and_safe_edits() {
    for chord in [
        "cmd+q",
        "cmd+shift+q",
        "cmd+option+shift+q",
        "cmd+option+escape",
        "cmd+option+shift+escape",
        "ctrl+cmd+q",
        "ctrl+cmd+power",
        "ctrl+cmd+eject",
        "ctrl+option+cmd+power",
        "ctrl+option+cmd+eject",
        "alt+f4",
        "ctrl+alt+delete",
        "ctrl+alt+forward_delete",
        "ctrl+alt+del",
        "Control+Option+Del",
        "ctrl+alt+KP_Delete",
        "ctrl+shift+escape",
    ] {
        let args = json!({"key": chord});
        assert!(
            admission("hotkey", args.as_object().unwrap(), None)
                .refused
                .is_some(),
            "{chord}"
        );
    }
    for key in ["del", "Delete", "KP_Delete"] {
        let args = json!({"key": key, "modifiers": ["ctrl", "alt"]});
        assert!(
            admission("press_key", args.as_object().unwrap(), None)
                .refused
                .is_some(),
            "{key}"
        );
    }
    for chord in ["cmd+w", "cmd+l", "cmd+z"] {
        let args = json!({"key": chord});
        assert!(
            admission("press_key", args.as_object().unwrap(), None)
                .refused
                .is_none(),
            "{chord}"
        );
    }
}

#[test]
fn approved_shortcut_is_stripped_from_driver_input() {
    use crate::cua::desktop::{
        bound::BoundWindow,
        input_plan::{DriverVersions, prepare_desktop_input},
    };
    let mut bound = BoundWindow::new(json!({"id":"test"}), 1, 1, "Editor".into());
    let args = json!({"key":"cmd+q", "destructive":true});
    let prepared = prepare_desktop_input(
        "press_key",
        args.as_object().unwrap(),
        &mut bound,
        &|_, _| None,
        None,
        DriverVersions::default(),
    )
    .unwrap();
    assert!(!prepared.forwarded.contains_key("destructive"));
}

#[test]
fn batch_preflight_refuses_destructive_chord() {
    for args in [
        json!({"key":"cmd+q"}),
        json!({"key":"del", "modifiers":["ctrl", "alt"]}),
    ] {
        batch_preflight_refuses(&args);
    }
}

fn batch_preflight_refuses(args: &Value) {
    let calls = [1_u64, 2];
    let result = preflight_desktop_batch(
        &calls,
        |id| {
            Ok((
                *id,
                GuardInput {
                    method: "press_key",
                    args: args.as_object().unwrap(),
                    app_id: "Editor",
                    bundle_id: None,
                    element_token: None,
                    element: None,
                    placed: None,
                    window_bounds: None,
                    last_clicked_table_cell: None,
                    drag_endpoints: None,
                    strict: Some(false),
                    clipboard_owned_by_cell: false,
                },
            ))
        },
        |id| *id,
    )
    .unwrap();
    assert_eq!(
        result[0].1.detail.as_deref(),
        Some("destructive_shortcut_requires_flag")
    );
    assert_eq!(result[1].1.code, "not_run");
}

#[test]
fn webapp_bundle_matching() {
    for id in [
        "COM.APPLE.SAFARI.WEBAPP",
        "com.kagi.kagimacOS.WebApp",
        "com.kagi.kagimacOS.WebApp.123",
    ] {
        assert!(crate::cua::desktop::webapp_shim::refusal(Some(id)).is_some());
    }
    for id in ["com.apple.Safari", "com.kagi.kagimacOS"] {
        assert!(crate::cua::desktop::webapp_shim::refusal(Some(id)).is_none());
    }
}
