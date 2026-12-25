use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{AgentCursorSnapshot, CursorNameLabel, RunId};

use super::*;
use crate::cursor::{CursorHub, ScreenCursorPhases, ScreenTargetKind, ScreenTargetRef};

fn binding(window_id: u64, app: &str, cursor_label: &str) -> OverlayTargetBinding {
    OverlayTargetBinding {
        window_id,
        pid: 42,
        app: app.to_owned(),
        cursor_label: cursor_label.to_owned(),
    }
}

#[test]
fn target_tracking_is_bounded_and_preserves_visible_target() {
    let mut bridge = NativeOverlayBridge::new();
    let thread = ThreadId::new("t1");
    bridge.bind_target(thread.clone(), "visible", binding(1, "app", "bot"));
    bridge.set_target_tool(&thread, "visible", Some("click"));
    assert!(
        bridge
            .on_cursor_event(
                &event(
                    "t1",
                    "visible",
                    1,
                    1,
                    AgentCursorPhase::Acting,
                    Some((0.5, 0.5))
                ),
                &HostCursorConfig::default()
            )
            .is_some()
    );
    for i in 0..200 {
        let target = format!("target:{i}");
        bridge.bind_target(thread.clone(), &target, binding(i, "app", "bot"));
        bridge.set_target_tool(&thread, &target, Some("click"));
    }
    assert!(bridge.bindings.len() <= 64);
    assert!(bridge.active_tools.len() <= 64);
    assert!(
        bridge
            .active_tools
            .keys()
            .all(|key| bridge.bindings.contains_key(key))
    );
    assert!(
        bridge
            .bindings
            .contains_key(&(thread.clone(), "visible".into()))
    );
    assert_eq!(
        bridge.unbind_target(&thread, "visible").unwrap()["op"],
        "hide"
    );
}

#[test]
fn tool_only_targets_are_bounded_and_unbinding_cleans_order() {
    let mut bridge = NativeOverlayBridge::new();
    let thread = ThreadId::new("tools");
    for i in 0..200 {
        bridge.set_target_tool(&thread, &format!("target:{i}"), Some("click"));
    }
    assert_eq!(bridge.active_tools.len(), 64);
    assert_eq!(bridge.target_order.len(), 64);
    assert!(bridge.unbind_thread(&thread).is_none());
    assert!(bridge.active_tools.is_empty());
    assert!(bridge.target_order.is_empty());
}

fn event(
    thread: &str,
    target: &str,
    generation: u64,
    seq: u64,
    phase: AgentCursorPhase,
    point: Option<(f64, f64)>,
) -> CursorPhaseEvent {
    CursorPhaseEvent {
        thread_id: ThreadId::new(thread),
        snapshot: AgentCursorSnapshot {
            identity: AgentCursorOwner {
                environment_id: "local".into(),
                run_id: RunId::new("run-1"),
                turn_id: "turn-1".into(),
                target_id: target.into(),
                generation,
                sequence: seq,
            },
            phase,
            point: point.map(|(fx, fy)| AgentCursorPoint { fx, fy }),
            label: None,
            needs_you: None,
            action: None,
            target_bounds: None,
            swipe_trail: None,
        },
        hide_reason: None,
        overlay_enabled: true,
        overlay_only: false,
    }
}

#[test]
fn emits_nested_fx_fy_point_and_agent_cursor_owner_with_sequence() {
    let mut bridge = NativeOverlayBridge::new();
    let cfg = HostCursorConfig::default();
    bridge.bind_target(
        ThreadId::new("t1"),
        "win:7",
        binding(7, "com.apple.iCal", "Calendar Bot"),
    );
    bridge.set_target_tool(&ThreadId::new("t1"), "win:7", Some("click"));

    let cmd = bridge
        .on_cursor_event(
            &event(
                "t1",
                "win:7",
                1,
                2,
                AgentCursorPhase::Acting,
                Some((0.4, 0.75)),
            ),
            &cfg,
        )
        .expect("show command");

    assert_eq!(cmd["op"], json!("show"));
    assert_eq!(cmd["windowId"], json!(7));
    assert_eq!(cmd["pid"], json!(42));
    assert_eq!(cmd["phase"], json!("acting"));
    assert_eq!(cmd["point"], json!({"fx": 0.4, "fy": 0.75}));
    assert_eq!(
        cmd["identity"],
        json!({
            "environmentId": "local",
            "runId": "run-1",
            "turnId": "turn-1",
            "targetId": "win:7",
            "generation": 1,
            "sequence": 2
        })
    );
    assert_eq!(cmd["showCursor"], json!(true));
    assert_eq!(cmd["showBorder"], json!(true));
    assert_eq!(cmd["showNameLabel"], json!(false)); // Minimal + 1 bot + not waiting
    assert_eq!(cmd["cursorLabel"], json!("Calendar Bot"));
}

#[test]
fn preserves_last_point_across_positionless_resting_and_rejects_stale_sequences() {
    let mut bridge = NativeOverlayBridge::new();
    let cfg = HostCursorConfig::default();
    bridge.bind_target(
        ThreadId::new("t1"),
        "win:7",
        binding(7, "com.apple.TextEdit", "Editor"),
    );

    let _ = bridge.on_cursor_event(
        &event(
            "t1",
            "win:7",
            1,
            2,
            AgentCursorPhase::Acting,
            Some((0.25, 0.5)),
        ),
        &cfg,
    );
    // Stale sequence 1 must be ignored.
    assert!(
        bridge
            .on_cursor_event(
                &event(
                    "t1",
                    "win:7",
                    1,
                    1,
                    AgentCursorPhase::Moving,
                    Some((0.9, 0.9))
                ),
                &cfg,
            )
            .is_none()
    );
    // Positionless resting at seq 3 keeps the last point (0.25, 0.5).
    let resting = bridge
        .on_cursor_event(
            &event("t1", "win:7", 1, 3, AgentCursorPhase::Resting, None),
            &cfg,
        )
        .expect("resting show");
    assert_eq!(resting["phase"], json!("resting"));
    assert_eq!(resting["identity"]["sequence"], json!(3));
    assert_eq!(resting["point"], json!({"fx": 0.25, "fy": 0.5}));
}

#[test]
fn settings_control_cursor_name_label_and_window_border_independently() {
    let mut bridge = NativeOverlayBridge::new();
    let mut cfg = HostCursorConfig::default();
    bridge.bind_target(
        ThreadId::new("t1"),
        "win:7",
        binding(7, "com.apple.iCal", "Planner"),
    );

    let _ = bridge.on_cursor_event(
        &event(
            "t1",
            "win:7",
            1,
            1,
            AgentCursorPhase::Moving,
            Some((0.5, 0.5)),
        ),
        &cfg,
    );

    // 1. cursorWindowBorder = false keeps cursor visible!
    cfg.cursor_window_border = false;
    let cursor_only = bridge
        .on_settings_changed(&cfg)
        .expect("cursor-only redraw");
    assert_eq!(cursor_only["op"], json!("show"));
    assert_eq!(cursor_only["showCursor"], json!(true));
    assert_eq!(cursor_only["showBorder"], json!(false));
    assert_eq!(cursor_only["overlayOnly"], json!(true));
    assert_eq!(cursor_only["point"], json!({"fx": 0.5, "fy": 0.5}));

    // 2. cursorNameLabel = Always enables name label beside cursor.
    cfg.cursor_name_label = CursorNameLabel::Always;
    let with_label = bridge.on_settings_changed(&cfg).expect("label redraw");
    assert_eq!(with_label["showNameLabel"], json!(true));
    assert_eq!(with_label["cursorLabel"], json!("Planner"));

    // 3. showAgentCursor = false with border = false hides the overlay completely.
    cfg.show_agent_cursor = false;
    let both_off = bridge
        .on_settings_changed(&cfg)
        .expect("hide when both off");
    assert_eq!(both_off["op"], json!("hide"));
    assert_eq!(both_off["reason"], json!("idle"));
    assert_eq!(both_off["overlayOnly"], json!(true));

    // 4. Re-enabling border only draws border without cursor or name label.
    cfg.cursor_window_border = true;
    let border_only = bridge
        .on_settings_changed(&cfg)
        .expect("border-only redraw");
    assert_eq!(border_only["op"], json!("show"));
    assert_eq!(border_only["showCursor"], json!(false));
    assert_eq!(border_only["showNameLabel"], json!(false));
    assert_eq!(border_only["showBorder"], json!(true));
}

