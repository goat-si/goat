//! #7070: a phone counts as paused only when a person or an emergency stop paused it, and a resume
//! ends that pause also in the sidecar, which keeps it on disk across restarts.
//!
//! [Daemon] answers like `agent-iphone` v0.1.0-alpha.29 does (measured with `serve --mock`): a
//! restarted daemon reports `paused: false` and grants a claim, but refuses input while its
//! `pause.json` holds a stop, and it refuses a per-device resume while that stop is global.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;

use crate::guards::ControlLockDenied;
use crate::{
    ActionEffect, CommandReceipt, CommandTarget, CommandVerdict, Goat2PhoneAdapter, PauseSource,
    PhoneCommand, PhoneError, SidecarDaemonProvider,
};

mod virtual_devices;

const EMULATOR: &str = "emulator-5554";
const OTHER: &str = "0A1B2C3D-SIM";
const PHYSICAL: &str = "R5CTPHONE";

#[derive(Debug, Default)]
struct State {
    running: bool,
    /// What `control status` answers. Lost on a restart.
    paused: BTreeSet<String>,
    stored_global: bool,
    stored: BTreeSet<String>,
    /// `pause.json` cannot be read: every input is refused.
    unreadable: bool,
    fail_pause: bool,
    tainted: BTreeSet<String>,
    /// Lists [PHYSICAL] too.
    with_phone: bool,
    secure_screen: bool,
    /// Not listed, and unknown to every call.
    unplugged: Option<String>,
    /// Runs once, right after the global stop was lifted.
    after_lift: Option<Hook>,
    /// Runs once, right after one device was resumed, and once after one was paused.
    after_resume: Option<Hook>,
    after_pause: Option<Hook>,
    calls: Vec<(String, Value)>,
}

struct Hook(Box<dyn FnOnce() + Send>);

impl std::fmt::Debug for Hook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Hook")
    }
}

#[derive(Debug)]
struct Daemon {
    socket: PathBuf,
    state: Arc<Mutex<State>>,
}

