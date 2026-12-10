//! Helper protocol, deadline, crash recovery, environment and lifecycle tests against mock helpers.

use super::tests::*;
use super::*;
use goat2_contracts::screen_relay::{ScreenRelaySelector, ScreenTabTarget};
use std::fs;
use tempfile::TempDir;

#[tokio::test]
async fn full_protocol_round_trip_open_observe_click_close_shutdown() {
    let dir = TempDir::new().unwrap();
    let script = write_mock_script(&dir, "full.js", FULL_MOCK_SCRIPT);
    let fake_browser = write_fake_browser_file(&dir);
    let client = BrowserHelperClient::new(make_config(script, Some(fake_browser)));
    let thread_key = ScreenRelayThreadKey::new("env:thread-42").unwrap();

    // 1. open
    let opened_tab = match client
        .send(&thread_key, open_req("https://example.org/app"), soon())
        .await
    {
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: Some(tab),
            value: Some(val),
            receipt: Some(receipt),
            ..
        }) => {
            assert_eq!(tab.thread_id.as_str(), "env:thread-42");
            assert_eq!(tab.tab_id.as_str(), "tab-1");
            assert!(val.as_value()["budgetMs"].as_u64().unwrap_or(0) >= 1);
            assert!(val.as_value()["deadlineAtMs"].as_u64().unwrap_or(0) > 0);
            let req_id_str = val.as_value()["requestId"].as_str().unwrap();
            assert!(ScreenRelayRequestId::new(req_id_str).is_some());
            assert_eq!(receipt.request_id.as_str(), req_id_str);
            assert!(req_id_str.ends_with("-1:1"), "unexpected id: {req_id_str}");
            tab
        }
        other => panic!("open failed: {other:?}"),
    };

    // 2. observe
    match client
        .send(
            &thread_key,
            ScreenTabRequest::Observe {
                interactive_only: None,
                full_page: None,
                scope: None,
                query: None,
                tab_ref: opened_tab.clone(),
                limits: None,
            },
            soon(),
        )
        .await
    {
        TabSend::Answered(ScreenTabOutcome::Ok {
            value: Some(val), ..
        }) => {
            assert_eq!(val.as_value()["title"], "Example Page");
        }
        other => panic!("observe failed: {other:?}"),
    }

    // 3. click
    match client
        .send(
            &thread_key,
            ScreenTabRequest::Click {
                checked: None,
                timeout_ms: None,
                tab_ref: opened_tab.clone(),
                target: ScreenTabTarget::Selector {
                    selector: ScreenRelaySelector::new("button.go").unwrap(),
                },
                button: None,
                count: None,
                modifiers: None,
            },
            soon(),
        )
        .await
    {
        TabSend::Answered(ScreenTabOutcome::Ok {
            value: Some(val),
            receipt: Some(_),
            ..
        }) => {
            assert_eq!(val.as_value()["clicked"], true);
        }
        other => panic!("click failed: {other:?}"),
    }

    // 4. close
    match client
        .send(
            &thread_key,
            ScreenTabRequest::Close {
                tab_ref: opened_tab,
            },
            soon(),
        )
        .await
    {
        TabSend::Answered(ScreenTabOutcome::Ok {
            receipt: Some(_), ..
        }) => {}
        other => panic!("close failed: {other:?}"),
    }

    // 5. probe & shutdown
    assert_eq!(client.probe(soon()).await, BrowserHelperReadiness::Ready);
    client.shutdown().await;
}

