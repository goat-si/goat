//! Integration tests for PRD Part 90 Wave 90-B (`G-06` live window-stack safety,
//! `H-08` surrogate-safe `<= 32` UTF-16 chunked typing, and PID-refcounted AX leases).

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{RunId, ThreadId};
use serde_json::{Value, json};

use super::*;
use crate::cua::desktop::frames::Rect;
use crate::cua::desktop::window_stack::{
    LiveWindowRecord, LiveWindowStackProbe, WindowStackProbeResult,
};
use crate::screen::app_port::{AppBinding, AppLimits};

#[derive(Default)]
struct AlwaysAllowDesk;

#[async_trait]
impl ApprovalDesk for AlwaysAllowDesk {
    fn audit(&self, _: &crate::cua::audit_log::Record) -> std::io::Result<()> {
        Ok(())
    }
    async fn full_access(&self, _: &ThreadId) -> bool {
        false
    }
    async fn active_run_full_access(&self, _: &ThreadId) -> Option<bool> {
        None
    }
    async fn ask(&self, _: &ThreadId, _: &RunId, _: &str) -> Result<(), ()> {
        Ok(())
    }
    async fn answer(&self, _: &ThreadId, _: &RunId, _: &str) -> Option<AppAnswer> {
        Some(AppAnswer::AlwaysAllow)
    }
    async fn foreground_allowed(&self, _: &ThreadId, _: &RunId) -> bool {
        true
    }
    async fn foreground_denied(&self, _: &ThreadId, _: &RunId) -> bool {
        false
    }
    async fn thread_mentioned_app(&self, _: &ThreadId, _: &str) -> bool {
        true
    }
    async fn ask_resume(&self, _: &ThreadId, _: &RunId, _: i64) -> Result<(), ()> {
        Ok(())
    }
    async fn resumed(&self, _: &ThreadId, _: &RunId, _: i64) -> bool {
        false
    }
    async fn run_active(&self, _: &ThreadId) -> bool {
        true
    }
    async fn always_allowed(&self, _: &ThreadId, _: &str) -> bool {
        true
    }
    async fn person_started(&self, _: &ThreadId, _: &RunId) -> bool {
        true
    }
    fn take_revocations(&self) -> Vec<(ThreadId, String)> {
        Vec::new()
    }
    async fn ask_permissions(
        &self,
        _: &ThreadId,
        _: &RunId,
        _: &str,
        _: &[&'static str],
    ) -> Result<(), ()> {
        Ok(())
    }
    async fn permissions_declined(&self, _: &ThreadId, _: &RunId) -> bool {
        false
    }
    async fn close_permissions(&self, _: &ThreadId, _: &RunId) {}
}

struct SequenceProbe {
    snapshots: Vec<WindowStackProbeResult>,
    cursor: AtomicUsize,
}

impl SequenceProbe {
    fn fixed(windows: Vec<LiveWindowRecord>) -> Arc<Self> {
        Arc::new(Self {
            snapshots: vec![WindowStackProbeResult::Live(windows)],
            cursor: AtomicUsize::new(0),
        })
    }