impl State {
    fn answer(&mut self, method: &str, params: &Value) -> Value {
        let device = params["deviceId"].as_str().unwrap_or_default().to_owned();
        let refuse = |code: &str, message: &str| json!({ "ok": false, "error": { "code": code, "message": message, "dispatched": false } });
        let ok = |result: Value| json!({ "ok": true, "result": result });
        let known = device.is_empty() || [EMULATOR, OTHER, PHYSICAL].contains(&device.as_str());
        if !known || self.unplugged.as_deref() == Some(device.as_str()) {
            return refuse("device_not_found", "requested device is not registered");
        }
        match (method, params["action"].as_str()) {
            ("status", _) => ok(json!({ "capabilities": {
                "foregroundBinding": true, "probeForeground": true, "tapPoint": true
            } })),
            ("list_devices" | "refresh_devices", _) => {
                let row = |id: &str| {
                    let platform = match id {
                        EMULATOR => "android_emulator",
                        OTHER => "ios_simulator",
                        _ => "physical_android",
                    };
                    json!({
                        "deviceId": id, "platform": platform, "name": id,
                        "osVersion": "15", "transport": "adb", "locked": false,
                        "orientation": "portrait", "scaleFactor": 1.0, "hostId": "local"
                    })
                };
                let mut listed = vec![EMULATOR, OTHER];
                if self.with_phone {
                    listed.push(PHYSICAL);
                }
                listed.retain(|id| self.unplugged.as_deref() != Some(id));
                let rows: Vec<Value> = listed.into_iter().map(row).collect();
                ok(json!({ "devices": rows }))
            }
            ("estop", _) => {
                self.stored_global = true;
                self.paused = [EMULATOR, OTHER].map(str::to_owned).into();
                self.stored = self.paused.clone();
                ok(
                    json!({ "emergencyStopped": true, "stoppedDevices": 2, "privacyCurtainActive": true }),
                )
            }
            ("resume", _) if device.is_empty() => {
                self.stored_global = false;
                self.paused.clear();
                self.stored.clear();
                self.tainted.clear();
                if let Some(Hook(hook)) = self.after_lift.take() {
                    hook();
                }
                ok(json!({ "scope": "global", "resumedDevices": 2 }))
            }
            ("control", Some("tainted")) => {
                ok(json!({ "deviceId": device, "tainted": self.tainted.contains(&device) }))
            }
            ("control", Some("resume")) if self.stored_global => refuse(
                "control_locked",
                "control lock denied: global emergency stop is active in pause.json; clear global pause first",
            ),
            ("control", Some("resume")) => {
                self.paused.remove(&device);
                self.stored.remove(&device);
                if let Some(Hook(hook)) = self.after_resume.take() {
                    hook();
                }
                ok(json!({ "controlEpoch": 7, "deviceId": device }))
            }
            ("control", Some("pause")) if self.fail_pause => {
                refuse("transport_error", "transport error: adb is gone")
            }
            ("control", Some("pause")) => {
                self.paused.insert(device.clone());
                self.stored.insert(device.clone());
                if let Some(Hook(hook)) = self.after_pause.take() {
                    hook();
                }
                ok(json!({ "controlEpoch": 8, "deviceId": device }))
            }
            ("control", Some("status")) => ok(json!({
                "deviceId": device, "owner": null, "controlEpoch": 1, "allowControl": false,
                "paused": self.paused.contains(&device)
            })),
            ("control", Some("claim")) if self.paused.contains(&device) => refuse(
                "control_paused",
                "device is paused after human takeover or emergency stop",
            ),
            // A grant takes control over from anyone, also while pause.json holds a stop.
            ("control", Some("claim" | "grant")) => {
                ok(json!({ "controlEpoch": 2, "deviceId": device, "owner": params["owner"] }))
            }
            ("control", _) => refuse("invalid_argument", "unsupported control action"),
            ("probe_foreground" | "observe", _) => {
                let detail = json!({
                    "deviceId": device, "platform": "android_emulator",
                    "foregroundBundle": "com.example.notes", "locked": false,
                    "secureScreenDetected": self.secure_screen, "privacyCurtainActive": false,
                    "surfaceAttested": true, "elements": [],
                    "control": { "paused": self.paused.contains(&device) }
                });
                if method == "observe" {
                    crate::test_sidecar::observed(detail)
                } else {
                    ok(detail)
                }
            }
            ("act", _)
                if self.unreadable || self.stored_global || self.stored.contains(&device) =>
            {
                ok(json!({
                    "verdict": "refused", "effect": "not_sent", "errorCode": "control_paused",
                    "nothingSent": true, "snapshotId": null,
                    "detail": { "reason": format!("device '{device}' is paused; explicit resume required") }
                }))
            }
            ("act", _) => ok(json!({
                "verdict": "confirmed", "effect": "done", "errorCode": null, "nothingSent": false,
                "snapshotId": null, "detail": {}
            })),
            _ => refuse("method_not_found", "unknown UDS method"),
        }
    }
}

#[async_trait::async_trait]
impl SidecarDaemonProvider for Daemon {
    async fn ensure_socket(&self) -> Result<PathBuf, PhoneError> {
        let mut state = self.state.lock().unwrap();
        if !state.running {
            state.running = true;
            state.paused.clear();
        }
        Ok(self.socket.clone())
    }

    async fn is_running(&self) -> bool {
        self.state.lock().unwrap().running
    }

    async fn shutdown(&self) {
        self.state.lock().unwrap().running = false;
    }
}

struct Phone {
    adapter: Arc<Goat2PhoneAdapter>,
    state: Arc<Mutex<State>>,
    server: tokio::task::JoinHandle<()>,
    _dir: tempfile::TempDir,
}