#[tokio::test]
async fn browser_not_installed_truthful_refusal_without_crashing_host() {
    let dir = TempDir::new().unwrap();
    let script = write_mock_script(
        &dir,
        "no_browser.js",
        r#"
const readline = require("readline");
const EPOCH = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
function send(msg) { process.stdout.write(JSON.stringify(msg) + "\n"); }
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  if (req.method === "initialize") {
    send({ id: req.id, result: { protocol: 1, epoch: EPOCH, browserAvailable: false } });
  } else if (req.method === "probe") {
    send({ id: req.id, result: { browserAvailable: false } });
  } else if (req.method === "tab_request") {
    send({
      id: req.id,
      result: {
        outcome: { kind: "refused", reason: "unavailable" },
      },
    });
  } else if (req.method === "shutdown") {
    send({ id: req.id, result: { ok: true } });
    process.exit(0);
  }
});
"#,
    );
    let fake_browser = write_fake_browser_file(&dir);
    // Even if the file probe initially saw a file, initialize/probe is authoritative.
    let client = BrowserHelperClient::new(make_config(script, Some(fake_browser)));
    assert_eq!(
        client.probe(soon()).await,
        BrowserHelperReadiness::BrowserNotInstalled
    );
    assert_eq!(
        client.readiness(),
        BrowserHelperReadiness::BrowserNotInstalled
    );

    let thread_key = ScreenRelayThreadKey::new("env:t1").unwrap();
    let outcome = client
        .send(&thread_key, open_req("https://example.com"), soon())
        .await;
    assert!(matches!(
        outcome,
        TabSend::Answered(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::Unavailable,
            receipt: None,
        })
    ));
    client.shutdown().await;
}

#[tokio::test]
async fn crash_recovery_returns_no_answer_then_respawns_fresh_generation() {
    let dir = TempDir::new().unwrap();
    let counter_path = dir.path().join("gen_count.txt");
    let script = write_mock_script(
        &dir,
        "crash_once.js",
        r#"
const fs = require("fs");
const readline = require("readline");
const counterFile = process.argv[2];
let run = 0;
if (fs.existsSync(counterFile)) {
  run = parseInt(fs.readFileSync(counterFile, "utf8"), 10) || 0;
}
run += 1;
fs.writeFileSync(counterFile, String(run));

const EPOCH = run === 1
  ? "11111111111111111111111111111111"
  : "22222222222222222222222222222222";

function send(msg) { process.stdout.write(JSON.stringify(msg) + "\n"); }
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  if (req.method === "initialize") {
    send({ id: req.id, result: { protocol: 1, epoch: EPOCH, browserAvailable: true } });
  } else if (req.method === "tab_request") {
    if (run === 1) {
      // Crash after receiving the written request.
      process.exit(1);
    }
    send({
      id: req.id,
      result: {
        outcome: {
          kind: "ok",
          tabRef: { threadId: req.params.threadKey, tabId: "recovered-tab", generation: 1 },
          value: { run, requestId: req.params.requestId },
          truncated: false,
          receipt: { kind: "dispatched", requestId: req.params.requestId },
        },
      },
    });
  } else if (req.method === "shutdown") {
    send({ id: req.id, result: { ok: true } });
    process.exit(0);
  }
});
"#,
    );
    let fake_browser = write_fake_browser_file(&dir);
    let mut cfg = make_config(script, Some(fake_browser));
    cfg.args.push(counter_path.clone().into_os_string());
    let client = BrowserHelperClient::new(cfg);
    let thread_key = ScreenRelayThreadKey::new("env:crash-test").unwrap();

    // Request 1 crashes helper after frame is written -> NoAnswer.
    let first = client
        .send(&thread_key, open_req("https://first.test"), soon())
        .await;
    assert!(
        matches!(first, TabSend::NoAnswer),
        "expected NoAnswer on crash, got {first:?}"
    );

    // Request 2 transparently respawns generation 2 and succeeds.
    let second = client
        .send(&thread_key, open_req("https://second.test"), soon())
        .await;
    match second {
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: Some(tab),
            value: Some(val),
            ..
        }) => {
            assert_eq!(tab.tab_id.as_str(), "recovered-tab");
            assert_eq!(val.as_value()["run"], 2);
            let req_id = val.as_value()["requestId"].as_str().unwrap();
            assert!(req_id.starts_with("22222222222222222222222222222222.host"));
            assert!(req_id.ends_with("-2:1"), "expected gen 2 seq 1: {req_id}");
        }
        other => panic!("expected respawned Ok, got {other:?}"),
    }
    client.shutdown().await;
}