#[test]
fn minimal_name_label_appears_with_multiple_bots_or_waiting_for_user() {
    let mut bridge = NativeOverlayBridge::new();
    let mut cfg = HostCursorConfig {
        cursor_name_label: CursorNameLabel::Minimal,
        active_bots: 1,
        waiting_for_user: false,
        ..HostCursorConfig::default()
    };
    bridge.bind_target(ThreadId::new("t1"), "win:7", binding(7, "Notes", "Scout"));

    let single = bridge
        .on_cursor_event(
            &event(
                "t1",
                "win:7",
                1,
                1,
                AgentCursorPhase::Acting,
                Some((0.2, 0.3)),
            ),
            &cfg,
        )
        .unwrap();
    assert_eq!(single["showNameLabel"], json!(false));

    cfg.active_bots = 2;
    let multi = bridge.on_settings_changed(&cfg).unwrap();
    assert_eq!(multi["showNameLabel"], json!(true));

    cfg.active_bots = 1;
    cfg.waiting_for_user = true;
    let waiting = bridge.on_settings_changed(&cfg).unwrap();
    assert_eq!(waiting["showNameLabel"], json!(true));
    assert_eq!(waiting["needsYou"], json!(true));
}

#[test]
fn capture_suppresses_concurrent_shows_and_restores_on_end() {
    let mut bridge = NativeOverlayBridge::new();
    let cfg = HostCursorConfig::default();
    bridge.bind_target(ThreadId::new("t1"), "win:7", binding(7, "Notes", "Bot"));
    let _ = bridge.on_cursor_event(
        &event(
            "t1",
            "win:7",
            1,
            1,
            AgentCursorPhase::Thinking,
            Some((0.3, 0.4)),
        ),
        &cfg,
    );

    let (hide, was_visible) = bridge.begin_capture();
    assert!(was_visible);
    assert_eq!(hide, json!({"op": "hide", "reason": "capture"}));

    // Events arriving mid-capture update state but emit nothing to fd 3.
    assert!(
        bridge
            .on_cursor_event(
                &event(
                    "t1",
                    "win:7",
                    1,
                    2,
                    AgentCursorPhase::Moving,
                    Some((0.6, 0.7))
                ),
                &cfg,
            )
            .is_none()
    );

    // Ending capture restores the latest state with overlayOnly: true.
    let restored = bridge.end_capture(&cfg).expect("restored after capture");
    assert_eq!(restored["op"], json!("show"));
    assert_eq!(restored["phase"], json!("moving"));
    assert_eq!(restored["point"], json!({"fx": 0.6, "fy": 0.7}));
    assert_eq!(restored["overlayOnly"], json!(true));
}

#[test]
fn ignores_unbound_browser_tab_events_and_handles_overlay_only_toggle() {
    let mut bridge = NativeOverlayBridge::new();
    let mut cfg = HostCursorConfig::default();
    bridge.bind_target(ThreadId::new("t1"), "win:7", binding(7, "Notes", "Bot"));

    // Unbound browser tab event produces nothing.
    assert!(
        bridge
            .on_cursor_event(
                &event(
                    "t1",
                    "tab:99",
                    1,
                    1,
                    AgentCursorPhase::Acting,
                    Some((0.5, 0.5))
                ),
                &cfg,
            )
            .is_none()
    );

    let _ = bridge.on_cursor_event(
        &event(
            "t1",
            "win:7",
            1,
            1,
            AgentCursorPhase::Acting,
            Some((0.5, 0.5)),
        ),
        &cfg,
    );

    // screen.cursor.setEnabled(false) sends overlay_only=true, overlay_enabled=false at seq 1.
    cfg.agent_cursor_enabled = false;
    let mut off_ev = event(
        "t1",
        "win:7",
        1,
        1,
        AgentCursorPhase::Acting,
        Some((0.5, 0.5)),
    );
    off_ev.overlay_enabled = false;
    off_ev.overlay_only = true;
    let toggled_off = bridge.on_cursor_event(&off_ev, &cfg).expect("border only");
    assert_eq!(toggled_off["op"], json!("show"));
    assert_eq!(toggled_off["showCursor"], json!(false));
    assert_eq!(toggled_off["showBorder"], json!(true));
    assert_eq!(toggled_off["overlayOnly"], json!(true));

    // setEnabled(true) restores cursor at the same seq 1.
    cfg.agent_cursor_enabled = true;
    let mut on_ev = event(
        "t1",
        "win:7",
        1,
        1,
        AgentCursorPhase::Acting,
        Some((0.5, 0.5)),
    );
    on_ev.overlay_enabled = true;
    on_ev.overlay_only = true;
    let toggled_on = bridge
        .on_cursor_event(&on_ev, &cfg)
        .expect("cursor restored");
    assert_eq!(toggled_on["op"], json!("show"));
    assert_eq!(toggled_on["showCursor"], json!(true));
    assert_eq!(toggled_on["point"], json!({"fx": 0.5, "fy": 0.5}));
}

struct FakeOverlayHarness {
    hub: Arc<CursorHub>,
    phases: ScreenCursorPhases,
    bridge: Arc<Mutex<NativeOverlayBridge>>,
    config: Arc<Mutex<HostCursorConfig>>,
    commands: Arc<Mutex<Vec<Value>>>,
}

impl FakeOverlayHarness {
    fn new() -> Self {
        let hub = CursorHub::new();
        let bridge = Arc::new(Mutex::new(NativeOverlayBridge::new()));
        let config = Arc::new(Mutex::new(HostCursorConfig::default()));
        let commands = Arc::new(Mutex::new(Vec::new()));

        let b = bridge.clone();
        let c = config.clone();
        let out = commands.clone();
        hub.set_native_overlay_sink(move |ev| {
            let cfg = c.lock().unwrap().clone();
            let cmd = b.lock().unwrap().on_cursor_event(ev, &cfg);
            if let Some(cmd) = cmd {
                out.lock().unwrap().push(cmd);
            }
        });

        let phases = hub.phases();
        Self {
            hub,
            phases,
            bridge,
            config,
            commands,
        }
    }

    fn bind(&self, thread: &str, target: &str, window_id: u64, app: &str, label: &str) {
        self.bridge.lock().unwrap().bind_target(
            ThreadId::new(thread),
            target,
            binding(window_id, app, label),
        );
    }

    fn set_tool(&self, thread: &str, target: &str, tool: Option<&str>) {
        self.bridge
            .lock()
            .unwrap()
            .set_target_tool(&ThreadId::new(thread), target, tool);
    }