impl Drop for Phone {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Phone {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("d.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let state = Arc::new(Mutex::new(State::default()));
        let served = Arc::clone(&state);
        let server = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (read, mut write) = stream.into_split();
                let mut line = String::new();
                if BufReader::new(read).read_line(&mut line).await.unwrap_or(0) == 0 {
                    continue;
                }
                let req: Value = serde_json::from_str(line.trim()).unwrap();
                let method = req["method"].as_str().unwrap_or_default().to_owned();
                let mut reply = {
                    let mut state = served.lock().unwrap();
                    state.calls.push((method.clone(), req["params"].clone()));
                    state.answer(&method, &req["params"])
                };
                reply["id"] = req["id"].clone();
                let _ = write.write_all(format!("{reply}\n").as_bytes()).await;
            }
        });
        let adapter = Goat2PhoneAdapter::for_daemon_provider(Arc::new(Daemon {
            socket,
            state: Arc::clone(&state),
        }));
        Self {
            adapter: Arc::new(adapter),
            state,
            server,
            _dir: dir,
        }
    }

    /// The daemon ends; its `pause.json` stays, as when device support is turned off.
    fn stop_daemon(&self) {
        self.state.lock().unwrap().running = false;
    }

    /// An emergency stop reaches this host right after the daemon ended the last one.
    fn stop_again_after_lift(&self) {
        let curtain = self.adapter.privacy_curtain();
        self.state.lock().unwrap().after_lift = Some(Hook(Box::new(move || {
            curtain.set_global_curtain(true);
            curtain.count_stop(None);
        })));
    }

    /// A second adapter on the same daemon and gate, as the iPhone panel has. The gate has to exist
    /// before both, so this makes both.
    fn with_panel() -> (Self, Goat2PhoneAdapter) {
        let mut phone = Self::new();
        let gate = Arc::new(crate::PrivacyCurtainGate::new());
        let adapter = || {
            let daemon: Arc<dyn SidecarDaemonProvider> = Arc::new(Daemon {
                socket: phone._dir.path().join("d.sock"),
                state: Arc::clone(&phone.state),
            });
            Goat2PhoneAdapter::new(crate::Goat2PhoneConfig {
                sidecar: crate::SidecarConfig::with_daemon_provider(daemon),
                privacy_curtain: Some(Arc::clone(&gate)),
                ..Default::default()
            })
        };
        let (engine, panel) = (adapter(), adapter());
        phone.adapter = Arc::new(engine);
        (phone, panel)
    }

    async fn claim(&self, device: &str) -> Result<u64, ControlLockDenied> {
        let lease = self.adapter.claim_control(device, "screen-cell:t").await?;
        Ok(lease.control_epoch)
    }

    async fn press(&self, device: &str) -> CommandReceipt {
        self.adapter
            .act(
                CommandTarget::with_epoch(device, 2),
                PhoneCommand::PressKey { key: "tab".into() },
            )
            .await
    }

    #[track_caller]
    fn assert_input_went(receipt: &CommandReceipt) {
        assert_eq!(receipt.verdict, CommandVerdict::Confirmed, "{receipt:?}");
    }

    #[track_caller]
    fn assert_not_paused(&self, device: &str) {
        assert_eq!(self.adapter.pause_source(device), None);
        assert!(!self.adapter.is_device_stopped(device));
    }
}

/// Device support off and on again, with no touch on the emulator: the daemon starts with the old
/// stop on disk. The agent claims control and its input goes out.
#[tokio::test]
async fn a_stop_ended_while_the_daemon_was_down_does_not_pause_the_emulator_later() {
    let phone = Phone::new();
    phone.claim(EMULATOR).await.unwrap();
    phone.adapter.emergency_stop_all().await;
    phone.stop_daemon();
    phone.adapter.resume_all().await.unwrap();
    phone.assert_not_paused(EMULATOR);

    phone.claim(EMULATOR).await.expect("nobody paused it");
    let sent = phone.press(EMULATOR).await;
    Phone::assert_input_went(&sent);
    phone.assert_not_paused(EMULATOR);
}

#[tokio::test]
async fn resuming_everything_ends_a_global_stop_in_a_running_daemon() {
    let phone = Phone::new();
    phone.claim(EMULATOR).await.unwrap();
    phone.adapter.emergency_stop_all().await;
    assert_eq!(
        phone.adapter.pause_source(EMULATOR),
        Some(PauseSource::EmergencyStop)
    );

    phone
        .adapter
        .resume_all()
        .await
        .expect("a person resumed it");
    phone.assert_not_paused(EMULATOR);
    phone.claim(EMULATOR).await.unwrap();
    Phone::assert_input_went(&phone.press(EMULATOR).await);
}

