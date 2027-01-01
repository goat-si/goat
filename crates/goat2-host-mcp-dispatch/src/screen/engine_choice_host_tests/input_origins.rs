// discipline-allow: test-bloat-ratio An audit found no gate to change; this proves it on a whole host, which had no coverage.
//! Browser Use (GOAT browser) and Phone Use answer the same whoever started a run and whoever spoke
//! into it since (owner 2027-01-01): a steer, a worker's or another machine's report and a channel
//! message never refuse a call or open an approval card. Stopping the run still does.

use super::*;
use std::sync::{Mutex, OnceLock};

use async_trait::async_trait;
use goat2_contracts::{
    Actor, CreationSource, DeliveryOutcome, InputMode, InputSource, LaunchLineage,
    LaunchLineageKind, LaunchLineageVia, ProjectText, ThreadId,
};
use goat2_host_device::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};
use serde_json::Value;

use crate::core::actor::{Msg, NewInput};
use crate::core::commands::{NewThread, ask, create_thread};
use crate::mcp::device_dispatch;
use crate::mcp::extra_dispatch::test_support::{
    codex_engine, host_options, manual_engine, open_fake_host, thread_spec,
};
use crate::screen::app_port::Effect;
use crate::screen::phone_port::{
    PhoneAccessDecision, PhoneAccessPolicy, PhoneCallCtx, PhoneEngine, PhoneError, PhoneMethod,
    PhoneReadiness, PhoneReply,
};

const SIM: &str = "11111111-2222-3333-4444-555555555555";

const CELL: &str = r#"
    const tab = await screen.openTab({ url: 'https://example.com/' });
    await tab.evaluate('1 + 1');
    await tab.goto('https://example.com/next');
    await screen.claimTab({ tabId: 'person-tab' });
    const phone = await screen.phone('11111111-2222-3333-4444-555555555555');
    await phone.claimControl();
    await phone.tap({ x: 10, y: 20 });
    return 'done';
"#;

/// A phone that lands every call the host's own access policy lets through.
#[derive(Default)]
struct PolicyPhone {
    policy: OnceLock<Arc<dyn PhoneAccessPolicy>>,
    landed: Mutex<Vec<PhoneMethod>>,
}

#[async_trait]
impl PhoneEngine for PolicyPhone {
    async fn readiness(&self, thread: &ThreadId) -> PhoneReadiness {
        self.policy.get().unwrap().check_readiness(thread).await
    }

    async fn call(
        &self,
        ctx: PhoneCallCtx,
        method: PhoneMethod,
        args: Value,
    ) -> Result<PhoneReply, PhoneError> {
        if let PhoneReadiness::NotReady { code, next_step } = self.readiness(&ctx.thread).await {
            return Err(PhoneError::not_sent(code, next_step));
        }
        let policy = self.policy.get().unwrap();
        if method.is_effecting()
            && let PhoneAccessDecision::Denied { code, next_step } =
                policy.check_mutation(&ctx.thread, SIM).await
        {
            return Err(PhoneError::not_sent(code, next_step));
        }
        self.landed.lock().unwrap().push(method);
        let id = &args["deviceId"];
        Ok(PhoneReply {
            value: match method {
                PhoneMethod::PhoneBind => {
                    json!({"deviceId": id, "binding": {"deviceId": id, "controlEpoch": null}})
                }
                _ => json!({"ok": true}),
            },
            effect: match method.is_effecting() {
                true => Effect::Started,
                false => Effect::NotSent,
            },
            image: None,
        })
    }

    async fn emergency_stop_all(&self) -> Value {
        json!({})
    }

    fn attach_access_policy(&self, policy: Arc<dyn PhoneAccessPolicy>) {
        let _ = self.policy.set(policy);
    }
}

struct Harness {
    host: Host,
    phone: Arc<PolicyPhone>,
    desktop: FakeDesktop,
    /// The thread the desktop answers for: an open names no thread.
    key: Arc<Mutex<String>>,
    dir: TempDir,
}

