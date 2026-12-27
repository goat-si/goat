use super::*;

#[test]
fn core_signature_paths_exclude_unavailable_paths_and_fit_budget() {
    for unavailable in [
        "thread.unwatch",
        "pull_request.watch",
        "pull_request.unwatch",
    ] {
        assert!(
            !CORE_SIGNATURE_PATHS.contains(&unavailable),
            "{unavailable} must not be listed in CORE_SIGNATURE_PATHS until implemented"
        );
    }
    let sigs = core_signatures(registry());
    assert_eq!(sigs.len(), CORE_SIGNATURE_PATHS.len());
    let added = format!("\nCommon paths: {}", sigs.join(" "));
    assert!(
        added.encode_utf16().count() <= 1500,
        "common paths exceeded 1500 UTF-16 budget: {}",
        added.encode_utf16().count()
    );
}

/// The arguments a coordinator needs on its first call are named where it looks first.
#[test]
fn common_paths_name_the_arguments_a_first_call_needs() {
    let sigs = core_signatures(registry());
    let of = |path: &str| {
        sigs.iter()
            .find(|s| s.starts_with(&format!("({path} ")))
            .unwrap_or_else(|| panic!("{path} is not listed"))
            .clone()
    };
    assert_eq!(
        of("thread.launch"),
        "(thread.launch :title :host? :projectId? :modelSelection? :runtimeMode? :workspaceStrategy? :message? ...)"
    );
    assert_eq!(
        of("host.status"),
        "(host.status :host? :placement? :compact? ...)"
    );
    assert_eq!(
        of("provider.list"),
        "(provider.list :search? :host? :allHosts? :compact?)"
    );
    assert_eq!(
        of("thread.status"),
        "(thread.status :threadId? :threadIds? :host?)"
    );
    // Every pinned argument exists on its path, so a renamed one cannot stay advertised.
    for (path, pinned) in PINNED_OPTIONALS {
        let entry = entry(path).unwrap_or_else(|| panic!("missing {path}"));
        for key in *pinned {
            assert!(
                entry["inputSchema"]["properties"].get(*key).is_some(),
                "{path} has no {key}"
            );
        }
    }
}

#[test]
fn common_paths_name_the_image_tools_with_their_key_options() {
    let tool = listed_tools(registry(), goat2_contracts::AgentToolListing::Core, |_| {
        false
    })
    .into_iter()
    .find(|t| t.name == "goat_call")
    .expect("goat_call listed");
    let description = tool.description.as_deref().unwrap_or_default();
    for signature in [
        "(media.generate_image :prompt :provider? :transparentBackground? :outputPath? :clientRequestId ...)",
        "(media.edit_image :prompt :provider? :referenceImages :transparentBackground? :outputPath? :clientRequestId ...)",
    ] {
        assert!(
            description.contains(signature),
            "{signature}: {description}"
        );
    }
}

#[test]
fn html_preview_is_blocked_in_plan_even_with_read_effect() {
    assert!(!plan_mode_allows_path(
        "html.preview",
        &json!({"effect":"read"})
    ));
}

