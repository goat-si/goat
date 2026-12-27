//! The companion bridge end to end on loopback: the real upgrade route, `DeviceService`, the phone
//! engine and a fake phone that checks nothing itself.

use goat2_phone::{
    ActionEffect, CommandReceipt, CommandTarget, CommandVerdict, FillSecretMode, Goat2PhoneAdapter,
    LiveInputEvent, PhoneCommand, PhoneError, SecretAccessScope, SecretAliasMeta, SecretHandle,
    SecretProvider, SecretValue,
};
use serde_json::{Value, json};

use super::*;
use crate::device::proxy_tests::{spawn_router, test_guard};
use crate::device::test_support::bridge_phone::{FakeBridgePhone, fresh_nonce, node};
use crate::device::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};

const THREAD: &str = "thr_1";
const OWNER: &str = "screen-cell:thr_1";
const UI: &str = "ui-token";

struct AdapterBridge(Arc<Goat2PhoneAdapter>);

#[async_trait::async_trait]
impl PhoneEngineBridge for AdapterBridge {
    fn is_emergency_stopped(&self) -> bool {
        self.0.is_emergency_stopped()
    }
    fn is_device_stopped(&self, device_id: &str) -> bool {
        self.0.is_device_stopped(device_id)
    }
    async fn resume_device(&self, device_id: &str) {
        self.0.resume_device_best_effort(device_id).await.unwrap();
    }
    async fn resume_all(&self) {
        self.0.resume_all().await.unwrap();
    }
    async fn revoke_device_control(&self, device_id: &str) {
        let _ = self.0.revoke_control(device_id).await;
    }
    async fn pause_device(&self, device_id: &str) {
        let _ = self.0.pause(device_id).await;
    }
    async fn admit_control(&self, device_id: &str, thread_id: &str) -> Result<u64, &'static str> {
        self.0
            .admit_companion_control(device_id, &format!("screen-cell:{thread_id}"))
            .await
    }
}

struct Host {
    svc: Arc<DeviceService>,
    engine: Arc<Goat2PhoneAdapter>,
    base: String,
    server: tokio::task::JoinHandle<()>,
    tmp: tempfile::TempDir,
}

impl Drop for Host {
    fn drop(&mut self) {
        self.server.abort();
    }
}

struct Paired {
    id: String,
    uri: String,
    phone: FakeBridgePhone,
}

async fn host_with(devices: Vec<FakeHubDevice>) -> Host {
    let tmp = tempfile::tempdir().unwrap();
    let fake = FakeDeviceHost::with_android(devices);
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), UI.to_owned(), fake);
    enable_device_support(&svc, true).await;
    let engine = Arc::new(Goat2PhoneAdapter::default());
    svc.follow_phone_guards(engine.guard_toggles());
    svc.attach_phone_bridge(Arc::new(AdapterBridge(engine.clone())));
    svc.attach_companion_registrar(engine.clone()).await;
    let (addr, server) = spawn_router(proxy::router(svc.clone(), test_guard())).await;
    let base = format!("http://{addr}");
    svc.set_local_host_base_url(&base);
    Host {
        svc,
        engine,
        base,
        server,
        tmp,
    }
}

impl Host {
    /// Waits until the published state satisfies `want`.
    async fn until(&self, what: &str, want: impl Fn(&DeviceServiceState) -> bool) {
        let mut events = self.svc.subscribe();
        let reached = async {
            while !want(&self.svc.state().await) {
                let _ = events.recv().await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), reached)
            .await
            .unwrap_or_else(|_| panic!("never happened: {what}"));
    }

    async fn row(&self, id: &str) -> Option<DeviceSummary> {
        let state = self.svc.state().await;
        state.devices.into_iter().find(|d| d.id == id)
    }

    async fn online(&self, id: &str) {
        self.until("the phone is listed", |s| {
            s.devices.iter().any(|d| d.id == id)
        })
        .await;
        // The driver is registered in the same critical section, right after the row.
        drop(self.svc.android_bridges.change.lock().await);
    }

    async fn offline(&self, id: &str) {
        self.until("the phone left", |s| s.devices.iter().all(|d| d.id != id))
            .await;
        drop(self.svc.android_bridges.change.lock().await);
    }

    async fn pair(&self) -> Paired {
        let invite = self.svc.pair_android_bridge(None).unwrap();
        let phone = FakeBridgePhone::connect(&invite.uri, "install-a")
            .await
            .unwrap();
        self.online(&invite.device_id).await;
        Paired {
            id: invite.device_id,
            uri: invite.uri,
            phone,
        }
    }

    async fn open(&self, id: &str) {
        let input = DeviceOpenInput {
            host_id: None,
            thread_id: THREAD.to_owned(),
            platform: DevicePlatform::Android,
            device_id: id.to_owned(),
            boot: None,
        };
        self.svc.open(input).await.unwrap();
    }

    async fn allow(&self, id: &str) {
        self.svc
            .set_physical_android_control(None, id, true, None, 0)
            .await
            .unwrap();
    }

    async fn claim(&self, id: &str) -> u64 {
        self.engine
            .claim_control(id, OWNER)
            .await
            .unwrap()
            .control_epoch
    }

    async fn look(&self, id: &str) -> CommandReceipt {
        self.engine.observe(CommandTarget::new(id)).await
    }

    /// Paired, controlled by the thread, and looked at once.
    async fn driven(&self) -> (Paired, u64) {
        let paired = self.pair().await;
        self.open(&paired.id).await;
        self.allow(&paired.id).await;
        let epoch = self.claim(&paired.id).await;
        assert_eq!(
            self.look(&paired.id).await.verdict,
            CommandVerdict::Confirmed
        );
        (paired, epoch)
    }

    async fn act(&self, id: &str, epoch: u64, command: PhoneCommand) -> CommandReceipt {
        self.engine
            .act(CommandTarget::with_epoch(id, epoch), command)
            .await
    }

    async fn reply(
        &self,
        id: &str,
        hash: &str,
        text: &str,
        op: &str,
    ) -> Result<ReplyStatus, String> {
        let reply = AndroidNotificationReply {
            key: "n1".to_owned(),
            identity_hash: hash.to_owned(),
            text: BridgeText::new(text),
            operation_id: op.to_owned(),
        };
        self.svc
            .android_bridge_notification_reply(THREAD, None, id, reply)
            .await
            .map_err(|e| e.reason)
    }
}

fn tap(ref_id: &str) -> PhoneCommand {
    PhoneCommand::Tap {
        ref_id: ref_id.to_owned(),
        snapshot_id: None,
    }
}

fn fill(ref_id: &str, text: &str) -> PhoneCommand {
    PhoneCommand::Fill {
        ref_id: ref_id.to_owned(),
        text: text.to_owned(),
        snapshot_id: None,
    }
}

fn code(receipt: &CommandReceipt) -> &str {
    let inner = receipt.detail.get("code").and_then(Value::as_str);
    inner.or(receipt.error_code.as_deref()).unwrap_or("none")
}

/// Refused before anything went out.
fn refused(receipt: &CommandReceipt) -> &str {
    assert_eq!(receipt.verdict, CommandVerdict::Refused, "{receipt:?}");
    assert_eq!(receipt.effect, ActionEffect::NotSent, "{receipt:?}");
    code(receipt)
}

struct Vault(&'static str);

#[async_trait::async_trait]
impl SecretProvider for Vault {
    fn provider_id(&self) -> &'static str {
        "test_vault"
    }
    fn requires_unlocked_device(&self) -> bool {
        true
    }
    async fn list_aliases(&self) -> Result<Vec<SecretAliasMeta>, PhoneError> {
        Ok(Vec::new())
    }
    async fn resolve(
        &self,
        _handle: &SecretHandle,
        _scope: &SecretAccessScope,
    ) -> Result<SecretValue, PhoneError> {
        Ok(SecretValue::new(self.0.to_owned()))
    }
}

