use super::*;
use serde_json::json;

const KEY: &str = "ocx_data_0123456789abcdef0123456789abcdef01234567";

fn attach(key: serde_json::Value) -> serde_json::Value {
    json!({"action": "attach", "linkId": "lnk_00000000000000ab", "apiKeyId": "key_1",
        "key": key, "tunnelPort": 19200, "homeListenerPort": 4510})
}

#[test]
fn attach_decodes_and_never_prints_or_echoes_the_key() {
    let request: OpenCodexChildLinkRequest = serde_json::from_value(attach(json!(KEY))).unwrap();
    let OpenCodexChildLinkRequest::Attach { key, .. } = &request else {
        panic!("not an attach: {request:?}");
    };
    assert_eq!(key.expose(), KEY);
    assert!(
        !format!("{request:?}").contains(&KEY[9..]),
        "Debug printed the key"
    );
    // The sender's encoder writes it back as it was.
    assert_eq!(serde_json::to_value(&request).unwrap(), attach(json!(KEY)));

    // A malformed key is refused, and the error never names what was sent.
    for bad in [
        json!("ocx_data_0123456789ABCDEF0123456789abcdef01234567"),
        json!("ocx_data_0123"),
        json!(format!("{KEY}0")),
        json!("sk-proj-0123456789abcdef0123456789abcdef0123"),
        json!(1234),
    ] {
        let err = serde_json::from_value::<OpenCodexChildLinkRequest>(attach(bad.clone()))
            .unwrap_err()
            .to_string();
        let shown = bad.as_str().map_or_else(|| bad.to_string(), str::to_owned);
        assert!(!err.contains(&shown), "{err}");
        assert_eq!(err, "invalid opencodex_child_link request");
    }
}

#[test]
fn the_actions_are_closed() {
    for refused in [
        json!({"action": "run", "command": "sh"}),
        json!({"action": "status", "extra": 1}),
        json!({"action": "detach", "linkId": "lnk_00000000000000ab", "purge": true}),
        {
            let mut a = attach(json!(KEY));
            a["homeNodeId"] = json!("aaaaaaaaaaaaaaaaaaaaaaaaaa");
            a
        },
        json!({"action": "attach", "linkId": "lnk_00000000000000ab"}),
        {
            let mut a = attach(json!(KEY));
            a["tunnelPort"] = json!(70000);
            a
        },
    ] {
        assert!(
            serde_json::from_value::<OpenCodexChildLinkRequest>(refused.clone()).is_err(),
            "{refused}"
        );
    }
    assert!(matches!(
        serde_json::from_value(json!({"action": "status"})).unwrap(),
        OpenCodexChildLinkRequest::Status {}
    ));
    assert!(matches!(
        serde_json::from_value(json!({"action": "detach", "linkId": "lnk_00000000000000ab"}))
            .unwrap(),
        OpenCodexChildLinkRequest::Detach { .. }
    ));
}

#[test]
fn ids_have_opencodex_shapes() {
    assert!(is_open_codex_link_id("lnk_00000000000000ab"));
    for bad in [
        "lnk_00000000000000AB",
        "lnk_0",
        "lnk_00000000000000ab0",
        "x",
    ] {
        assert!(!is_open_codex_link_id(bad), "{bad}");
    }
    assert!(is_open_codex_key_id("key_1") && is_open_codex_key_id("a.b:c-d_e"));
    for bad in ["", "_key", "key 1", "key/1", &"k".repeat(257)] {
        assert!(!is_open_codex_key_id(bad), "{bad}");
    }
    assert!(is_open_codex_link_key(KEY));
}

#[test]
fn a_status_never_has_room_for_a_key() {
    let status = OpenCodexChildLinkStatus::detached();
    let value = serde_json::to_value(&status).unwrap();
    assert_eq!(
        value,
        json!({"state": "detached", "ownedByCaller": false, "forwardRunning": false, "forwardRestarts": 0})
    );
}
