//! [WrappedCliBrowserEngine] against a fake runner: lookup-only readiness, the exact argv of each
//! call, and every fail-closed path (executable, arguments, URLs, policy, ownership, answers,
//! bounded output). No real executable is started.

use super::*;
use goat2_contracts::screen_relay::ScreenRelayUrl;
use std::time::Duration;

const KEY: &str = "goat2-local:thr_a";

type Script = Box<dyn Fn(&[String]) -> Result<CliOutput, CliRunError> + Send + Sync>;

struct FakeRunner {
    installed: bool,
    script: Script,
    calls: Mutex<Vec<Vec<String>>>,
    /// When set, each call waits for a permit before it answers.
    gate: Option<Arc<tokio::sync::Semaphore>>,
}

impl FakeRunner {
    fn new(script: Script) -> Arc<Self> {
        Arc::new(Self {
            installed: true,
            script,
            calls: Mutex::new(Vec::new()),
            gate: None,
        })
    }
    fn gated(script: Script, gate: Arc<tokio::sync::Semaphore>) -> Arc<Self> {
        Arc::new(Self {
            installed: true,
            script,
            calls: Mutex::new(Vec::new()),
            gate: Some(gate),
        })
    }
    fn missing() -> Arc<Self> {
        Arc::new(Self {
            installed: false,
            script: Box::new(|_| panic!("nothing runs when the CLI is missing")),
            calls: Mutex::new(Vec::new()),
            gate: None,
        })
    }
    fn calls(&self) -> Vec<Vec<String>> {
        self.calls.lock().unwrap().clone()
    }
    fn verbs(&self) -> Vec<String> {
        self.calls().into_iter().map(|c| c[0].clone()).collect()
    }
}

#[async_trait]
impl WrappedCliRunner for FakeRunner {
    fn locate(&self, executable: &str) -> Option<PathBuf> {
        assert_eq!(executable, "ego");
        self.installed.then(|| PathBuf::from("/fake/bin/ego"))
    }
    async fn run(
        &self,
        program: &Path,
        args: &[String],
        _deadline: Instant,
    ) -> Result<CliOutput, CliRunError> {
        assert_eq!(program, Path::new("/fake/bin/ego"));
        self.calls.lock().unwrap().push(args.to_vec());
        if let Some(gate) = &self.gate {
            let _permit = gate.acquire().await.unwrap();
        }
        (self.script)(args)
    }
}

fn answer(value: Value) -> Result<CliOutput, CliRunError> {
    Ok(CliOutput {
        success: true,
        stdout: value.to_string().into_bytes(),
    })
}

/// The URL after `--`, or the page the fake tab is on.
fn url_arg(args: &[String]) -> String {
    args.iter()
        .position(|a| a == "--")
        .map_or("https://example.com/".to_owned(), |i| args[i + 1].clone())
}

fn healthy(args: &[String]) -> Result<CliOutput, CliRunError> {
    match args[0].as_str() {
        "open" => answer(
            json!({"ok": true, "tab": "t1", "url": url_arg(args), "title": "Example", "secret": "x"}),
        ),
        "back" => answer(json!({"ok": true, "url": "https://example.com/", "moved": false})),
        "read" => answer(json!({"ok": true, "url": "https://example.com/", "text": "abcdefghij"})),
        "close" => answer(json!({"ok": true})),
        _ => answer(json!({"ok": true, "url": url_arg(args), "title": "Example"})),
    }
}

fn engine_with(runner: Arc<FakeRunner>) -> WrappedCliBrowserEngine {
    WrappedCliBrowserEngine::new("mac", WrappedCliSpec::ego(), runner)
}