async fn fill_secret(host: &Host, id: &str, epoch: u64, ref_id: Option<&str>) -> CommandReceipt {
    let command = PhoneCommand::FillSecret {
        handle: SecretHandle::new("vault-ref").unwrap(),
        mode: FillSecretMode::Text,
        snapshot_id: None,
        ref_id: ref_id.map(str::to_owned),
    };
    host.engine
        .act_with_secret_provider(
            CommandTarget::with_epoch(id, epoch),
            command,
            Arc::new(Vault("s3cret")),
        )
        .await
}

#[tokio::test]
async fn a_paired_phone_is_listed_next_to_usb_phones_and_starts_read_only() {
    let usb = FakeHubDevice::android("R5CT1", "Pixel").booted().physical();
    let host = host_with(vec![usb]).await;
    host.svc.list(false, None).await.unwrap();
    let paired = host.pair().await;
    let row = host.row(&paired.id).await.unwrap();
    // The phone called itself emulator-5554; the id here is this host's.
    assert!(is_android_bridge_id(&row.id));
    assert_eq!(row.transport.as_deref(), Some(ANDROID_BRIDGE_TRANSPORT));
    assert_eq!((row.physical, row.allow_control), (true, Some(false)));
    assert_eq!(row.name, "Pixel 9");
    // A full adb listing neither names the phone nor drops it.
    let state = host.svc.list(false, None).await.unwrap();
    let ids: Vec<_> = state.devices.iter().map(|d| d.id.as_str()).collect();
    assert!(
        ids.contains(&"R5CT1") && ids.contains(&paired.id.as_str()),
        "{ids:?}"
    );
    host.open(&paired.id).await;
    assert_eq!(host.svc.state().await.sessions.len(), 1);

    let usb_grants = host.svc.android_control_generation();
    paired.phone.cut();
    host.offline(&paired.id).await;
    assert_eq!(host.svc.android_control_generation(), usb_grants);
    let gone = host.look(&paired.id).await;
    assert_ne!(gone.verdict, CommandVerdict::Confirmed);
}

#[tokio::test]
async fn the_round_trip_reaches_the_phone_and_hides_what_it_must() {
    let host = host_with(Vec::new()).await;
    let (paired, epoch) = host.driven().await;
    let (id, phone) = (&paired.id, &paired.phone);
    let seen = host.look(id).await;
    let shown = seen.detail.to_string();
    assert!(shown.contains("Send") && shown.contains("draft"));
    assert!(
        !shown.contains("hunter2"),
        "a password field's text left the host"
    );

    let done = host.act(id, epoch, tap("@e1")).await;
    assert_eq!(done.effect, ActionEffect::Done, "{done:?}");
    let sent = &phone.sent("tap")[0];
    assert_eq!((&sent["x"], &sent["y"]), (&json!(200.0), &json!(220.0)));

    let done = host.act(id, epoch, fill("@e2", "hello")).await;
    assert_eq!(done.effect, ActionEffect::Done, "{done:?}");
    let typed = &phone.sent("type")[0];
    assert_eq!(typed["text"], "hello");
    assert_eq!(
        (&typed["ref"], &typed["vaultSecret"]),
        (&json!("@e2"), &json!(false))
    );

    let button = PhoneCommand::Button {
        button: "back".to_owned(),
    };
    assert_eq!(host.act(id, epoch, button).await.effect, ActionEffect::Done);
    assert_eq!(phone.sent("press")[0]["key"], "back");

    let frame = host.svc.relay_phone_frame(None, id).await.unwrap();
    let picture = frame.frame.unwrap();
    let jpeg = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        picture.data_base64,
    )
    .unwrap();
    assert_eq!((picture.width, picture.height), (54, 120));
    assert!(jpeg.ends_with(&[0xFF, 0xD9]), "bytes after the picture");
    let marker = b"PRIVATE-MARKER";
    assert!(!jpeg.windows(marker.len()).any(|w| w == marker));
    // The engine's own observation carries the same picture when asked.
    let with_image = host
        .engine
        .observe_with_image(CommandTarget::new(id.as_str()), true)
        .await;
    assert!(with_image.detail["screenshotBase64"].is_string());
}

#[tokio::test]
async fn text_never_reaches_a_password_field_and_a_vault_secret_reaches_nothing_else() {
    let host = host_with(Vec::new()).await;
    let (paired, epoch) = host.driven().await;
    let (id, phone) = (&paired.id, &paired.phone);
    let blocked = host.act(id, epoch, fill("@e3", "typed")).await;
    assert_eq!(refused(&blocked), "secure_field_requires_fill_secret");
    let blocked = fill_secret(&host, id, epoch, Some("@e2")).await;
    refused(&blocked);
    assert!(phone.sent("type").is_empty());

    // The password field takes the focus after the caller looked: plain typing is refused.
    phone.script().screen["nodes"][1]["focused"] = json!(false);
    phone.script().screen["nodes"][2]["focused"] = json!(true);
    let text = LiveInputEvent::Text {
        text: "typed".to_owned(),
    };
    let blocked = host.engine.send_live_input(id, epoch, text).await;
    assert!(
        matches!(blocked, Err(PhoneError::PolicyDenied { .. })),
        "{blocked:?}"
    );
    // The caller's text field turns into a password field: same answer.
    phone.script().screen["nodes"][1]["passwordField"] = json!(true);
    refused(&host.act(id, epoch, fill("@e2", "typed")).await);
    assert!(phone.sent("type").is_empty());
    phone.script().screen["nodes"][1]["passwordField"] = json!(false);

    host.look(id).await;
    let filled = fill_secret(&host, id, epoch, Some("@e3")).await;
    assert_eq!(filled.effect, ActionEffect::Done, "{filled:?}");
    assert!(!format!("{filled:?}").contains("s3cret"));
    let typed = &phone.sent("type")[0];
    assert_eq!(
        (&typed["ref"], &typed["vaultSecret"]),
        (&json!("@e3"), &json!(true))
    );

    // Two password fields and no named one: refused instead of guessed.
    let mut second = node("@e4", "edit_text", "", 500.0);
    second["passwordField"] = json!(true);
    phone.script().screen["nodes"]
        .as_array_mut()
        .unwrap()
        .push(second);
    host.look(id).await;
    assert_eq!(
        refused(&fill_secret(&host, id, epoch, None).await),
        "ambiguous_selector"
    );
    assert_eq!(phone.sent("type").len(), 1);
}

