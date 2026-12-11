//! Closed deserializer and helpers for a person's Add project on another machine (lane RP, owner P0
//! 2026-12-07): `browse_directory`, `open_project_folder` and `create_project` addressed to a machine of
//! this fleet travel as `PeerRpcBody::UiProjects` on `/mesh/rpc`
//! ([crate::peer::MESH_CAP_UI_REMOTE_ADD_PROJECT]). GOAT 1 let a person add a project on any connected
//! environment from the palette (`apps/web/src/components/CommandPalette.tsx:1045-1161` @ 916b5ccc1b2).

use goat2_contracts::{ClientFrame, MachineRef};
use serde_json::Value;

/// `subscribe_projects` is a one-snapshot read here ([crate::peer::MESH_CAP_UI_REMOTE_PROJECTS]).
const ALLOWED_PROJECT_TYPES: &[&str] = &[
    "browse_directory",
    "open_project_folder",
    "create_project",
    "create_directory",
    "subscribe_projects",
];

/// Closed deserializer for `PeerRpcBody::UiProjects`: accepts only the allowlisted Add project
/// frames and refuses any frame carrying `machine` (no two-hop forwarding).
pub fn deserialize_ui_projects<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Box<ClientFrame>, D::Error> {
    use serde::Deserialize;
    use serde::de::Error;
    let value = Value::deserialize(d)?;
    let object = value
        .as_object()
        .ok_or_else(|| D::Error::custom("expected UI project frame"))?;
    let kind = object
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| D::Error::custom("missing UI project frame type"))?;
    if !ALLOWED_PROJECT_TYPES.contains(&kind) {
        return Err(D::Error::custom("unsupported UI project frame"));
    }
    if object.contains_key("machine") {
        return Err(D::Error::custom(
            "peer project frame must not carry machine",
        ));
    }
    let frame: ClientFrame = serde_json::from_value(value).map_err(D::Error::custom)?;
    Ok(Box::new(frame))
}

/// The target `machine` of an Add project frame, if present.
pub fn projects_machine(frame: &ClientFrame) -> Option<&MachineRef> {
    match frame {
        ClientFrame::BrowseDirectory { machine, .. }
        | ClientFrame::OpenProjectFolder { machine, .. }
        | ClientFrame::CreateProject { machine, .. }
        | ClientFrame::CreateDirectory { machine, .. } => machine.as_ref(),
        _ => None,
    }
}

/// Clears `machine` on an Add project frame before it runs here or is forwarded. Returns `false` for
/// any other frame.
pub fn clear_projects_machine(frame: &mut ClientFrame) -> bool {
    match frame {
        ClientFrame::BrowseDirectory { machine, .. }
        | ClientFrame::OpenProjectFolder { machine, .. }
        | ClientFrame::CreateProject { machine, .. }
        | ClientFrame::CreateDirectory { machine, .. } => {
            *machine = None;
            true
        }
        _ => false,
    }
}

/// The target `machine` of a `subscribe_projects` (another machine's project list), if present.
pub fn projects_feed_machine(frame: &ClientFrame) -> Option<&MachineRef> {
    match frame {
        ClientFrame::SubscribeProjects { machine, .. } => machine.as_ref(),
        _ => None,
    }
}

/// Clears `machine` on a `subscribe_projects` before it is forwarded. Returns `false` for any other frame.
pub fn clear_projects_feed_machine(frame: &mut ClientFrame) -> bool {
    match frame {
        ClientFrame::SubscribeProjects { machine, .. } => {
            *machine = None;
            true
        }
        _ => false,
    }
}

/// True for the frames that change the owning host's projects (a transport drop mid-flight is an
/// `unknown_outcome`, and the receiving peer finishes them even if the stream closes).
pub fn is_mutating_projects_frame(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::OpenProjectFolder { .. }
            | ClientFrame::CreateProject { .. }
            | ClientFrame::CreateDirectory { .. }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[derive(serde::Deserialize)]
    struct Body {
        #[serde(deserialize_with = "deserialize_ui_projects")]
        frame: Box<ClientFrame>,
    }

    fn body(frame: Value) -> Result<Body, serde_json::Error> {
        serde_json::from_value(json!({ "frame": frame }))
    }

    #[test]
    fn only_the_add_project_frames_pass_and_never_with_a_machine() {
        for frame in [
            json!({"type":"browse_directory","reqId":"r","clientRequestId":"c","partialPath":"~/"}),
            json!({"type":"open_project_folder","reqId":"r","clientRequestId":"c","workspaceRoot":"/a"}),
            json!({"type":"create_project","reqId":"r","clientRequestId":"c","title":"a","workspaceRoot":"/a","createWorkspaceRootIfMissing":true}),
            json!({"type":"create_directory","reqId":"r","clientRequestId":"c","parentPath":"~/","name":"new-app"}),
            json!({"type":"subscribe_projects","subId":"s"}),
        ] {
            let parsed = body(frame.clone())
                .unwrap_or_else(|e| panic!("{frame}: {e}"))
                .frame;
            assert!(projects_machine(&parsed).is_none());
            assert!(projects_feed_machine(&parsed).is_none());
            let mut with_machine = frame.clone();
            with_machine["machine"] = json!({"nodeId":"n","name":"n"});
            assert!(
                body(with_machine).is_err(),
                "{frame} with machine must be refused"
            );
        }
        for frame in [
            json!({"type":"update_project","reqId":"r","clientRequestId":"c","projectId":"p","title":"x"}),
            json!({"type":"delete_project","reqId":"r","clientRequestId":"c","projectId":"p"}),
            json!({"type":"clone_project","reqId":"r","clientRequestId":"c","remoteUrl":"https://x/y.git","destinationPath":"/a"}),
            json!({"type":"update_settings","reqId":"r","clientRequestId":"c"}),
        ] {
            assert!(body(frame.clone()).is_err(), "{frame} must be refused");
        }
    }

    #[test]
    fn machine_is_read_and_cleared_on_the_add_project_frames_only() {
        let mut frame: ClientFrame = serde_json::from_value(json!({"type":"open_project_folder","reqId":"r","clientRequestId":"c","workspaceRoot":"/a","machine":{"nodeId":"n","name":"N"}})).unwrap();
        assert_eq!(
            projects_machine(&frame).map(|m| m.node_id.as_str()),
            Some("n")
        );
        assert!(is_mutating_projects_frame(&frame));
        assert!(clear_projects_machine(&mut frame));
        assert!(projects_machine(&frame).is_none());
        let browse: ClientFrame = serde_json::from_value(
            json!({"type":"browse_directory","reqId":"r","clientRequestId":"c","partialPath":"~/"}),
        )
        .unwrap();
        assert!(!is_mutating_projects_frame(&browse));
        let mut other: ClientFrame =
            serde_json::from_value(json!({"type":"unsubscribe","subId":"s"})).unwrap();
        assert!(!clear_projects_machine(&mut other));
        assert!(!clear_projects_feed_machine(&mut other));
        // The feed has its own pair: the Add project command route never takes a subscription.
        let mut feed: ClientFrame = serde_json::from_value(
            json!({"type":"subscribe_projects","subId":"s","machine":{"nodeId":"n","name":"N"}}),
        )
        .unwrap();
        assert!(projects_machine(&feed).is_none());
        assert!(!is_mutating_projects_frame(&feed));
        assert_eq!(
            projects_feed_machine(&feed).map(|m| m.node_id.as_str()),
            Some("n")
        );
        assert!(clear_projects_feed_machine(&mut feed));
        assert!(projects_feed_machine(&feed).is_none());
    }
}