/// A person resumes one device after a global stop: only that one runs again.
#[tokio::test]
async fn resuming_one_device_after_a_global_stop_leaves_the_others_stopped() {
    for daemon_was_down in [false, true] {
        let phone = Phone::new();
        phone.adapter.list_devices().await;
        phone.claim(EMULATOR).await.unwrap();
        phone.adapter.emergency_stop_all().await;
        if daemon_was_down {
            phone.stop_daemon();
        }
        phone
            .adapter
            .resume_device_best_effort(EMULATOR)
            .await
            .expect("a person resumed it");

        phone.claim(EMULATOR).await.unwrap();
        Phone::assert_input_went(&phone.press(EMULATOR).await);
        phone.assert_not_paused(EMULATOR);

        assert!(phone.adapter.is_device_stopped(OTHER), "{daemon_was_down}");
        let state = phone.state.lock().unwrap();
        assert!(!state.stored_global, "{daemon_was_down}");
        assert_eq!(
            state.stored,
            BTreeSet::from([OTHER.to_owned()]),
            "{daemon_was_down}: the daemon keeps the other device paused under its own id"
        );
    }
}

/// The others cannot be paused again, so the global stop goes back and nothing is resumed.
#[tokio::test]
async fn a_global_stop_stays_when_the_other_devices_cannot_be_paused_again() {
    let phone = Phone::new();
    phone.adapter.list_devices().await;
    phone.adapter.emergency_stop_all().await;
    phone.state.lock().unwrap().fail_pause = true;

    assert!(phone.adapter.resume(EMULATOR).await.is_err());
    assert!(phone.adapter.is_device_stopped(EMULATOR));
    assert!(phone.adapter.is_device_stopped(OTHER));
    assert!(phone.state.lock().unwrap().stored_global);
}

/// A pause that a person makes after the resume counts, whether or not the daemon was told of the
/// resume yet.
#[tokio::test]
async fn a_newer_pause_cancels_a_resume_the_daemon_has_not_heard_of() {
    let phone = Phone::new();
    phone.claim(EMULATOR).await.unwrap();
    phone.adapter.emergency_stop_all().await;
    phone.stop_daemon();
    phone.adapter.resume_all().await.unwrap();
    phone.adapter.record_operator_pause(EMULATOR);

    let _ = phone.claim(EMULATOR).await;
    assert_eq!(
        phone.adapter.pause_source(EMULATOR),
        Some(PauseSource::Operator)
    );
    let refused = phone.press(EMULATOR).await;
    assert_eq!(refused.effect, ActionEffect::NotSent, "{refused:?}");
}

/// A stop that lands while an older resume is being delivered wins.
#[tokio::test]
async fn an_emergency_stop_during_a_late_resume_is_sent_to_the_daemon_again() {
    let phone = Phone::new();
    phone.claim(EMULATOR).await.unwrap();
    phone.adapter.emergency_stop_all().await;
    phone.stop_daemon();
    phone.adapter.resume_all().await.unwrap();
    phone.stop_again_after_lift();

    assert!(phone.claim(EMULATOR).await.is_err());
    assert!(phone.adapter.is_device_stopped(EMULATOR));
    assert!(phone.state.lock().unwrap().stored_global);
}

/// Claiming control never ends a stop that nobody resumed, also after the daemon restarted.
#[tokio::test]
async fn an_agent_claim_does_not_end_a_stop_nobody_resumed() {
    let phone = Phone::new();
    phone.claim(EMULATOR).await.unwrap();
    phone.adapter.emergency_stop_all().await;
    phone.stop_daemon();

    let _ = phone.claim(EMULATOR).await;
    let refused = phone.press(EMULATOR).await;
    assert_eq!(refused.effect, ActionEffect::NotSent, "{refused:?}");
    assert!(phone.adapter.is_device_stopped(EMULATOR));
    assert!(phone.state.lock().unwrap().stored_global);
}

/// The sidecar refuses input as paused while it cannot read its own state, though its lock is not
/// paused. That input is refused, the device is not marked paused, and the next input goes out.
#[tokio::test]
async fn a_refusal_the_daemon_lock_does_not_confirm_never_pauses_the_device() {
    let phone = Phone::new();
    phone.claim(EMULATOR).await.unwrap();
    phone.state.lock().unwrap().unreadable = true;
    let refused = phone.press(EMULATOR).await;
    assert_eq!(refused.error_code.as_deref(), Some("control_paused"));
    assert!(refused.nothing_sent);
    phone.assert_not_paused(EMULATOR);

    phone.state.lock().unwrap().unreadable = false;
    Phone::assert_input_went(&phone.press(EMULATOR).await);
}