    fn sequence(snapshots: Vec<WindowStackProbeResult>) -> Arc<Self> {
        Arc::new(Self {
            snapshots,
            cursor: AtomicUsize::new(0),
        })
    }
}

impl LiveWindowStackProbe for SequenceProbe {
    fn snapshot(&self) -> WindowStackProbeResult {
        let idx = self.cursor.fetch_add(1, Ordering::SeqCst);
        let clamped = idx.min(self.snapshots.len().saturating_sub(1));
        self.snapshots[clamped].clone()
    }
}

fn target_window() -> LiveWindowRecord {
    LiveWindowRecord {
        window_id: 7,
        pid: 42,
        bundle_id: Some("com.apple.TextEdit".into()),
        title: Some("Notes.txt".into()),
        title_readable: true,
        bounds: Rect {
            x: 0.0,
            y: 0.0,
            w: 500.0,
            h: 400.0,
        },
        layer: 0,
        z_order: 1,
        is_on_screen: true,
        alpha: 1.0,
        is_host_owned: false,
        is_goat_overlay: false,
    }
}

fn excluded_occluder() -> LiveWindowRecord {
    LiveWindowRecord {
        window_id: 99,
        pid: 9001,
        bundle_id: Some("com.1password.1password".into()),
        title: Some("Vault Secret Master Password".into()),
        title_readable: true,
        bounds: Rect {
            x: 0.0,
            y: 0.0,
            w: 300.0,
            h: 300.0,
        },
        layer: 0,
        z_order: 0,
        is_on_screen: true,
        alpha: 1.0,
        is_host_owned: false,
        is_goat_overlay: false,
    }
}

fn wave90b_ctx(binding: Option<AppBinding>) -> AppCallCtx {
    AppCallCtx {
        thread: ThreadId::new("thread-wave90b"),
        run_id: RunId::new("run-wave90b"),
        turn_id: "turn-wave90b".into(),
        cell_id: "cell-wave90b".into(),
        call_id: 1,
        binding,
        binding_hints: crate::screen::ScreenBindingHints::empty().clone(),
        target_ref: binding.map(|_| {
            json!({
                "id": "t-wave90b",
                "kind": "app",
                "environmentId": "e",
                "runId": "run-wave90b",
                "turnId": "turn-wave90b",
                "generation": 1
            })
        }),
        limits: AppLimits::default(),
        secret_requests: None,
        deadline: tokio::time::Instant::now() + Duration::from_secs(30),
    }
}

fn write_fake_driver(dir: &Path, log_path: &Path) -> PathBuf {
    let version = super::super::super::pin::DRIVER_VERSION;
    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, socket, sys, threading

LOG_PATH = {log_path:?}

def log_event(obj):
    with open(LOG_PATH, "a", encoding="utf-8") as f:
        f.write(json.dumps(obj, ensure_ascii=False) + "\n")
        f.flush()

def ok_result(structured):
    return {{
        "content": [{{"type": "text", "text": "ok"}}],
        "structuredContent": structured,
        "isError": False,
    }}

def proven_screenshot():
    # Off macOS a pixel click needs a screenshot whose window position the driver proved
    # (target_points refuses stale_reference without one): a 500x400 picture of window 7 at 1x.
    import base64, struct, zlib
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xffffffff)
    rows = b"".join(b"\x00" * 501 for _ in range(400))
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 500, 400, 8, 0, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")
    return {{
        "isError": False,
        "content": [
            {{"type": "text", "text": "window"}},
            {{"type": "image", "mimeType": "image/png", "data": base64.b64encode(png).decode("ascii")}},
        ],
        "structuredContent": {{
            "pid": 42,
            "window_id": 7,
            "window_title": "Notes.txt",
            "snapshot_id": "snap-w90b",
            "window_bounds": {{"x": 0, "y": 0, "width": 500, "height": 400}},
            "screenshot_width": 500,
            "screenshot_height": 400,
            "screenshot_scale": 1.0,
            "capture_id": "cap-w90b",
            "window_basis": {{"snapshot_id": "basis-w90b", "capture_width": 500, "capture_height": 400, "pid": 42, "window_id": 7}},
        }},
    }}

def handle_call(name, args):
    log_event({{"tool": name, "args": args}})
    if name == "get_window_state" and args.get("include_screenshot"):
        return proven_screenshot()
    if name == "set_agent_cursor_enabled":
        return ok_result({{"session": args.get("session", "goat-host"), "enabled": bool(args.get("enabled", True))}})
    if name == "bind_app":
        return ok_result({{
            "pid": 42,
            "window_id": 7,
            "bundle_id": "com.apple.TextEdit",
            "app_name": "TextEdit",
            "window_bounds": {{"x": 0, "y": 0, "width": 500, "height": 400}},
        }})
    if name == "list_apps":
        # The app row names the program, as the macOS driver's rows do: without it a Linux bind
        # identifies the window by /proc/42/exe and refuses this fixture's made-up pid (#5789).
        return ok_result({{
            "apps": [{{"pid": 42, "name": "TextEdit", "bundle_id": "com.apple.TextEdit"}}]
        }})
    if name == "list_windows":
        return ok_result({{
            "windows": [{{
                "pid": 42,
                "window_id": 7,
                "bundle_id": "com.apple.TextEdit",
                "app_name": "TextEdit",
                "title": "Notes.txt",
                "bounds": {{"x": 0, "y": 0, "width": 500, "height": 400}},
            }}]
        }})
    if name in ("click", "press_key"):
        return ok_result({{"effect": "confirmed"}})
    if name == "type_text":
        return ok_result({{"effect": "confirmed", "verified": True, "path": "ax"}})
    return ok_result({{}})

if "serve" in sys.argv and "--socket" in sys.argv:
    sock_path = sys.argv[sys.argv.index("--socket") + 1]
    stop_event = threading.Event()
    srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    srv.bind(sock_path)
    srv.listen(16)
    srv.settimeout(0.05)

    def watch_stdin():
        try:
            sys.stdin.read()
        finally:
            stop_event.set()