    fn update_config(&self, f: impl FnOnce(&mut HostCursorConfig)) {
        let cfg = {
            let mut guard = self.config.lock().unwrap();
            f(&mut guard);
            guard.clone()
        };
        let cmd = self.bridge.lock().unwrap().on_settings_changed(&cfg);
        if let Some(cmd) = cmd {
            self.commands.lock().unwrap().push(cmd);
        }
    }

    fn take_commands(&self) -> Vec<Value> {
        std::mem::take(&mut *self.commands.lock().unwrap())
    }
}

fn app_target(
    thread: &str,
    run: &str,
    turn: &str,
    target: &str,
    generation: u64,
) -> ScreenTargetRef {
    ScreenTargetRef {
        thread_id: ThreadId::new(thread),
        id: target.into(),
        kind: ScreenTargetKind::App,
        environment_id: "local".into(),
        run_id: run.into(),
        turn_id: turn.into(),
        generation,
    }
}

#[test]
fn e2e_target_switch_a_b_a_bumps_generation_and_drops_late_gen1_reports() {
    let h = FakeOverlayHarness::new();
    h.bind("t1", "win:1", 101, "com.apple.TextEdit", "Editor Bot");
    h.bind("t1", "win:2", 202, "com.apple.calculator", "Calc Bot");

    let target_a = app_target("t1", "run-1", "turn-1", "win:1", 1);
    let target_b = app_target("t1", "run-1", "turn-1", "win:2", 1);

    // 1. Target A starts at generation 1 (keep call_a1 open to simulate a late settle later).
    let call_a1 = h.phases.track(&target_a, 1.into());
    h.phases
        .pointed(&target_a, AgentCursorPoint { fx: 0.2, fy: 0.3 }, true);
    assert_eq!(h.phases.generation_of(&target_a, None), 1);

    let cmds_a1 = h.take_commands();
    assert_eq!(cmds_a1.len(), 2);
    assert_eq!(cmds_a1[0]["windowId"], json!(101));
    assert_eq!(cmds_a1[0]["phase"], json!("thinking"));
    assert_eq!(cmds_a1[0]["identity"]["targetId"], json!("win:1"));
    assert_eq!(cmds_a1[0]["identity"]["generation"], json!(1));
    assert_eq!(cmds_a1[0]["identity"]["sequence"], json!(1));
    assert_eq!(cmds_a1[1]["phase"], json!("acting"));
    assert_eq!(cmds_a1[1]["identity"]["generation"], json!(1));
    assert_eq!(cmds_a1[1]["identity"]["sequence"], json!(2));
    assert_eq!(cmds_a1[1]["point"], json!({"fx": 0.2, "fy": 0.3}));

    // 2. Switch to target B within the same turn -> generation bumps to 2, sequence resets to 1.
    let call_b = h.phases.track(&target_b, 2.into());
    h.phases
        .pointed(&target_b, AgentCursorPoint { fx: 0.6, fy: 0.4 }, true);
    drop(call_b);
    assert_eq!(h.phases.generation_of(&target_b, None), 2);

    let cmds_b = h.take_commands();
    assert_eq!(cmds_b.len(), 3);
    assert_eq!(cmds_b[0]["windowId"], json!(202));
    assert_eq!(cmds_b[0]["identity"]["targetId"], json!("win:2"));
    assert_eq!(cmds_b[0]["identity"]["generation"], json!(2));
    assert_eq!(cmds_b[0]["identity"]["sequence"], json!(1));
    assert_eq!(cmds_b[1]["identity"]["generation"], json!(2));
    assert_eq!(cmds_b[1]["identity"]["sequence"], json!(2));
    assert_eq!(cmds_b[1]["point"], json!({"fx": 0.6, "fy": 0.4}));
    assert_eq!(cmds_b[2]["phase"], json!("resting"));
    assert_eq!(cmds_b[2]["identity"]["generation"], json!(2));
    assert_eq!(cmds_b[2]["identity"]["sequence"], json!(3));

    // 3. Switch back to target A within the same turn -> generation bumps to 3.
    let call_a3 = h.phases.track(&target_a, 3.into());
    assert_eq!(h.phases.generation_of(&target_a, None), 3);

    let cmds_a3 = h.take_commands();
    assert_eq!(cmds_a3.len(), 1);
    assert_eq!(cmds_a3[0]["windowId"], json!(101));
    assert_eq!(cmds_a3[0]["phase"], json!("thinking"));
    assert_eq!(cmds_a3[0]["identity"]["targetId"], json!("win:1"));
    assert_eq!(cmds_a3[0]["identity"]["generation"], json!(3));
    assert_eq!(cmds_a3[0]["identity"]["sequence"], json!(1));

    // 4. Settling the old generation-1 call on A emits nothing (stale call generation).
    drop(call_a1);
    assert!(h.take_commands().is_empty());

    // 5. Late out-of-order reports from generation 1 (even with huge sequence) or generation 2
    //    are dropped by NativeOverlayBridge.
    let cfg = h.config.lock().unwrap().clone();
    let late_gen1 = event(
        "t1",
        "win:1",
        1,
        99,
        AgentCursorPhase::Acting,
        Some((0.9, 0.9)),
    );
    let late_gen2 = event(
        "t1",
        "win:2",
        2,
        99,
        AgentCursorPhase::Acting,
        Some((0.8, 0.8)),
    );
    assert!(
        h.bridge
            .lock()
            .unwrap()
            .on_cursor_event(&late_gen1, &cfg)
            .is_none()
    );
    assert!(
        h.bridge
            .lock()
            .unwrap()
            .on_cursor_event(&late_gen2, &cfg)
            .is_none()
    );

    // Current generation-3 call still settles cleanly to resting at seq 2.
    drop(call_a3);
    let settled = h.take_commands();
    assert_eq!(settled.len(), 1);
    assert_eq!(settled[0]["phase"], json!("resting"));
    assert_eq!(settled[0]["identity"]["generation"], json!(3));
    assert_eq!(settled[0]["identity"]["sequence"], json!(2));
}

#[test]
fn e2e_drag_sequence_emits_monotonic_sequence_and_nested_fx_fy_preserving_to_point() {
    let h = FakeOverlayHarness::new();
    h.bind("t1", "win:7", 7, "com.apple.finder", "Finder Bot");
    h.set_tool("t1", "win:7", Some("drag"));

    let target = app_target("t1", "run-1", "turn-1", "win:7", 1);
    let call = h.phases.track(&target, "cell-1\0drag".into());
    // Drag from (0.15, 0.25) -> moving, then to (0.85, 0.75) -> acting, then settle -> resting.
    h.phases
        .pointed(&target, AgentCursorPoint { fx: 0.15, fy: 0.25 }, false);
    h.phases
        .pointed(&target, AgentCursorPoint { fx: 0.85, fy: 0.75 }, true);
    h.set_tool("t1", "win:7", None);
    drop(call);

    let cmds = h.take_commands();
    assert_eq!(cmds.len(), 4);

    let seqs: Vec<u64> = cmds
        .iter()
        .map(|c| c["identity"]["sequence"].as_u64().unwrap())
        .collect();
    assert_eq!(seqs, vec![1, 2, 3, 4]);

    assert_eq!(cmds[0]["op"], json!("show"));
    assert_eq!(cmds[0]["phase"], json!("thinking"));
    assert!(cmds[0].get("point").is_none());

    assert_eq!(cmds[1]["phase"], json!("moving"));
    assert_eq!(cmds[1]["point"], json!({"fx": 0.15, "fy": 0.25}));
    assert!(cmds[1].get("x").is_none() && cmds[1].get("y").is_none());
    assert_eq!(cmds[1]["statusText"], json!("GOAT · Dragging in Finder"));

    assert_eq!(cmds[2]["phase"], json!("acting"));
    assert_eq!(cmds[2]["point"], json!({"fx": 0.85, "fy": 0.75}));
    assert_eq!(cmds[2]["statusText"], json!("GOAT · Dragging in Finder"));

    assert_eq!(cmds[3]["phase"], json!("resting"));
    assert_eq!(cmds[3]["point"], json!({"fx": 0.85, "fy": 0.75}));
    assert_eq!(cmds[3]["statusText"], json!("GOAT · Controlling Finder"));
}

