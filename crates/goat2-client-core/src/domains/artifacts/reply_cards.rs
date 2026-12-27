//! Which artifacts stand as cards in a bot chat, and under which reply (golden vectors in
//! tests/fixtures/reply-artifacts.json). A phone folds a long reply, so a link inside it can be out of sight. The card
//! is a row of its own and always shows.

use std::collections::HashMap;

use goat2_client_markdown::{LinkKind, LinkTarget, NodeKind, RichText, parse};

use super::projection::{artifact_result_kind, project_turn_artifact};

/// A reply that lists many artifacts gets this many cards. The other links stay in its text.
pub const MAX_LINKED_ARTIFACT_CARDS: usize = 8;

const LINK_PREFIX: &str = "goat-artifact://v1/";

/// One line of a chat, in the order of the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReplyArtifactEntry {
    /// A finished reply that the person sees.
    Reply {
        id: String,
        run_id: Option<String>,
        markdown: String,
    },
    /// A finished tool call. Only one that made or changed an artifact gives a card, not one that read or deleted it.
    Call {
        id: String,
        run_id: Option<String>,
        tool_name: String,
        input_json: String,
        /// The output, or outputMeta when the output was left out.
        output_json: String,
    },
}

/// An artifact to show under the row anchor_id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplyArtifactCard {
    /// The reply, or the tool call when no reply of its run follows it.
    pub anchor_id: String,
    pub artifact_id: String,
    pub title: Option<String>,
    pub kind: Option<String>,
    /// None opens the latest version.
    pub version: Option<i32>,
    /// The machine a link names. None is the machine of the chat.
    pub host: Option<String>,
}

struct Placed {
    at: usize,
    run: Option<String>,
    card: ReplyArtifactCard,
}

/// The cards of a chat, in feed order. A run shows an artifact once: under its last reply that links it, else under the
/// run's last reply. Until a reply follows the call that saved it, the card stands at the call.
pub fn place_reply_artifacts(entries: &[ReplyArtifactEntry]) -> Vec<ReplyArtifactCard> {
    let mut last_reply: HashMap<&str, usize> = HashMap::new();
    for (at, entry) in entries.iter().enumerate() {
        if let ReplyArtifactEntry::Reply {
            run_id: Some(run), ..
        } = entry
        {
            last_reply.insert(run, at);
        }
    }
    let mut linked: Vec<Placed> = Vec::new();
    let mut saved: Vec<Placed> = Vec::new();
    for (at, entry) in entries.iter().enumerate() {
        match entry {
            ReplyArtifactEntry::Reply {
                id,
                run_id,
                markdown,
            } => {
                for card in linked_artifacts(id, markdown) {
                    if run_id.is_some() {
                        linked.retain(|old| {
                            old.run != *run_id || old.card.artifact_id != card.artifact_id
                        });
                    }
                    linked.push(Placed {
                        at,
                        run: run_id.clone(),
                        card,
                    });
                }
            }
            ReplyArtifactEntry::Call {
                id,
                run_id,
                tool_name,
                input_json,
                output_json,
            } => {
                let Some(call) = project_turn_artifact(tool_name, input_json, output_json, id)
                else {
                    continue;
                };
                let Some(artifact_id) = call.artifact_id else {
                    continue;
                };
                let reply = run_id
                    .as_deref()
                    .and_then(|run| last_reply.get(run).copied())
                    .filter(|reply| *reply > at);
                let anchor = match reply.and_then(|reply| entries.get(reply)) {
                    Some(ReplyArtifactEntry::Reply { id: reply_id, .. }) => reply_id,
                    _ => id,
                };
                let mut card = ReplyArtifactCard {
                    anchor_id: anchor.clone(),
                    artifact_id: artifact_id.clone(),
                    title: filled(Some(&call.title)),
                    kind: filled(artifact_result_kind(output_json).as_deref()),
                    version: call.version,
                    host: None,
                };
                if run_id.is_some()
                    && let Some(old) = saved
                        .iter()
                        .position(|old| old.run == *run_id && old.card.artifact_id == artifact_id)
                {
                    let old = saved.remove(old).card;
                    if old.version > card.version {
                        card.version = old.version;
                        card.title = old.title.or(card.title);
                    } else {
                        card.title = card.title.or(old.title);
                    }
                    card.kind = card.kind.or(old.kind);
                }
                saved.push(Placed {
                    at: reply.unwrap_or(at),
                    run: run_id.clone(),
                    card,
                });
            }
        }
    }
    // A link to what the run saved is the same card. The call knows the artifact's own title and its machine.
    for link in &mut linked {
        if link.run.is_none() {
            continue;
        }
        if let Some(found) = saved
            .iter()
            .position(|s| s.run == link.run && s.card.artifact_id == link.card.artifact_id)
        {
            let call = saved.remove(found).card;
            link.card.title = call.title.or(link.card.title.take());
            link.card.kind = call.kind;
            link.card.version = link.card.version.or(call.version);
            link.card.host = None;
        }
    }
    linked.append(&mut saved);
    linked.sort_by_key(|placed| placed.at);
    linked.into_iter().map(|placed| placed.card).collect()
}

fn filled(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

/// The artifacts a message links, each once, without links in code.
fn linked_artifacts(anchor_id: &str, markdown: &str) -> Vec<ReplyArtifactCard> {
    // Almost no message has one, and a chat is read again with every change.
    if !markdown.contains(LINK_PREFIX) {
        return Vec::new();
    }
    let mut cards: Vec<ReplyArtifactCard> = Vec::new();
    let blocks = parse(markdown);
    for node in blocks.iter().flat_map(|block| &block.nodes) {
        match &node.kind {
            NodeKind::Paragraph { text } | NodeKind::Heading { text, .. } => {
                collect_links(anchor_id, text, &mut cards);
            }
            NodeKind::Table { header, rows, .. } => {
                for cell in header.iter().chain(rows.iter().flatten()) {
                    collect_links(anchor_id, &cell.text, &mut cards);
                }
            }
            _ => {}
        }
    }
    cards
}

fn collect_links(anchor_id: &str, text: &RichText, cards: &mut Vec<ReplyArtifactCard>) {
    for link in &text.links {
        let LinkTarget::Context { href } = &link.target else {
            continue;
        };
        if link.kind == LinkKind::Image || cards.len() >= MAX_LINKED_ARTIFACT_CARDS {
            continue;
        }
        // The classifier has checked the whole link, so it only has to be cut here.
        let Some(rest) = href.strip_prefix(LINK_PREFIX) else {
            continue;
        };
        let (artifact_id, query) = rest.split_once('?').unwrap_or((rest, ""));
        let field = |name: &str| {
            query
                .split('&')
                .filter_map(|part| part.split_once('='))
                .find_map(|(key, value)| (key == name).then_some(value))
        };
        if cards.iter().any(|card| card.artifact_id == artifact_id) {
            continue;
        }
        let label = usize::try_from(link.display.byte_start)
            .ok()
            .zip(usize::try_from(link.display.byte_end).ok())
            .and_then(|(start, end)| text.text.get(start..end))
            .filter(|_| link.kind == LinkKind::Inline);
        cards.push(ReplyArtifactCard {
            anchor_id: anchor_id.to_owned(),
            artifact_id: artifact_id.to_owned(),
            title: filled(label),
            kind: None,
            version: field("version").and_then(|v| v.parse().ok()),
            host: field("host").map(str::to_owned),
        });
    }
}