    threading.Thread(target=watch_stdin, daemon=True).start()
    try:
        while not stop_event.is_set():
            try:
                conn, _ = srv.accept()
            except socket.timeout:
                continue
            except OSError:
                break
            with conn:
                data = b""
                while b"\n" not in data:
                    chunk = conn.recv(65536)
                    if not chunk:
                        break
                    data += chunk
                if not data:
                    continue
                req = json.loads(data.decode("utf-8").strip())
                method = req.get("method")
                if method == "metadata":
                    resp = {{"ok": True, "result": {{"driver_version": "{version}", "embedded": True, "pid": os.getpid()}}}}
                elif method == "call":
                    resp = {{"ok": True, "result": handle_call(req.get("name") or "", req.get("args") or {{}})}}
                elif method == "turn_ended":
                    resp = {{"ok": True, "result": {{"handles_closed": True, "cursor_parked": True}}}}
                elif method == "shutdown":
                    resp = {{"ok": True, "result": {{"shutdown": True}}}}
                    conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
                    stop_event.set()
                    break
                else:
                    resp = {{"ok": True, "result": {{}}}}
                conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
    finally:
        srv.close()
        try:
            os.unlink(sock_path)
        except FileNotFoundError:
            pass
"#
    );
    let exe = dir.join("fake-wave90b-driver");
    std::fs::write(&exe, script).expect("write fake driver");
    let mut perms = std::fs::metadata(&exe).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&exe, perms).unwrap();
    exe
}

fn read_logged_calls(log_path: &Path) -> Vec<Value> {
    let Ok(raw) = std::fs::read_to_string(log_path) else {
        return Vec::new();
    };
    raw.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect()
}

fn setup_engine(dir: &Path) -> (CuaAppEngine, PathBuf) {
    let log = dir.join("calls.jsonl");
    let exe = write_fake_driver(dir, &log);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.join("cua"),
        helper: None,
    };
    let engine = CuaAppEngine::new(Some(launch), None, Arc::new(AlwaysAllowDesk));
    (engine, log)
}

/// Takes the screenshot whose proven basis the pixel clicks count in off macOS; macOS maps pixels
/// to window points without one, so its path stays as it was.
async fn prove_pixel_basis_off_mac(engine: &CuaAppEngine) {
    if cfg!(target_os = "macos") {
        return;
    }
    let mut ctx = wave90b_ctx(Some(AppBinding {
        pid: 42,
        window_id: 7,
    }));
    ctx.call_id = 100;
    let shot = engine
        .call(ctx, AppMethod::Screenshot, json!({}))
        .await
        .expect("screenshot with a proven window basis");
    assert!(shot.image.is_some(), "the capture delivered its picture");
}

#[tokio::test]
async fn window_stack_occlusion_refuses_click_not_sent_and_redacts_peer_metadata() {
    let dir = tempfile::Builder::new()
        .prefix("cua-w90b-occ-")
        .tempdir_in("/tmp")
        .unwrap();
    let (engine, log) = setup_engine(dir.path());
    engine
        .call(
            wave90b_ctx(None),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        )
        .await
        .expect("bind");

    engine.set_window_stack_probe(SequenceProbe::fixed(vec![
        excluded_occluder(),
        target_window(),
    ]));
    prove_pixel_basis_off_mac(&engine).await;

    let err = engine
        .call(
            wave90b_ctx(Some(AppBinding {
                pid: 42,
                window_id: 7,
            })),
            AppMethod::Click,
            json!({"x": 50, "y": 50}),
        )
        .await
        .expect_err("occluded click must fail closed before driver dispatch");

    assert_eq!(err.effect(), Effect::NotSent);
    assert_eq!(err.code(), "app_excluded");
    let msg = format!("{} {:?}", err.message(), err.next_step());
    assert!(!msg.contains("1Password"), "peer app leaked: {msg}");
    assert!(!msg.contains("Vault Secret"), "peer title leaked: {msg}");
    assert!(!msg.contains("9001"), "peer pid leaked: {msg}");

    let calls = read_logged_calls(&log);
    assert!(
        !calls.iter().any(|c| c["tool"] == "click"),
        "driver must not receive click when window-stack gate refuses: {calls:?}"
    );
}