#[tokio::test]
async fn e2e_set_enabled_toggles_overlay_only_while_ws_subscriber_keeps_normal_phases() {
    let h = FakeOverlayHarness::new();
    let flusher = tokio::spawn(h.hub.clone().run());
    let (replay, mut ws_rx) = h.hub.subscribe(&ThreadId::new("t1"));
    assert!(replay.is_empty());

    h.bind("t1", "win:7", 7, "Notes", "Scout");
    let target = app_target("t1", "run-1", "turn-1", "win:7", 1);

    let _call = h.phases.track(&target, 1.into());
    let ws1 = tokio::time::timeout(Duration::from_millis(500), ws_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ws1.phase, AgentCursorPhase::Thinking);
    assert_eq!(ws1.identity.sequence, 1);

    h.phases
        .pointed(&target, AgentCursorPoint { fx: 0.4, fy: 0.6 }, true);
    let ws2 = tokio::time::timeout(Duration::from_millis(500), ws_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ws2.phase, AgentCursorPhase::Acting);
    assert_eq!(ws2.identity.sequence, 2);
    assert_eq!(ws2.point, Some(AgentCursorPoint { fx: 0.4, fy: 0.6 }));
    let _ = h.take_commands();

    // Part 1: cursorWindowBorder = true -> setEnabled(false) keeps border and toggles
    // showCursor off at the SAME sequence (2) with overlayOnly: true.
    h.phases.set_enabled("run-1", false);
    let off_border = h.take_commands();
    assert_eq!(off_border.len(), 1);
    assert_eq!(off_border[0]["op"], json!("show"));
    assert_eq!(off_border[0]["overlayOnly"], json!(true));
    assert_eq!(off_border[0]["showCursor"], json!(false));
    assert_eq!(off_border[0]["showBorder"], json!(true));
    assert_eq!(off_border[0]["showNameLabel"], json!(false));
    assert_eq!(off_border[0]["identity"]["sequence"], json!(2));
    assert!(
        tokio::time::timeout(Duration::from_millis(80), ws_rx.recv())
            .await
            .is_err(),
        "overlay-only toggle must not publish to WebSocket subscribers"
    );

    // While disabled, normal cursor motion still streams to the WebSocket subscriber
    // and updates border state without turning the native cursor back on.
    h.phases
        .pointed(&target, AgentCursorPoint { fx: 0.7, fy: 0.2 }, false);
    let ws3 = tokio::time::timeout(Duration::from_millis(500), ws_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ws3.phase, AgentCursorPhase::Moving);
    assert_eq!(ws3.identity.sequence, 3);
    assert_eq!(ws3.point, Some(AgentCursorPoint { fx: 0.7, fy: 0.2 }));

    let while_off = h.take_commands();
    assert_eq!(while_off.len(), 1);
    assert_eq!(while_off[0]["op"], json!("show"));
    assert_eq!(while_off[0]["showCursor"], json!(false));
    assert_eq!(while_off[0]["showBorder"], json!(true));
    assert_eq!(while_off[0]["identity"]["sequence"], json!(3));
    assert!(while_off[0].get("overlayOnly").is_none());

    // setEnabled(true) restores showCursor at the SAME sequence (3) with overlayOnly: true.
    h.phases.set_enabled("run-1", true);
    let on_border = h.take_commands();
    assert_eq!(on_border.len(), 1);
    assert_eq!(on_border[0]["op"], json!("show"));
    assert_eq!(on_border[0]["overlayOnly"], json!(true));
    assert_eq!(on_border[0]["showCursor"], json!(true));
    assert_eq!(on_border[0]["showBorder"], json!(true));
    assert_eq!(on_border[0]["identity"]["sequence"], json!(3));
    assert_eq!(on_border[0]["point"], json!({"fx": 0.7, "fy": 0.2}));
    assert!(
        tokio::time::timeout(Duration::from_millis(80), ws_rx.recv())
            .await
            .is_err(),
        "re-enabling native overlay must not publish a toggle frame to WebSocket subscribers"
    );

    // Part 2: cursorWindowBorder = false -> setEnabled(false) hides with overlayOnly: true
    // at the SAME sequence (3), WS still receives normal phases, and setEnabled(true) restores.
    h.update_config(|c| c.cursor_window_border = false);
    let _ = h.take_commands();

    h.phases.set_enabled("run-1", false);
    let off_no_border = h.take_commands();
    assert_eq!(off_no_border.len(), 1);
    assert_eq!(off_no_border[0]["op"], json!("hide"));
    assert_eq!(off_no_border[0]["reason"], json!("idle"));
    assert_eq!(off_no_border[0]["overlayOnly"], json!(true));
    assert!(
        off_no_border[0].get("identity").is_none(),
        "visuals-off overlayOnly hide must be unscoped (v1 agentCursorReports.ts:174,209)"
    );

    h.phases
        .pointed(&target, AgentCursorPoint { fx: 0.25, fy: 0.85 }, true);
    let ws4 = tokio::time::timeout(Duration::from_millis(500), ws_rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ws4.phase, AgentCursorPhase::Acting);
    assert_eq!(ws4.identity.sequence, 4);
    assert_eq!(ws4.point, Some(AgentCursorPoint { fx: 0.25, fy: 0.85 }));
    // Already hidden on native helper, so no redundant native hide/show is emitted.
    assert!(h.take_commands().is_empty());

    h.phases.set_enabled("run-1", true);
    let restored = h.take_commands();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0]["op"], json!("show"));
    assert_eq!(restored[0]["overlayOnly"], json!(true));
    assert_eq!(restored[0]["showCursor"], json!(true));
    assert_eq!(restored[0]["showBorder"], json!(false));
    assert_eq!(restored[0]["identity"]["sequence"], json!(4));
    assert_eq!(restored[0]["point"], json!({"fx": 0.25, "fy": 0.85}));

    flusher.abort();
}