#[tokio::test]
async fn deadline_expiry_distinguishes_not_sent_and_no_answer() {
    let dir = TempDir::new().unwrap();
    let received_marker = dir.path().join("slow-received");
    let script = write_mock_script(
        &dir,
        "slow.js",
        r#"
const fs = require("fs");
const readline = require("readline");
const receivedMarker = process.argv[2] || "";
const EPOCH = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
function send(msg) { process.stdout.write(JSON.stringify(msg) + "\n"); }
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  if (req.method === "initialize") {
    send({ id: req.id, result: { protocol: 1, epoch: EPOCH, browserAvailable: true } });
  } else if (req.method === "tab_request") {
    if (req.params.request.url === "https://slow.test") {
      if (receivedMarker) {
        fs.writeFileSync(receivedMarker, "received");
      }
      // discipline-allow: test-fixed-sleep the mock delays its reply on purpose so the call outlives its deadline after write admission (moved unchanged from browser_helper.rs)
      setTimeout(() => {
        send({
          id: req.id,
          result: {
            outcome: { kind: "ok", truncated: false },
          },
        });
      }, 5000);
    } else {
      send({
        id: req.id,
        result: {
          outcome: {
            kind: "ok",
            value: { fast: true },
            truncated: false,
            receipt: { kind: "dispatched", requestId: req.params.requestId },
          },
        },
      });
    }
  } else if (req.method === "shutdown") {
    send({ id: req.id, result: { ok: true } });
    process.exit(0);
  }
});
"#,
    );
    let fake_browser = write_fake_browser_file(&dir);
    let mut cfg = make_config(script, Some(fake_browser));
    cfg.args.push(received_marker.clone().into_os_string());
    let client = BrowserHelperClient::new(cfg);
    let thread_key = ScreenRelayThreadKey::new("env:deadline").unwrap();

    // Already-expired deadline before spawning -> NotSent immediately.
    let expired = Instant::now() - Duration::from_millis(5);
    assert!(matches!(
        client
            .send(&thread_key, open_req("https://never.test"), expired)
            .await,
        TabSend::NotSent
    ));

    // AGENTS.md fake-child rule: prove the child is spawned, initialized, and responding
    // with a generous deadline BEFORE arming the short deadline under test.
    let warmup = client
        .send(
            &thread_key,
            open_req("https://warmup.test"),
            Instant::now() + Duration::from_secs(10),
        )
        .await;
    assert!(
        matches!(warmup, TabSend::Answered(ScreenTabOutcome::Ok { .. })),
        "warmup call must prove helper is running: {warmup:?}"
    );

    // Now arm a generous 400ms deadline against the slow operation -> frame is written and
    // received by the warm child, then times out before the 5s reply -> NoAnswer.
    let slow = client
        .send(
            &thread_key,
            open_req("https://slow.test"),
            Instant::now() + Duration::from_millis(400),
        )
        .await;
    let marker_wait_until = Instant::now() + Duration::from_secs(2);
    while !received_marker.exists() && Instant::now() < marker_wait_until {
        // discipline-allow: test-fixed-sleep bounded poll (2 s max) until the condition holds (moved unchanged from browser_helper.rs)
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        received_marker.exists(),
        "slow helper must have received the written frame"
    );
    assert!(
        matches!(slow, TabSend::NoAnswer),
        "written slow call past deadline must return NoAnswer, got {slow:?}"
    );

    // Already-expired deadline while child is warm -> NotSent.
    let expired_warm = Instant::now() - Duration::from_millis(1);
    assert!(matches!(
        client
            .send(&thread_key, open_req("https://never2.test"), expired_warm)
            .await,
        TabSend::NotSent
    ));

    // Subsequent fast call still succeeds on the same healthy generation (late reply ignored).
    let after = client
        .send(&thread_key, open_req("https://after.test"), soon())
        .await;
    assert!(matches!(
        after,
        TabSend::Answered(ScreenTabOutcome::Ok { .. })
    ));

    client.shutdown().await;
}

