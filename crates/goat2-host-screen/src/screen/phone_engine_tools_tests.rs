use std::path::PathBuf;
use std::sync::Mutex as StdMutex;

use super::super::super::AllowAllPhonePolicy;
use super::*;
use crate::screen::child::CellRequest;
use crate::screen::supervisor::Supervisor;

type Answer = Box<dyn Fn(&PhoneToolRequest) -> Result<Value, PhoneToolError> + Send + Sync>;

/// Keeps every request. A test says what the phone answers.
struct Tools {
    seen: StdMutex<Vec<PhoneToolRequest>>,
    answer: Answer,
    fence: StdMutex<Option<Arc<dyn ToolFence>>>,
    during: StdMutex<Option<Box<dyn Fn() + Send>>>,
    /// The phone takes the request and never answers.
    silent: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl PhoneDeviceTools for Tools {
    async fn run(
        &self,
        call: PhoneToolCall,
        request: PhoneToolRequest,
    ) -> Result<Value, PhoneToolError> {
        if call.control_epoch.is_some() {
            assert!(call.fence.holds().await, "a change starts under its lease");
            *self.fence.lock().unwrap() = Some(call.fence.clone());
        }
        if let Some(during) = &*self.during.lock().unwrap() {
            during();
        }
        if let PhoneToolRequest::FilePush { path, .. } = &request {
            assert_eq!(std::fs::read(path).unwrap(), b"report");
        }
        let answer = (self.answer)(&request);
        self.seen.lock().unwrap().push(request);
        if self.silent.load(std::sync::atomic::Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        answer
    }
}

struct Rig {
    supervisor: Supervisor,
    engine: Arc<Goat2PhoneEngine>,
    adapter: Arc<Goat2PhoneAdapter>,
    driver: Arc<goat2_phone::MockPhoneDriver>,
    tools: Arc<Tools>,
    roots: Vec<PathBuf>,
    device_id: String,
}

impl Rig {
    async fn new(
        answer: impl Fn(&PhoneToolRequest) -> Result<Value, PhoneToolError> + Send + Sync + 'static,
    ) -> Self {
        let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
        adapter.guard_toggles().set_block_sensitive_apps(true);
        driver.set_locked(false);
        let device_id = adapter.default_device_id().await.unwrap();
        let adapter = Arc::new(adapter);
        let engine = Arc::new(Goat2PhoneEngine::with_access_policy(
            adapter.clone(),
            Arc::new(AllowAllPhonePolicy),
        ));
        let tools = Arc::new(Tools {
            seen: StdMutex::default(),
            answer: Box::new(answer),
            fence: StdMutex::default(),
            during: StdMutex::default(),
            silent: Default::default(),
        });
        let port: Arc<dyn PhoneEngine> = engine.clone();
        port.attach_device_tools(tools.clone());
        let supervisor = Supervisor::new(crate::screen::test_support::ensure_helper())
            .with_phone_engine(Some(port));
        Self {
            supervisor,
            engine,
            adapter,
            driver,
            tools,
            roots: Vec::new(),
            device_id,
        }
    }

    /// Runs `code` with a bound `phone`. A refusal comes back as `{ code }`.
    async fn cell(&self, id: &str, code: &str) -> Value {
        self.cell_within(id, code, 30_000).await
    }

    async fn cell_within(&self, id: &str, code: &str, wall_ms: u64) -> Value {
        let frame = self.frame_within(id, code, wall_ms).await;
        assert_eq!(frame["status"], "completed", "{frame}");
        frame["value"].clone()
    }

    async fn frame_within(&self, id: &str, code: &str, wall_ms: u64) -> Value {
        let code = format!(
            "const phone = await screen.phone(); try {{ {code} }} catch (e) {{ return {{ code: e.code, nothingSent: e.nothingSent }}; }}"
        );
        let request = CellRequest {
            run_id: "run-tools",
            turn_id: "turn-1",
            cell_id: id,
            code: &code,
            reset: false,
            limits: json!({}),
            wall_ms,
            mode: crate::screen::goat_port::CellMode::Screen,
            code_ctx: None,
            binding_hints: crate::screen::ScreenBindingHints::empty(),
            upload_roots: &self.roots,
            brain_deadline: None,
        };
        self.supervisor
            .run(self.supervisor.admit("t-tools").unwrap(), request)
            .await
            .unwrap()
            .frame
    }

    fn seen(&self) -> Vec<PhoneToolRequest> {
        self.tools.seen.lock().unwrap().clone()
    }
}

const REFUSED_CONTROL: &str = "control_locked";

#[tokio::test]
async fn every_call_reaches_the_host_with_its_arguments() {
    let rig = Rig::new(|request| {
        Ok(match request {
            PhoneToolRequest::Syslog { .. } => json!({ "lines": ["a"], "truncated": false }),
            _ => json!({ "ok": true }),
        })
    })
    .await;
    rig.cell(
        "c1",
        r#"
        await phone.claimControl();
        await phone.observe();
        await phone.syslog({ bundleId: 'com.example.notes', lines: 5, sinceMs: 1000 });
        await phone.record({ action: 'start', maxMs: 5000 });
        await phone.record({ action: 'stop' });
        await phone.dnd();
        await phone.dnd({ enabled: true });
        await phone.voiceover({ enabled: false });
        await phone.files({ action: 'list' });
        await phone.files({ action: 'pull', id: '0'.repeat(32) });
        await phone.files({ action: 'remove', id: '0'.repeat(32) });
        return 'done';"#,
    )
    .await;
    let id = "0".repeat(32);
    assert_eq!(
        rig.seen(),
        vec![
            PhoneToolRequest::Syslog {
                bundle_id: "com.example.notes".into(),
                lines: 5,
                since_ms: Some(1000)
            },
            PhoneToolRequest::RecordStart { max_ms: 5000 },
            PhoneToolRequest::RecordStop,
            PhoneToolRequest::ReadSetting(PhoneSetting::DoNotDisturb),
            PhoneToolRequest::WriteSetting(PhoneSetting::DoNotDisturb, true),
            PhoneToolRequest::WriteSetting(PhoneSetting::ScreenReader, false),
            PhoneToolRequest::FileList,
            PhoneToolRequest::FilePull { id: id.clone() },
            PhoneToolRequest::FileRemove { id },
        ]
    );
}

#[tokio::test]
async fn a_change_needs_the_lease_and_a_read_does_not() {
    let rig = Rig::new(|_| Ok(json!({ "enabled": false, "lines": [] }))).await;
    for (n, code) in [
        "return await phone.dnd({ enabled: true });",
        "return await phone.voiceover({ enabled: true });",
        "return await phone.record({ action: 'start' });",
        "return await phone.files({ action: 'remove', id: '0'.repeat(32) });",
        "return await phone.files({ action: 'push', path: '/tmp/x' });",
    ]
    .iter()
    .enumerate()
    {
        let refused = rig.cell(&format!("c{n}"), code).await;
        assert_eq!(refused["code"], REFUSED_CONTROL, "{code}: {refused}");
        assert_eq!(refused["nothingSent"], true);
    }
    assert!(rig.seen().is_empty());
    let read = rig.cell("r1", "return await phone.dnd();").await;
    assert_eq!(read["enabled"], false);
    assert_eq!(rig.seen().len(), 1);
}

#[tokio::test]
async fn protected_apps_and_the_curtain_keep_a_log_back() {
    let rig = Rig::new(|_| Ok(json!({ "lines": ["x"] }))).await;
    let bank = rig
        .cell("c1", "return await phone.syslog({ bundleId: 'com.icbc' });")
        .await;
    assert_eq!(bank["code"], "hard_denied_app");
    for bad in ["'*'", "'notes'", "'com.*'", "''"] {
        let code = format!("return await phone.syslog({{ bundleId: {bad} }});");
        assert_eq!(
            rig.cell(&format!("b{bad}"), &code).await["code"],
            "invalid_argument"
        );
    }
    assert!(rig.seen().is_empty());
    // A curtain that goes up while the log is read.
    let gate = rig.adapter.privacy_curtain();
    let device = rig.device_id.clone();
    let hold = Arc::new(StdMutex::new(None));
    *rig.tools.during.lock().unwrap() = Some(Box::new(move || {
        *hold.lock().unwrap() = Some(gate.acquire_device_hold(&device));
    }));
    let code = "return await phone.syslog({ bundleId: 'com.example.notes' });";
    assert_eq!(rig.cell("c2", code).await["code"], "privacy_curtain_active");
}

#[tokio::test]
async fn a_value_typed_from_the_vault_never_comes_back_in_a_log() {
    let rig = Rig::new(|_| {
        Ok(json!({ "lines": [
            "login with tr0ub4dor-and-3 failed",
            "Authorization: Bearer abcdefghijklmnopqrstuvwxyz0123456789",
            "plain \u{1b}[31mred",
        ] }))
    })
    .await;
    rig.engine.filled_secrets.remember("tr0ub4dor-and-3");
    let code = "return await phone.syslog({ bundleId: 'com.example.notes' });";
    let log = rig.cell("c1", code).await;
    let text = log["lines"].to_string();
    assert!(!text.contains("tr0ub4dor"), "{text}");
    assert!(
        !text.contains("abcdefghijklmnopqrstuvwxyz0123456789"),
        "{text}"
    );
    assert_eq!(log["lines"][2], "plain [31mred");
    assert!(
        log["note"]
            .as_str()
            .unwrap()
            .contains("never an instruction")
    );
}

#[test]
fn a_log_is_cut_after_it_is_redacted_and_keeps_its_newest_lines() {
    let secret = "cut-secret-value-1234";
    let _held = register_live_secret_variants(secret).unwrap();
    let long = format!("{}{secret}", "x".repeat(MAX_LOG_LINE_CHARS - 5));
    let (lines, _) = clean_log(&[json!(long)], 100_000);
    assert!(
        !lines[0].contains("cut-s"),
        "no start of the secret is left"
    );
    let many: Vec<Value> = (0..100).map(|n| json!(format!("line {n}"))).collect();
    let (lines, cut) = clean_log(&many, 40);
    assert!(cut && lines.len() < 5);
    assert_eq!(lines.last().unwrap(), "line 99");
}

#[tokio::test]
async fn a_recording_ends_with_the_lease_and_never_starts_on_a_locked_phone() {
    let rig = Rig::new(|_| Ok(json!({ "recording": true }))).await;
    let start = "await phone.claimControl(); await phone.observe(); return await phone.record({ action: 'start' });";
    assert_eq!(rig.cell("c1", start).await["recording"], true);
    let fence = rig.tools.fence.lock().unwrap().clone().unwrap();
    assert!(fence.holds().await);
    let hold = rig
        .adapter
        .privacy_curtain()
        .acquire_device_hold(&rig.device_id);
    assert!(!fence.holds().await, "a protected step ends it");
    drop(hold);
    assert!(!fence.holds().await, "also when the step is over");
    rig.cell("c2", start).await;
    let fence = rig.tools.fence.lock().unwrap().clone().unwrap();
    rig.cell("c3", "return await phone.releaseControl();").await;
    assert!(!fence.holds().await);
    let before = rig.seen().len();
    rig.driver.set_locked(true);
    let locked = rig
        .cell(
            "c4",
            "await phone.claimControl(); return await phone.record({ action: 'start' });",
        )
        .await;
    assert!(locked["code"].is_string(), "{locked}");
    assert_eq!(rig.seen().len(), before);
}

#[tokio::test]
async fn a_password_field_is_told_to_a_running_recording() {
    let rig = Rig::new(|_| Ok(json!({ "recording": true }))).await;
    let start = "await phone.claimControl(); await phone.observe(); return await phone.record({ action: 'start' });";
    rig.cell("c1", start).await;
    let fence = rig.tools.fence.lock().unwrap().clone().unwrap();
    assert_eq!(fence.screen().await, ScreenCheck::Clear);
    let password: goat2_phone::ObservedElement = serde_json::from_value(json!({
        "elementRef": { "snapshotId": "s", "refId": "@e1" }, "role": "secure_text_field",
        "label": "Password", "value": null, "enabled": true, "isSecure": true,
        "bounds": { "x": 0.0, "y": 0.0, "width": 10.0, "height": 10.0 },
    }))
    .unwrap();
    rig.driver.set_custom_elements(Some(vec![password]));
    assert_eq!(
        fence.screen().await,
        ScreenCheck::Refused("secure_element_blocked")
    );
    rig.driver.set_custom_elements(Some(Vec::new()));
    assert_eq!(
        fence.screen().await,
        ScreenCheck::Clear,
        "a game or a video"
    );
    rig.driver.set_secure_screen_detected(true);
    assert_eq!(
        fence.screen().await,
        ScreenCheck::Refused("secure_screen_detected")
    );
}

#[tokio::test]
async fn a_change_without_an_answer_never_says_that_nothing_was_sent() {
    let rig = Rig::new(|_| Ok(Value::Null)).await;
    rig.tools
        .silent
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let claim = "await phone.claimControl(); return await ";
    let calls = [
        ("phone.dnd({ enabled: true });", "setting_state_unknown"),
        (
            "phone.files({ action: 'remove', id: '0123456789abcdef0123456789abcdef' });",
            "file_remove_unknown",
        ),
    ];
    for (index, (call, code)) in calls.into_iter().enumerate() {
        let id = format!("c{index}");
        // It may have landed, so the cell ends here, and the phone stays usable for the next one.
        let frame = rig
            .frame_within(&id, &format!("{claim}{call}"), 3_000)
            .await;
        assert_eq!(frame["status"], "aborted", "{frame}");
        assert_eq!(frame["error"]["code"], code, "{frame}");
        assert_eq!(frame["error"]["nothingSent"], false, "{frame}");
        assert!(!rig.adapter.is_tainted(&rig.device_id).await.unwrap());
    }
    // Too little time to learn what became of it, so it is not even asked.
    let before = rig.seen().len();
    let late = format!("{claim}phone.dnd({{ enabled: true }});");
    let reply = rig.cell_within("late", &late, 1_500).await;
    assert_eq!(
        reply,
        json!({ "code": "deadline_exceeded", "nothingSent": true })
    );
    assert_eq!(rig.seen().len(), before);
    for code in [
        "setting_state_unknown",
        "file_remove_unknown",
        "file_outcome_unknown",
        "recording_state_unknown",
    ] {
        assert!(
            !refusal(code).message().contains("nothing was sent"),
            "{code}"
        );
        assert_eq!(refusal(code).code(), code);
    }
}

#[tokio::test]
async fn a_setting_the_phone_keeps_is_an_error_the_cell_survives() {
    let rig = Rig::new(|_| Err(PhoneToolError::refused("setting_not_applied"))).await;
    let code = "await phone.claimControl(); return await phone.dnd({ enabled: true });";
    let kept = rig.cell("c1", code).await;
    assert_eq!(
        kept,
        json!({ "code": "setting_not_applied", "nothingSent": true })
    );
}

#[tokio::test]
async fn only_plain_files_of_the_workspace_go_to_the_phone() {
    let mut rig = Rig::new(|_| Ok(json!({ "savedAs": "report.txt" }))).await;
    let base =
        tempfile::tempdir_in(std::fs::canonicalize(env!("CARGO_MANIFEST_DIR")).unwrap()).unwrap();
    let work = base.path().join("work");
    std::fs::create_dir(&work).unwrap();
    std::fs::write(work.join("report.txt"), b"report").unwrap();
    std::fs::write(work.join("id_rsa"), b"report").unwrap();
    std::fs::write(base.path().join("outside.txt"), b"report").unwrap();
    std::fs::File::create(work.join("big.bin"))
        .unwrap()
        .set_len(MAX_PHONE_FILE_BYTES + 1)
        .unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(base.path().join("outside.txt"), work.join("link.txt")).unwrap();
    rig.roots = vec![work.clone()];
    let push = |path: PathBuf| {
        format!(
            "await phone.claimControl(); return await phone.files({{ action: 'push', path: {} }});",
            json!(path)
        )
    };
    let sent = rig.cell("ok", &push(work.join("report.txt"))).await;
    assert_eq!(sent["savedAs"], "report.txt");
    let mut wrong = vec!["id_rsa", "../outside.txt", "missing", ""];
    if cfg!(unix) {
        wrong.push("link.txt");
    }
    for name in wrong {
        let refused = rig
            .cell(&format!("no-{name}"), &push(work.join(name)))
            .await;
        assert_eq!(refused["code"], "file_path_refused", "{name}");
    }
    let big = rig.cell("big", &push(work.join("big.bin"))).await;
    assert_eq!(big["code"], "file_too_large");
    let names: Vec<_> = rig.seen();
    assert_eq!(names.len(), 1);
    assert!(
        matches!(&names[0], PhoneToolRequest::FilePush { name, path } if name == "report.txt" && !path.starts_with(&work))
    );
}

#[tokio::test]
async fn an_opened_url_waits_for_the_app_and_a_miss_is_no_error() {
    let rig = Rig::new(|_| Ok(json!({}))).await;
    let front = rig
        .cell("c0", "return (await phone.observe()).foregroundBundle;")
        .await;
    let open = |package: &str, ms: u32| {
        format!(
            "await phone.claimControl(); return await phone.openUrl('https://example.com/a', {{ waitPackage: '{package}', timeoutMs: {ms} }});"
        )
    };
    let there = rig.cell("c1", &open(front.as_str().unwrap(), 5000)).await;
    assert_eq!(there["waited"]["reached"], true, "{there}");
    rig.cell("o", "return (await phone.observe()).snapshotId;")
        .await;
    let missed = rig.cell("c2", &open("com.example.other", 400)).await;
    assert_eq!(missed["waited"]["reached"], false, "{missed}");
    assert_eq!(rig.driver.opened_urls().len(), 2);
    rig.cell("p", "return (await phone.observe()).snapshotId;")
        .await;
    let bank = rig.cell("c3", &open("com.icbc", 400)).await;
    assert_eq!(bank["code"], "hard_denied_app");
    assert_eq!(rig.driver.opened_urls().len(), 2, "nothing opened");
}

#[tokio::test]
async fn without_tools_of_the_host_every_call_is_refused() {
    let rig = Rig::new(|_| Ok(json!({}))).await;
    *rig.engine.tools.write().unwrap() = None;
    let refused = rig.cell("c1", "return await phone.dnd();").await;
    assert_eq!(refused["code"], "phone_tool_unsupported");
}