#[test]
fn e2e_finish_run_emits_terminal_scoped_hide_and_drops_stale_same_generation_events() {
    let h = FakeOverlayHarness::new();
    h.bind("t1", "win:7", 7, "Notes", "Scout");
    let target = app_target("t1", "run-1", "turn-1", "win:7", 1);

    let call = h.phases.track(&target, 1.into());
    h.phases
        .pointed(&target, AgentCursorPoint { fx: 0.3, fy: 0.7 }, true);
    let _ = h.take_commands();

    h.phases.finish_run("run-1");
    let hides = h.take_commands();
    assert_eq!(hides.len(), 1);
    assert_eq!(hides[0]["op"], json!("hide"));
    assert_eq!(hides[0]["phase"], json!("hidden"));
    // Scoped hides send reason="idle" (v1 ComputerUseOverlay.ts:184-186) so they never kill
    // the shared macOS helper's McpNativeSession via interruptNativeMcp.
    assert_eq!(hides[0]["reason"], json!("idle"));
    assert!(hides[0].get("overlayOnly").is_none());
    assert_eq!(
        hides[0]["identity"],
        json!({
            "environmentId": "local",
            "runId": "run-1",
            "turnId": "turn-1",
            "targetId": "win:7",
            "generation": 1,
            "sequence": 3
        })
    );
    assert!(!h.bridge.lock().unwrap().has_scoped_active());

    // Dropping the in-flight guard or pointing after finish_run emits nothing.
    drop(call);
    h.phases
        .pointed(&target, AgentCursorPoint { fx: 0.1, fy: 0.1 }, false);
    assert!(h.take_commands().is_empty());

    // Any stale event arriving later for that generation (even higher sequence or overlayOnly)
    // is rejected by NativeOverlayBridge.
    let cfg = h.config.lock().unwrap().clone();
    let stale_normal = event(
        "t1",
        "win:7",
        1,
        4,
        AgentCursorPhase::Acting,
        Some((0.5, 0.5)),
    );
    let mut stale_overlay_only = stale_normal.clone();
    stale_overlay_only.overlay_only = true;
    assert!(
        h.bridge
            .lock()
            .unwrap()
            .on_cursor_event(&stale_normal, &cfg)
            .is_none()
    );
    assert!(
        h.bridge
            .lock()
            .unwrap()
            .on_cursor_event(&stale_overlay_only, &cfg)
            .is_none()
    );
}

#[test]
fn e2e_paused_takeover_and_human_input_emit_scoped_hides_and_resume_at_higher_generation() {
    let h = FakeOverlayHarness::new();
    h.bind("t1", "win:7", 7, "Notes", "Scout");
    let target = app_target("t1", "run-1", "turn-1", "win:7", 1);

    // 1. Active in generation 1, then paused for Takeover -> phase: "yielded", reason: "takeover".
    let call1 = h.phases.track(&target, 1.into());
    h.phases
        .pointed(&target, AgentCursorPoint { fx: 0.4, fy: 0.4 }, true);
    let _ = h.take_commands();

    h.phases.paused(&target, CursorHideReason::Takeover);
    let takeover_hides = h.take_commands();
    assert_eq!(takeover_hides.len(), 1);
    assert_eq!(takeover_hides[0]["op"], json!("hide"));
    assert_eq!(takeover_hides[0]["phase"], json!("yielded"));
    assert_eq!(takeover_hides[0]["reason"], json!("idle"));
    assert_eq!(takeover_hides[0]["identity"]["generation"], json!(1));
    assert_eq!(takeover_hides[0]["identity"]["sequence"], json!(3));

    // Dropping call1 emits nothing and stale generation-1 events are rejected.
    drop(call1);
    assert!(h.take_commands().is_empty());
    let cfg = h.config.lock().unwrap().clone();
    assert!(
        h.bridge
            .lock()
            .unwrap()
            .on_cursor_event(
                &event(
                    "t1",
                    "win:7",
                    1,
                    4,
                    AgentCursorPhase::Acting,
                    Some((0.5, 0.5))
                ),
                &cfg,
            )
            .is_none()
    );

    // 2. Resuming in the same turn publishes at generation 2 and draws cleanly.
    let call2 = h.phases.track(&target, 2.into());
    h.phases
        .pointed(&target, AgentCursorPoint { fx: 0.6, fy: 0.6 }, true);
    let resumed_gen2 = h.take_commands();
    assert_eq!(resumed_gen2.len(), 2);
    assert_eq!(resumed_gen2[0]["op"], json!("show"));
    assert_eq!(resumed_gen2[0]["phase"], json!("thinking"));
    assert_eq!(resumed_gen2[0]["identity"]["generation"], json!(2));
    assert_eq!(resumed_gen2[0]["identity"]["sequence"], json!(1));
    assert_eq!(resumed_gen2[1]["phase"], json!("acting"));
    assert_eq!(resumed_gen2[1]["identity"]["generation"], json!(2));
    assert_eq!(resumed_gen2[1]["identity"]["sequence"], json!(2));
    assert_eq!(resumed_gen2[1]["point"], json!({"fx": 0.6, "fy": 0.6}));

    // 3. Pause for HumanInput -> phase: "hidden", reason: "human_input".
    h.phases.paused(&target, CursorHideReason::HumanInput);
    let human_hides = h.take_commands();
    assert_eq!(human_hides.len(), 1);
    assert_eq!(human_hides[0]["op"], json!("hide"));
    assert_eq!(human_hides[0]["phase"], json!("hidden"));
    assert_eq!(human_hides[0]["reason"], json!("idle"));
    assert_eq!(human_hides[0]["identity"]["generation"], json!(2));
    assert_eq!(human_hides[0]["identity"]["sequence"], json!(3));

    drop(call2);
    assert!(h.take_commands().is_empty());
    assert!(
        h.bridge
            .lock()
            .unwrap()
            .on_cursor_event(
                &event(
                    "t1",
                    "win:7",
                    2,
                    4,
                    AgentCursorPhase::Acting,
                    Some((0.5, 0.5))
                ),
                &cfg,
            )
            .is_none()
    );

    // 4. Resuming again publishes at generation 3 and draws cleanly through resting.
    let call3 = h.phases.track(&target, 3.into());
    h.phases
        .pointed(&target, AgentCursorPoint { fx: 0.8, fy: 0.2 }, false);
    drop(call3);
    let resumed_gen3 = h.take_commands();
    assert_eq!(resumed_gen3.len(), 3);
    assert_eq!(resumed_gen3[0]["identity"]["generation"], json!(3));
    assert_eq!(resumed_gen3[0]["identity"]["sequence"], json!(1));
    assert_eq!(resumed_gen3[1]["phase"], json!("moving"));
    assert_eq!(resumed_gen3[1]["identity"]["generation"], json!(3));
    assert_eq!(resumed_gen3[1]["identity"]["sequence"], json!(2));
    assert_eq!(resumed_gen3[1]["point"], json!({"fx": 0.8, "fy": 0.2}));
    assert_eq!(resumed_gen3[2]["phase"], json!("resting"));
    assert_eq!(resumed_gen3[2]["identity"]["generation"], json!(3));
    assert_eq!(resumed_gen3[2]["identity"]["sequence"], json!(3));
    assert_eq!(resumed_gen3[2]["point"], json!({"fx": 0.8, "fy": 0.2}));
}