#[tokio::test]
async fn a_secure_locked_or_protected_screen_fails_closed() {
    let host = host_with(Vec::new()).await;
    let (paired, epoch) = host.driven().await;
    let (id, phone) = (&paired.id, &paired.phone);

    phone.script().secure_picture = true;
    let frame = host.svc.relay_phone_frame(None, id).await.unwrap();
    assert!(frame.secure_screen && frame.frame.is_none());
    phone.script().secure_picture = false;

    phone.script().screen["secureScreen"] = json!(true);
    // The caller still holds the earlier, open screen.
    assert_eq!(
        refused(&host.act(id, epoch, tap("@e1")).await),
        "secure_screen_active"
    );
    let secure = host.look(id).await;
    assert_eq!(secure.detail["secureScreenDetected"], true);
    assert_eq!(secure.detail["elements"], json!([]));
    let frame = host.svc.relay_phone_frame(None, id).await.unwrap();
    assert!(frame.secure_screen && frame.frame.is_none());
    phone.script().screen["secureScreen"] = json!(false);
    host.look(id).await;

    for (locked, want) in [
        (json!(true), "device_locked"),
        (Value::Null, "device_lock_state_unknown"),
    ] {
        phone.script().screen["locked"] = locked;
        assert_eq!(refused(&host.act(id, epoch, tap("@e1")).await), want);
    }
    phone.script().screen["locked"] = json!(false);

    // An authenticator is protected whatever the person chose.
    let auth = "com.google.android.apps.authenticator2";
    let open = PhoneCommand::OpenApp {
        bundle_id: auth.to_owned(),
    };
    refused(&host.act(id, epoch, open).await);
    phone.script().screen["packageName"] = json!(auth);
    refused(&host.act(id, epoch, tap("@e1")).await);
    let pictures = phone.sent("screenshot").len();
    assert!(host.svc.relay_phone_frame(None, id).await.is_err());
    assert_eq!(phone.sent("screenshot").len(), pictures);
    let hidden = host.look(id).await;
    assert!(!hidden.detail.to_string().contains("Send"));
    // Another app than the one the caller saw.
    phone.script().screen["packageName"] = json!("com.example.chat");
    host.look(id).await;
    phone.script().screen["packageName"] = json!("com.example.other");
    assert_eq!(
        refused(&host.act(id, epoch, tap("@e1")).await),
        "foreground_changed"
    );
    assert!(phone.sent("tap").is_empty() && phone.sent("open_app").is_empty());
}

#[tokio::test]
async fn a_reply_without_its_safety_fields_is_not_read_as_safe() {
    let host = host_with(Vec::new()).await;
    let (paired, epoch) = host.driven().await;
    let nodes = paired.phone.script().screen["nodes"].clone();
    let mut unmarked = nodes.clone();
    unmarked[0].as_object_mut().unwrap().remove("passwordField");
    paired.phone.script().screen["nodes"] = unmarked;
    refused(&host.act(&paired.id, epoch, tap("@e1")).await);
    paired.phone.script().screen["nodes"] = nodes;
    paired
        .phone
        .script()
        .screen
        .as_object_mut()
        .unwrap()
        .remove("secureScreen");
    refused(&host.act(&paired.id, epoch, tap("@e1")).await);
    assert!(paired.phone.sent("tap").is_empty());
}

#[tokio::test]
async fn a_pause_here_stops_a_tap_that_already_waits_for_the_phone() {
    let host = host_with(Vec::new()).await;
    let (paired, epoch) = host.driven().await;
    let id = paired.id.clone();
    paired.phone.script().hold.insert("observe");
    let looks = paired.phone.sent("observe").len();
    let engine = host.engine.clone();
    let waiting = tokio::spawn(async move {
        engine
            .act(CommandTarget::with_epoch(id, epoch), tap("@e1"))
            .await
    });
    paired.phone.asked("observe", looks + 1).await;
    host.svc.pause_device(None, &paired.id).await.unwrap();
    paired.phone.release();
    refused(&waiting.await.unwrap());
    assert!(
        paired.phone.sent("tap").is_empty(),
        "a tap went out after the pause"
    );
    // The phone is told, and a resume needs its answer.
    paired.phone.asked("control_state", 1).await;
    host.svc.resume_device(None, &paired.id).await.unwrap();
    let epoch = host.claim(&paired.id).await;
    host.look(&paired.id).await;
    let done = host.act(&paired.id, epoch, tap("@e1")).await;
    assert_eq!(done.effect, ActionEffect::Done, "{done:?}");
}

#[tokio::test]
async fn control_turned_off_stops_a_waiting_tap_and_leaves_usb_phones_alone() {
    let usb = FakeHubDevice::android("R5CT1", "Pixel").booted().physical();
    let host = host_with(vec![usb]).await;
    host.svc.list(false, None).await.unwrap();
    let generation = host.svc.android_control_generation();
    host.svc
        .set_physical_android_control(None, "R5CT1", true, Some("HW-1".into()), generation)
        .await
        .unwrap();
    let (paired, epoch) = host.driven().await;
    let id = paired.id.clone();
    paired.phone.script().hold.insert("observe");
    let looks = paired.phone.sent("observe").len();
    let engine = host.engine.clone();
    let waiting = tokio::spawn(async move {
        engine
            .act(CommandTarget::with_epoch(id, epoch), tap("@e1"))
            .await
    });
    paired.phone.asked("observe", looks + 1).await;
    host.svc
        .set_physical_android_control(None, &paired.id, false, None, 0)
        .await
        .unwrap();
    paired.phone.release();
    refused(&waiting.await.unwrap());
    assert!(paired.phone.sent("tap").is_empty());
    assert_eq!(
        host.row(&paired.id).await.unwrap().allow_control,
        Some(false)
    );
    assert_eq!(host.row("R5CT1").await.unwrap().allow_control, Some(true));
    let saved = std::fs::read_to_string(host.tmp.path().join("device/config.json")).unwrap();
    assert!(
        !saved.contains("bridge-"),
        "an adb fence for a companion phone: {saved}"
    );

    // And the other way round.
    host.allow(&paired.id).await;
    host.svc
        .set_physical_android_control(None, "R5CT1", false, None, generation)
        .await
        .unwrap();
    assert_eq!(
        host.row(&paired.id).await.unwrap().allow_control,
        Some(true)
    );
}

#[tokio::test]
async fn a_pause_on_the_phone_blocks_at_once_and_is_lifted_only_there() {
    let host = host_with(Vec::new()).await;
    let (paired, epoch) = host.driven().await;
    let id = &paired.id;
    {
        let mut phone = paired.phone.script();
        phone.paused = true;
        phone.paused_on_phone = true;
    }
    paired.phone.event("paused", json!({}));
    host.until("the pause is shown", |s| {
        s.devices
            .iter()
            .any(|d| d.id == *id && d.paused == Some(true))
    })
    .await;
    refused(&host.act(id, epoch, tap("@e1")).await);
    assert!(paired.phone.sent("tap").is_empty());

    let refused_resume = host.svc.resume_device(None, id).await.unwrap_err();
    assert_eq!(refused_resume.reason, "paused_on_phone");
    assert_eq!(host.row(id).await.unwrap().paused, Some(true));
    {
        let mut phone = paired.phone.script();
        phone.paused = false;
        phone.paused_on_phone = false;
    }
    paired.phone.event(
        "service_state",
        json!({ "paused": false, "revoked": false }),
    );
    // The phone runs again, but this host waits for the person here.
    refused(&host.act(id, epoch, tap("@e1")).await);
    host.svc.resume_device(None, id).await.unwrap();
    let epoch = host.claim(id).await;
    host.look(id).await;
    assert_eq!(
        host.act(id, epoch, tap("@e1")).await.effect,
        ActionEffect::Done
    );
}

#[tokio::test]
async fn a_revoke_ends_everything_until_the_phone_is_paired_again() {
    let host = host_with(Vec::new()).await;
    let (mut paired, epoch) = host.driven().await;
    paired.phone.event("revoked", json!({}));
    paired.phone.ended().await;
    host.offline(&paired.id).await;
    refused(&host.act(&paired.id, epoch, tap("@e1")).await);
    assert!(paired.phone.sent("tap").is_empty());
    let again = FakeBridgePhone::connect(&paired.uri, "install-a").await;
    assert_eq!(again.err(), Some(401));
    let fresh = host.pair().await;
    assert_ne!(fresh.id, paired.id);
    assert_eq!(
        host.row(&fresh.id).await.unwrap().allow_control,
        Some(false)
    );

    // The same from this side, through the person's route.
    let http = reqwest::Client::new();
    let url = format!("{}/api/device/android/bridge/unpair", host.base);
    let body = json!({ "deviceId": fresh.id }).to_string();
    let send = |token: &str| http.post(&url).bearer_auth(token).body(body.clone()).send();
    assert_eq!(send("wrong").await.unwrap().status(), 401);
    assert_eq!(send(UI).await.unwrap().status(), 200);
    assert_eq!(fresh.phone.sent("control_state")[0]["action"], "revoke_all");
    let again = FakeBridgePhone::connect(&fresh.uri, "install-a").await;
    assert_eq!(again.err(), Some(401));
}