impl Harness {
    async fn open() -> Self {
        crate::screen::test_support::ensure_helper();
        let dir = TempDir::new().unwrap();
        let devices = goat2_host_device::DeviceService::with_host(
            dir.path().join("devices"),
            "token".into(),
            FakeDeviceHost::new(vec![FakeHubDevice::ios(SIM, "iPhone 17").booted()]),
        );
        enable_device_support(&devices, true).await;
        let phone = Arc::new(PolicyPhone::default());
        let mut opts = host_options(dir.path(), "token");
        opts.devices = Some(devices);
        opts.phone_engine = Some(phone.clone());
        let host = open_fake_host(opts, Arc::new(manual_engine()));
        host.start(&[]).await.unwrap();
        let relay = host.screen_state().screen_relay();
        relay.serve_for_tests();
        let key: Arc<Mutex<String>> = Arc::default();
        let current = key.clone();
        let desktop = FakeDesktop::attach(relay, move |request| {
            let opened = match request {
                ScreenTabRequest::Open { .. } => Some("agent-tab"),
                ScreenTabRequest::ClaimExternalTab { .. } => Some("person-tab"),
                _ => None,
            };
            let value = match request {
                ScreenTabRequest::Status { .. } => {
                    json!({"url": "https://example.com/", "navPhase": "loaded"})
                }
                ScreenTabRequest::Evaluate { .. } => json!({"result": 2}),
                _ => json!({}),
            };
            Some(ScreenTabOutcome::Ok {
                tab_ref: opened.map(|id| tab(&current.lock().unwrap(), id, 1)),
                value: goat2_contracts::screen_relay::ScreenRelayValue::new(value),
                truncated: false,
                receipt: None,
            })
        });
        Self {
            host,
            phone,
            desktop,
            key,
            dir,
        }
    }

    /// A thread in the strictest mode, so anything that can ask would ask.
    fn thread(&self, title: &str, launched_by: Option<LaunchLineage>) -> ThreadId {
        let cwd = self.dir.path().display().to_string();
        let engine = codex_engine("m", RuntimeMode::ApprovalRequired, cwd);
        let new = NewThread {
            launched_by,
            ..thread_spec(title, engine)
        };
        create_thread(&self.host, None, new).unwrap().id
    }

    async fn input(&self, thread: &ThreadId, what: &str, from: InputSource) {
        let input = NewInput {
            from,
            mode: Some(InputMode::Steer),
            ..NewInput::system(format!("{what} speaks"), format!("{what}-{thread}"))
        };
        ask(&self.host, thread, |tx| Msg::Input(input, tx))
            .await
            .unwrap();
    }

    async fn running(&self, thread: &ThreadId) -> Caller {
        let kind = self.host.store().card(thread).unwrap().kind;
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                if let Some(rt) = self.host.runtime_of(thread)
                    && let Some(run_id) = rt.active_run
                    && rt.screen_turn_id.is_some()
                {
                    return Caller {
                        process_generation: rt.process_generation,
                        thread_id: thread.clone(),
                        run_id,
                        kind: kind.clone(),
                    };
                }
                // discipline-allow: test-fixed-sleep polling host state in test
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the run started")
    }

    async fn cell(&self, caller: &Caller) -> SurfaceResult {
        let request = serde_json::from_value(json!({"code": CELL})).unwrap();
        self.host.mcp().screen_run(caller, request, true).await
    }

    /// Every call lands, and nobody is asked.
    async fn assert_usable(&self, caller: &Caller, what: &str) {
        let tabs = self.host.screen_state().tab_port();
        let key = tabs.thread_key(&caller.thread_id).unwrap();
        *self.key.lock().unwrap() = key.as_str().to_owned();
        let sent = self.desktop.requests().len();
        for path in ["device.list", "device.open", "device.screenshot"] {
            let res = device_dispatch::handle_host(&self.host, caller, path, json!({})).await;
            assert!(
                matches!(res, Some(SurfaceResult::Ok { .. })),
                "{what}: {path}: {res:?}"
            );
        }
        let SurfaceResult::Ok { value, .. } = self.cell(caller).await else {
            panic!("{what}: screen.run was refused");
        };
        assert_eq!(value["value"], "done", "{what}: {value}");
        let sent = self.desktop.requests().split_off(sent);
        let claimed = |r: &ScreenTabRequest| matches!(r, ScreenTabRequest::ClaimExternalTab { .. });
        assert!(sent.iter().any(|(_, _, r)| claimed(r)), "{what}: {sent:?}");
        let landed = std::mem::take(&mut *self.phone.landed.lock().unwrap());
        assert!(
            landed.contains(&PhoneMethod::PhoneTap),
            "{what}: {landed:?}"
        );
        let fold = self.host.store().fold(&caller.thread_id).unwrap();
        assert!(fold.open_requests.is_empty(), "{what}: {fold:?}");
    }