#[test]
fn e2e_settings_matrix_produces_exact_overlay_order_json_fields() {
    let h = FakeOverlayHarness::new();
    h.bind("t1", "win:7", 7, "com.apple.calculator", "Calc Bot");
    h.set_tool("t1", "win:7", Some("click"));

    let target = app_target("t1", "run-1", "turn-1", "win:7", 1);
    let _call = h.phases.track(&target, 1.into());
    h.phases
        .pointed(&target, AgentCursorPoint { fx: 0.35, fy: 0.65 }, true);

    let expected_identity = json!({
        "environmentId": "local",
        "runId": "run-1",
        "turnId": "turn-1",
        "targetId": "win:7",
        "generation": 1,
        "sequence": 2
    });
    let expected_point = json!({"fx": 0.35, "fy": 0.65});

    // Baseline: showAgentCursor=true, Minimal + 1 bot + not waiting, cursorWindowBorder=true.
    let initial = h.take_commands();
    let baseline = initial.last().expect("acting show");
    assert_eq!(baseline["op"], json!("show"));
    assert_eq!(baseline["windowId"], json!(7));
    assert_eq!(baseline["pid"], json!(42));
    assert_eq!(baseline["phase"], json!("acting"));
    assert_eq!(baseline["identity"], expected_identity);
    assert_eq!(baseline["point"], expected_point);
    assert_eq!(baseline["showCursor"], json!(true));
    assert_eq!(baseline["showBorder"], json!(true));
    assert_eq!(baseline["showNameLabel"], json!(false));
    assert_eq!(baseline["cursorLabel"], json!("Calc Bot"));
    assert_eq!(baseline["needsYou"], json!(false));
    assert_eq!(baseline["statusText"], json!("GOAT · Clicking Calculator"));

    struct Case {
        show_agent_cursor: bool,
        cursor_name_label: CursorNameLabel,
        active_bots: usize,
        waiting_for_user: bool,
        cursor_window_border: bool,
        expect_show_cursor: bool,
        expect_show_border: bool,
        expect_show_name_label: bool,
        expect_needs_you: bool,
        expect_status: &'static str,
    }

    let cases = [
        // Minimal + 2 bots -> showNameLabel = true
        Case {
            show_agent_cursor: true,
            cursor_name_label: CursorNameLabel::Minimal,
            active_bots: 2,
            waiting_for_user: false,
            cursor_window_border: true,
            expect_show_cursor: true,
            expect_show_border: true,
            expect_show_name_label: true,
            expect_needs_you: false,
            expect_status: "GOAT · Clicking Calculator",
        },
        // Minimal + 1 bot + waiting_for_user -> showNameLabel = true, needsYou = true
        Case {
            show_agent_cursor: true,
            cursor_name_label: CursorNameLabel::Minimal,
            active_bots: 1,
            waiting_for_user: true,
            cursor_window_border: true,
            expect_show_cursor: true,
            expect_show_border: true,
            expect_show_name_label: true,
            expect_needs_you: true,
            expect_status: "Waiting for you · Calculator",
        },
        // Always + 1 bot + border off -> cursor + name label shown, border hidden
        Case {
            show_agent_cursor: true,
            cursor_name_label: CursorNameLabel::Always,
            active_bots: 1,
            waiting_for_user: false,
            cursor_window_border: false,
            expect_show_cursor: true,
            expect_show_border: false,
            expect_show_name_label: true,
            expect_needs_you: false,
            expect_status: "GOAT · Clicking Calculator",
        },
        // showAgentCursor = false + border on + Always + 2 bots + waiting -> border only,
        // name label MUST stay false because cursor is hidden.
        Case {
            show_agent_cursor: false,
            cursor_name_label: CursorNameLabel::Always,
            active_bots: 2,
            waiting_for_user: true,
            cursor_window_border: true,
            expect_show_cursor: false,
            expect_show_border: true,
            expect_show_name_label: false,
            expect_needs_you: true,
            expect_status: "Waiting for you · Calculator",
        },
    ];

    for case in cases {
        h.update_config(|c| {
            c.show_agent_cursor = case.show_agent_cursor;
            c.cursor_name_label = case.cursor_name_label;
            c.active_bots = case.active_bots;
            c.waiting_for_user = case.waiting_for_user;
            c.cursor_window_border = case.cursor_window_border;
        });
        let cmds = h.take_commands();
        assert_eq!(cmds.len(), 1);
        let cmd = &cmds[0];
        assert_eq!(cmd["op"], json!("show"));
        assert_eq!(cmd["windowId"], json!(7));
        assert_eq!(cmd["pid"], json!(42));
        assert_eq!(cmd["phase"], json!("acting"));
        assert_eq!(cmd["identity"], expected_identity);
        assert_eq!(cmd["point"], expected_point);
        assert_eq!(cmd["showCursor"], json!(case.expect_show_cursor));
        assert_eq!(cmd["showBorder"], json!(case.expect_show_border));
        assert_eq!(cmd["showNameLabel"], json!(case.expect_show_name_label));
        assert_eq!(cmd["cursorLabel"], json!("Calc Bot"));
        assert_eq!(cmd["needsYou"], json!(case.expect_needs_you));
        assert_eq!(cmd["statusText"], json!(case.expect_status));
        assert_eq!(cmd["overlayOnly"], json!(true));
    }

    // Both showAgentCursor=false and cursorWindowBorder=false -> emits unscoped overlayOnly hide.
    h.update_config(|c| {
        c.show_agent_cursor = false;
        c.cursor_window_border = false;
    });
    let hidden = h.take_commands();
    assert_eq!(hidden.len(), 1);
    assert_eq!(hidden[0]["op"], json!("hide"));
    assert_eq!(hidden[0]["reason"], json!("idle"));
    assert_eq!(hidden[0]["overlayOnly"], json!(true));
    assert!(hidden[0].get("identity").is_none());
}

#[test]
fn concurrent_runs_at_gen1_do_not_suppress_each_other_and_preserve_tombstones() {
    let mut bridge = NativeOverlayBridge::new();
    let cfg = HostCursorConfig::default();
    bridge.bind_target(
        ThreadId::new("t1"),
        "win:7",
        binding(7, "com.apple.TextEdit", "TextEdit"),
    );
    bridge.bind_target(
        ThreadId::new("t2"),
        "win:8",
        OverlayTargetBinding {
            window_id: 8,
            pid: 43,
            app: "com.apple.Notes".into(),
            cursor_label: "Notes".into(),
        },
    );

    let make = |thread: &str,
                run: &str,
                target: &str,
                generation: u64,
                sequence: u64,
                phase: AgentCursorPhase,
                point: Option<(f64, f64)>| CursorPhaseEvent {
        thread_id: ThreadId::new(thread),
        snapshot: AgentCursorSnapshot {
            identity: AgentCursorOwner {
                environment_id: thread.into(),
                run_id: RunId::new(run),
                turn_id: "turn-1".into(),
                target_id: target.into(),
                generation,
                sequence,
            },
            phase,
            point: point.map(|(fx, fy)| AgentCursorPoint { fx, fy }),
            label: None,
            needs_you: None,
            action: None,
            target_bounds: None,
            swipe_trail: None,
        },
        hide_reason: None,
        overlay_enabled: true,
        overlay_only: false,
    };

    // Run A shows at gen=1, seq=1.
    let show_a = bridge
        .on_cursor_event(
            &make(
                "t1",
                "run-a",
                "win:7",
                1,
                1,
                AgentCursorPhase::Acting,
                Some((0.2, 0.3)),
            ),
            &cfg,
        )
        .expect("Run A show accepted");
    assert_eq!(show_a["windowId"], json!(7));

    // Concurrent Run B ALSO starts at gen=1, seq=1: must NOT be suppressed by Run A.
    let show_b = bridge
        .on_cursor_event(
            &make(
                "t2",
                "run-b",
                "win:8",
                1,
                1,
                AgentCursorPhase::Acting,
                Some((0.7, 0.8)),
            ),
            &cfg,
        )
        .expect("Run B show accepted alongside live Run A");
    assert_eq!(show_b["windowId"], json!(8));

    // Run A hides while Run B is active on screen: records Run A's tombstone WITHOUT hiding Run B.
    let hide_a = bridge.on_cursor_event(
        &make("t1", "run-a", "win:7", 1, 2, AgentCursorPhase::Hidden, None),
        &cfg,
    );
    assert!(
        hide_a.is_none(),
        "hiding background Run A must not hide active Run B"
    );

    // Run B now hides -> actually emits scoped hide.
    let hide_b = bridge
        .on_cursor_event(
            &make("t2", "run-b", "win:8", 1, 2, AgentCursorPhase::Hidden, None),
            &cfg,
        )
        .expect("Run B hide emitted");
    assert_eq!(hide_b["op"], json!("hide"));
    assert_eq!(hide_b["reason"], json!("idle"));

    // Delayed show from Run A's already-hidden gen=1 MUST still be rejected by Run A's tombstone.
    assert!(
        bridge
            .on_cursor_event(
                &make(
                    "t1",
                    "run-a",
                    "win:7",
                    1,
                    3,
                    AgentCursorPhase::Acting,
                    Some((0.4, 0.5))
                ),
                &cfg,
            )
            .is_none(),
        "late Run A gen=1 show must be rejected after Run A tombstone"
    );
}