#[test]
fn plan_mode_blocks_every_non_read_listed_path_except_explicit_allowlist() {
    const EXPLICIT_NON_READ_ALLOWLIST: &[&str] = &[
        "code.run",
        "request.ask",
        "handoff.withdraw",
        "decision.escalate",
        "origin.report",
        "thread.report_result",
        "user.send",
        "thread.start",
        "task.create",
        "thread.launch",
        "thread.fork",
    ];
    let mut checked_reads = 0usize;
    let mut checked_blocked = 0usize;
    for entry in registry() {
        let path = entry["path"].as_str().expect("registry path");
        let effect = entry["effect"].as_str().expect("registry effect");
        let allowed = plan_mode_allows_path(path, entry);
        if path == "html.preview" {
            assert!(!allowed, "preview scripts may send public network requests");
            checked_blocked += 1;
        } else if effect == "read" {
            assert!(
                allowed,
                "read-only path {path} must stay allowed in Plan mode"
            );
            checked_reads += 1;
        } else if EXPLICIT_NON_READ_ALLOWLIST.contains(&path) {
            assert!(
                allowed,
                "allowlisted path {path} must reach its dedicated Plan-mode handler"
            );
        } else {
            assert!(
                !allowed,
                "non-read path {path} (effect={effect}) must be blocked by Plan mode guard"
            );
            checked_blocked += 1;
        }
    }
    assert!(
        checked_reads >= 40,
        "expected >=40 read paths, saw {checked_reads}"
    );
    assert!(
        checked_blocked >= 60,
        "expected >=60 blocked write/destructive paths, saw {checked_blocked}"
    );
    // Spot-check every concrete bypass called out in security review.
    for must_block in [
        "terminal.open",
        "terminal.write",
        "terminal.clear",
        "terminal.restart",
        "terminal.close",
        "screen.run",
        "computer_use.request",
        "computer_use.update",
        "device.open",
        "device.close",
        "workspace.write",
        "worktree.handoff",
        "worktree.remove",
        "worktree.cleanup",
        "thread.send",
        "thread.send_attachments",
        "thread.merge_back",
        "thread.interrupt",
        "thread.stop",
        "thread.organize",
        "thread.resend",
        "pull_request.link",
        "html.render",
        "bot.notes_change",
        "bot.wait_until",
        "bot.cancel_wait",
        "ssh.thread_launch",
        "ssh.host_add",
        "ssh.host_forget",
        "decision.request",
    ] {
        let entry =
            entry(must_block).unwrap_or_else(|| panic!("missing registry entry {must_block}"));
        assert!(
            !plan_mode_allows_path(must_block, entry),
            "{must_block} must be blocked in Plan mode"
        );
    }
}

#[test]
fn signature_shows_all_keys_for_normal_schemas_and_preserves_oversized_keys() {
    let launch = entry("thread.launch").expect("thread.launch registered");
    let sig = signature(launch);
    assert!(
        !sig.contains("..."),
        "normal schema signature must not truncate optional keys: {sig}"
    );
    assert!(sig.contains(":workspaceStrategy?"), "{sig}");
    assert!(sig.contains(":reportDelivery?"), "{sig}");

    let ws_schema = &launch["inputSchema"]["properties"]["workspaceStrategy"];
    let variants = ws_schema["oneOf"]
        .as_array()
        .expect("thread.launch workspaceStrategy must expose explicit oneOf variants");
    let variant_types: Vec<&str> = variants
        .iter()
        .filter_map(|v| v["properties"]["type"]["const"].as_str())
        .collect();
    assert_eq!(
        variant_types,
        ["root", "worktree", "existing_worktree", "snapshot"]
    );
    let worktree_variant = variants
        .iter()
        .find(|v| v["properties"]["type"]["const"] == "worktree")
        .unwrap();
    assert!(
        worktree_variant["properties"]["baseRef"].is_object(),
        "worktree variant must list baseRef property"
    );
    let wt_required: Vec<&str> = worktree_variant["required"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(
        wt_required,
        ["type"],
        "baseRef must be optional on worktree strategy"
    );
    let shapes = goat2_host_mcp_catalog::shapes::argument_shapes(launch)
        .expect("thread.launch argument shapes");
    let ws_shape = shapes["workspaceStrategy"].as_str().unwrap_or_default();
    assert!(ws_shape.contains("baseRef?"), "{ws_shape}");
    assert!(ws_shape.contains("worktreePath"), "{ws_shape}");

    let mut oversized = launch.clone();
    oversized["inputSchema"]["properties"]["é".repeat(800)] = json!({"type": "string"});
    assert!(
        signature(&oversized).len() > 1500,
        "oversized key must remain visible so signature budget validation catches it"
    );
}

#[test]
fn pull_request_aliases_resolve_to_canonical_paths() {
    for (alias, canonical) in [
        ("link_pull_request", "pull_request.link"),
        ("list_thread_pull_requests", "pull_request.list"),
        ("watch_pull_request", "pull_request.watch"),
        ("unwatch_pull_request", "pull_request.unwatch"),
    ] {
        let found = entry(alias).unwrap_or_else(|| panic!("missing alias {alias}"));
        assert_eq!(found["path"], canonical);
    }
}