#[tokio::test]
async fn notification_replies_need_what_a_tap_needs() {
    let host = host_with(Vec::new()).await;
    let paired = host.pair().await;
    let id = &paired.id;
    let list = |thread: &'static str| host.svc.android_bridge_notifications(thread, None, id);
    assert_eq!(list(THREAD).await.unwrap_err().reason, "device_not_open");
    host.open(id).await;
    paired
        .phone
        .script()
        .notifications
        .as_array_mut()
        .unwrap()
        .push(json!({
            "key": "n2", "identityHash": "h9", "title": "Code 123456",
            "packageName": "com.google.android.apps.authenticator2", "canReply": true,
        }));
    let listed = list(THREAD).await.unwrap();
    assert_eq!(listed.len(), 1, "a protected app's notification was listed");
    assert!(!format!("{listed:?}").contains("Where are you"));

    assert_eq!(
        host.reply(id, "h1", "hi", "op-1").await,
        Err("control_disabled".into())
    );
    host.allow(id).await;
    assert_eq!(
        host.reply(id, "h1", "hi", "op-1").await,
        Err("control_locked".into())
    );
    host.claim(id).await;
    assert_eq!(
        host.reply(id, "h1", "hi", "op-1").await,
        Ok(ReplyStatus::Sent)
    );
    let sent = &paired.phone.sent("notification_reply")[0];
    assert_eq!(
        (&sent["identityHash"], &sent["operationId"]),
        (&json!("h1"), &json!("op-1"))
    );
    let again = host.reply(id, "h1", "hi", "op-1").await;
    assert_eq!(again, Ok(ReplyStatus::DuplicateSuppressed));
    let other = host.reply(id, "h1", "something else", "op-1").await;
    assert_eq!(other, Err("operation_id_conflict".into()));
    let sent = paired.phone.sent("notification_reply").len();
    assert_eq!(sent, 1, "a posted reply is not even sent again");

    // Refused here: another conversation than the listed one.
    assert_eq!(
        host.reply(id, "h0", "hi", "op-2").await,
        Err("conversation_changed".into())
    );
    assert_eq!(paired.phone.sent("notification_reply").len(), sent);
    // Refused by the phone: it changed and no event said so.
    paired.phone.script().notifications[0]["identityHash"] = json!("h2");
    assert_eq!(
        host.reply(id, "h1", "hi", "op-3").await,
        Err("conversation_changed".into())
    );
    assert_eq!(
        host.reply(id, "h1", "hi", "op-4").await,
        Err("notification_not_found".into())
    );

    host.svc.pause_device(None, id).await.unwrap();
    assert_eq!(
        host.reply(id, "h1", "hi", "op-5").await,
        Err("device_paused".into())
    );
    assert_eq!(list(THREAD).await.unwrap_err().reason, "device_paused");
    host.svc.resume_device(None, id).await.unwrap();
    host.claim(id).await;
    host.engine.emergency_stop_all().await;
    assert_eq!(
        host.reply(id, "h1", "hi", "op-6").await,
        Err("device_paused".into())
    );
}

#[tokio::test]
async fn a_reply_is_not_posted_twice_across_a_lost_connection() {
    let host = host_with(Vec::new()).await;
    let paired = host.pair().await;
    let id = &paired.id;
    host.open(id).await;
    host.allow(id).await;
    host.claim(id).await;
    let list = || host.svc.android_bridge_notifications(THREAD, None, id);
    list().await.unwrap();
    // The answer to a retry inside the phone's own window comes from the phone.
    paired
        .phone
        .script()
        .refuse
        .insert("notification_reply", "reply_failed");
    let failed = host.reply(id, "h1", "hi", "op-1").await;
    assert_eq!(failed, Err("reply_failed".into()));
    paired.phone.script().refuse.clear();
    let retried = host.reply(id, "h1", "hi", "op-1").await;
    assert_eq!(retried, Ok(ReplyStatus::Sent));

    paired.phone.cut();
    host.offline(id).await;
    let phone = FakeBridgePhone::connect(&paired.uri, "install-a")
        .await
        .unwrap();
    host.online(id).await;
    host.open(id).await;
    host.claim(id).await;
    list().await.unwrap();
    let again = host.reply(id, "h1", "hi", "op-1").await;
    assert_eq!(again, Ok(ReplyStatus::DuplicateSuppressed));
    assert!(phone.sent("notification_reply").is_empty());
}

#[tokio::test]
async fn taking_a_phone_back_waits_for_one_that_is_connecting() {
    let host = host_with(Vec::new()).await;
    let paired = host.pair().await;
    host.allow(&paired.id).await;
    let bridges = &host.svc.android_bridges;
    // A connection holds this lock from reading the pairing until the phone is published.
    let connecting = bridges.change.lock().await;
    let mut off = Box::pin(host.svc.set_android_bridge_control(&paired.id, false));
    let mut unpair = Box::pin(host.svc.unpair_android_bridge(&paired.id));
    assert!(futures_util::poll!(&mut off).is_pending());
    assert!(futures_util::poll!(&mut unpair).is_pending());
    assert_eq!(bridges.pairings.control(&paired.id), Some(true));
    drop(connecting);
    off.await.unwrap();
    assert_eq!(bridges.pairings.control(&paired.id), Some(false));
    unpair.await.unwrap();
    assert_eq!(bridges.pairings.control(&paired.id), None);
}

#[tokio::test]
async fn dialing_again_clears_no_safety_state() {
    let host = host_with(Vec::new()).await;
    let (paired, epoch) = host.driven().await;
    let id = &paired.id;
    // The tap goes out and the link breaks before the answer: nobody knows what happened.
    paired.phone.script().hold.insert("tap");
    let engine = host.engine.clone();
    let target = CommandTarget::with_epoch(id.as_str(), epoch);
    let waiting = tokio::spawn(async move { engine.act(target, tap("@e1")).await });
    paired.phone.asked("tap", 1).await;
    paired.phone.cut();
    let lost = waiting.await.unwrap();
    assert_eq!(lost.effect, ActionEffect::Unknown, "{lost:?}");
    host.offline(id).await;
    host.engine
        .begin_wait_auth(id, "sign in", 60_000)
        .await
        .unwrap();

    let phone = FakeBridgePhone::connect(&paired.uri, "install-a")
        .await
        .unwrap();
    host.online(id).await;
    // The control a person turned on is still on, but the lease is not.
    assert_eq!(host.row(id).await.unwrap().allow_control, Some(true));
    refused(&host.act(id, epoch, tap("@e1")).await);
    let epoch = host.claim(id).await;
    assert!(host.engine.is_tainted(id).await.unwrap());
    assert!(host.engine.pending_wait_auth(id).await.unwrap().is_some());
    let open = PhoneCommand::OpenApp {
        bundle_id: "com.example.chat".to_owned(),
    };
    assert_eq!(refused(&host.act(id, epoch, open).await), "tainted_session");
    assert!(phone.sent("open_app").is_empty());
}

