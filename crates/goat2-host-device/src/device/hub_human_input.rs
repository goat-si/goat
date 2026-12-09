//! Hears a person's input on a device-hub live-preview socket (iOS Simulator, Android Emulator)
//! so the agent's phone mutations on that device yield to the person (see the host screen
//! co-driving rules). Only the person's own gestures count: a touch start, a hardware button, a
//! key press or text. Touch moves, ends and cancels, orientation changes and anything the
//! socket does not recognise are ignored, so teardown and programmatic frames never open a yield.

use std::sync::Arc;

use axum::extract::ws::Message as AxumWsMsg;
use serde_json::Value;

use super::DeviceService;

const IOS_MSG_TOUCH: u8 = 0x03;
const IOS_MSG_BUTTON: u8 = 0x04;
const IOS_MSG_KEY: u8 = 0x06;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HubSocketKind {
    IosSimulator,
    AndroidEmulator,
}

/// One live-preview socket's person-input reporter.
pub(crate) struct HubHumanInput {
    service: Arc<DeviceService>,
    device_id: String,
    kind: HubSocketKind,
}

impl HubHumanInput {
    /// A reporter for the hub WebSocket at `hub_path` streaming `device`, or `None` for sockets
    /// that carry no person input.
    pub(crate) fn for_socket(
        service: Arc<DeviceService>,
        hub_path: &str,
        device: Option<&str>,
    ) -> Option<Self> {
        let kind = match hub_path {
            "/vendor/serve-sim/helper/ws" => HubSocketKind::IosSimulator,
            "/vendor/serve-emu/ws" => HubSocketKind::AndroidEmulator,
            _ => return None,
        };
        let device_id = device?.trim();
        (!device_id.is_empty()).then(|| Self {
            service,
            device_id: device_id.to_owned(),
            kind,
        })
    }

    /// Reports `msg` (client to hub) when it is a person's gesture.
    pub(crate) fn observe(&self, msg: &AxumWsMsg) {
        if let Some(typing) = classify(self.kind, msg) {
            self.service
                .note_human_device_input(&self.device_id, typing);
        }
    }
}

/// `Some(true)` for typing, `Some(false)` for a tap or button, `None` for anything else.
pub(crate) fn classify(kind: HubSocketKind, msg: &AxumWsMsg) -> Option<bool> {
    match (kind, msg) {
        (HubSocketKind::IosSimulator, AxumWsMsg::Binary(bytes)) => {
            let (&tag, payload) = bytes.split_first()?;
            let phase = || {
                serde_json::from_slice::<Value>(payload)
                    .ok()
                    .and_then(|v| v.get("type").and_then(Value::as_str).map(str::to_owned))
            };
            match tag {
                IOS_MSG_TOUCH => (phase()? == "begin").then_some(false),
                IOS_MSG_BUTTON => Some(false),
                IOS_MSG_KEY => (phase()? == "down").then_some(true),
                _ => None,
            }
        }
        (HubSocketKind::AndroidEmulator, AxumWsMsg::Text(text)) => {
            let value: Value = serde_json::from_str(text.as_str()).ok()?;
            match value.get("type").and_then(Value::as_str)? {
                "touch" => {
                    (value.get("action").and_then(Value::as_str)? == "down").then_some(false)
                }
                // Hardware buttons the preview rail sends (stream.ts pressButton).
                "back" | "home" | "recents" | "power" => Some(false),
                "key" | "text" => Some(true),
                _ => None,
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Bytes;

    fn ios(tag: u8, json: &str) -> AxumWsMsg {
        let mut bytes = vec![tag];
        bytes.extend_from_slice(json.as_bytes());
        AxumWsMsg::Binary(Bytes::from(bytes))
    }

    fn android(json: &str) -> AxumWsMsg {
        AxumWsMsg::Text(json.into())
    }

    #[test]
    fn ios_simulator_touch_start_button_and_key_down_are_person_input() {
        let k = HubSocketKind::IosSimulator;
        assert_eq!(
            classify(k, &ios(0x03, r#"{"type":"begin","x":0.1,"y":0.2}"#)),
            Some(false)
        );
        assert_eq!(
            classify(k, &ios(0x03, r#"{"type":"move","x":0.1,"y":0.2}"#)),
            None
        );
        assert_eq!(
            classify(k, &ios(0x03, r#"{"type":"cancel","x":0.1,"y":0.2}"#)),
            None
        );
        assert_eq!(classify(k, &ios(0x04, r#"{"button":"home"}"#)), Some(false));
        assert_eq!(
            classify(k, &ios(0x06, r#"{"type":"down","usage":4}"#)),
            Some(true)
        );
        assert_eq!(classify(k, &ios(0x06, r#"{"type":"up","usage":4}"#)), None);
        assert_eq!(
            classify(k, &ios(0x07, r#"{"orientation":"portrait"}"#)),
            None
        );
        assert_eq!(classify(k, &AxumWsMsg::Binary(Bytes::new())), None);
        assert_eq!(
            classify(k, &android(r#"{"type":"touch","action":"down"}"#)),
            None
        );
    }

    #[test]
    fn android_emulator_touch_down_back_key_and_text_are_person_input() {
        let k = HubSocketKind::AndroidEmulator;
        assert_eq!(
            classify(
                k,
                &android(r#"{"type":"touch","action":"down","x":1,"y":2}"#)
            ),
            Some(false)
        );
        assert_eq!(
            classify(k, &android(r#"{"type":"touch","action":"up","x":1,"y":2}"#)),
            None
        );
        for button in ["back", "home", "recents", "power"] {
            let msg = android(&format!(r#"{{"type":"{button}"}}"#));
            assert_eq!(classify(k, &msg), Some(false), "{button}");
        }
        assert_eq!(
            classify(k, &android(r#"{"type":"key","keycode":66}"#)),
            Some(true)
        );
        assert_eq!(
            classify(k, &android(r#"{"type":"text","text":"hi"}"#)),
            Some(true)
        );
        assert_eq!(classify(k, &android(r#"{"type":"config"}"#)), None);
        assert_eq!(classify(k, &android("not json")), None);
    }

    #[test]
    fn only_input_sockets_with_a_device_get_a_reporter() {
        let tmp = tempfile::tempdir().unwrap();
        let service = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
        let kind = |path: &str, device: Option<&str>| {
            HubHumanInput::for_socket(service.clone(), path, device).map(|r| (r.kind, r.device_id))
        };
        assert_eq!(
            kind("/vendor/serve-sim/helper/ws", Some(" SIM-1 ")),
            Some((HubSocketKind::IosSimulator, "SIM-1".to_owned()))
        );
        assert_eq!(
            kind("/vendor/serve-emu/ws", Some("emulator-5554")),
            Some((HubSocketKind::AndroidEmulator, "emulator-5554".to_owned()))
        );
        assert_eq!(kind("/api/devices/ws", Some("SIM-1")), None);
        assert_eq!(kind("/vendor/serve-sim/helper/ws", None), None);
        assert_eq!(kind("/vendor/serve-sim/helper/ws", Some("  ")), None);
    }
}