    fn steers(&self, caller: &Caller) -> usize {
        let lines = self.host.store().read_after(&caller.thread_id, 0).unwrap();
        lines
            .iter()
            .filter(|l| {
                matches!(&l.event, LogEvent::InputDelivered(d)
                    if d.run_id == caller.run_id && d.outcome == DeliveryOutcome::Accepted)
            })
            .count()
    }
}

/// Everyone whose words can reach a run of the owner's thread.
fn speakers() -> Vec<(&'static str, InputSource)> {
    let channel = |v: Value| serde_json::from_value::<InputSource>(v).unwrap();
    vec![
        ("person", InputSource::User),
        (
            "<remote_reports> worker",
            InputSource::Child {
                thread_id: ThreadId::new("thr_on_another_machine"),
            },
        ),
        ("host", InputSource::System),
        (
            "slack",
            channel(
                json!({"kind": "slack", "connectionId": "c", "teamId": "t", "channelId": "ch",
                "userId": "u", "messageTs": "1.0", "replyAddress": {"channelId": "ch"}}),
            ),
        ),
        (
            "discord",
            channel(
                json!({"kind": "discord", "connectionId": "c", "channelId": "ch",
                "userId": "u", "messageId": "m"}),
            ),
        ),
        (
            "telegram",
            channel(
                json!({"kind": "telegram", "connectionId": "c", "chatId": "1",
                "userId": "u", "messageId": "m"}),
            ),
        ),
        (
            "sidecar",
            channel(json!({"kind": "sidecar", "slotId": "s", "senderId": "u", "eventKey": "e"})),
        ),
    ]
}

#[tokio::test]
async fn whoever_starts_or_steers_a_run_it_keeps_the_browser_and_the_phone() {
    let h = Harness::open().await;
    for (who, from) in speakers() {
        let thread = h.thread(who, None);
        h.input(&thread, who, from).await;
        let caller = h.running(&thread).await;
        h.assert_usable(&caller, &format!("started by {who}")).await;
    }

    let bot = h.host.bots_snapshot().into_iter().next().expect("main bot");
    let launched = h.thread(
        "launched",
        Some(LaunchLineage {
            kind: LaunchLineageKind::Launch,
            thread_id: ProjectText::parse("thr_hub").unwrap(),
            environment_id: Some(ProjectText::parse("hub-device").unwrap()),
            environment_label: Some("hub".into()),
            thread_title: Some("Hub".into()),
            via: Some(LaunchLineageVia::DelegateTask),
            work_kind: None,
            run_id: None,
        }),
    );
    let launch = NewInput {
        from: InputSource::User,
        created_by: Some(Actor::Agent),
        creation_source: Some(CreationSource::Mcp),
        ..NewInput::system("do the task".into(), format!("remote:{launched}:launch"))
    };
    ask(&h.host, &launched, |tx| Msg::Input(launch, tx))
        .await
        .unwrap();
    h.input(&bot.session_thread_id, "start", InputSource::System)
        .await;
    let owners = h.thread("owner", None);
    h.input(&owners, "start", InputSource::User).await;

    for (what, thread) in [
        ("owner's thread", owners),
        ("owner's bot", bot.session_thread_id),
        ("peer's launch", launched),
    ] {
        let caller = h.running(&thread).await;
        h.assert_usable(&caller, what).await;
        for (who, from) in speakers() {
            let before = h.steers(&caller);
            h.input(&thread, who, from).await;
            assert_eq!(h.steers(&caller), before + 1, "{who} steered {what}");
            h.assert_usable(&caller, &format!("{what} steered by {who}"))
                .await;
        }
        h.host.runtime_update(&thread, |rt| rt.stopping = true);
        let stopped = h.cell(&caller).await;
        assert_eq!(stopped.error().unwrap().reason, "screen_stopped", "{what}");
    }
    h.host.shutdown().await;
}