#[test]
fn show_direct_visuals_off_redraws_when_border_enabled_and_unbind_run_hides() {
    let mut bridge = NativeOverlayBridge::new();
    let off = HostCursorConfig {
        show_agent_cursor: false,
        cursor_window_border: false,
        ..HostCursorConfig::default()
    };

    // Starting with both visuals off returns None, but STILL saves active target + run_id.
    assert!(
        bridge
            .show_direct(
                Some(&ThreadId::new("t1")),
                Some("run-bind"),
                binding(7, "com.apple.TextEdit", "TextEdit"),
                AgentCursorPhase::Thinking,
                None,
                None,
                &off,
            )
            .is_none()
    );

    // Turning border ON later immediately redraws without needing another app call.
    let border_on = HostCursorConfig {
        show_agent_cursor: false,
        cursor_window_border: true,
        ..HostCursorConfig::default()
    };
    let redraw = bridge
        .on_settings_changed(&border_on)
        .expect("border enable immediately redraws direct bind target");
    assert_eq!(redraw["op"], json!("show"));
    assert_eq!(redraw["windowId"], json!(7));
    assert_eq!(redraw["showCursor"], json!(false));
    assert_eq!(redraw["showBorder"], json!(true));
    assert_eq!(redraw["overlayOnly"], json!(true));

    // Unrelated run finishing does not hide it.
    assert!(bridge.unbind_run("other-run").is_none());

    // Owning run finishing emits non-fatal idle hide and clears active state.
    let hide = bridge
        .unbind_run("run-bind")
        .expect("unbind_run emits hide for bind-only run");
    assert_eq!(hide, json!({"op": "hide", "reason": "idle"}));
    assert!(bridge.unbind_run("run-bind").is_none());
}

#[test]
fn cross_run_disable_unscoped_hide_and_bind_never_desyncs_scoped_owner() {
    let mut bridge = NativeOverlayBridge::new();
    let cfg_no_border = HostCursorConfig {
        show_agent_cursor: true,
        cursor_window_border: false,
        ..HostCursorConfig::default()
    };
    bridge.bind_target(
        ThreadId::new("t1"),
        "win:7",
        binding(7, "com.apple.TextEdit", "TextEdit"),
    );
    bridge.bind_target(
        ThreadId::new("t2"),
        "win:8",
        binding(8, "com.apple.Notes", "Notes"),
    );

    let make = |thread: &str,
                run: &str,
                target: &str,
                generation: u64,
                sequence: u64,
                phase: AgentCursorPhase,
                point: Option<(f64, f64)>,
                overlay_enabled: bool,
                overlay_only: bool| CursorPhaseEvent {
        thread_id: ThreadId::new(thread),
        snapshot: AgentCursorSnapshot {
            identity: AgentCursorOwner {
                environment_id: thread.into(),
                run_id: RunId::new(run),
                turn_id: "turn-1".into(),
                target_id: target.into(),
                generation,
                sequence,
            },
            phase,
            point: point.map(|(fx, fy)| AgentCursorPoint { fx, fy }),
            label: None,
            needs_you: None,
            action: None,
            target_bounds: None,
            swipe_trail: None,
        },
        hide_reason: None,
        overlay_enabled,
        overlay_only,
    };

    // 1. Run A is shown with cursorWindowBorder=false.
    let show_a = bridge
        .on_cursor_event(
            &make(
                "t1",
                "run-a",
                "win:7",
                1,
                1,
                AgentCursorPhase::Acting,
                Some((0.3, 0.4)),
                true,
                false,
            ),
            &cfg_no_border,
        )
        .expect("Run A show");
    assert_eq!(show_a["windowId"], json!(7));

    // 2. Run B toggles setEnabled(false): MUST emit unscoped overlayOnly idle hide (not a
    //    B-scoped hide that Swift would ignore while displaying A) and keep A as active owner.
    let hide_from_b = bridge
        .on_cursor_event(
            &make(
                "t2",
                "run-b",
                "win:8",
                1,
                1,
                AgentCursorPhase::Acting,
                Some((0.7, 0.8)),
                false,
                true,
            ),
            &cfg_no_border,
        )
        .expect("unscoped overlayOnly hide");
    assert_eq!(
        hide_from_b,
        json!({"op": "hide", "reason": "idle", "overlayOnly": true})
    );

    // 3. Re-enabling restores Run A (still active owner) cleanly.
    let restored_a = bridge
        .on_cursor_event(
            &make(
                "t2",
                "run-b",
                "win:8",
                1,
                1,
                AgentCursorPhase::Acting,
                Some((0.7, 0.8)),
                true,
                true,
            ),
            &cfg_no_border,
        )
        .expect("Run A restored");
    assert_eq!(restored_a["op"], json!("show"));
    assert_eq!(restored_a["windowId"], json!(7));
    assert_eq!(restored_a["identity"]["runId"], json!("run-a"));

    // 4. Unscoped show_direct from Run B bind_app while scoped Run A is active MUST NOT overwrite
    //    Run A or emit an unscoped show that Swift would reject.
    assert!(
        bridge
            .show_direct(
                Some(&ThreadId::new("t2")),
                Some("run-b"),
                binding(8, "com.apple.Notes", "Notes"),
                AgentCursorPhase::Thinking,
                None,
                None,
                &HostCursorConfig::default(),
            )
            .is_none()
    );
    assert!(bridge.has_scoped_active());

    // 5. Finishing Run A still emits scoped hide for Run A cleanly.
    let hide_a = bridge
        .on_cursor_event(
            &make(
                "t1",
                "run-a",
                "win:7",
                1,
                2,
                AgentCursorPhase::Hidden,
                None,
                true,
                false,
            ),
            &cfg_no_border,
        )
        .expect("Run A scoped hide still emitted");
    assert_eq!(hide_a["op"], json!("hide"));
    assert_eq!(hide_a["identity"]["runId"], json!("run-a"));
    assert!(!bridge.has_scoped_active());
}