#[tokio::test]
async fn chunked_type_text_splits_surrogate_pairs_under_32_utf16_and_strips_replace_after_chunk_zero()
 {
    let dir = tempfile::Builder::new()
        .prefix("cua-w90b-type-")
        .tempdir_in("/tmp")
        .unwrap();
    let (engine, log) = setup_engine(dir.path());
    engine
        .call(
            wave90b_ctx(None),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        )
        .await
        .expect("bind");
    engine.set_window_stack_probe(SequenceProbe::fixed(vec![target_window()]));

    // 31 ASCII + 2-UTF-16 emoji + CJK supplementary char + suffix -> > 32 UTF-16 units.
    let text = format!("{}🚀𠀀hello-world-chunk-2", "a".repeat(31));
    assert!(text.encode_utf16().count() > 32);

    let reply = engine
        .call(
            wave90b_ctx(Some(AppBinding {
                pid: 42,
                window_id: 7,
            })),
            AppMethod::TypeText,
            json!({"text": text, "replace": true}),
        )
        .await
        .expect("chunked type_text should succeed");
    assert_eq!(reply.effect, Effect::Started);

    let typed_calls: Vec<Value> = read_logged_calls(&log)
        .into_iter()
        .filter(|c| c["tool"] == "type_text")
        .collect();
    assert!(
        typed_calls.len() >= 2,
        "expected >= 2 chunks, got {typed_calls:?}"
    );
    assert_eq!(
        typed_calls[0]["args"]["replace"],
        json!(true),
        "chunk 0 must preserve replace: true"
    );
    for (idx, call) in typed_calls.iter().enumerate() {
        let chunk = call["args"]["text"].as_str().unwrap();
        let u16_len = chunk.encode_utf16().count();
        assert!(
            u16_len > 0 && u16_len <= 32,
            "chunk {idx} exceeded 32 UTF-16 units: {u16_len}"
        );
        if idx > 0 {
            assert!(
                call["args"].get("replace").is_none(),
                "chunk {idx} must NOT carry replace: true"
            );
        }
    }
    let reassembled: String = typed_calls
        .iter()
        .map(|c| c["args"]["text"].as_str().unwrap())
        .collect();
    assert_eq!(reassembled, text);
}

#[tokio::test]
async fn chunked_type_text_halts_with_effect_unknown_when_occluded_mid_stream() {
    let dir = tempfile::Builder::new()
        .prefix("cua-w90b-mid-")
        .tempdir_in("/tmp")
        .unwrap();
    let (engine, log) = setup_engine(dir.path());
    engine
        .call(
            wave90b_ctx(None),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        )
        .await
        .expect("bind");

    // Chunk 0 sees clean stack; chunk 1 sees an excluded window jump to front.
    engine.set_window_stack_probe(SequenceProbe::sequence(vec![
        WindowStackProbeResult::Live(vec![target_window()]),
        WindowStackProbeResult::Live(vec![excluded_occluder(), target_window()]),
    ]));

    let text = "x".repeat(80);
    let err = engine
        .call(
            wave90b_ctx(Some(AppBinding {
                pid: 42,
                window_id: 7,
            })),
            AppMethod::TypeText,
            json!({"text": text}),
        )
        .await
        .expect_err("mid-stream occlusion must halt chunked typing");

    assert_eq!(err.code(), "type_text_incomplete");
    assert_eq!(
        err.effect(),
        Effect::Unknown,
        "after chunk 0 landed, refusal must report Effect::Unknown"
    );

    let typed_calls: Vec<Value> = read_logged_calls(&log)
        .into_iter()
        .filter(|c| c["tool"] == "type_text")
        .collect();
    assert_eq!(
        typed_calls.len(),
        1,
        "chunk 1+ must NOT be sent after mid-stream occlusion"
    );
}

#[tokio::test]
async fn ax_pid_leases_reuse_warm_entries_and_force_release_on_emergency_stop() {
    let dir = tempfile::Builder::new()
        .prefix("cua-w90b-ax-")
        .tempdir_in("/tmp")
        .unwrap();
    let (engine, _log) = setup_engine(dir.path());
    engine
        .call(
            wave90b_ctx(None),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        )
        .await
        .expect("bind");
    engine.set_window_stack_probe(SequenceProbe::fixed(vec![target_window()]));
    prove_pixel_basis_off_mac(&engine).await;

    let bound = Some(AppBinding {
        pid: 42,
        window_id: 7,
    });
    engine
        .call(
            wave90b_ctx(bound),
            AppMethod::Click,
            json!({"x": 40, "y": 40}),
        )
        .await
        .expect("click 1");
    engine
        .call(
            wave90b_ctx(bound),
            AppMethod::Click,
            json!({"x": 45, "y": 45}),
        )
        .await
        .expect("click 2");

    let stats = engine.ax_pid_pool_stats();
    assert_eq!(stats.total_acquires, 2);
    assert!(
        stats.reuse_hits >= 1,
        "rapid consecutive CUA steps must reuse warm PID lease: {stats:?}"
    );
    assert_eq!(stats.active_pids + stats.pending_release_pids, 1);

    let _ = engine.emergency_stop_all("test_stop").await;
    let after = engine.ax_pid_pool_stats();
    assert_eq!(
        after.active_pids + after.pending_release_pids,
        0,
        "emergency_stop_all must force-release all delayed AX PID entries"
    );
}