#[tokio::test]
async fn an_emergency_stop_holds_for_a_phone_that_was_away() {
    let host = host_with(Vec::new()).await;
    let first = host.pair().await;
    host.allow(&first.id).await;
    let invite = host.svc.pair_android_bridge(None).unwrap();
    host.engine.emergency_stop_all().await;
    let _late = FakeBridgePhone::connect(&invite.uri, "install-b")
        .await
        .unwrap();
    host.online(&invite.device_id).await;
    host.svc.resume_device(None, &first.id).await.unwrap();
    host.claim(&first.id).await;
    let claim = host.engine.claim_control(&invite.device_id, OWNER).await;
    assert!(claim.is_err(), "resuming one phone released another");

    // Resume all reaches a phone that is away.
    host.engine.emergency_stop_all().await;
    first.phone.cut();
    host.offline(&first.id).await;
    host.svc.resume_all_devices().await;
    let _back = FakeBridgePhone::connect(&first.uri, "install-a")
        .await
        .unwrap();
    host.online(&first.id).await;
    host.claim(&first.id).await;
}

#[tokio::test]
async fn a_newer_connection_replaces_the_old_one_and_support_off_ends_both() {
    let host = host_with(Vec::new()).await;
    let (mut paired, epoch) = host.driven().await;
    let mut newer = FakeBridgePhone::connect(&paired.uri, "install-a")
        .await
        .unwrap();
    paired.phone.ended().await;
    host.online(&paired.id).await;
    let looked = host.look(&paired.id).await;
    assert_eq!(looked.verdict, CommandVerdict::Confirmed);
    assert_eq!(newer.sent("observe").len(), 1);
    // The lease of the old connection does not reach the new one.
    refused(&host.act(&paired.id, epoch, tap("@e1")).await);
    assert!(newer.sent("tap").is_empty());

    enable(&host, false).await;
    newer.ended().await;
    assert!(host.row(&paired.id).await.is_none());
    let off = FakeBridgePhone::connect(&paired.uri, "install-a").await;
    assert_eq!(off.err(), Some(401));
}

async fn enable(host: &Host, on: bool) {
    let input = DeviceConfigureInput {
        enabled: Some(on),
        ..DeviceConfigureInput::default()
    };
    host.svc.configure(input).await.unwrap();
}

#[tokio::test]
async fn a_point_tap_is_one_whole_tap_and_a_cancelled_touch_is_none() {
    let host = host_with(Vec::new()).await;
    let (paired, epoch) = host.driven().await;
    let id = paired.id.as_str();
    let (contact_id, x, y) = (1, 150.0, 220.0);
    let begin = |y: f64| LiveInputEvent::TouchBegin {
        contact_id,
        x,
        y,
        edge: Default::default(),
    };
    let end = || LiveInputEvent::TouchEnd { contact_id, x, y };
    let send = |event| host.engine.send_live_input(id, epoch, event);
    assert_eq!(send(begin(y)).await, Ok(ActionEffect::Done));
    assert!(paired.phone.sent("tap").is_empty());
    assert_eq!(send(end()).await, Ok(ActionEffect::Done));
    assert_eq!(paired.phone.sent("tap").len(), 1);

    host.look(id).await;
    assert_eq!(send(begin(y)).await, Ok(ActionEffect::Done));
    let cancel = LiveInputEvent::TouchCancel { contact_id };
    assert_eq!(send(cancel).await, Ok(ActionEffect::Done));
    assert_eq!(send(end()).await, Ok(ActionEffect::NotSent));
    // A point on the password field.
    assert!(send(begin(420.0)).await.is_err());
    assert_eq!(paired.phone.sent("tap").len(), 1);
}

#[tokio::test]
async fn a_finger_that_went_down_before_a_pause_does_nothing_after_the_resume() {
    let host = host_with(Vec::new()).await;
    let (paired, epoch) = host.driven().await;
    let (x, y) = (150.0, 220.0);
    let id = paired.id.as_str();
    let begin = LiveInputEvent::TouchBegin {
        contact_id: 1,
        x,
        y,
        edge: Default::default(),
    };
    let down = host.engine.send_live_input(id, epoch, begin).await;
    assert_eq!(down, Ok(ActionEffect::Done));
    // The phone paused and was resumed before the rest of this host heard of it, so the lease is still the same.
    let session = host.svc.android_bridges.session(id).unwrap();
    session.raise_pause();
    assert!(session.finish_resume(session.pauses()));
    session.set_live_epoch(Some(epoch));
    let end = LiveInputEvent::TouchEnd {
        contact_id: 1,
        x,
        y,
    };
    let up = host.engine.send_live_input(id, epoch, end).await;
    assert_ne!(up, Ok(ActionEffect::Done));
    assert!(paired.phone.sent("tap").is_empty());
}

fn diagnosed(receipt: &CommandReceipt, code: &str, subcode: &str) {
    refused(receipt);
    assert_eq!(receipt.error_code.as_deref(), Some(code), "{receipt:?}");
    let diagnostics = &receipt.detail["disconnectDiagnostics"];
    assert_eq!(diagnostics["subcode"], subcode, "{receipt:?}");
    assert!(
        diagnostics["nextStep"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );
}

#[tokio::test]
async fn a_phone_that_left_says_why_and_what_to_do() {
    let host = host_with(Vec::new()).await;
    let (paired, epoch) = host.driven().await;
    let id = &paired.id;
    paired.phone.cut();
    host.offline(id).await;
    diagnosed(
        &host.act(id, epoch, tap("@e1")).await,
        "device_not_found",
        "link_dropped",
    );
    diagnosed(&host.look(id).await, "device_not_found", "link_dropped");
    let away = host
        .svc
        .android_bridge_notifications(THREAD, None, id)
        .await;
    let away = away.unwrap_err();
    assert_eq!(
        (away.reason.as_str(), away.retryable),
        ("link_dropped", true)
    );

    // Back again, and then taken away by the person.
    let mut phone = FakeBridgePhone::connect(&paired.uri, "install-a")
        .await
        .unwrap();
    host.online(id).await;
    assert_eq!(host.look(id).await.verdict, CommandVerdict::Confirmed);
    phone.event("revoked", json!({}));
    phone.ended().await;
    host.offline(id).await;
    diagnosed(
        &host.act(id, epoch, tap("@e1")).await,
        "device_not_found",
        "revoked_on_phone",
    );

    let host = host_with(Vec::new()).await;
    let (paired, epoch) = host.driven().await;
    host.svc.unpair_android_bridge(&paired.id).await.unwrap();
    diagnosed(
        &host.act(&paired.id, epoch, tap("@e1")).await,
        "device_not_found",
        "unpaired",
    );
}

#[tokio::test]
async fn a_service_the_person_switched_off_is_named_before_an_input_and_a_look() {
    let host = host_with(Vec::new()).await;
    let (paired, epoch) = host.driven().await;
    let id = &paired.id;
    {
        let mut script = paired.phone.script();
        script.refuse.insert("observe", "accessibility_unavailable");
        script.disconnect_reason = Some("turned_off");
    }
    for receipt in [host.act(id, epoch, tap("@e1")).await, host.look(id).await] {
        diagnosed(
            &receipt,
            "accessibility_unavailable",
            "accessibility_turned_off",
        );
    }
    assert!(paired.phone.sent("tap").is_empty());
}

#[tokio::test]
async fn a_screen_that_took_too_long_is_a_refusal_and_not_an_unknown_effect() {
    let host = host_with(Vec::new()).await;
    let (paired, epoch) = host.driven().await;
    paired
        .phone
        .script()
        .refuse
        .insert("tap", "deadline_exceeded");
    let receipt = host.act(&paired.id, epoch, tap("@e1")).await;
    refused(&receipt);
    assert_eq!(receipt.error_code.as_deref(), Some("ax_timeout"));
    assert!(!host.engine.is_tainted(&paired.id).await.unwrap());
}

#[tokio::test]
async fn a_replayed_or_foreign_dial_gets_a_plain_401() {
    let host = host_with(Vec::new()).await;
    let invite = host.svc.pair_android_bridge(None).unwrap();
    let nonce = fresh_nonce();
    let dial = |device: &'static str, nonce: String| {
        let uri = invite.uri.clone();
        async move { FakeBridgePhone::connect_with(&uri, device, &nonce, |_| {}).await }
    };
    let _phone = dial("install-a", nonce.clone()).await.unwrap();
    assert_eq!(dial("install-a", nonce).await.err(), Some(401));
    assert_eq!(dial("install-b", fresh_nonce()).await.err(), Some(401));
    let url = format!("{}{}", host.base, super::super::ANDROID_BRIDGE_PATH);
    assert_eq!(reqwest::get(url).await.unwrap().status(), 401);
    let http = reqwest::Client::new();
    let pair = format!("{}/api/device/android/bridge/pair", host.base);
    let send = |token: &str| http.post(&pair).bearer_auth(token).body("{}").send();
    assert_eq!(send("wrong").await.unwrap().status(), 401);
    let answer = send(UI).await.unwrap();
    assert_eq!(answer.headers()["cache-control"], "no-store");
    let code: Value = answer.json().await.unwrap();
    let uri = code["uri"].as_str().unwrap();
    assert!(uri.starts_with("goat2-bridge://pair?v=1&endpoint=ws%3A%2F%2F127.0.0.1"));
    assert!(uri.contains("%2Fandroid-bridge%2Fv1&token="));
}