/// Paused in the daemon itself, by someone GOAT knows nothing about: the device stays paused.
#[tokio::test]
async fn a_pause_the_daemon_lock_confirms_pauses_the_device() {
    let phone = Phone::new();
    phone.claim(EMULATOR).await.unwrap();
    {
        let mut state = phone.state.lock().unwrap();
        state.paused.insert(EMULATOR.to_owned());
        state.stored.insert(EMULATOR.to_owned());
    }
    let refused = phone.press(EMULATOR).await;
    assert_eq!(refused.error_code.as_deref(), Some("control_paused"));
    assert!(phone.adapter.is_device_stopped(EMULATOR));
    assert!(phone.claim(EMULATOR).await.is_err());
}

/// Closing an emulator clears its own leftover pause, never a global stop.
#[tokio::test]
async fn closing_an_emulator_does_not_end_a_global_stop() {
    let phone = Phone::new();
    phone.claim(EMULATOR).await.unwrap();
    phone.state.lock().unwrap().stored_global = true;
    phone
        .adapter
        .clear_ephemeral_pause(EMULATOR, &|| false)
        .await;
    assert!(phone.state.lock().unwrap().stored_global);
}

/// Two devices are resumed one by one while the daemon is down. Both run again, in any order.
#[tokio::test]
async fn two_resumes_the_daemon_missed_both_count() {
    let phone = Phone::new();
    phone.adapter.list_devices().await;
    phone.adapter.emergency_stop_all().await;
    phone.stop_daemon();
    for device in [EMULATOR, OTHER] {
        let resumed = phone.adapter.resume_device_best_effort(device).await;
        resumed.expect("a person resumed it");
    }
    for device in [EMULATOR, OTHER] {
        phone.claim(device).await.unwrap();
        Phone::assert_input_went(&phone.press(device).await);
    }
    assert!(phone.state.lock().unwrap().stored.is_empty());
}

/// The remembered resume is older than a stop somebody made in the daemon since it started.
#[tokio::test]
async fn a_late_resume_never_ends_a_stop_made_in_the_daemon_since() {
    let phone = Phone::new();
    phone.claim(EMULATOR).await.unwrap();
    phone.adapter.emergency_stop_all().await;
    phone.stop_daemon();
    phone.adapter.resume_all().await.unwrap();
    phone.adapter.list_devices().await;
    // `agent-iphone stop`, which this host does not hear of.
    phone.state.lock().unwrap().answer("estop", &json!({}));

    assert!(phone.claim(EMULATOR).await.is_err());
    assert!(phone.state.lock().unwrap().stored_global);
    assert!(phone.adapter.is_device_stopped(EMULATOR));
}

/// The daemon knows ids by exact case, and an unplugged device not at all: the resume waits.
#[tokio::test]
async fn a_late_resume_reaches_the_exact_device_once_it_is_back() {
    let phone = Phone::new();
    phone.adapter.list_devices().await;
    phone.adapter.pause(OTHER).await.unwrap();
    phone.stop_daemon();
    let lower = OTHER.to_ascii_lowercase();
    phone
        .adapter
        .resume_device_best_effort(&lower)
        .await
        .unwrap();

    phone.state.lock().unwrap().unplugged = Some(OTHER.to_owned());
    assert!(phone.claim(OTHER).await.is_err());
    phone.state.lock().unwrap().unplugged = None;
    phone.claim(OTHER).await.unwrap();
    Phone::assert_input_went(&phone.press(OTHER).await);
}

/// The daemon's global resume forgets taints. A phone whose last touch may have gone through still
/// has to be looked at first.
#[tokio::test]
async fn ending_a_global_stop_keeps_taints() {
    for everything in [true, false] {
        let phone = Phone::new();
        phone.adapter.list_devices().await;
        phone.adapter.emergency_stop_all().await;
        phone.state.lock().unwrap().tainted.insert(OTHER.to_owned());
        if everything {
            phone.adapter.resume_all().await.unwrap();
        } else {
            phone.adapter.resume(EMULATOR).await.unwrap();
        }
        assert!(phone.state.lock().unwrap().tainted.is_empty());
        assert!(phone.adapter.is_adapter_tainted(OTHER), "{everything}");
        assert!(!phone.adapter.is_adapter_tainted(EMULATOR), "{everything}");
    }
}

