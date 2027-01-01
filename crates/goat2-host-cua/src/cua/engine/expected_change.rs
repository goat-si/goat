//! Prove dismissal by absence from a complete process window list. Reconfiguration requires
//! `committed: "committed"` on this write (ActionCommit::Committed confirms the edit ended with
//! the value in place). Otherwise keep the ambiguous driver result.

use super::*;
use crate::cua::desktop::expected_change::{
    COMMITTED_EVIDENCE, ExpectedChange, WINDOW_CLOSED_EVIDENCE, driver_committed_the_edit,
};
use crate::cua::desktop::window_closure::authoritative_ids;

/// Bounded settle intervals after an intentional dismissal whose window tears down asynchronously
/// (e.g., Windows 11 WinUI3 Notepad CloseButton returning UIA Invoke before HWND teardown).
const CLOSE_SETTLE_DELAYS_MS: [u64; 3] = [60, 120, 200];

impl CuaAppEngine {
    /// The evidence of the expected change when it happened; None means unproven (a read failed,
    /// came back incomplete, still lists the window, or the driver did not report a commit).
    pub(super) async fn prove_expected_change(
        &self,
        inner: &mut Inner,
        ctx: &AppCallCtx,
        change: ExpectedChange,
        reply: &Value,
        target: (u64, u64),
        before_window_ids: Option<&[u64]>,
    ) -> Result<Option<Vec<String>>, AppError> {
        let (pid, window_id) = target;
        if change == ExpectedChange::Reconfiguration {
            return Ok(
                driver_committed_the_edit(reply).then(|| vec![COMMITTED_EVIDENCE.to_owned()])
            );
        }
        let Ok(pid_i64) = i64::try_from(pid) else {
            return Ok(None);
        };
        for attempt in 0..=CLOSE_SETTLE_DELAYS_MS.len() {
            if attempt > 0 {
                let remaining = ctx
                    .deadline
                    .saturating_duration_since(tokio::time::Instant::now());
                if remaining < Duration::from_millis(50) {
                    break;
                }
                let delay = Duration::from_millis(CLOSE_SETTLE_DELAYS_MS[attempt - 1])
                    .min(remaining.saturating_sub(Duration::from_millis(25)));
                if !delay.is_zero() {
                    tokio::time::sleep(delay).await;
                }
            }
            if self.is_emergency_stopped() || self.pause().is_paused() {
                return Ok(None);
            }
            let Some(driver) = inner.driver.as_ref() else {
                return Ok(None);
            };
            if driver.is_connection_lost() {
                return Ok(None);
            }
            let generation = inner.generation.to_string();
            let listing = driver
                .call_envelope("list_windows", json!({"pid": pid}), ctx.deadline)
                .await;
            if driver_envelope_wedge_kind(&listing.envelope) == DriverWedgeKind::Immediate {
                inner.timeout_suspect = true;
            }
            let person_stopped = self.dispatch_embedded_daemon_signals(inner, &listing.envelope);
            Self::record_driver_call_outcome(inner, &listing.envelope);
            if is_driver_connection_lost(&listing.envelope)
                || inner
                    .driver
                    .as_ref()
                    .is_some_and(CuaDriver::is_connection_lost)
            {
                self.handle_driver_drop_locked(inner).await;
                return Ok(None);
            }
            if person_stopped {
                return Err(AppError::new(
                    "stopped_by_person",
                    "A person stopped computer use.",
                    Effect::Unknown,
                ));
            }
            if driver_error(&listing.envelope, Some("list_windows"), None).is_some()
                || inner.generation.to_string() != generation
            {
                return Ok(None);
            }
            let listed = driver_value(&listing.envelope);
            match window_closure(listed, pid_i64, window_id) {
                WindowClosure::Closed => return Ok(Some(vec![WINDOW_CLOSED_EVIDENCE.to_owned()])),
                WindowClosure::Unproven => return Ok(None),
                WindowClosure::Present => {
                    // Abort extra settle polls immediately if a new dialog (e.g. "Save changes?")
                    // appeared for this process while the bound window remained open. The other
                    // windows of the shared frame host are other apps.
                    let own_process = !crate::cua::windows_hosted::is_frame_host(pid);
                    let dialogs_since = before_window_ids.filter(|_| own_process);
                    let new_dialog_appeared = dialogs_since.is_some_and(|before| {
                        authoritative_ids(listed, pid_i64).is_some_and(|ids| {
                            ids.iter()
                                .any(|id| *id != window_id && !before.contains(id))
                        })
                    });
                    if new_dialog_appeared {
                        return Ok(None);
                    }
                }
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cua::engine::tests::{allow_desk, bound_ctx};
    use crate::cua::{manifest::capability_manifest, pin::DRIVER_VERSION};
    use rmcp::ServiceExt as _;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

    const NP_STATE: &str = r#"{"content":[{"type":"text","text":"ok"}],"isError":false,"structuredContent":{"pid":42,"window_id":7,"title":"Untitled - Notepad","snapshot_id":"s1","tree_markdown":"- [0] Window \"Untitled - Notepad\"\n  - [1] Button \"Close Tab\" [id=CloseButton]\n  - [2] Button \"Apply\"","elements":[{"element_index":0,"element_token":"t0","role":"Window","label":"Untitled - Notepad","frame":{"x":0,"y":0,"w":640,"h":480}},{"element_index":1,"element_token":"t1","parent_index":0,"role":"Button","label":"Close Tab","identifier":"CloseButton","actions":["invoke"],"frame":{"x":180,"y":8,"w":24,"h":24}},{"element_index":2,"element_token":"t2","parent_index":0,"role":"Button","label":"Apply","actions":["invoke"],"frame":{"x":20,"y":40,"w":60,"h":24}}]}}"#;

    #[tokio::test]
    async fn windows_notepad_close_button_confirms_only_when_window_closes_cleanly() {
        for (mode, ok, want_polls) in [(0, true, 1), (1, true, 2), (2, false, 1), (3, false, 0)] {
            let (polls, (c_io, s_io)) = (Arc::new(AtomicUsize::new(0)), tokio::io::duplex(65536));
            let ps = polls.clone();
            tokio::spawn(async move {
                let (rh, mut wh) = tokio::io::split(s_io);
                let (mut lines, mut clicked) = (BufReader::new(rh).lines(), false);
                let w = |&id| json!({"window_id":id,"pid":42,"title":"NP","is_on_screen":true,"layer":0});
                let reply = |sc| json!({"content":[{"type":"text","text":"ok"}],"isError":false,"structuredContent":sc});
                let init = json!({"protocolVersion":"2024-11-05","capabilities":{"tools":{}},"serverInfo":{"name":"f","version":DRIVER_VERSION}});
                while let Ok(Some(line)) = lines.next_line().await {
                    let m: Value = serde_json::from_str(&line).unwrap();
                    let Some(id) = m.get("id") else { continue };
                    let res = match (m["method"].as_str(), m["params"]["name"].as_str()) {
                        (Some("initialize"), _) => init.clone(),
                        (_, Some("get_window_state")) => serde_json::from_str(NP_STATE).unwrap(),
                        (_, Some("click")) => {
                            clicked = true;
                            json!({"content":[{"type":"text","text":"UIA"}],"isError":mode != 1,"structuredContent":{"path":"ax","verified":false,"effect":"unverifiable"}})
                        }
                        (_, Some("list_windows")) => {
                            let n = if clicked {
                                ps.fetch_add(1, SeqCst) + 1
                            } else {
                                0
                            };
                            let ids: &[u64] = match (clicked, mode, n) {
                                (false, _, _) | (true, 1, 1) => &[7],
                                (true, 2, _) => &[7, 88],
                                _ => &[],
                            };
                            let mut sc = json!({"windows": ids.iter().map(w).collect::<Vec<_>>()});
                            if !cfg!(windows) {
                                sc["enumeration_complete"] = json!(true);
                                sc["authoritative_window_ids"] = json!(ids);
                            }
                            reply(sc)
                        }
                        _ => reply(json!({"ok":true})),
                    };
                    let msg = format!("{}\n", json!({"jsonrpc":"2.0","id":id,"result":res}));
                    let _ = wh.write_all(msg.as_bytes()).await;
                }
            });
            let c = ().serve(c_io).await.unwrap();
            let mf = capability_manifest(&[admitted_app_from_id("Notepad.exe".into())], None);
            let drv = CuaDriver::from_test_mcp_service(c, DRIVER_VERSION.into(), mf);
            let eng = CuaAppEngine::new(None, None, allow_desk());
            {
                let mut g = eng.inner.lock().await;
                (g.driver, g.generation) = (Some(drv), 1);
                g.admitted.insert("Notepad.exe".into());
                let np = ("Notepad.exe".into(), Some("Notepad.exe".into()));
                g.bindings.insert((ThreadId::new("thread-a"), 42, 7), np);
            }
            let obs_call = eng.call(bound_ctx(), AppMethod::GetWindowState, json!({}));
            let obs = obs_call.await.unwrap();
            let (mut cc, idx) = (bound_ctx(), if mode == 3 { 2 } else { 1 });
            cc.call_id = 2;
            let eref = &obs.value["elements"].as_array().unwrap()[idx]["ref"];
            let click_call = eng.call(cc, AppMethod::Click, json!({"elementRef": eref}));
            let res = click_call.await;
            assert_eq!(polls.load(SeqCst), want_polls, "mode {mode}");
            match (ok, res) {
                (true, Ok(r)) => {
                    let ev = r.value["evidence"].to_string();
                    assert_eq!(r.value["category"], "confirmed", "mode {mode}");
                    assert!(ev.contains(WINDOW_CLOSED_EVIDENCE));
                    assert!(ev.contains("observed:expected_dismissal"));
                }
                (false, Err(e)) => assert_eq!(e.code(), "unknown_outcome", "mode {mode}"),
                (w, got) => panic!("mode {mode}: want ok={w}, got {got:?}"),
            }
        }
    }
}
