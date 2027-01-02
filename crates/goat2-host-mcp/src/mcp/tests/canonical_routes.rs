/// An absolute path on this OS for a Unix-style test path: "/a" on Unix, "C:\\a" on Windows,
/// where a path without a drive is not absolute and the router refuses it
/// (worktree_paths_that_are_not_absolute_are_refused).
fn abs_path(unix: &str) -> String {
    if cfg!(windows) {
        format!("C:{}", unix.replace('/', "\\"))
    } else {
        unix.to_owned()
    }
}

/// The catalog's worktree and project.clone examples name Unix paths ("/example"). On Windows their
/// absolute-path fields get a drive so the example is a valid call there too; every other example
/// is sent as written.
fn os_example_args(path: &str, args: &Value) -> Value {
    let mut args = args.clone();
    let fields: &[&str] = match path {
        "worktree.inventory" | "worktree.cleanup" => &["repo"],
        "worktree.remove" => &["path"],
        "project.clone" => &["targetDir"],
        _ => &[],
    };
    for field in fields {
        if let Some(value) = args.get(*field).and_then(Value::as_str) {
            args[*field] = json!(abs_path(value));
        }
    }
    args
}

/// Exercise the real Service admission and dispatcher over HTTP, with effects confined to Fake.
#[tokio::test]
async fn every_canonical_example_reaches_a_handler() {
    let (url, host) = serve().await;
    for e in registry() {
        let path = e["path"].as_str().unwrap();
        if e.get("canonicalPath").unwrap_or(&e["path"]).as_str() != Some(path) {
            continue;
        }
        for example in e["examples"].as_array().unwrap() {
            let before = host.routes.lock().unwrap().len();
            let token = if path == "thread.report_result" {
                "worker"
            } else {
                "parent"
            };
            // goat_call refuses the meta tools as its path (no meta hops): call them directly.
            let result = if matches!(path, "surface.describe" | "surface.call") {
                call(
                    &url,
                    token,
                    e["name"].as_str().unwrap(),
                    example["args"].clone(),
                )
                .await
            } else {
                call(
                    &url,
                    token,
                    "goat_call",
                    json!({"path": path, "args": os_example_args(path, &example["args"])}),
                )
                .await
            };
            let recorded = host.routes.lock().unwrap();
            match path {
                "screen.run" => {
                    assert_eq!(
                        result["error"]["reason"], "screen_runtime_not_ready",
                        "{path}: {result}"
                    );
                    assert_eq!(&recorded[before..], &[] as &[&str]);
                }
                "code.run" => {
                    assert_eq!(
                        result["error"]["reason"], "code_mode_disabled",
                        "{path}: {result}"
                    );
                    assert_eq!(&recorded[before..], &[] as &[&str]);
                }
                "operation.read" | "operation.wait" | "operation.cancel" => {
                    assert_eq!(result["error"]["reason"], "not_found", "{path}: {result}");
                    assert_eq!(&recorded[before..], &[] as &[&str]);
                }
                "surface.describe" => {
                    assert_eq!(result["status"], "ok", "{path}: {result}");
                    assert_eq!(result["value"]["depth"], "surface", "{result}");
                    assert_eq!(&recorded[before..], &[] as &[&str]);
                }
                "surface.call" => {
                    assert_eq!(result["status"], "ok", "{path}: {result}");
                    assert_eq!(example["args"]["path"], "thread.list");
                    assert_eq!(result["value"], json!({}));
                    assert_eq!(&recorded[before..], &["thread.list"]);
                }
                "queued_run.start" => {
                    assert_eq!(result["status"], "ok", "{path}: {result}");
                    assert_eq!(&recorded[before..], &[path]);
                }
                // One read for a thread, one for each of several.
                "thread.status" => {
                    assert_eq!(result["status"], "ok", "{path}: {result}");
                    let named = example["args"]["threadIds"].as_array().map(Vec::len);
                    match named {
                        None => assert_eq!(result["value"], json!({}), "{path}: {result}"),
                        Some(n) => assert_eq!(result["value"]["returned"], n, "{path}: {result}"),
                    }
                    assert_eq!(&recorded[before..], vec![path; named.unwrap_or(1)]);
                }
                "thread.start" => {
                    assert_eq!(result["status"], "ok", "{path}: {result}");
                    assert_eq!(
                        result["value"],
                        json!({"threadId":"parent", "task":example["args"]["task"]})
                    );
                    assert_eq!(&recorded[before..], &["thread.start"]);
                }
                "thread.fork"
                | "thread.merge_back"
                | "thread.organize"
                | "decision.list"
                | "decision.read"
                | "decision.answer"
                | "decision.escalate"
                | "worktree.list"
                | "worktree.inventory"
                | "worktree.cleanup"
                | "worktree.remove"
                | "workspace.list"
                | "workspace.read"
                | "workspace.search"
                | "project.list"
                | "provider.list"
                | "provider.diagnose"
                | "provider.addable_list"
                | "terminal.list"
                | "terminal.read"
                | "terminal.open"
                | "terminal.write"
                | "terminal.clear"
                | "terminal.restart"
                | "terminal.close"
                | "project.read"
                | "project.create"
                | "project.update"
                | "thread.send"
                | "thread.send_attachments"
                | "attachment.prepare_upload"
                | "attachment.deliver"
                | "attachment.pending_list"
                | "attachment.discard"
                | "thread.read"
                | "thread.turn_diff"
                | "thread.launch"
                | "task.create"
                | "origin.report"
                | "artifact.pull"
                | "artifact.push"
                | "thread.list"
                | "thread.wait"
                | "thread.replies_inbox"
                | "mailbox.register"
                | "mailbox.send"
                | "mailbox.read"
                | "mailbox.wait"
                | "mailbox.close"
                | "thread.stop"
                | "thread.interrupt"
                | "thread.resend"
                | "thread.report_result"
                | "user.send"
                | "request.ask"
                | "bot.notes_read"
                | "bot.wait_until"
                | "bot.list_waits"
                | "bot.cancel_wait"
                | "bot.notes_change"
                | "bot.proactive_update"
                | "host.status"
                | "host.diagnostics"
                | "environment.settings_read"
                | "environment.settings_update"
                | "environment.usage"
                | "provider.set_enabled"
                | "provider.update"
                | "provider.set_default"
                | "provider.use"
                | "provider.check"
                | "provider.add"
                | "provider.remove"
                | "provider.install"
                | "provider.login"
                | "provider.auth_respond"
                | "provider.logout"
                | "pen.phone_pairings"
                | "pen.pair_machine"
                | "pen.unpair_machine"
                | "pen.create_phone_invite"
                | "pen.answer_phone_pairing"
                | "pen.cancel_phone_invite"
                | "machine.status"
                | "machine.connect"
                | "machine.trust"
                | "machine.forget"
                | "machine.cordon"
                | "machine.uncordon"
                | "machine.drain"
                | "machine.complete_drain"
                | "machine.hide"
                | "machine.unhide"
                | "machine.decommission"
                | "machine.decommission_status"
                | "machine.placement"
                | "memory.search"
                | "memory.read"
                | "memory.edit"
                | "memory.remember"
                | "memory.forget"
                | "memory.source"
                | "memory.status"
                | "schedule.create"
                | "schedule.list"
                | "schedule.update"
                | "schedule.delete"
                | "schedule.run"
                | "schedule.delivery_list"
                | "schedule.test_filter"
                | "scheduler.status"
                | "decision.request"
                | "html.preview"
                | "task.read"
                | "task.cancel"
                | "thread.search"
                | "thread.unwatch"
                | "pull_request.link"
                | "pull_request.list"
                | "pull_request.watch"
                | "pull_request.unwatch"
                | "pull_request.read"
                | "pull_request.checks"
                | "pull_request.activity"
                | "pull_request.action"
                | "pull_request.create"
                | "review_findings.record"
                | "review_findings.export"
                | "cloud.capabilities"
                | "cloud.preflight"
                | "cloud.status"
                | "cloud.start"
                | "cloud.sleep"
                | "cloud.wake"
                | "cloud.keep_awake"
                | "cloud.raise_budget"
                | "cloud.stop"
                | "computer_use.request"
                | "computer_use.update"
                | "browser.export_state"
                | "browser.import_state"
                | "queue.list"
                | "queue.read"
                | "queue.hold"
                | "queue.edit"
                | "queue.cancel"
                | "queue.reorder"
                | "queue.resume"
                | "goal.pause"
                | "goal.resume"
                | "thread.side_chat.create"
                | "thread.pre_compact_fork"
                | "ssh.thread_launch"
                | "project.secrets_check"
                | "ssh.host_list"
                | "ssh.host_status"
                | "ssh.host_prepare"
                | "ssh.host_add"
                | "ssh.host_forget"
                | "docs.search"
                | "docs.read"
                | "repo.map"
                | "environment.read"
                | "environment.settings_schema"
                | "bot.list"
                | "bot.read"
                | "bot.create"
                | "bot.update"
                | "mcp_server.list"
                | "mcp_server.status"
                | "mcp.events"
                | "workflow.run"
                | "skill.list"
                | "skill.set_enabled"
                | "secret.list"
                | "secret.fetch"
                | "secret.set"
                | "secret.create"
                | "secret.rotate"
                | "secret.update"
                | "secret.restore_previous_password"
                | "secret.prepare_fill"
                | "secret.enroll_totp"
                | "secret.delete"
                | "secret.locate_peer_vault"
                | "channel.list"
                | "channel.status"
                | "control.find"
                | "control.plan"
                | "control.run"
                | "control.status"
                | "control.undo"
                | "device.list"
                | "device.open"
                | "device.screenshot"
                | "device.close"
                | "artifact.create"
                | "artifact.update"
                | "artifact.read"
                | "artifact.list"
                | "goat_apps.discover"
                | "goat_apps.list"
                | "goat_apps.manage"
                | "artifact.delete"
                | "artifact.rename"
                | "artifact.promote"
                | "process.run"
                | "process.read"
                | "process.list"
                | "process.stop"
                | "server.start"
                | "server.list"
                | "server.open"
                | "server.logs"
                | "server.restart"
                | "server.stop"
                | "server.stop_all"
                | "job.create"
                | "job.list"
                | "job.read"
                | "job.stop_running"
                | "thread_group.create"
                | "thread_group.list"
                | "thread_group.read"
                | "thread_group.update"
                | "thread_group.delete"
                | "thread_group.spawn"
                | "thread.force_stop"
                | "board.read"
                | "board.post"
                | "board.wait"
                | "board.ack"
                | "board.channel"
                | "board.members"
                | "board.join"
                | "board.leave"
                | "board.plan.read"
                | "board.plan.update" => {
                    assert_eq!(result["status"], "ok", "{path}: {result}");
                    assert_eq!(result["value"], json!({}), "{path}: {result}");
                    assert_eq!(&recorded[before..], &[path]);
                }
                "workspace.write" => {
                    assert_eq!(result["status"], "ok", "{path}: {result}");
                    assert_eq!(&recorded[before..], &[path]);
                }
                "bot.propose" | "bot.proposals" => {
                    assert_eq!(result["status"], "ok", "{path}: {result}");
                    assert_eq!(&recorded[before..], &[path]);
                    if path == "bot.propose" {
                        assert_eq!(result["value"]["proposalId"], "proposal");
                    } else {
                        assert_eq!(result["value"]["botProposals"], json!([]));
                    }
                }
                "html.list" => {
                    assert_eq!(result["status"], "ok", "{path}: {result}");
                    assert_eq!(&recorded[before..], &[path]);
                }
                "html.render" => {
                    assert_eq!(result["status"], "ok", "{path}: {result}");
                    assert_eq!(
                        result["value"]["htmlRender"]["title"], example["args"]["title"],
                        "{result}"
                    );
                    assert_eq!(&recorded[before..], &[path]);
                }
                "handoff.create" => {
                    assert_eq!(result["status"], "needs_human", "{path}: {result}");
                    assert_eq!(result["handoff"]["title"], example["args"]["label"]);
                    assert_eq!(&recorded[before..], &[path]);
                }
                "handoff.withdraw" => {
                    assert_eq!(result["status"], "ok", "{path}: {result}");
                    assert_eq!(
                        result["value"]["handoff"]["handoffId"],
                        example["args"]["handoffId"]
                    );
                    assert_eq!(result["value"]["handoff"]["state"], "cancelled");
                    assert_eq!(&recorded[before..], &[path]);
                }
                "appearance.theme_read"
                | "appearance.theme_set"
                | "machine.color_set"
                | "worktree.status"
                | "worktree.handoff"
                | "worktree.restore"
                | "project.clone"
                | "project.delete"
                | "thread.delete"
                | "thread.delete_finished"
                | "thread.diff"
                | "thread.set_model"
                | "queue.promote_to_steer" => {
                    assert_eq!(result["status"], "ok", "{path}: {result}");
                    assert_eq!(&recorded[before..], &[path]);
                }
                // The fake host has no storage diagnostics: refused, nothing recorded or deleted.
                "storage.usage" | "storage.clean" => {
                    assert_eq!(result["status"], "error", "{path}: {result}");
                    assert_eq!(
                        result["error"]["reason"], "not_available",
                        "{path}: {result}"
                    );
                    assert!(recorded[before..].is_empty(), "{path}: {recorded:?}");
                }
                // The fake host has no live AssetService: media handlers refuse cleanly.
                "media.generate_image" | "media.edit_image" | "media.generate_video" => {
                    assert_eq!(result["status"], "error", "{path}: {result}");
                    assert_eq!(
                        result["error"]["reason"], "media_gen_unavailable",
                        "{path}: {result}"
                    );
                    assert!(recorded[before..].is_empty(), "{path}: {recorded:?}");
                }
                // The fake host's decision.* answer {} (no items, no item): the adapter reaches
                // the host and refuses the empty answer instead of reading it as "nothing open".
                "pending_request.list" => {
                    assert_eq!(result["status"], "error", "{path}: {result}");
                    assert_eq!(&recorded[before..], &["decision.list"]);
                }
                "pending_request.read" | "pending_request.respond" => {
                    assert_eq!(result["status"], "error", "{path}: {result}");
                    assert_eq!(&recorded[before..], &["decision.read"]);
                }
                // The fake host's Slack and Discord are not connected: refused before the host is asked.
                p if goat2_contracts::SlackToolTier::of_path(p).is_some() => {
                    assert_eq!(
                        result["error"]["reason"], "slack_not_connected",
                        "{path}: {result}"
                    );
                    assert!(recorded[before..].is_empty(), "{path}: {recorded:?}");
                }
                p if goat2_contracts::is_discord_tool_path(p) => {
                    assert_eq!(
                        result["error"]["reason"], "discord_not_connected",
                        "{path}: {result}"
                    );
                    assert!(recorded[before..].is_empty(), "{path}: {recorded:?}");
                }
                p if goat2_contracts::is_telegram_tool_path(p) => {
                    assert_eq!(
                        result["error"]["reason"], "telegram_not_connected",
                        "{path}: {result}"
                    );
                    assert!(recorded[before..].is_empty(), "{path}: {recorded:?}");
                }
                p if p.starts_with("connector.") => {
                    assert_eq!(result["status"], "error", "{path}: {result}");
                    assert_eq!(
                        result["error"]["reason"], "connectors_unavailable",
                        "{path}: {result}"
                    );
                }
                _ => panic!("no dispatch expectation for {path}"),
            }
        }
    }
}