#[tokio::test]
async fn receipt_request_id_mismatch_becomes_unknown_not_in_ledger() {
    let dir = TempDir::new().unwrap();
    let script = write_mock_script(
        &dir,
        "bad_receipt.js",
        r#"
const readline = require("readline");
const EPOCH = "cccccccccccccccccccccccccccccccc";
function send(msg) { process.stdout.write(JSON.stringify(msg) + "\n"); }
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  if (req.method === "initialize") {
    send({ id: req.id, result: { protocol: 1, epoch: EPOCH, browserAvailable: true } });
  } else if (req.method === "tab_request") {
    send({
      id: req.id,
      result: {
        outcome: {
          kind: "ok",
          truncated: false,
          receipt: {
            kind: "dispatched",
            requestId: "cccccccccccccccccccccccccccccccc.host0000000000000000-99:999"
          }
        }
      }
    });
  } else if (req.method === "shutdown") {
    send({ id: req.id, result: { ok: true } });
    process.exit(0);
  }
});
"#,
    );
    let fake_browser = write_fake_browser_file(&dir);
    let client = BrowserHelperClient::new(make_config(script, Some(fake_browser)));
    let thread_key = ScreenRelayThreadKey::new("env:receipt").unwrap();

    let outcome = client
        .send(&thread_key, open_req("https://example.com"), soon())
        .await;
    assert!(matches!(
        outcome,
        TabSend::Answered(ScreenTabOutcome::Unknown {
            reason: ScreenTabUnknownReason::NotInLedger,
        })
    ));
    client.shutdown().await;
}

#[tokio::test]
async fn child_environment_is_allowlisted_and_never_leaks_host_token() {
    let dir = TempDir::new().unwrap();
    let script = write_mock_script(
        &dir,
        "check_env.js",
        r#"
const readline = require("readline");
const EPOCH = "dddddddddddddddddddddddddddddddd";
function send(msg) { process.stdout.write(JSON.stringify(msg) + "\n"); }
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  if (req.method === "initialize") {
    send({ id: req.id, result: { protocol: 1, epoch: EPOCH, browserAvailable: true } });
  } else if (req.method === "tab_request") {
    send({
      id: req.id,
      result: {
        outcome: {
          kind: "ok",
          value: {
            hasHostToken: Object.prototype.hasOwnProperty.call(process.env, "GOAT2_HOST_TOKEN"),
            hasCargoManifestDir: Object.prototype.hasOwnProperty.call(process.env, "CARGO_MANIFEST_DIR"),
            hasExecutable: Object.prototype.hasOwnProperty.call(process.env, "GOAT2_BROWSER_HELPER_EXECUTABLE"),
            runAsNode: process.env.ELECTRON_RUN_AS_NODE || null,
          },
          truncated: false,
          receipt: { kind: "dispatched", requestId: req.params.requestId },
        },
      },
    });
  } else if (req.method === "shutdown") {
    send({ id: req.id, result: { ok: true } });
    process.exit(0);
  }
});
"#,
    );
    let fake_browser = write_fake_browser_file(&dir);
    let cfg = make_config(script, Some(fake_browser.clone()));
    let client = BrowserHelperClient::new(cfg);

    // 1. Builder-level check with a simulated parent env containing GOAT2_HOST_TOKEN.
    let mut fake_parent_env: HashMap<&str, OsString> = HashMap::new();
    fake_parent_env.insert("PATH", OsString::from("/usr/bin"));
    fake_parent_env.insert("HOME", OsString::from("/tmp/home"));
    fake_parent_env.insert("GOAT2_HOST_TOKEN", OsString::from("canary-host-secret"));
    fake_parent_env.insert("AWS_SECRET_ACCESS_KEY", OsString::from("canary-aws-secret"));
    let cmd = client
        .inner
        .build_std_command_with_env(|k| fake_parent_env.get(k).cloned());
    let env_keys: Vec<String> = cmd
        .get_envs()
        .filter_map(|(k, v)| v.map(|_| k.to_string_lossy().into_owned()))
        .collect();
    assert!(env_keys.iter().any(|k| k == "PATH"));
    assert!(env_keys.iter().any(|k| k == "HOME"));
    assert!(env_keys.iter().any(|k| k == ENV_BROWSER_HELPER_EXECUTABLE));
    assert!(!env_keys.iter().any(|k| k == "GOAT2_HOST_TOKEN"));
    assert!(!env_keys.iter().any(|k| k == "AWS_SECRET_ACCESS_KEY"));
    assert!(!env_keys.iter().any(|k| k == "ELECTRON_RUN_AS_NODE"));

    // 2. Live child process check: no GOAT2_HOST_TOKEN and no ambient Cargo env vars.
    let thread_key = ScreenRelayThreadKey::new("env:iso").unwrap();
    match client
        .send(&thread_key, open_req("https://env.test"), soon())
        .await
    {
        TabSend::Answered(ScreenTabOutcome::Ok {
            value: Some(val), ..
        }) => {
            assert_eq!(val.as_value()["hasHostToken"], false);
            assert_eq!(val.as_value()["hasCargoManifestDir"], false);
            assert_eq!(val.as_value()["hasExecutable"], true);
            assert_eq!(val.as_value()["runAsNode"], Value::Null);
        }
        other => panic!("unexpected env check outcome: {other:?}"),
    }
    client.shutdown().await;
}

