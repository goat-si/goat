//! What the preview tells the person beside the counts. Clients localise by `key` and show `text`
//! for a key they do not know.

use goat2_contracts::DisconnectNotice;

fn list(entries: &[(&str, &str)]) -> Vec<DisconnectNotice> {
    entries
        .iter()
        .map(|(key, text)| DisconnectNotice {
            key: (*key).to_owned(),
            text: (*text).to_owned(),
        })
        .collect()
}

pub(super) fn notices() -> Vec<DisconnectNotice> {
    list(&[
        (
            "irreversible",
            "This cannot be undone. Deleted conversations that could still be restored are removed for good when they hold this data.",
        ),
        (
            "your_messages_stay",
            "Messages you wrote stay, and so do conversations this data did not reach. Assistant answers, summaries and tool results from the first use on are replaced by \"Removed when disconnected\".",
        ),
        (
            "ai_context_resets",
            "The AI engines keep their own session files until they are deleted. GOAT deletes the sessions that held this data, so these conversations continue without the AI's earlier context.",
        ),
        (
            "running_work_stops",
            "Work running in these conversations stops now. Forks of them pause for a moment.",
        ),
    ])
}

/// Places a disconnect does not reach.
pub(super) fn non_automatic_locations() -> Vec<DisconnectNotice> {
    list(&[
        (
            "typed_notes",
            "Messages, goals, answers and notes you typed yourself, also when they quote this data",
        ),
        (
            "copied_text",
            "Text or files you or an agent copied elsewhere: project files, terminals, artifacts, sent emails and chat messages, webhook deliveries",
        ),
        (
            "goat_side_records",
            "Messages agents posted to boards, bot briefings and drafts, saved code and screen cell results, and memory pages that merged several sources and no longer name this one",
        ),
        (
            "other_conversations",
            "Conversations that read an affected one through GOAT's tools without being its child, fork or side chat",
        ),
        (
            "engine_sessions",
            "Engine sessions you also used outside GOAT, sessions GOAT cannot tell from yours or cannot find, sessions of engines that cannot delete them, sessions an engine made for its own subagents, and sessions you forked in its terminal app",
        ),
        (
            "own_servers",
            "What a Google server you set up yourself returned, in an engine or as your own MCP server",
        ),
        (
            "engine_memories",
            "Memories an engine wrote for itself, such as Codex's memories folder and Claude Code's auto memory",
        ),
        (
            "other_devices",
            "Copies on other machines, on devices that are offline, and in other GOAT data folders",
        ),
        (
            "os_backups",
            "Backups such as Time Machine, and disk snapshots",
        ),
        (
            "historical_logs",
            "Older and rotated log files of GOAT and of the engines",
        ),
        (
            "ai_providers",
            "What the AI provider keeps of earlier requests under its own terms",
        ),
    ])
}
