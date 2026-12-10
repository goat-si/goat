//! The parity-verified index of every MCP path GOAT 2 serves (checked against goat2-host-mcp-catalog
//! in instructions_tests.rs) and the resident "Direct cells" rule built from it, split out of
//! instructions.rs. The rule's text is measured by the prompt-budget ratchet
//! (scripts/lib/ratchets-prompt-budget.ts); the index is never sent to agents.

pub(super) struct CatalogGroup {
    #[allow(dead_code)]
    pub(super) label: &'static str,
    pub(super) paths: &'static [&'static str],
}

/// Complete grouped index of GOAT 2's implemented MCP catalog paths. Every entry is filtered at
/// runtime through `listed` (plus session capability gates for `screen.run` and `code.run`) so
/// unserved paths are never advertised. Verified by unit test against goat2-host-mcp-catalog's
/// `src/registry.json` and `src/catalog/*.json`.
pub(super) const MCP_CATALOG_GROUPS: &[CatalogGroup] = &[
    CatalogGroup {
        label: "Core & cells",
        paths: &["surface.describe", "surface.call", "code.run", "screen.run"],
    },
    CatalogGroup {
        label: "Threads & tasks",
        paths: &[
            "thread.start",
            "thread.launch",
            "thread.status",
            "thread.read",
            "thread.diff",
            "thread.turn_diff",
            "thread.list",
            "thread.search",
            "thread.send",
            "thread.wait",
            "thread.replies_inbox",
            "thread.unwatch",
            "thread.interrupt",
            "thread.stop",
            "thread.organize",
            "thread.set_model",
            "thread.resend",
            "thread.fork",
            "thread.merge_back",
            "thread.send_attachments",
            "thread.report_result",
            "task.create",
            "task.read",
            "task.cancel",
            "origin.report",
            "artifact.pull",
            "artifact.push",
            "mailbox.register",
            "mailbox.send",
            "mailbox.read",
            "mailbox.wait",
            "mailbox.close",
            "review_findings.record",
            "review_findings.export",
        ],
    },
    CatalogGroup {
        label: "Queues & operations",
        paths: &[
            "queue.list",
            "queue.read",
            "queue.edit",
            "queue.cancel",
            "queue.reorder",
            "queue.resume",
            "queue.promote_to_steer",
            "queued_run.start",
            "operation.read",
            "operation.wait",
            "operation.cancel",
        ],
    },
    CatalogGroup {
        label: "Decisions, asks & handoffs",
        paths: &[
            "decision.request",
            "decision.list",
            "decision.read",
            "decision.answer",
            "decision.escalate",
            "pending_request.list",
            "pending_request.read",
            "pending_request.respond",
            "request.ask",
            "handoff.create",
            "handoff.withdraw",
            "user.send",
        ],
    },
    CatalogGroup {
        label: "Pull requests",
        paths: &[
            "pull_request.link",
            "pull_request.list",
            "pull_request.watch",
            "pull_request.unwatch",
            "pull_request.read",
            "pull_request.checks",
            "pull_request.activity",
            "pull_request.action",
        ],
    },
    CatalogGroup {
        label: "Workspace, projects & worktrees",
        paths: &[
            "workspace.list",
            "workspace.read",
            "workspace.search",
            "workspace.write",
            "project.list",
            "project.read",
            "project.create",
            "project.update",
            "project.clone",
            "project.delete",
            "worktree.list",
            "worktree.status",
            "worktree.handoff",
            "worktree.restore",
            "worktree.inventory",
            "worktree.remove",
            "worktree.cleanup",
        ],
    },
    CatalogGroup {
        label: "Terminals, visuals & attachments",
        paths: &[
            "terminal.list",
            "terminal.read",
            "terminal.open",
            "terminal.write",
            "terminal.clear",
            "terminal.restart",
            "terminal.close",
            "html.list",
            "html.preview",
            "html.render",
            "attachment.prepare_upload",
            "attachment.pending_list",
            "attachment.discard",
        ],
    },
    CatalogGroup {
        label: "Memory & docs",
        paths: &[
            "memory.search",
            "memory.read",
            "memory.edit",
            "memory.remember",
            "memory.forget",
            "memory.source",
            "memory.status",
            "docs.search",
            "docs.read",
        ],
    },
    CatalogGroup {
        label: "Schedules & placement",
        paths: &[
            "schedule.create",
            "schedule.list",
            "schedule.update",
            "schedule.delete",
            "schedule.run",
            "schedule.delivery_list",
            "scheduler.status",
        ],
    },
    CatalogGroup {
        label: "Hosts, machines, SSH & updates",
        paths: &[
            "host.status",
            "host.diagnostics",
            "storage.usage",
            "storage.clean",
            "machine.status",
            "machine.connect",
            "machine.trust",
            "machine.forget",
            "machine.color_set",
            "machine.cordon",
            "machine.uncordon",
            "machine.drain",
            "machine.complete_drain",
            "machine.hide",
            "machine.unhide",
            "machine.decommission",
            "machine.decommission_status",
            "machine.placement",
            "ssh.host_list",
            "ssh.host_status",
            "ssh.host_prepare",
            "ssh.host_add",
            "ssh.host_forget",
            "ssh.thread_launch",
        ],
    },
    CatalogGroup {
        label: "Environment, providers & appearance",
        paths: &[
            "environment.read",
            "environment.settings_read",
            "environment.settings_update",
            "environment.settings_schema",
            "environment.usage",
            "provider.list",
            "provider.check",
            "provider.diagnose",
            "provider.addable_list",
            "provider.set_enabled",
            "provider.update",
            "provider.set_default",
            "appearance.theme_read",
            "appearance.theme_set",
        ],
    },
    CatalogGroup {
        label: "Bots, skills, MCP, channels, secrets & CUA",
        paths: &[
            "bot.list",
            "bot.read",
            "bot.create",
            "bot.update",
            "bot.propose",
            "bot.proposals",
            "bot.notes_read",
            "bot.notes_change",
            "bot.wait_until",
            "bot.list_waits",
            "bot.cancel_wait",
            "skill.list",
            "skill.set_enabled",
            "mcp_server.list",
            "mcp_server.status",
            "channel.list",
            "channel.status",
            "slack.reply",
            "slack.thread_read",
            "slack.react",
            "slack.upload",
            "slack.members_list",
            "slack.user_lookup",
            "slack.history",
            "slack.search",
            "secret.list",
            "computer_use.request",
            "computer_use.update",
        ],
    },
    CatalogGroup {
        label: "Artifacts",
        paths: &[
            "artifact.create",
            "artifact.update",
            "artifact.read",
            "artifact.list",
            "artifact.delete",
            "artifact.promote",
        ],
    },
    CatalogGroup {
        label: "Devices (simulators, emulators & physical)",
        paths: &[
            "device.list",
            "device.open",
            "device.screenshot",
            "device.close",
        ],
    },
];