// goat2_server_full_archive: a headless install (no variables, no Node on PATH) runs the browser helper on the
// Node the server archive ships beside goat2-host.
// PERF-P1-04 review: the heap ceiling now leads the arguments; the entry check must still look at the entry.

#[tokio::test]
async fn shutdown_sets_closed_and_prevents_late_respawn() {
    let dir = TempDir::new().unwrap();
    let count_script = write_mock_script(
        &dir,
        "count_spawn.js",
        r#"
const fs = require("fs");
const readline = require("readline");
const countFile = process.argv[2];
let count = 0;
if (fs.existsSync(countFile)) {
  count = parseInt(fs.readFileSync(countFile, "utf8"), 10) || 0;
}
count += 1;
fs.writeFileSync(countFile, String(count));
const EPOCH = "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
function send(msg) { process.stdout.write(JSON.stringify(msg) + "\n"); }
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  if (req.method === "initialize") {
    send({ id: req.id, result: { protocol: 1, epoch: EPOCH, browserAvailable: true } });
  } else if (req.method === "probe") {
    send({ id: req.id, result: { browserAvailable: true } });
  } else if (req.method === "tab_request") {
    send({
      id: req.id,
      result: {
        outcome: {
          kind: "ok",
          tabRef: { threadId: req.params.threadKey, tabId: "tab-1", generation: 1 },
          truncated: false,
          receipt: { kind: "dispatched", requestId: req.params.requestId },
        },
      },
    });
  } else if (req.method === "shutdown") {
    send({ id: req.id, result: { ok: true } });
    rl.close();
    process.exit(0);
  }
});
"#,
    );
    let fake_browser = write_fake_browser_file(&dir);
    let thread_key = ScreenRelayThreadKey::new("env:closed").unwrap();

    // 1. Shutdown before any spawn permanently blocks spawning.
    let never_spawned_count = dir.path().join("count_before.txt");
    let mut cfg1 = make_config(count_script.clone(), Some(fake_browser.clone()));
    cfg1.args.push(never_spawned_count.clone().into_os_string());
    let client1 = BrowserHelperClient::new(cfg1);
    assert_eq!(client1.readiness(), BrowserHelperReadiness::Ready);
    client1.shutdown().await;
    assert!(client1.is_closed());
    assert_eq!(
        client1.readiness(),
        BrowserHelperReadiness::HelperUnavailable
    );
    assert_eq!(
        client1.probe(soon()).await,
        BrowserHelperReadiness::HelperUnavailable
    );
    assert!(matches!(
        client1
            .send(&thread_key, open_req("https://closed1.test"), soon())
            .await,
        TabSend::Unavailable
    ));
    assert!(
        !never_spawned_count.exists(),
        "shutdown client must never spawn a child process"
    );

    // 2. Shutdown after active use stops the child and prevents any late respawn.
    let active_count = dir.path().join("count_after.txt");
    let mut cfg2 = make_config(count_script, Some(fake_browser));
    cfg2.args.push(active_count.clone().into_os_string());
    let client2 = BrowserHelperClient::new(cfg2);
    let first = client2
        .send(&thread_key, open_req("https://alive.test"), soon())
        .await;
    assert!(matches!(
        first,
        TabSend::Answered(ScreenTabOutcome::Ok { .. })
    ));
    assert_eq!(fs::read_to_string(&active_count).unwrap().trim(), "1");

    client2.shutdown().await;
    assert!(client2.is_closed());
    assert_eq!(
        client2.readiness(),
        BrowserHelperReadiness::HelperUnavailable
    );
    assert_eq!(
        client2.probe(soon()).await,
        BrowserHelperReadiness::HelperUnavailable
    );
    assert!(matches!(
        client2
            .send(&thread_key, open_req("https://closed2.test"), soon())
            .await,
        TabSend::Unavailable
    ));
    assert_eq!(
        fs::read_to_string(&active_count).unwrap().trim(),
        "1",
        "closed client must never respawn a second generation"
    );
}

