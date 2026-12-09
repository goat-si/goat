use super::*;

#[test]
fn read_only_target_table_is_strictly_sorted_and_excludes_dispatchers_and_writes() {
    for pair in GOAT_READ_ONLY_TARGETS.windows(2) {
        assert!(
            pair[0] < pair[1],
            "GOAT_READ_ONLY_TARGETS must be strictly sorted without duplicates: {:?} >= {:?}",
            pair[0],
            pair[1]
        );
    }
    for forbidden in [
        "goat_call",
        "surface.call",
        "goat_surface_call",
        "goat_screen_run",
        "screen.run",
        "worktree.remove",
        "goat_worktree_remove",
        "worktree.cleanup",
        "terminal.write",
        "terminal.open",
        "thread.start",
        "thread.send",
        "thread.fork",
        "thread.merge_back",
        "thread.organize",
        "workspace.write",
        "project.create",
        "project.update",
        "memory.remember",
        "memory.edit",
        "memory.forget",
        "environment.settings_update",
        "appearance.theme_set",
        "goat_appearance_theme_set",
        "theme.set",
        "goat_theme_set",
        "machine.color_set",
        "goat_machine_color_set",
        "machine.cordon",
        "goat_machine_cordon",
        "machine.uncordon",
        "goat_machine_uncordon",
        "machine.drain",
        "goat_machine_drain",
        "machine.complete_drain",
        "goat_machine_complete_drain",
        "bot.create",
        "bot.wait_until",
        "bot.cancel_wait",
        "goat_bot_wait_until",
        "goat_bot_cancel_wait",
        "goat_bot_create",
        "bot.update",
        "goat_bot_update",
        "skill.set_enabled",
        "goat_skill_set_enabled",
        "decision.answer",
        "handoff.create",
        "html.render",
        "task.create",
        "thread.launch",
    ] {
        assert!(
            !is_read_only_goat_target(forbidden),
            "non-read tool {forbidden} must never be in GOAT_READ_ONLY_TARGETS"
        );
    }
}

