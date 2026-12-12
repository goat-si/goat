//! One rule for whether a conversation is inside a connection's channel scope, shared by inbound
//! routing (which messages the bot answers) and the outbound agent tools (where a tool may send)
//! of Slack and Discord, so the two never disagree on blank, padded or repeated ids.

/// The allowed ids as stored: trimmed, blanks dropped, first occurrence kept.
pub fn normalized_scope_ids<S: AsRef<str>>(raw: impl IntoIterator<Item = S>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in raw {
        let id = id.as_ref().trim();
        if !id.is_empty() && !out.iter().any(|known| known == id) {
            out.push(id.to_owned());
        }
    }
    out
}

/// Whether a conversation is in scope. A direct message always is; with every channel allowed
/// (`listed` false) any channel is; otherwise the channel id, or the id of the thread inside it,
/// must match an allowed id after trimming. A blank channel id is never in scope.
pub fn channel_in_scope<S: AsRef<str>>(
    listed: bool,
    allowed: impl IntoIterator<Item = S>,
    direct_message: bool,
    channel_id: &str,
    thread_id: Option<&str>,
) -> bool {
    let channel_id = channel_id.trim();
    if channel_id.is_empty() {
        return false;
    }
    if direct_message || !listed {
        return true;
    }
    let thread_id = thread_id.map(str::trim).filter(|t| !t.is_empty());
    allowed.into_iter().any(|id| {
        let id = id.as_ref().trim();
        !id.is_empty() && (id == channel_id || Some(id) == thread_id)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_blank_padded_and_repeated_ids() {
        assert_eq!(
            normalized_scope_ids([" C1 ", "", "C2", "C1", "  "]),
            ["C1", "C2"]
        );
    }

    #[test]
    fn listed_scope_matches_trimmed_channel_or_thread_ids_only() {
        let allowed = [" C1 ", "", "T9"];
        assert!(channel_in_scope(true, allowed, false, "C1", None));
        assert!(channel_in_scope(true, allowed, false, " C1", None));
        assert!(channel_in_scope(true, allowed, false, "C2", Some("T9")));
        assert!(!channel_in_scope(true, allowed, false, "C2", None));
        assert!(!channel_in_scope(true, allowed, false, "C2", Some(" ")));
        assert!(!channel_in_scope(true, [""], false, "", None));
        // A direct message and the open scope never need the list.
        assert!(channel_in_scope(true, [] as [&str; 0], true, "D1", None));
        assert!(channel_in_scope(false, [] as [&str; 0], false, "C7", None));
        assert!(!channel_in_scope(false, [] as [&str; 0], false, "  ", None));
    }
}