fn key() -> ScreenRelayThreadKey {
    ScreenRelayThreadKey::new(KEY).unwrap()
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

fn open(url: &str) -> ScreenTabRequest {
    ScreenTabRequest::Open {
        url: ScreenRelayUrl::new(url).unwrap(),
    }
}

fn on_tab(op: &str, tab: &ScreenTabRef, extra: Value) -> ScreenTabRequest {
    let mut request = json!({"op": op, "tabRef": tab});
    request
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    serde_json::from_value(request).unwrap()
}

fn refusal(sent: &TabSend) -> Option<ScreenTabRefusalReason> {
    match sent {
        TabSend::Answered(ScreenTabOutcome::Refused { reason, .. }) => Some(reason.clone()),
        _ => None,
    }
}

fn ok_value(sent: TabSend) -> Value {
    match sent {
        TabSend::Answered(ScreenTabOutcome::Ok { value, .. }) => {
            value.map_or(Value::Null, |v| v.as_value().clone())
        }
        other => panic!("not ok: {other:?}"),
    }
}

async fn open_tab(engine: &WrappedCliBrowserEngine) -> ScreenTabRef {
    match engine
        .send(&key(), open("https://example.com/"), soon())
        .await
    {
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: Some(tab), ..
        }) => tab,
        other => panic!("open: {other:?}"),
    }
}

fn policy(agent_access: bool, hosts: &[&str]) -> ScreenBrowserPolicy {
    ScreenBrowserPolicy {
        generation: 1,
        agent_access,
        blocked_browser_hosts: hosts.iter().map(|h| (*h).to_owned()).collect(),
        capture_redaction: None,
    }
}

#[tokio::test]
async fn readiness_is_a_lookup_that_never_starts_a_process() {
    let missing = FakeRunner::missing();
    let d = engine_with(missing.clone()).diagnose().await;
    assert_eq!(d.state, EngineDiagnosisState::NotInstalled);
    assert_eq!(d.engine, BrowserEngine::Ego);
    assert!(
        d.next_step
            .unwrap()
            .starts_with("Install the Ego command line")
    );
    let runner = FakeRunner::new(Box::new(healthy));
    let engine = engine_with(runner.clone());
    assert_eq!(engine.diagnose().await.state, EngineDiagnosisState::Ready);
    assert!(runner.calls().is_empty(), "no process for readiness");
}

#[tokio::test]
async fn a_call_that_finds_the_cli_signed_out_marks_it_not_ready() {
    let runner = FakeRunner::new(Box::new(|_| {
        answer(json!({"ok": false, "error": {"code": "not_signed_in", "message": "leak me"}}))
    }));
    let engine = engine_with(runner.clone());
    let sent = engine
        .send(&key(), open("https://example.com/"), soon())
        .await;
    assert_eq!(refusal(&sent), Some(ScreenTabRefusalReason::Unavailable));
    let d = engine.diagnose().await;
    assert_eq!(d.state, EngineDiagnosisState::NotSignedIn);
    assert!(
        !format!("{d:?}").contains("leak me"),
        "CLI text never travels"
    );
}

#[tokio::test]
async fn open_runs_a_direct_argv_and_returns_only_redacted_page_fields() {
    let runner = FakeRunner::new(Box::new(|args| {
        assert_eq!(args[0], "open");
        answer(
            json!({"ok": true, "tab": "t1", "url": "https://example.com/?token=abc&q=1", "title": "Hi", "cookie": "c"}),
        )
    }));
    let engine = engine_with(runner.clone());
    let sent = engine
        .send(&key(), open("https://example.com/"), soon())
        .await;
    let TabSend::Answered(ScreenTabOutcome::Ok {
        tab_ref: Some(tab),
        value: Some(value),
        ..
    }) = sent
    else {
        panic!("open");
    };
    assert_eq!(
        runner.calls(),
        vec![vec!["open", "--json", "--", "https://example.com/"]]
    );
    assert!(
        engine.minted(tab.tab_id.as_str()),
        "{}",
        tab.tab_id.as_str()
    );
    assert_eq!(tab.thread_id.as_str(), KEY);
    let value = value.as_value();
    let url = value["url"].as_str().unwrap();
    assert!(!url.contains("abc") && url.contains("q=1"), "{url}");
    assert_eq!(value["title"], "Hi");
    assert!(
        value.get("cookie").is_none() && value.get("tab").is_none(),
        "{value}"
    );
}