#[test]
fn classifies_read_only_vs_approval_required_goat_mcp_calls_fail_closed() {
    // Direct read-only tools.
    assert!(is_read_only_goat_mcp_call(
        "mcp__goat__goat_describe",
        &json!({"query": "thread"})
    ));
    assert!(is_read_only_goat_mcp_call(
        "mcp__goat__goat_thread_read",
        &json!({"threadId": "t1"})
    ));
    assert!(is_read_only_goat_mcp_call(
        "mcp__goat__goat_task_read",
        &json!({"taskId": "t1"})
    ));
    assert!(is_read_only_goat_mcp_call(
        "mcp__goat__goat_host_diagnostics",
        &json!({})
    ));
    assert!(is_read_only_goat_mcp_call(
        "mcp__goat__goat_machine_placement",
        &json!({})
    ));

    // Direct write / screen / unknown / non-GOAT tools require approval.
    for (tool, input) in [
        ("mcp__goat__goat_screen_run", json!({"code": "1+1"})),
        ("mcp__goat__goat_worktree_remove", json!({})),
        ("mcp__goat__goat_terminal_write", json!({})),
        ("mcp__goat__goat_machine_cordon", json!({})),
        ("mcp__goat__goat_machine_uncordon", json!({})),
        ("mcp__goat__goat_machine_drain", json!({})),
        ("mcp__goat__goat_machine_complete_drain", json!({})),
        ("mcp__goat__unknown_future_tool", json!({})),
        ("mcp__goat__", json!({})),
        ("mcp__other__goat_describe", json!({})),
        ("Bash", json!({"command": "ls"})),
    ] {
        assert!(
            !is_read_only_goat_mcp_call(tool, &input),
            "{tool} {input} must require approval"
        );
    }

    // `goat_call` with unambiguous read-only paths/aliases (including nested `surface.call`).
    for input in [
        json!({"path": "appearance.theme_read", "args": {}}),
        json!({"path": "goat_appearance_theme_read", "args": {}}),
        json!({"path": "thread.read", "args": {"threadId": "t1"}}),
        json!({"path": "task.read", "args": {"taskId": "t1"}}),
        json!({"path": "goat_task_read", "args": {"taskId": "t1"}}),
        json!({"path": "memory.search", "args": {"query": "foo"}}),
        json!({"path": "memory.recall", "args": {"query": "foo"}}),
        json!({"path": "memory_search", "args": {"query": "foo"}}),
        json!({"path": "memory.source", "args": {}}),
        json!({"path": "memory.status", "args": {}}),
        json!({"path": "bot.notes_read", "args": {}}),
        json!({"path": "bot.list_waits", "args": {}}),
        json!({"path": "goat_bot_list_waits", "args": {}}),
        json!({"path": "bot.list", "args": {}}),
        json!({"path": "goat_bot_list", "args": {}}),
        json!({"path": "bot.read", "args": {"botId": "goat"}}),
        json!({"path": "goat_bot_read", "args": {"botId": "goat"}}),
        json!({"path": "channel.list", "args": {}}),
        json!({"path": "goat_channel_list", "args": {}}),
        json!({"path": "channel.status", "args": {}}),
        json!({"path": "goat_channel_status", "args": {}}),
        json!({"path": "environment.settings_schema", "args": {}}),
        json!({"path": "goat_environment_settings_schema", "args": {}}),
        json!({"path": "mcp_server.list", "args": {}}),
        json!({"path": "goat_mcp_server_list", "args": {}}),
        json!({"path": "mcp_server.status", "args": {}}),
        json!({"path": "goat_mcp_server_status", "args": {}}),
        json!({"path": "secret.list", "args": {}}),
        json!({"path": "goat_secret_list", "args": {}}),
        json!({"path": "skill.list", "args": {}}),
        json!({"path": "goat_skill_list", "args": {}}),
        json!({"path": "appearance.theme_read", "args": {}}),
        json!({"path": "goat_appearance_theme_read", "args": {}}),
        json!({"path": "machine.placement", "args": {}}),
        json!({"path": "goat_machine_placement", "args": {}}),
        json!({"path": "machine.status", "args": {}}),
        json!({"path": "host.diagnostics", "args": {}}),
        json!({"path": "goat_host_diagnostics", "args": {}}),
        json!({"path": "project.list", "args": {}}),
        json!({"path": "worktree.inventory", "args": {}}),
        json!({"path": "terminal.read", "args": {}}),
        json!({"path": "orchestrator_capabilities", "args": {}}),
        json!({"name": "thread.list", "arguments": {}}),
        json!({"resource": "thread", "verb": "status"}),
        json!({"path": "surface.call", "args": {"path": "thread.read", "args": {"threadId": "t1"}}}),
    ] {
        assert!(
            is_read_only_goat_mcp_call(GOAT_CALL_TOOL, &input),
            "expected read-only auto-allow for {input}"
        );
    }

    // `goat_call` with write/destructive, screen, empty, unknown, conflicting, or nested destructive targets.
    for input in [
        json!({"path": "appearance.theme_set", "args": {"themeId": "midnight", "clientRequestId": "k1"}}),
        json!({"path": "theme.set", "args": {"themeId": "midnight", "clientRequestId": "k2"}}),
        json!({"path": "goat_theme_set", "args": {"themeId": "midnight", "clientRequestId": "k3"}}),
        json!({"path": "machine.color_set", "args": {"color": "#0169cc", "clientRequestId": "k4"}}),
        json!({"path": "machine.cordon", "args": {"nodeId": "mac-studio", "clientRequestId": "k5"}}),
        json!({"path": "goat_machine_cordon", "args": {"nodeId": "mac-studio", "clientRequestId": "k6"}}),
        json!({"path": "machine.uncordon", "args": {"nodeId": "mac-studio", "clientRequestId": "k7"}}),
        json!({"path": "goat_machine_uncordon", "args": {"nodeId": "mac-studio", "clientRequestId": "k8"}}),
        json!({"path": "machine.drain", "args": {"nodeId": "mac-studio", "clientRequestId": "k9"}}),
        json!({"path": "goat_machine_drain", "args": {"nodeId": "mac-studio", "clientRequestId": "k10"}}),
        json!({"path": "machine.complete_drain", "args": {"nodeId": "mac-studio", "clientRequestId": "k11"}}),
        json!({"path": "goat_machine_complete_drain", "args": {"nodeId": "mac-studio", "clientRequestId": "k12"}}),
        json!({"path": "worktree.remove", "args": {"worktreeId": "w1"}}),
        json!({"path": "terminal.write", "args": {"data": "rm -rf /"}}),
        json!({"path": "thread.start", "args": {"task": "hi"}}),
        json!({"path": "task.cancel", "args": {"taskId": "t1"}}),
        json!({"path": "workspace.write", "args": {"path": "a.txt", "content": "x"}}),
        json!({"path": "project.create", "args": {"name": "p"}}),
        json!({"path": "bot.create", "args": {"name": "b", "clientRequestId": "c1"}}),
        json!({"path": "goat_bot_create", "args": {"name": "b", "clientRequestId": "c1"}}),
        json!({"path": "bot.update", "args": {"botId": "goat", "instructions": "x", "clientRequestId": "u1"}}),
        json!({"path": "goat_bot_update", "args": {"botId": "goat", "instructions": "x", "clientRequestId": "u1"}}),
        json!({"path": "skill.set_enabled", "args": {"name": "browser", "enabled": false, "clientRequestId": "s1"}}),
        json!({"path": "goat_skill_set_enabled", "args": {"name": "browser", "enabled": false, "clientRequestId": "s1"}}),
        json!({"path": "screen.run", "args": {"code": "screen.tab()"}}),
        json!({"path": "goat_screen_run", "args": {"code": "screen.tab()"}}),
        json!({"path": "unknown.tool", "args": {}}),
        json!({"path": "thread.read", "name": "worktree.remove"}),
        json!({"path": "thread.read", "tool": "worktree.remove"}),
        json!({"path": "thread.read", "resource": "worktree", "verb": "remove"}),
        json!({"path": "thread.read", "resource": "worktree"}),
        json!({"path": "thread.read", "args": {"a": 1}, "arguments": {"a": 2}}),
        json!({"path": "surface.call", "args": {"path": "worktree.remove"}}),
        json!({"path": "surface.call", "args": {"path": "screen.run"}}),
        json!({"path": "surface.call"}),
        json!({"path": "goat_call"}),
        json!({}),
        json!({"path": ""}),
        json!({"path": " thread.read "}),
        json!({"path": "THREAD.READ"}),
    ] {
        assert!(
            !is_read_only_goat_mcp_call(GOAT_CALL_TOOL, &input),
            "expected approval required (fail-closed) for {input}"
        );
    }
}

