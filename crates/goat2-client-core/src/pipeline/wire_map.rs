//! Canonical Host WS wire method normalizer (`M1-INT`).
//!
//! Translates logical M1-H2 domain RPC method names (`notes.*`, `memory.*`, `git.*`, `live_view.*`)
//! onto the exact snake_case `ClientFrame` `type` tags defined by `goat2-contracts` so every
//! outbound RPC sent through `NativeClientHandle::send_rpc_request` matches the host wire schema
//! 1:1 while preserving 100% backward compatibility with individual domain store unit tests.

/// Map a logical domain RPC method name onto the authoritative `goat2-contracts::ClientFrame`
/// snake_case wire `type` tag. Already-canonical or unknown methods pass through unchanged.
pub fn canonical_host_ws_method(method: &str) -> &str {
    match method {
        // Notes (`ClientFrame::{ListBotNotes, WriteBotNotes}`)
        "notes.list" => "list_bot_notes",
        "notes.create" | "notes.update" | "notes.write" => "write_bot_notes",
        // Memory (`ClientFrame::Memory*`)
        "memory.list" => "memory_list_files",
        "memory.read" => "memory_read_file",
        "memory.edit" | "memory.upsert" | "memory.write" => "memory_write_file",
        "memory.search" => "memory_search",
        "memory.forget" => "memory_forget",
        "memory.remove" => "memory_remove_file",
        // Git / Worktrees (`ClientFrame::{Git*, HandoffWorktree}`)
        "git.status" => "git_status",
        "git.pull" => "git_pull",
        "git.stage"
        | "git.unstage"
        | "git.commit"
        | "git.discard"
        | "git.stash.push"
        | "git.runStackedAction" => "git_run_action",
        "git.branch.create" => "git_create_branch",
        "git.branch.checkout" => "git_checkout_branch",
        "git.worktree.create" | "git.worktree.switch" => "handoff_worktree",
        // Live View (`ClientFrame::LiveView*`)
        "live_view.control.acquire" => "live_view_take_control",
        "live_view.control.release" => "live_view_release_control",
        "live_view.input" => "live_view_input",
        "live_view.navigate" => "live_view_navigate",
        "live_view.close_tab" => "live_view_close_tab",
        other => other,
    }
}