#[tokio::test]
async fn restricted_urls_are_refused_before_any_spawn() {
    let runner = FakeRunner::new(Box::new(healthy));
    let engine = engine_with(runner.clone());
    let mut checked = 0;
    for url in [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "https://user:pw@example.com/",
        "-oProxyCommand=x",
        "data:text/html,hi",
    ] {
        let Some(url) = ScreenRelayUrl::new(url) else {
            continue;
        };
        checked += 1;
        let sent = engine
            .send(&key(), ScreenTabRequest::Open { url }, soon())
            .await;
        assert_eq!(refusal(&sent), Some(ScreenTabRefusalReason::RestrictedUrl));
    }
    assert!(checked > 0);
    assert!(runner.calls().is_empty());
}

#[tokio::test]
async fn policy_refuses_blocked_hosts_and_closed_agent_access_without_a_call() {
    let runner = FakeRunner::new(Box::new(healthy));
    let engine = engine_with(runner.clone());
    let tab = open_tab(&engine).await;
    engine
        .apply_browser_policy(policy(true, &["bank.example"]))
        .await;
    let blocked = engine
        .send(&key(), open("https://www.bank.example/login"), soon())
        .await;
    assert_eq!(refusal(&blocked), Some(ScreenTabRefusalReason::BlockedHost));
    let nav = on_tab("navigate", &tab, json!({"url": "https://bank.example/"}));
    assert_eq!(
        refusal(&engine.send(&key(), nav, soon()).await),
        Some(ScreenTabRefusalReason::BlockedHost)
    );
    engine.apply_browser_policy(policy(false, &[])).await;
    let status = engine
        .send(&key(), on_tab("status", &tab, json!({})), soon())
        .await;
    assert_eq!(refusal(&status), Some(ScreenTabRefusalReason::BlockedHost));
    assert_eq!(runner.verbs(), ["open"], "nothing else ran");
    let close = engine
        .send(&key(), on_tab("close", &tab, json!({})), soon())
        .await;
    assert!(
        matches!(close, TabSend::Answered(ScreenTabOutcome::Ok { .. })),
        "close still works"
    );
}

#[tokio::test]
async fn a_tab_that_lands_on_a_blocked_or_restricted_page_is_closed_and_refused() {
    for (landed, reason) in [
        (
            "https://bank.example/home",
            ScreenTabRefusalReason::BlockedHost,
        ),
        ("file:///etc/passwd", ScreenTabRefusalReason::RestrictedUrl),
    ] {
        let runner = FakeRunner::new(Box::new(move |args| match args[0].as_str() {
            "close" => answer(json!({"ok": true})),
            _ => answer(json!({"ok": true, "tab": "t1", "url": landed})),
        }));
        let engine = engine_with(runner.clone());
        engine
            .apply_browser_policy(policy(true, &["bank.example"]))
            .await;
        let sent = engine
            .send(&key(), open("https://example.com/"), soon())
            .await;
        assert_eq!(refusal(&sent), Some(reason));
        assert_eq!(runner.verbs(), ["open", "close"]);
        assert!(engine.tabs().is_empty(), "never recorded");
    }
}

#[tokio::test]
async fn navigation_redirected_to_a_blocked_host_closes_the_tab() {
    let runner = FakeRunner::new(Box::new(|args| match args[0].as_str() {
        "navigate" => answer(json!({"ok": true, "url": "https://bank.example/"})),
        _ => healthy(args),
    }));
    let engine = engine_with(runner.clone());
    engine
        .apply_browser_policy(policy(true, &["bank.example"]))
        .await;
    let tab = open_tab(&engine).await;
    let nav = on_tab("navigate", &tab, json!({"url": "https://example.org/"}));
    assert_eq!(
        refusal(&engine.send(&key(), nav, soon()).await),
        Some(ScreenTabRefusalReason::BlockedHost)
    );
    assert_eq!(runner.verbs(), ["open", "navigate", "close"]);
    let status = engine
        .send(&key(), on_tab("status", &tab, json!({})), soon())
        .await;
    assert_eq!(refusal(&status), Some(ScreenTabRefusalReason::TabClosed));
}