#[tokio::test]
async fn a_revoke_or_pause_right_before_hanging_up_is_kept() {
    for _ in 0..12 {
        let host = host_with(Vec::new()).await;
        let (paired, _) = host.driven().await;
        paired.phone.event("paused", json!({}));
        paired.phone.close();
        host.offline(&paired.id).await;
        // This phone forgot its own pause.
        let phone = FakeBridgePhone::connect(&paired.uri, "install-a")
            .await
            .unwrap();
        host.online(&paired.id).await;
        assert_eq!(host.row(&paired.id).await.unwrap().paused, Some(true));
        assert!(host.engine.claim_control(&paired.id, OWNER).await.is_err());

        phone.event("revoked", json!({}));
        phone.close();
        host.offline(&paired.id).await;
        assert_eq!(host.svc.android_bridges.pairings.control(&paired.id), None);
        let again = FakeBridgePhone::connect(&paired.uri, "install-a").await;
        assert_eq!(again.err(), Some(401));
    }
}

#[tokio::test]
async fn a_revoke_before_the_first_answer_ends_the_pairing() {
    let host = host_with(Vec::new()).await;
    let invite = host.svc.pair_android_bridge(None).unwrap();
    let mut phone =
        FakeBridgePhone::connect_with(&invite.uri, "install-a", &fresh_nonce(), |script| {
            script.hold.insert("health");
        })
        .await
        .unwrap();
    phone.asked("health", 1).await;
    phone.event("revoked", json!({}));
    phone.ended().await;
    let pairings = &host.svc.android_bridges.pairings;
    let forgotten = async {
        while pairings.control(&invite.device_id).is_some() {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), forgotten)
        .await
        .expect("the pairing outlived the revoke");
}

