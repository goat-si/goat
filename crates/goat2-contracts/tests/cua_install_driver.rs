//! Settings > Computer use > Install driver: the `computer_use_install_driver` command, its
//! `computerUseDriverInstall` answer and the additive `driverState` / `linuxSession` fields of
//! `computerUsePermissions`.

use goat2_contracts::{
    ClientFrame, ComputerUseDisplayServer, ComputerUseDriverState, ComputerUsePermissions,
    ComputerUseProbeStatus, HostFrame,
};
use serde_json::json;

#[test]
fn install_command_is_closed_keyed_and_takes_an_optional_machine() {
    let frame: ClientFrame = serde_json::from_str(include_str!(
        "fixtures/client_frame/computer_use_install_driver.json"
    ))
    .unwrap();
    assert!(matches!(
        frame,
        ClientFrame::ComputerUseInstallDriver { machine: None, .. }
    ));
    assert_eq!(frame.client_request_id(), Some("c"));
    let remote = json!({"type":"computer_use_install_driver","reqId":"r","clientRequestId":"c","machine":{"nodeId":"node-1","name":"lidge"}});
    assert!(matches!(
        serde_json::from_value::<ClientFrame>(remote).unwrap(),
        ClientFrame::ComputerUseInstallDriver {
            machine: Some(_),
            ..
        }
    ));
    // Closed: an extra field (say an archive URL to fetch instead) is refused without echoing it.
    let extra = json!({"type":"computer_use_install_driver","reqId":"r","clientRequestId":"c","url":"SECRET_SENTINEL"});
    let err = serde_json::from_value::<ClientFrame>(extra)
        .unwrap_err()
        .to_string();
    assert!(!err.contains("SECRET_SENTINEL"), "{err}");
    let missing_key = json!({"type":"computer_use_install_driver","reqId":"r"});
    assert!(serde_json::from_value::<ClientFrame>(missing_key).is_err());
}

#[test]
fn install_answer_round_trips_and_rejects_null_and_extras() {
    let answer = |value: serde_json::Value| json!({"type":"command_result","reqId":"r","ok":true,"value":{"computerUseDriverInstall":value}});
    let ok: HostFrame = serde_json::from_value(answer(
        json!({"driverVersion":"0.73.1-goat.12","source":"installed"}),
    ))
    .unwrap();
    let back = serde_json::to_value(&ok).unwrap();
    assert_eq!(
        back["value"]["computerUseDriverInstall"],
        json!({"driverVersion":"0.73.1-goat.12","source":"installed"})
    );
    assert!(serde_json::from_value::<HostFrame>(answer(json!(null))).is_err());
    assert!(
        serde_json::from_value::<HostFrame>(answer(
            json!({"driverVersion":"0.73.1-goat.12","source":"installed","path":"/x"})
        ))
        .is_err()
    );
    // A newer source still reads (open enum).
    assert!(
        serde_json::from_value::<HostFrame>(answer(
            json!({"driverVersion":"0.73.1-goat.12","source":"from_the_future"})
        ))
        .is_ok()
    );
}

#[test]
fn permissions_carry_driver_state_and_linux_session_additively() {
    let raw = include_str!("fixtures/computer_use_permissions/linux_driver_not_installed.json");
    let perms: ComputerUsePermissions = serde_json::from_str(raw).unwrap();
    assert_eq!(
        perms.driver_state,
        Some(ComputerUseDriverState::NotInstalled)
    );
    let session = perms.linux_session.clone().unwrap();
    assert_eq!(session.display_server, ComputerUseDisplayServer::X11);
    assert_eq!(session.input, ComputerUseProbeStatus::Limited);
    assert_eq!(session.uinput_writable, Some(false));
    let value = serde_json::to_value(&perms).unwrap();
    assert_eq!(
        value,
        serde_json::from_str::<serde_json::Value>(raw).unwrap()
    );
    let schema = jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<
        ComputerUsePermissions,
    >())
    .unwrap();
    assert!(schema.is_valid(&value));

    // Older hosts send neither field; null is invalid for both.
    let mut older = value.clone();
    older.as_object_mut().unwrap().remove("driverState");
    older.as_object_mut().unwrap().remove("linuxSession");
    let older: ComputerUsePermissions = serde_json::from_value(older).unwrap();
    assert_eq!(older.driver_state, None);
    assert_eq!(older.linux_session, None);
    for key in ["driverState", "linuxSession"] {
        let mut nulled = value.clone();
        nulled[key] = serde_json::Value::Null;
        assert!(
            serde_json::from_value::<ComputerUsePermissions>(nulled).is_err(),
            "{key}: null must be invalid"
        );
    }
}