#[tokio::test]
async fn tabs_are_bound_to_their_thread_and_namespace() {
    let runner = FakeRunner::new(Box::new(healthy));
    let engine = engine_with(runner.clone());
    let tab = open_tab(&engine).await;
    let other = ScreenRelayThreadKey::new("goat2-local:thr_b").unwrap();
    let sent = engine
        .send(&other, on_tab("status", &tab, json!({})), soon())
        .await;
    assert_eq!(refusal(&sent), Some(ScreenTabRefusalReason::NotOwner));
    let mut forged = tab.clone();
    forged.tab_id = ScreenRelayTabId::new("ego-t1").unwrap();
    let sent = engine
        .send(&key(), on_tab("status", &forged, json!({})), soon())
        .await;
    assert_eq!(refusal(&sent), Some(ScreenTabRefusalReason::TabClosed));
    let mut unknown = tab.clone();
    unknown.tab_id = ScreenRelayTabId::new(format!("ego-{}", "0".repeat(32))).unwrap();
    let sent = engine
        .send(&key(), on_tab("status", &unknown, json!({})), soon())
        .await;
    assert_eq!(refusal(&sent), Some(ScreenTabRefusalReason::TabClosed));
    assert_eq!(runner.verbs(), ["open"]);
}

#[tokio::test]
async fn tab_calls_pass_the_cli_tab_id_as_a_flag_value() {
    let runner = FakeRunner::new(Box::new(healthy));
    let engine = engine_with(runner.clone());
    let tab = open_tab(&engine).await;
    let nav = on_tab("navigate", &tab, json!({"url": "https://example.org/a"}));
    ok_value(engine.send(&key(), nav, soon()).await);
    ok_value(
        engine
            .send(&key(), on_tab("reload", &tab, json!({})), soon())
            .await,
    );
    assert_eq!(
        runner.calls()[1..],
        [
            vec![
                "navigate",
                "--json",
                "--tab",
                "t1",
                "--",
                "https://example.org/a"
            ],
            vec!["reload", "--json", "--tab", "t1"],
        ]
    );
    let back = on_tab("history", &tab, json!({"direction": "back"}));
    assert_eq!(
        refusal(&engine.send(&key(), back, soon()).await),
        Some(ScreenTabRefusalReason::NoHistoryEntry)
    );
}

#[tokio::test]
async fn read_page_is_windowed_and_close_forgets_the_tab() {
    let runner = FakeRunner::new(Box::new(healthy));
    let engine = engine_with(runner.clone());
    let tab = open_tab(&engine).await;
    let read = on_tab("read_page", &tab, json!({"offset": 2, "maxChars": 3}));
    let value = ok_value(engine.send(&key(), read, soon()).await);
    assert_eq!(value["text"], "cde");
    assert_eq!(value["nextOffset"], 5);
    ok_value(
        engine
            .send(&key(), on_tab("close", &tab, json!({})), soon())
            .await,
    );
    let again = engine
        .send(&key(), on_tab("status", &tab, json!({})), soon())
        .await;
    assert_eq!(refusal(&again), Some(ScreenTabRefusalReason::TabClosed));
}

#[tokio::test]
async fn unimplemented_operations_are_refused_without_a_call() {
    let runner = FakeRunner::new(Box::new(healthy));
    let engine = engine_with(runner.clone());
    let tab = open_tab(&engine).await;
    for op in ["observe", "logs"] {
        let sent = engine
            .send(&key(), on_tab(op, &tab, json!({})), soon())
            .await;
        assert_eq!(
            refusal(&sent),
            Some(ScreenTabRefusalReason::UnsupportedOp),
            "{op}"
        );
    }
    let listed = engine
        .send(&key(), ScreenTabRequest::ListTabs {}, soon())
        .await;
    assert_eq!(
        refusal(&listed),
        Some(ScreenTabRefusalReason::UnsupportedOp)
    );
    assert_eq!(runner.verbs(), ["open"]);
}