#[test]
fn ending_newer_target_in_same_turn_does_not_reopen_gate_for_older_target() {
    let mut bridge = NativeOverlayBridge::new();
    let cfg = HostCursorConfig::default();
    bridge.bind_target(
        ThreadId::new("t1"),
        "win:7",
        binding(7, "com.apple.TextEdit", "TextEdit"),
    );
    bridge.bind_target(
        ThreadId::new("t1"),
        "win:8",
        binding(8, "com.apple.Notes", "Notes"),
    );

    // Same turn: A (gen 1) -> B (gen 2) -> terminal hide B (gen 2).
    assert!(
        bridge
            .on_cursor_event(
                &event(
                    "t1",
                    "win:7",
                    1,
                    1,
                    AgentCursorPhase::Acting,
                    Some((0.2, 0.2))
                ),
                &cfg,
            )
            .is_some()
    );
    assert!(
        bridge
            .on_cursor_event(
                &event(
                    "t1",
                    "win:8",
                    2,
                    1,
                    AgentCursorPhase::Acting,
                    Some((0.8, 0.8))
                ),
                &cfg,
            )
            .is_some()
    );
    assert!(
        bridge
            .on_cursor_event(
                &event("t1", "win:8", 2, 2, AgentCursorPhase::Hidden, None),
                &cfg,
            )
            .is_some()
    );

    // Replayed same-sequence overlayOnly event for A (gen 1) MUST be rejected.
    let mut replay_a = event(
        "t1",
        "win:7",
        1,
        1,
        AgentCursorPhase::Acting,
        Some((0.2, 0.2)),
    );
    replay_a.overlay_only = true;
    assert!(
        bridge.on_cursor_event(&replay_a, &cfg).is_none(),
        "ending B (gen 2) must not reopen same-turn gate for stale A (gen 1) replay"
    );

    // Fresh switch back to A at gen 3 MUST succeed.
    let fresh_a = bridge
        .on_cursor_event(
            &event(
                "t1",
                "win:7",
                3,
                1,
                AgentCursorPhase::Acting,
                Some((0.5, 0.5)),
            ),
            &cfg,
        )
        .expect("fresh A at gen 3 accepted");
    assert_eq!(fresh_a["windowId"], json!(7));
    assert_eq!(fresh_a["identity"]["generation"], json!(3));
}

#[test]
fn daemon_cursor_sync_emits_monotonic_frames_and_queues_forgets_on_unbind_end_turn_and_stop() {
    use super::super::cursor_sync::{FrameOutcome, HostCursorEmitter};

    let mut bridge = NativeOverlayBridge::new();
    let mut emitter = HostCursorEmitter::new();
    let cfg = HostCursorConfig::default();
    let t1 = ThreadId::new("t1");
    let t2 = ThreadId::new("t2");

    bridge.bind_target(t1.clone(), "win:7", binding(7, "Editor", "Bot"));
    let _ = bridge.on_cursor_event(
        &event(
            "t1",
            "win:7",
            1,
            1,
            AgentCursorPhase::Acting,
            Some((0.5, 0.5)),
        ),
        &cfg,
    );

    // Non-finite coords are rejected cleanly.
    assert!(
        bridge
            .build_active_host_cursor_frame(&mut emitter, &cfg, f64::NAN, 100.0)
            .is_none()
    );

    // Acting phase -> visible: true, pressed: true, monotonic (epoch 1, gen 1).
    let f1 = bridge
        .build_active_host_cursor_frame(&mut emitter, &cfg, 320.0, 240.0)
        .expect("daemon cursor frame");
    assert_eq!(f1.key, host_cursor_key(&t1, "win:7"));
    assert_eq!((f1.epoch, f1.generation), (1, 1));
    assert!(f1.visible);
    assert!(f1.pressed);
    emitter.record_outcome(&f1, FrameOutcome::Applied);
    assert_eq!(emitter.acked_generation(&f1.key), Some((1, 1)));

    // Capture suppresses visibility without losing target tracking; NotDelivered keeps ack at (1, 1).
    let _ = bridge.begin_capture();
    let f2 = bridge
        .build_active_host_cursor_frame(&mut emitter, &cfg, 320.0, 240.0)
        .expect("capture hidden frame");
    assert!(!f2.visible);
    assert!(!f2.pressed);
    emitter.record_outcome(&f2, FrameOutcome::NotDelivered);
    assert_eq!(emitter.acked_generation(&f2.key), Some((1, 1)));
    let _ = bridge.end_capture(&cfg);

    // unbind_target queues host_cursor_forget for t1:win:7.
    assert!(bridge.unbind_target(&t1, "win:7").is_some());
    assert_eq!(
        bridge.drain_pending_cursor_forgets(),
        vec![host_cursor_key(&t1, "win:7")]
    );

    // end_turn hides active target and queues forget.
    bridge.bind_target(t1.clone(), "win:8", binding(8, "Editor", "Bot"));
    let _ = bridge.on_cursor_event(
        &event(
            "t1",
            "win:8",
            2,
            1,
            AgentCursorPhase::Moving,
            Some((0.2, 0.3)),
        ),
        &cfg,
    );
    assert!(bridge.end_turn(&t1, "turn-1").is_some());
    let turn_forgets = bridge.drain_pending_cursor_forgets();
    assert!(
        turn_forgets.contains(&host_cursor_key(&t1, "win:8")),
        "end_turn must queue host_cursor_forget for turn's active target: {turn_forgets:?}"
    );

    // unbind_thread queues forgets for every target on that thread.
    bridge.bind_target(t2.clone(), "win:9", binding(9, "Notes", "Bot"));
    bridge.bind_target(t2.clone(), "win:10", binding(10, "Notes", "Bot"));
    let _ = bridge.unbind_thread(&t2);
    let mut t2_forgets = bridge.drain_pending_cursor_forgets();
    t2_forgets.sort();
    assert_eq!(
        t2_forgets,
        vec![
            host_cursor_key(&t2, "win:10"),
            host_cursor_key(&t2, "win:9"),
        ]
    );

    // Emergency stop queues forgets for all tracked targets.
    bridge.bind_target(t1.clone(), "win:11", binding(11, "Notes", "Bot"));
    assert!(
        bridge
            .set_suppressed(Some(OverlaySuppression::EmergencyStopped))
            .is_some()
    );
    let stop_forgets = bridge.drain_pending_cursor_forgets();
    assert!(stop_forgets.contains(&host_cursor_key(&t1, "win:11")));
}

#[test]
fn the_staged_window_alone_keeps_a_border_whatever_the_setting_says() {
    let mut bridge = NativeOverlayBridge::new();
    let thread = ThreadId::new("t1");
    let border_off = HostCursorConfig {
        cursor_window_border: false,
        ..HostCursorConfig::default()
    };
    for (target, window) in [("staged", 7), ("other", 8)] {
        bridge.bind_target(thread.clone(), target, binding(window, "app", "bot"));
        bridge.set_target_tool(&thread, target, Some("click"));
    }
    bridge.set_staged(Some(7));
    let show = |bridge: &mut NativeOverlayBridge, target: &str, seq: u64, phase| {
        bridge
            .on_cursor_event(
                &event("t1", target, seq, seq, phase, Some((0.5, 0.5))),
                &border_off,
            )
            .expect("shown")
    };
    let staged = show(&mut bridge, "staged", 1, AgentCursorPhase::Resting);
    assert_eq!(
        (&staged["showBorder"], &staged["hold"]),
        (&json!(true), &json!(true))
    );
    let other = show(&mut bridge, "other", 2, AgentCursorPhase::Acting);
    assert_eq!(
        (&other["showBorder"], other.get("hold")),
        (&json!(false), None)
    );
    let staged = show(&mut bridge, "staged", 3, AgentCursorPhase::Acting);
    assert_eq!(staged["hold"], json!(true));
    bridge.set_staged(None);
    let back = bridge.on_settings_changed(&border_off).expect("redrawn");
    assert_eq!(
        (&back["showBorder"], back.get("hold")),
        (&json!(false), None)
    );
}