/// The device list can report a resume late, after a newer stop.
#[tokio::test]
async fn following_a_resume_in_the_device_list_never_ends_a_stop() {
    let phone = Phone::new();
    phone.claim(EMULATOR).await.unwrap();
    phone.adapter.emergency_stop_all().await;
    phone.adapter.follow_device_resume(EMULATOR).await;
    assert!(phone.adapter.is_emergency_stopped());
    assert!(phone.state.lock().unwrap().stored_global);

    // A stop this host does not know of.
    let phone = Phone::new();
    phone.claim(EMULATOR).await.unwrap();
    phone.state.lock().unwrap().answer("estop", &json!({}));
    phone.adapter.follow_device_resume(EMULATOR).await;
    assert!(phone.state.lock().unwrap().stored_global);
    phone.stop_daemon();
    phone.adapter.follow_device_resume(EMULATOR).await;
    let _ = phone.claim(EMULATOR).await;
    assert!(phone.state.lock().unwrap().stored_global);
}

/// Turning device support off and on ends its own stop only.
#[tokio::test]
async fn device_support_off_and_on_keeps_pauses_and_emergency_stops() {
    let phone = Phone::new();
    phone.adapter.list_devices().await;
    phone.adapter.pause(OTHER).await.unwrap();
    // The stop arrives twice: from the media watch and from the device list.
    phone.adapter.stop_for_device_support_off().await;
    phone.adapter.stop_for_device_support_off().await;
    phone.stop_daemon();
    phone
        .adapter
        .resume_after_device_support_on()
        .await
        .unwrap();

    phone.claim(EMULATOR).await.unwrap();
    Phone::assert_input_went(&phone.press(EMULATOR).await);
    assert_eq!(
        phone.adapter.pause_source(OTHER),
        Some(PauseSource::Operator)
    );
    let stored = phone.state.lock().unwrap().stored.clone();
    assert_eq!(stored, BTreeSet::from([OTHER.to_owned()]));

    for stop_first in [true, false] {
        let phone = Phone::new();
        phone.adapter.list_devices().await;
        if stop_first {
            phone.adapter.emergency_stop_all().await;
        }
        phone.adapter.stop_for_device_support_off().await;
        if !stop_first {
            phone.adapter.emergency_stop_all().await;
        }
        phone
            .adapter
            .resume_after_device_support_on()
            .await
            .unwrap();
        assert!(phone.adapter.is_emergency_stopped(), "{stop_first}");
    }
}

/// A stop stored in the daemon that nobody told GOAT about: the second refusal in a row shows it as
/// a pause, and a person can end it.
#[tokio::test]
async fn a_lasting_unexplained_refusal_becomes_a_pause_a_person_can_end() {
    let phone = Phone::new();
    phone.claim(EMULATOR).await.unwrap();
    phone
        .state
        .lock()
        .unwrap()
        .stored
        .insert(EMULATOR.to_owned());
    let _ = phone.press(EMULATOR).await;
    phone.assert_not_paused(EMULATOR);
    let _ = phone.press(EMULATOR).await;
    assert_eq!(
        phone.adapter.pause_source(EMULATOR),
        Some(PauseSource::SidecarTransition)
    );

    phone
        .adapter
        .resume_device_best_effort(EMULATOR)
        .await
        .unwrap();
    phone.claim(EMULATOR).await.unwrap();
    Phone::assert_input_went(&phone.press(EMULATOR).await);
}

/// Everything is stopped again while a person resumes everything: it stays stopped.
#[tokio::test]
async fn an_emergency_stop_during_resume_all_wins() {
    let phone = Phone::new();
    phone.claim(EMULATOR).await.unwrap();
    phone.adapter.emergency_stop_all().await;
    phone.stop_again_after_lift();
    assert!(phone.adapter.resume_all().await.is_err());
    assert!(phone.adapter.is_emergency_stopped());
    assert!(phone.state.lock().unwrap().stored_global);
}