#[test]
fn summarize_tool_request_redacts_screen_and_goat_call_args() {
    assert_eq!(
        summarize_tool_request(
            "mcp__goat__goat_screen_run",
            &json!({"code": "secret_js()"})
        ),
        "Screen tool"
    );
    assert_eq!(
        summarize_tool_request(
            GOAT_CALL_TOOL,
            &json!({"path": "screen.run", "args": {"code": "secret_js()"}})
        ),
        "Screen tool"
    );
    assert_eq!(
        summarize_tool_request(
            GOAT_CALL_TOOL,
            &json!({"name": "worktree.remove", "args": {"token": "secret-val"}})
        ),
        "mcp__goat__goat_call: worktree.remove"
    );
    // Ambiguous/unresolved `goat_call` fails closed under screen redaction (no raw args leaked).
    let ambiguous = summarize_tool_request(
        GOAT_CALL_TOOL,
        &json!({"path": "thread.read", "name": "worktree.remove", "args": {"token": "secret-val"}}),
    );
    assert_eq!(ambiguous, "Screen tool");
    assert!(!ambiguous.contains("secret-val"));

    // Universal Code Mode (`goat_run` / `code.run`) summarizes as "Code mode" and never leaks raw JS.
    let code_direct =
        summarize_tool_request("mcp__goat__goat_run", &json!({"code": "secret_js()"}));
    assert_eq!(code_direct, "Code mode");
    assert!(!code_direct.contains("secret_js"));

    let code_dispatched = summarize_tool_request(
        GOAT_CALL_TOOL,
        &json!({"path": "code.run", "args": {"code": "secret_js()"}}),
    );
    assert_eq!(code_dispatched, "Code mode");
    assert!(!code_dispatched.contains("secret_js"));
}