#[tokio::test]
async fn init_failure_sets_backoff_and_truthful_readiness() {
    let dir = TempDir::new().unwrap();
    let count_file = dir.path().join("init_spawn_count.txt");
    let fail_flag = dir.path().join("fail_init.flag");
    fs::write(&fail_flag, "fail").unwrap();

    let script = write_mock_script(
        &dir,
        "flaky_init.js",
        r#"
const fs = require("fs");
const readline = require("readline");
const countFile = process.argv[2];
const failFlag = process.argv[3];
let count = 0;
if (fs.existsSync(countFile)) {
  count = parseInt(fs.readFileSync(countFile, "utf8"), 10) || 0;
}
count += 1;
fs.writeFileSync(countFile, String(count));
if (fs.existsSync(failFlag)) {
  process.exit(1);
}
const EPOCH = "ffffffffffffffffffffffffffffffff";
function send(msg) { process.stdout.write(JSON.stringify(msg) + "\n"); }
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  if (req.method === "initialize") {
    send({ id: req.id, result: { protocol: 1, epoch: EPOCH, browserAvailable: true } });
  } else if (req.method === "tab_request") {
    send({
      id: req.id,
      result: {
        outcome: {
          kind: "ok",
          tabRef: { threadId: req.params.threadKey, tabId: "recovered-init", generation: 1 },
          truncated: false,
          receipt: { kind: "dispatched", requestId: req.params.requestId },
        },
      },
    });
  } else if (req.method === "shutdown") {
    send({ id: req.id, result: { ok: true } });
    rl.close();
    process.exit(0);
  }
});
"#,
    );
    let fake_browser = write_fake_browser_file(&dir);
    let mut cfg = make_config(script, Some(fake_browser));
    cfg.args.push(count_file.clone().into_os_string());
    cfg.args.push(fail_flag.clone().into_os_string());
    let client = BrowserHelperClient::new(cfg);
    // Use a long backoff while asserting suppression so CPU load cannot race expiry.
    client.set_init_failure_backoff(Duration::from_secs(30));
    let thread_key = ScreenRelayThreadKey::new("env:init-backoff").unwrap();

    // First attempt fails during startup -> Unavailable + truthful HelperUnavailable readiness.
    let failed = client
        .send(&thread_key, open_req("https://fail1.test"), soon())
        .await;
    assert!(matches!(failed, TabSend::Unavailable));
    assert_eq!(fs::read_to_string(&count_file).unwrap().trim(), "1");
    assert_eq!(
        client.readiness(),
        BrowserHelperReadiness::HelperUnavailable
    );

    // Immediate retry during backoff returns Unavailable without respawning Node.
    let suppressed = client
        .send(&thread_key, open_req("https://fail2.test"), soon())
        .await;
    assert!(matches!(suppressed, TabSend::Unavailable));
    assert_eq!(
        fs::read_to_string(&count_file).unwrap().trim(),
        "1",
        "backoff must prevent tight-loop respawning"
    );

    // Fix the helper script and shorten the active backoff deadline so expiry is fast.
    fs::remove_file(&fail_flag).unwrap();
    client.set_init_backoff_deadline_for_test(Instant::now() + Duration::from_millis(30));
    let wait_limit = Instant::now() + Duration::from_secs(2);
    while client.inner.is_init_backed_off() && Instant::now() < wait_limit {
        // discipline-allow: test-fixed-sleep bounded poll (2 s max) until the condition holds (moved unchanged from browser_helper.rs)
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(!client.inner.is_init_backed_off());

    // After backoff expires, the next call retries, succeeds, and restores Ready readiness.
    let recovered = client
        .send(&thread_key, open_req("https://recovered.test"), soon())
        .await;
    match recovered {
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: Some(tab), ..
        }) => {
            assert_eq!(tab.tab_id.as_str(), "recovered-init");
        }
        other => panic!("expected Ok after backoff expiry, got {other:?}"),
    }
    assert_eq!(fs::read_to_string(&count_file).unwrap().trim(), "2");
    assert_eq!(client.readiness(), BrowserHelperReadiness::Ready);

    client.shutdown().await;
}