/// The direct cell tools rule for a session: `- Direct cells: ...` naming the cell tools the
/// session serves, appended to the orchestration section (whose header already points at
/// `goat_describe` / `goat_call`; R1-L2 dropped the separate `## GOAT MCP catalog` section that
/// repeated it). `None` when no catalog path or no cell tool is served.
pub fn mcp_catalog(listed: impl Fn(&str) -> bool) -> Option<String> {
    mcp_catalog_with_options(listed, true, true)
}

/// Like [mcp_catalog], gating the session-scoped cell tools (`screen.run`, `code.run`) on the
/// session's capabilities. `MCP_CATALOG_GROUPS` stays the parity-verified index of every served
/// path; agents read paths and schemas through `goat_describe`.
pub fn mcp_catalog_with_options(
    listed: impl Fn(&str) -> bool,
    include_screen: bool,
    include_code_mode: bool,
) -> Option<String> {
    let has_any = MCP_CATALOG_GROUPS.iter().any(|group| {
        group.paths.iter().copied().any(|path| match path {
            "screen.run" => include_screen && listed(path),
            "code.run" => include_code_mode && listed(path),
            _ => listed(path),
        })
    });
    if !has_any {
        return None;
    }
    let mut cell_tools: Vec<&str> = Vec::new();
    if include_code_mode && listed("code.run") {
        cell_tools.push("`code.run` (`goat_run`)");
    }
    if include_screen && listed("screen.run") {
        cell_tools.push("`screen.run` (`goat_screen_run`)");
    }
    if cell_tools.is_empty() {
        return None;
    }
    Some(format!("- Direct cells: {}.", cell_tools.join(", ")))
}