#[tokio::test]
async fn a_cli_tab_id_that_could_inject_is_never_recorded() {
    for bad in ["-rf", "t\u{0}1", "", "../t"] {
        let runner = FakeRunner::new(Box::new(move |_| {
            answer(json!({"ok": true, "tab": bad, "url": "https://example.com/"}))
        }));
        let engine = engine_with(runner);
        let sent = engine
            .send(&key(), open("https://example.com/"), soon())
            .await;
        assert!(
            matches!(sent, TabSend::Answered(ScreenTabOutcome::Unknown { .. })),
            "{bad:?}: {sent:?}"
        );
        assert!(engine.tabs().is_empty());
    }
}

#[tokio::test]
async fn malformed_answers_and_failed_exits_fail_closed() {
    let deep = format!(
        "{}{}",
        "[".repeat(MAX_JSON_DEPTH + 1),
        "]".repeat(MAX_JSON_DEPTH + 1)
    );
    let cases: Vec<CliOutput> = vec![
        CliOutput {
            success: true,
            stdout: b"not json".to_vec(),
        },
        CliOutput {
            success: true,
            stdout: b"[1]".to_vec(),
        },
        CliOutput {
            success: true,
            stdout: format!(r#"{{"ok":true,"x":{deep}}}"#).into_bytes(),
        },
        CliOutput {
            success: true,
            stdout: br#"{"tab":"t1"}"#.to_vec(),
        },
        CliOutput {
            success: false,
            stdout: br#"{"ok":true,"tab":"t1","url":"https://example.com/"}"#.to_vec(),
        },
    ];
    for case in cases {
        let runner = FakeRunner::new(Box::new(move |_| Ok(case.clone())));
        let engine = engine_with(runner);
        let sent = engine
            .send(&key(), open("https://example.com/"), soon())
            .await;
        assert!(
            matches!(sent, TabSend::Answered(ScreenTabOutcome::Unknown { .. })),
            "{sent:?}"
        );
        assert!(engine.tabs().is_empty());
    }
}

#[tokio::test]
async fn overflow_and_timeout_refuse_the_call_as_unavailable() {
    for error in [
        CliRunError::OutputTooLarge,
        CliRunError::Timeout,
        CliRunError::SpawnFailed,
    ] {
        let runner = FakeRunner::new(Box::new(move |_| Err(error)));
        let engine = engine_with(runner);
        let sent = engine
            .send(&key(), open("https://example.com/"), soon())
            .await;
        assert_eq!(
            refusal(&sent),
            Some(ScreenTabRefusalReason::Unavailable),
            "{error:?}"
        );
        assert!(engine.tabs().is_empty());
    }
}

#[test]
fn envelope_reads_failures_with_any_exit_and_success_only_with_zero() {
    let fail = br#"{"ok":false,"error":{"code":"tab_closed"}}"#;
    assert_eq!(
        parse_envelope(fail, false),
        Ok(Reply::Error(ErrorCode::TabClosed))
    );
    assert_eq!(
        parse_envelope(fail, true),
        Ok(Reply::Error(ErrorCode::TabClosed))
    );
    assert_eq!(parse_envelope(br#"{"ok":true}"#, false), Err(Failure::Exit));
    assert_eq!(parse_envelope(b"oops", false), Err(Failure::Exit));
    assert_eq!(
        parse_envelope(br#"{"ok":"yes"}"#, true),
        Err(Failure::Malformed)
    );
    let big = vec![b' '; MAX_CLI_STDOUT_BYTES + 1];
    assert_eq!(parse_envelope(&big, true), Err(Failure::Overflow));
}

#[test]
fn json_depth_counts_nesting_outside_strings() {
    assert!(json_depth_within(br#"{"a":"[[[[[[[[\"]]"}"#, 1));
    assert!(json_depth_within(b"[[1]]", 2));
    assert!(!json_depth_within(b"[[[1]]]", 2));
}

#[test]
fn arguments_and_urls_are_validated() {
    assert!(arg_ok("--json") && !arg_ok("") && !arg_ok("a\u{0}b") && !arg_ok("a\nb"));
    assert!(!arg_ok(&"x".repeat(MAX_ARG_BYTES + 1)));
    assert!(positional_ok("https://a.example/") && !positional_ok("--help"));
    assert_eq!(
        cli_url("https://Example.com").as_deref(),
        Some("https://example.com/")
    );
    assert_eq!(cli_url("about:blank").as_deref(), Some("about:blank"));
    for bad in [
        "ftp://a.example/",
        "https://u@a.example/",
        "https://a.example/ x",
        "-x",
        "chrome://settings/",
        "file:///etc/passwd",
        "https://vault.bitwarden.com/",
        "https://0x7f.0.0.1/",
    ] {
        assert_eq!(cli_url(bad), None, "{bad}");
    }
    assert_eq!(
        cli_url("localhost:3000").as_deref(),
        Some("http://localhost:3000/")
    );
    assert_eq!(build_args("info", Some("-t"), None), None);
    assert_eq!(build_args("open", None, Some("-x")), None);
    assert!(engine_tab_id_ok("tab_1:2") && !engine_tab_id_ok(".t") && !engine_tab_id_ok("t 1"));
}

#[test]
fn only_the_allowed_basename_is_found_in_safe_folders() {
    let dir = tempfile::tempdir().unwrap();
    let name = if cfg!(windows) { "ego.exe" } else { "ego" };
    let exe = dir.path().join(name);
    std::fs::write(&exe, b"").unwrap();
    std::fs::write(dir.path().join("sh"), b"").unwrap();
    let here = || vec![dir.path().to_path_buf()];
    for bad in [
        "",
        "..",
        "../ego",
        "/usr/bin/ego",
        "bin/ego",
        "-ego",
        "ego\u{0}",
        "sh",
    ] {
        assert_eq!(locate_in(here(), bad), None, "{bad:?}");
    }
    let not_a_file = tempfile::tempdir().unwrap();
    std::fs::create_dir(not_a_file.path().join(name)).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(locate_in(here(), "ego"), None, "not executable");
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let dirs = vec![
        PathBuf::from("relative"),
        dir.path().join("sub").join(".."),
        not_a_file.path().to_path_buf(),
        dir.path().to_path_buf(),
    ];
    assert_eq!(locate_in(dirs, "ego"), Some(exe));
}

#[tokio::test]
async fn output_is_collected_within_its_caps() {
    let out = collect_output(
        &br#"{"ok":true}"#[..],
        &b"warn"[..],
        async { Ok(true) },
        soon(),
    )
    .await;
    assert_eq!(
        out,
        Ok(CliOutput {
            success: true,
            stdout: br#"{"ok":true}"#.to_vec()
        })
    );
    let out = collect_output(
        tokio::io::repeat(b'x'),
        &b""[..],
        async { Ok(true) },
        soon(),
    )
    .await;
    assert_eq!(out, Err(CliRunError::OutputTooLarge));
    let out = collect_output(
        &b""[..],
        tokio::io::repeat(b'x'),
        async { Ok(true) },
        soon(),
    )
    .await;
    assert_eq!(
        out,
        Err(CliRunError::OutputTooLarge),
        "stderr is capped too"
    );
    let exact = vec![b'x'; MAX_CLI_STDERR_BYTES];
    let out = collect_output(&b"{}"[..], &exact[..], async { Ok(false) }, soon()).await;
    assert_eq!(out.map(|o| o.success), Ok(false));
}

#[tokio::test(start_paused = true)]
async fn a_process_that_never_finishes_times_out() {
    // The write half stays open, so stdout never ends; paused time reaches the deadline.
    let (_writer, reader) = tokio::io::duplex(64);
    let deadline = Instant::now() + Duration::from_secs(2);
    let out = collect_output(reader, &b""[..], async { Ok(true) }, deadline).await;
    assert_eq!(out, Err(CliRunError::Timeout));
}

#[tokio::test]
async fn every_result_must_report_a_plain_allowed_page_or_the_tab_is_closed() {
    // back onto a file page, a status with no url, a reload onto a browser page, a read onto a
    // tier A vault: each closes and forgets the tab and returns no title or text.
    let cases: [(&str, Value, ScreenTabRefusalReason); 4] = [
        (
            "history",
            json!({"ok": true, "url": "file:///etc/passwd", "title": "T", "moved": true}),
            ScreenTabRefusalReason::RestrictedUrl,
        ),
        (
            "status",
            json!({"ok": true, "title": "T"}),
            ScreenTabRefusalReason::RestrictedUrl,
        ),
        (
            "reload",
            json!({"ok": true, "url": "chrome://settings/", "title": "T"}),
            ScreenTabRefusalReason::RestrictedUrl,
        ),
        (
            "read_page",
            json!({"ok": true, "url": "https://vault.bitwarden.com/", "text": "secret"}),
            ScreenTabRefusalReason::RestrictedUrl,
        ),
    ];
    for (op, reply, reason) in cases {
        let landed = reply.clone();
        let runner = FakeRunner::new(Box::new(move |args| match args[0].as_str() {
            "open" | "close" => healthy(args),
            _ => answer(landed.clone()),
        }));
        let engine = engine_with(runner.clone());
        let tab = open_tab(&engine).await;
        let extra = if op == "history" {
            json!({"direction": "back"})
        } else {
            json!({})
        };
        let sent = engine.send(&key(), on_tab(op, &tab, extra), soon()).await;
        assert_eq!(refusal(&sent), Some(reason), "{op}: {sent:?}");
        assert_eq!(
            runner.verbs().last().map(String::as_str),
            Some("close"),
            "{op}"
        );
        assert!(engine.tabs().is_empty(), "{op}: forgotten");
    }
}

#[tokio::test]
async fn page_text_reaches_the_agent_only_from_read_page() {
    let runner = FakeRunner::new(Box::new(|args| match args[0].as_str() {
        "open" => healthy(args),
        _ => answer(
            json!({"ok": true, "url": "https://example.com/", "title": "T", "text": "body", "moved": true}),
        ),
    }));
    let engine = engine_with(runner);
    let tab = open_tab(&engine).await;
    for (op, extra) in [
        ("reload", json!({})),
        ("history", json!({"direction": "forward"})),
        ("status", json!({})),
    ] {
        let value = ok_value(engine.send(&key(), on_tab(op, &tab, extra), soon()).await);
        assert!(value.get("text").is_none(), "{op}: {value}");
        assert_eq!(value["title"], "T");
    }
    let value = ok_value(
        engine
            .send(&key(), on_tab("read_page", &tab, json!({})), soon())
            .await,
    );
    assert_eq!(value["text"], "body");
}

#[tokio::test]
async fn concurrent_opens_never_pass_the_tab_cap() {
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let runner = FakeRunner::gated(Box::new(healthy), gate.clone());
    let mut engine = engine_with(runner.clone());
    engine.max_tabs = 2;
    let release = async {
        // Every open below is polled (and holds or is refused a slot) before any CLI answers.
        tokio::task::yield_now().await;
        gate.add_permits(16);
    };
    let thread = key();
    let (a, b, c, ()) = tokio::join!(
        engine.send(&thread, open("https://example.com/"), soon()),
        engine.send(&thread, open("https://example.com/"), soon()),
        engine.send(&thread, open("https://example.com/"), soon()),
        release,
    );
    let limited = [&a, &b, &c]
        .iter()
        .filter(|s| refusal(s) == Some(ScreenTabRefusalReason::TabLimit))
        .count();
    assert_eq!(limited, 1, "{a:?} {b:?} {c:?}");
    assert_eq!(engine.tabs().len(), 2);
    assert_eq!(runner.verbs(), ["open", "open"]);
    assert_eq!(engine.opening.load(Ordering::SeqCst), 0, "slots released");
    let full = engine
        .send(&key(), open("https://example.com/"), soon())
        .await;
    assert_eq!(refusal(&full), Some(ScreenTabRefusalReason::TabLimit));
}

#[tokio::test]
async fn a_failed_open_releases_its_slot() {
    let runner = FakeRunner::new(Box::new(|_| Err(CliRunError::SpawnFailed)));
    let mut engine = engine_with(runner);
    engine.max_tabs = 1;
    for _ in 0..3 {
        let sent = engine
            .send(&key(), open("https://example.com/"), soon())
            .await;
        assert_eq!(refusal(&sent), Some(ScreenTabRefusalReason::Unavailable));
    }
    assert_eq!(engine.opening.load(Ordering::SeqCst), 0);
}