#[tokio::test]
async fn tab_favicon_side_channel_frame_is_ingested_without_retiring_helper() {
    let dir = TempDir::new().unwrap();
    let mock_script = r#"
const readline = require("node:readline");
const EPOCH = "0123456789abcdef0123456789abcdef";
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  if (req.method === "initialize") {
    process.stdout.write(JSON.stringify({ id: req.id, result: { protocol: 1, epoch: EPOCH, browserAvailable: true } }) + "\n");
    return;
  }
  if (req.method === "probe") {
    process.stdout.write(JSON.stringify({ id: req.id, result: { browserAvailable: true } }) + "\n");
    return;
  }
  if (req.method === "tab_request") {
    const p = req.params;
    process.stdout.write(JSON.stringify({
      t: "tabFavicon",
      tabId: "tab-fav-1",
      origin: "https://example.org",
      dataUrl: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==",
    }) + "\n");
    process.stdout.write(JSON.stringify({
      id: req.id,
      result: {
        outcome: {
          kind: "ok",
          tabRef: { threadId: p.threadKey, tabId: "tab-fav-1", generation: 1 },
          receipt: { kind: "dispatched", requestId: p.requestId },
          value: { url: "https://example.org/docs", title: "Docs" },
          truncated: false,
        },
      },
    }) + "\n");
    return;
  }
  if (req.method === "shutdown") {
    process.stdout.write(JSON.stringify({ id: req.id, result: { ok: true } }) + "\n");
    process.exit(0);
  }
});
"#;
    let script = write_mock_script(&dir, "favicon.js", mock_script);
    let fake_browser = write_fake_browser_file(&dir);
    let client = BrowserHelperClient::new(make_config(script, Some(fake_browser)));
    let expected_hash = "a".repeat(64);
    let expected_for_cb = expected_hash.clone();
    client.set_surface_icon_store(Arc::new(move |data_url: &str| {
        assert!(data_url.starts_with("data:image/png;base64,"));
        Some(expected_for_cb.clone())
    }));

    let thread_key = ScreenRelayThreadKey::new("env:thread-fav").unwrap();
    let res = client
        .send(&thread_key, open_req("https://example.org/docs"), soon())
        .await;
    match res {
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: Some(tab), ..
        }) => {
            assert_eq!(tab.tab_id.as_str(), "tab-fav-1");
        }
        other => panic!("expected Ok after tabFavicon side-channel frame, got {other:?}"),
    }
    assert_eq!(
        client.favicon_hash_for_tab("tab-fav-1", "https://example.org"),
        Some(expected_hash)
    );
    assert_eq!(
        client.favicon_hash_for_tab("tab-fav-1", "https://other.example.org"),
        None
    );

    client.shutdown().await;
}