/// Nothing was stopped in the daemon, so telling it about a resume must not end the control that
/// somebody has over another device.
#[tokio::test]
async fn a_late_resume_uses_the_global_resume_only_after_a_global_stop() {
    let phone = Phone::new();
    phone.adapter.resume_all().await.unwrap();
    phone.claim(EMULATOR).await.unwrap();
    phone.claim(OTHER).await.unwrap();
    phone.claim(EMULATOR).await.unwrap();
    let state = phone.state.lock().unwrap();
    let count = |wanted: &str, action: Option<&str>| {
        let hits = state.calls.iter();
        hits.filter(|(m, p)| m == wanted && p["action"].as_str() == action)
            .count()
    };
    assert_eq!(count("resume", None), 0);
    assert_eq!(count("control", Some("resume")), 2, "each device once");
}

/// A device connected during a global stop is under it too, and this host says so.
#[tokio::test]
async fn a_device_connected_during_a_global_stop_shows_as_stopped() {
    let phone = Phone::new();
    phone.claim(EMULATOR).await.unwrap();
    phone.adapter.emergency_stop_all().await;
    phone.adapter.resume(EMULATOR).await.unwrap();
    assert_eq!(
        phone.adapter.pause_source(OTHER),
        Some(PauseSource::EmergencyStop)
    );
    phone.adapter.resume(OTHER).await.unwrap();
    phone.claim(OTHER).await.unwrap();
    Phone::assert_input_went(&phone.press(OTHER).await);
}

/// A person pauses and resumes a phone in its panel, the resume while the daemon is down. The next
/// control handed out there delivers it.
#[tokio::test]
async fn a_resume_in_the_panel_reaches_the_daemon_with_the_next_grant() {
    let (phone, panel) = Phone::with_panel();
    panel.pause(OTHER).await.unwrap();
    assert!(phone.adapter.is_device_stopped(OTHER));
    phone.stop_daemon();
    panel.resume_shared_device(OTHER, false).await.unwrap();
    phone.assert_not_paused(OTHER);

    panel.grant_control(OTHER, "panel").await.unwrap();
    assert!(!phone.state.lock().unwrap().stored.contains(OTHER));
    Phone::assert_input_went(&phone.press(OTHER).await);
}

/// Everything was resumed through the engine while the daemon was down. Whichever adapter asks for
/// control first, no device is paused again.
#[tokio::test]
async fn one_adapter_delivers_what_was_resumed_through_the_other() {
    let (phone, panel) = Phone::with_panel();
    phone.claim(EMULATOR).await.unwrap();
    panel.pause(OTHER).await.unwrap();
    phone.adapter.emergency_stop_all().await;
    phone.stop_daemon();
    phone.adapter.resume_all().await.unwrap();

    panel.grant_control(OTHER, "panel").await.unwrap();
    phone.claim(EMULATOR).await.expect("a person resumed it");
    for device in [OTHER, EMULATOR] {
        phone.assert_not_paused(device);
        Phone::assert_input_went(&phone.press(device).await);
    }
}

/// A pause of one device while everything is being resumed stays, in this host and in the daemon.
#[tokio::test]
async fn a_pause_during_resume_all_stays() {
    for daemon_runs in [true, false] {
        let phone = Phone::new();
        phone.claim(EMULATOR).await.unwrap();
        phone.claim(OTHER).await.unwrap();
        phone.adapter.emergency_stop_all().await;
        let (adapter, state) = (Arc::clone(&phone.adapter), Arc::clone(&phone.state));
        let pause = move || adapter.record_operator_pause(EMULATOR);
        if daemon_runs {
            state.lock().unwrap().after_lift = Some(Hook(Box::new(pause)));
            phone.adapter.resume_all().await.unwrap();
        } else {
            phone.stop_daemon();
            phone.adapter.resume_all().await.unwrap();
            pause();
        }
        assert!(
            phone.adapter.is_device_stopped(EMULATOR),
            "daemon runs: {daemon_runs}"
        );
        phone.assert_not_paused(OTHER);
        phone.claim(OTHER).await.unwrap();
        Phone::assert_input_went(&phone.press(OTHER).await);
        assert!(phone.state.lock().unwrap().stored.contains(EMULATOR));

        phone.adapter.resume(EMULATOR).await.unwrap();
        phone.assert_not_paused(EMULATOR);
        Phone::assert_input_went(&phone.press(EMULATOR).await);
    }
}
