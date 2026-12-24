//! The ports and the resume report in the answer of terminal.list. The answer itself, its grants and its handles come
//! from goat2-host-core.

use goat2_host_ports::core::terminal_handles::issued_terminal;
use goat2_host_terminal::terminal::TerminalActivity;
use serde_json::json;

use super::Host;
use crate::api::{Caller, SurfaceResult};

/// Adds "ports" and "resumeAnnounced" to each listed terminal. Null where they are not known. A refusal stays as it is.
pub(super) async fn add(host: &Host, caller: &Caller, mut listed: SurfaceResult) -> SurfaceResult {
    let SurfaceResult::Ok { value, .. } = &mut listed else {
        return listed;
    };
    let Some(entries) = value["terminals"]
        .as_array_mut()
        .filter(|entries| !entries.is_empty())
    else {
        return listed;
    };
    let terminals = host.files_state().terminals();
    let infos = terminals.list(caller.thread_id.as_str()).await;
    let activity = terminals.activity(&infos.unwrap_or_default()).await;
    for entry in entries {
        let own = entry["handle"].as_str().and_then(issued_terminal);
        let known = own
            // Started again since: the answer is about the program before.
            .filter(|(address, generation)| terminals.generation(address) == *generation)
            .and_then(|(address, _)| activity.get(&address).cloned());
        let TerminalActivity {
            ports,
            resume_announced,
        } = known.unwrap_or_default();
        entry["ports"] = json!(ports);
        entry["resumeAnnounced"] = json!(resume_announced);
    }
    listed
}