/// Such a phone could not refuse an input that was on its way while the person paused and resumed.
#[tokio::test]
async fn a_phone_that_tells_no_pause_epoch_is_not_connected() {
    let host = host_with(Vec::new()).await;
    let invite = host.svc.pair_android_bridge(None).unwrap();
    let mut phone =
        FakeBridgePhone::connect_with(&invite.uri, "install-a", &fresh_nonce(), |script| {
            script.pause_epoch = None;
        })
        .await
        .unwrap();
    phone.asked("health", 1).await;
    tokio::time::timeout(Duration::from_secs(5), phone.ended())
        .await
        .expect("the host kept a phone it cannot fence");
    assert!(
        host.engine
            .claim_control(&invite.device_id, OWNER)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_code_the_host_does_not_know_is_an_unknown_outcome_and_never_shown() {
    let host = host_with(Vec::new()).await;
    let (paired, epoch) = host.driven().await;
    let id = &paired.id;
    paired
        .phone
        .script()
        .refuse
        .extend([("tap", "gesture_timeout"), ("type", "swordfish")]);
    let tapped = host.act(id, epoch, tap("@e1")).await;
    assert_eq!(tapped.effect, ActionEffect::Unknown, "{tapped:?}");
    assert!(!format!("{tapped:?}").contains("gesture_timeout"));

    let host = host_with(Vec::new()).await;
    let (paired, epoch) = host.driven().await;
    let id = &paired.id;
    paired
        .phone
        .script()
        .refuse
        .extend([("type", "swordfish"), ("notification_reply", "swordfish")]);
    let typed = host.act(id, epoch, fill("@e2", "swordfish")).await;
    assert_eq!(typed.effect, ActionEffect::Unknown);
    assert!(!format!("{typed:?}").contains("swordfish"), "{typed:?}");

    let host = host_with(Vec::new()).await;
    let (paired, _) = host.driven().await;
    let id = &paired.id;
    paired
        .phone
        .script()
        .refuse
        .insert("notification_reply", "swordfish");
    host.svc
        .android_bridge_notifications(THREAD, None, id)
        .await
        .unwrap();
    let replied = host.reply(id, "h1", "swordfish", "op-1").await;
    assert_eq!(replied, Err("phone_refused".into()));
}

#[tokio::test]
async fn resume_all_reaches_the_phone_and_leaves_its_own_pause() {
    let host = host_with(Vec::new()).await;
    let (paired, _) = host.driven().await;
    let id = &paired.id;
    host.svc.emergency_stop_physical_sessions().await;
    host.engine.emergency_stop_all().await;
    paired.phone.cut();
    host.offline(id).await;
    let phone = FakeBridgePhone::connect(&paired.uri, "install-a")
        .await
        .unwrap();
    host.online(id).await;
    host.svc.resume_all_devices().await;
    host.until("the phone runs again", |s| {
        s.devices
            .iter()
            .any(|d| d.id == *id && d.paused != Some(true))
    })
    .await;
    let epoch = host.claim(id).await;
    host.look(id).await;
    let tapped = host.act(id, epoch, tap("@e1")).await;
    assert_eq!(tapped.effect, ActionEffect::Done, "{tapped:?}");

    phone.script().paused_on_phone = true;
    phone.event("paused", json!({}));
    host.until("the pause is shown", |s| {
        s.devices.iter().any(|d| d.paused == Some(true))
    })
    .await;
    let asked = phone.sent("control_state").len();
    host.svc.resume_all_devices().await;
    phone.asked("control_state", asked + 1).await;
    // One more answer from the phone: its refusal was handled before it.
    let session = host.svc.android_bridges.session(id).unwrap();
    session.health().await.unwrap();
    assert_eq!(host.row(id).await.unwrap().paused, Some(true));
    assert!(host.engine.claim_control(id, OWNER).await.is_err());
}

#[tokio::test]
async fn an_unknown_app_or_an_impossible_screen_shows_nothing() {
    let host = host_with(Vec::new()).await;
    let (paired, epoch) = host.driven().await;
    let id = &paired.id;
    paired.phone.script().screen["packageName"] = Value::Null;
    let looked = host.look(id).await;
    assert!(!format!("{looked:?}").contains("Send"), "{looked:?}");
    paired.phone.script().screen["packageName"] = json!("com.example.chat");
    host.look(id).await;
    paired.phone.script().screen["width"] = json!(4_000_000_000_u32);
    refused(&host.act(id, epoch, tap("@e1")).await);
    assert!(paired.phone.sent("tap").is_empty());
}

/// A phone whose own pause is over, and whose answer to a resume the test holds back.
async fn slow_to_resume(host: &Host) -> Paired {
    let (paired, _) = host.driven().await;
    paired.phone.event("paused", json!({}));
    host.until("the pause is shown", |s| {
        s.devices
            .iter()
            .any(|d| d.id == paired.id && d.paused == Some(true))
    })
    .await;
    paired.phone.script().hold.insert("control_state");
    paired
}

#[tokio::test]
async fn a_pause_made_while_resume_all_waits_for_a_phone_stays() {
    const USB: &str = "R5CT12345AB";
    let host = host_with(vec![FakeHubDevice::android(USB, "usb").booted().physical()]).await;
    let paired = slow_to_resume(&host).await;
    let svc = host.svc.clone();
    let resuming = tokio::spawn(async move { svc.resume_all_devices().await });
    paired.phone.asked("control_state", 1).await;
    host.svc.pause_device(None, USB).await.unwrap();
    // The phone that did not answer yet is not resumed either.
    assert_eq!(host.row(&paired.id).await.unwrap().paused, Some(true));
    paired.phone.release();
    resuming.await.unwrap();
    host.until("the phone runs again", |s| {
        s.devices
            .iter()
            .any(|d| d.id == paired.id && d.paused != Some(true))
    })
    .await;
    assert_eq!(host.row(USB).await.unwrap().paused, Some(true));
    let epoch = host.claim(&paired.id).await;
    host.look(&paired.id).await;
    let tapped = host.act(&paired.id, epoch, tap("@e1")).await;
    assert_eq!(tapped.effect, ActionEffect::Done, "{tapped:?}");
}

#[tokio::test]
async fn an_emergency_stop_beats_a_resume_that_waits_for_the_phone() {
    for all in [true, false] {
        let host = host_with(Vec::new()).await;
        let paired = slow_to_resume(&host).await;
        let (svc, id) = (host.svc.clone(), paired.id.clone());
        let resuming = tokio::spawn(async move {
            if all {
                svc.resume_all_devices().await;
            } else {
                let _ = svc.resume_device(None, &id).await;
            }
        });
        paired.phone.asked("control_state", 1).await;
        host.svc.emergency_stop_physical_sessions().await;
        host.engine.emergency_stop_all().await;
        paired.phone.release();
        resuming.await.unwrap();
        // One more answer from the phone: the late resume answer was handled before it.
        let session = host.svc.android_bridges.session(&paired.id).unwrap();
        session.health().await.unwrap();
        tokio::task::yield_now().await;
        assert_eq!(host.row(&paired.id).await.unwrap().paused, Some(true));
        assert_eq!(session.level(), FenceLevel::Paused);
        assert!(host.engine.claim_control(&paired.id, OWNER).await.is_err());
    }
}

#[tokio::test]
async fn a_pause_before_the_first_answer_is_kept() {
    let host = host_with(Vec::new()).await;
    let invite = host.svc.pair_android_bridge(None).unwrap();
    let mut phone =
        FakeBridgePhone::connect_with(&invite.uri, "install-a", &fresh_nonce(), |script| {
            script.hold.insert("health");
        })
        .await
        .unwrap();
    phone.asked("health", 1).await;
    phone.event("paused", json!({}));
    phone.close();
    phone.ended().await;
    let key = (LOCAL_DEVICE_HOST_ID.to_owned(), invite.device_id.clone());
    let recorded = async {
        while !host.svc.inner.lock().unwrap().paused_devices.contains(&key) {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), recorded)
        .await
        .expect("the pause was lost");
    let _phone = FakeBridgePhone::connect(&invite.uri, "install-a")
        .await
        .unwrap();
    host.online(&invite.device_id).await;
    host.allow(&invite.device_id).await;
    let row = host.row(&invite.device_id).await.unwrap();
    assert_eq!(row.paused, Some(true));
    let claim = host.engine.claim_control(&invite.device_id, OWNER).await;
    assert!(claim.is_err());
    host.svc.resume_device(None, &row.id).await.unwrap();
    host.claim(&row.id).await;
}

#[tokio::test]
async fn an_app_opened_right_before_a_pause_is_not_reported_as_not_opened() {
    let host = host_with(Vec::new()).await;
    let (paired, epoch) = host.driven().await;
    paired.phone.script().refuse.insert("open_app", "paused");
    let open = PhoneCommand::OpenApp {
        bundle_id: "com.example.notes".to_owned(),
    };
    let opened = host.act(&paired.id, epoch, open).await;
    assert_eq!(opened.effect, ActionEffect::Unknown, "{opened:?}");
}

#[tokio::test]
async fn only_what_the_app_accepts_is_sent() {
    let host = host_with(Vec::new()).await;
    let (paired, epoch) = host.driven().await;
    let session = host.svc.android_bridges.session(&paired.id).unwrap();
    session
        .swipe(
            (500.0, 1_200.0),
            (500.0, 900.0),
            Duration::ZERO,
            Duration::from_secs(9),
            epoch,
        )
        .await
        .unwrap();
    assert_eq!(paired.phone.sent("swipe")[0]["durationMs"], 3_000);
    for key in ["backspace", "delete", "tab"] {
        let refused = session.press(key, epoch).await.unwrap_err();
        assert_eq!(refused.code, "unsupported_key");
    }
    session.press("back", epoch).await.unwrap();
    assert_eq!(paired.phone.sent("press").len(), 1);
}

impl Host {
    /// Still stopped everywhere: the row, the fence and the engine.
    async fn stays_paused(&self, id: &str) {
        let session = self.svc.android_bridges.session(id).unwrap();
        // One more answer from the phone: everything it said before was handled.
        session.health().await.unwrap();
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        assert_eq!(self.row(id).await.unwrap().paused, Some(true));
        assert_eq!(session.level(), FenceLevel::Paused);
        assert!(self.engine.claim_control(id, OWNER).await.is_err());
    }
}

#[tokio::test]
async fn a_newer_pause_of_the_same_phone_beats_a_resume_that_waits() {
    for all in [true, false] {
        let host = host_with(Vec::new()).await;
        let paired = slow_to_resume(&host).await;
        let (svc, id) = (host.svc.clone(), paired.id.clone());
        let resuming = tokio::spawn(async move {
            if all {
                svc.resume_all_devices().await;
            } else {
                let _ = svc.resume_device(None, &id).await;
            }
        });
        paired.phone.asked("control_state", 1).await;
        host.svc.pause_device(None, &paired.id).await.unwrap();
        paired.phone.release();
        resuming.await.unwrap();
        host.stays_paused(&paired.id).await;
        // The next resume is the person's own again.
        host.svc.resume_device(None, &paired.id).await.unwrap();
        host.claim(&paired.id).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_emergency_stop_right_after_resume_all_holds() {
    for _ in 0..20 {
        let host = host_with(Vec::new()).await;
        let paired = slow_to_resume(&host).await;
        host.svc.resume_all_devices().await;
        host.svc.emergency_stop_physical_sessions().await;
        host.engine.emergency_stop_all().await;
        paired.phone.release();
        host.stays_paused(&paired.id).await;
    }
}

#[tokio::test]
async fn a_pause_on_the_phone_during_a_resume_that_was_not_needed_is_kept() {
    let host = host_with(Vec::new()).await;
    let (paired, _) = host.driven().await;
    paired.phone.script().hold.insert("control_state");
    let (svc, id) = (host.svc.clone(), paired.id.clone());
    let resuming = tokio::spawn(async move { svc.resume_device(None, &id).await });
    paired.phone.asked("control_state", 1).await;
    paired.phone.event("paused", json!({}));
    paired.phone.release();
    assert!(resuming.await.unwrap().is_err());
    host.stays_paused(&paired.id).await;
}

#[tokio::test]
async fn a_stop_made_by_an_agent_beats_a_resume_that_waits() {
    for (all_resumed, all_stopped) in [(true, true), (true, false), (false, true), (false, false)] {
        let host = host_with(Vec::new()).await;
        let paired = slow_to_resume(&host).await;
        let (svc, id) = (host.svc.clone(), paired.id.clone());
        let resuming = tokio::spawn(async move {
            if all_resumed {
                svc.resume_all_devices().await;
            } else {
                let _ = svc.resume_device(None, &id).await;
            }
        });
        paired.phone.asked("control_state", 1).await;
        // `phone.emergencyStop()` reaches the engine only.
        if all_stopped {
            host.engine.emergency_stop_all().await;
        } else {
            host.engine.emergency_stop_device(&paired.id).await;
        }
        paired.phone.release();
        resuming.await.unwrap();
        host.stays_paused(&paired.id).await;
        // A person's next resume works.
        host.svc.resume_device(None, &paired.id).await.unwrap();
        host.claim(&paired.id).await;
    }
}

#[tokio::test]
async fn turning_device_support_off_and_on_leaves_no_pause_behind() {
    let host = host_with(Vec::new()).await;
    let (mut paired, _) = host.driven().await;
    let session = host.svc.android_bridges.session(&paired.id).unwrap();
    // Support is off, and the engine is stopped for it before the connection ends.
    host.svc.inner.lock().unwrap().config.enable_device_support = false;
    host.engine.emergency_stop_all().await;
    assert!(session.is_paused());
    // One answer from the phone and some turns: the pause was seen by whoever records pauses.
    session.health().await.unwrap();
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    let recorded = || host.svc.inner.lock().unwrap().paused_devices.len();
    assert_eq!(recorded(), 0);
    enable(&host, false).await;
    paired.phone.ended().await;
    host.engine.resume_all().await.unwrap();
    enable(&host, true).await;
    let _phone = FakeBridgePhone::connect(&paired.uri, "install-a")
        .await
        .unwrap();
    host.online(&paired.id).await;
    assert_eq!(recorded(), 0);
    host.claim(&paired.id).await;
}

#[tokio::test]
async fn a_resume_from_before_the_engine_has_the_phone_does_not_finish() {
    let host = host_with(Vec::new()).await;
    let paired = slow_to_resume(&host).await;
    paired.phone.release();
    let session = host.svc.android_bridges.session(&paired.id).unwrap();
    let mut early = BridgeResume::begin(&paired.id, session.clone());
    assert!(early.registered, "a connected phone is registered");
    early.registered = false;
    let late = host.svc.resume_device_from(None, &paired.id, Some(early));
    assert_eq!(late.await.unwrap_err().reason, "paused_again");
    host.stays_paused(&paired.id).await;
    host.svc.resume_device(None, &paired.id).await.unwrap();
}

#[tokio::test]
async fn an_absent_companion_phone_is_not_waited_for() {
    let host = host_with(Vec::new()).await;
    let paired = host.pair().await;
    host.open(&paired.id).await;
    paired.phone.cut();
    host.offline(&paired.id).await;
    // The thread's session is still there, which makes the host wait for a USB phone.
    assert!(host.svc.expects_android_phone(&paired.id));
    let waited = host
        .svc
        .await_android_phone(LOCAL_DEVICE_HOST_ID, &paired.id);
    let mut waited = Box::pin(waited);
    match futures_util::poll!(&mut waited) {
        std::task::Poll::Ready(back) => assert!(!back.unwrap()),
        std::task::Poll::Pending => panic!("waited for a phone that is on no cable"),
    }
}

#[tokio::test]
async fn a_web_address_opens_only_in_the_app_the_phone_named_and_the_host_allows() {
    let host = host_with(Vec::new()).await;
    let (paired, epoch) = host.driven().await;
    let id = paired.id.as_str();
    let open = || PhoneCommand::OpenUrl {
        url: "https://example.com/page".to_owned(),
        target_bundle_id: None,
    };
    let done = host.act(id, epoch, open()).await;
    assert_eq!(done.effect, ActionEffect::Done, "{done:?}");
    assert_eq!(done.detail["handlerBundleId"], "com.example.browser");
    let sent = paired.phone.sent("open_app");
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0],
        json!({ "packageName": "com.example.browser", "url": "https://example.com/page" })
    );

    // A protected handler, a phone that would ask the person, and an older app all open nothing.
    host.look(id).await;
    paired.phone.script().url_handler = "com.1password.1password";
    refused(&host.act(id, epoch, open()).await);
    for code in ["app_not_found", "unknown_op"] {
        paired.phone.script().refuse.insert("resolve_url", code);
        assert_eq!(
            refused(&host.act(id, epoch, open()).await),
            "url_handler_blocked",
            "{code}"
        );
    }
    let script = PhoneCommand::OpenUrl {
        url: "intent://scan/#Intent;end".to_owned(),
        target_bundle_id: None,
    };
    refused(&host.act(id, epoch, script).await);
    assert_eq!(paired.phone.sent("open_app").len(), 1);
}

#[tokio::test]
async fn a_protected_app_added_in_settings_closes_a_companion_phone_at_once() {
    let host = host_with(Vec::new()).await;
    let (paired, epoch) = host.driven().await;
    let id = paired.id.as_str();
    let input = DeviceConfigureInput {
        protected_apps: Some(goat2_contracts::PhoneProtectedApps {
            added: ["com.example.chat".to_owned()].into(),
            excluded: Default::default(),
        }),
        ..Default::default()
    };
    host.svc.configure(input).await.unwrap();
    refused(&host.act(id, epoch, tap("@e1")).await);
    let open = PhoneCommand::OpenApp {
        bundle_id: "com.example.chat".to_owned(),
    };
    refused(&host.act(id, epoch, open).await);
    assert!(paired.phone.sent("tap").is_empty() && paired.phone.sent("open_app").is_empty());
}

#[test]
fn a_missing_service_is_named_without_repeating_the_phone() {
    let health = |extra: Value| {
        let mut all = json!({
            "protocol": "goat2-android-bridge/v1", "pauseEpoch": 0, "paused": false, "revoked": false,
        });
        if let (Some(all), Some(extra)) = (all.as_object_mut(), extra.as_object()) {
            all.extend(extra.clone());
        }
        serde_json::from_value::<HealthResult>(all)
            .unwrap()
            .missing_services()
    };
    assert_eq!(health(json!({})), MissingServices::default());
    let away = health(json!({
        "accessibilityDisconnectReason": "service_unbound",
        "notificationDisconnectReason": "notification_listener_unbound",
    }));
    assert_eq!(
        away.accessibility,
        Some(DisconnectCause::AccessibilityUnbound)
    );
    assert_eq!(
        away.notifications,
        Some(DisconnectCause::NotificationListenerUnbound)
    );
    let odd = health(json!({
        "accessibilityDisconnectReason": "text of a screen", "screenError": "text of a screen",
    }));
    assert_eq!(odd.screen, Some("phone_refused"));
    let hung = health(json!({ "screenError": "deadline_exceeded" }));
    assert_eq!(hung.screen, Some("deadline_exceeded"));
    assert_eq!(odd.accessibility, Some(DisconnectCause::Other));
}
