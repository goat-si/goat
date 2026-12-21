//! The messages a thread title is made from (thread_actions/title.rs in goat2-host-core reads them
//! with the store's pages and blobs): v1's user and assistant messages, in bounded pages.

use goat2_contracts::{LogEvent, TurnItemBody};

use crate::title_prompt::{Role, TitleMessage};

/// Lines per page of the bounded read (as the store pages).
const PAGE: usize = 512;
/// Most pages read backward for recent messages (about 200 000 lines), and forward for the first
/// person message. A thread past them is titled from what was read: past the backward cap, older
/// messages v1 could still have picked are left out (the prompt marks earlier content as
/// truncated); past the forward cap, the prompt starts with the oldest message read instead of
/// the thread's first one.
const MAX_PAGES: usize = 400;
const FIRST_PAGES: usize = 8;

/// The least of v1's 8 000-unit context budget one picked message can use: its role prefix, the
/// joiner and at least min(length, 20) units of its text; 0 for a message the formatter drops
/// (no text, no attachments), which can never be picked (`limitTitleMessage` keeps either the
/// whole text or about its budget, and is never given less than 22).
fn min_cost(role: Role, text: &str, attachments: bool) -> i64 {
    if text.trim().is_empty() && !attachments {
        return 0;
    }
    let prefix = match role {
        Role::User => 6,
        Role::Assistant => 11,
    };
    prefix + 2 + text.trim().encode_utf16().count().min(20) as i64
}

/// A kept text cut to its first and last 8 000 UTF-16 units: `limitTitleMessage` keeps at most
/// 4 000 from either end within an 8 000 budget, so the title prompt is the same.
fn cut_ends(text: String) -> String {
    // Trimmed first, as v1's formatter trims before it limits.
    let text = text.trim();
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() <= 16_000 {
        return text.to_owned();
    }
    let mut out = String::from_utf16_lossy(&units[..8_000]);
    out.push_str(&String::from_utf16_lossy(&units[units.len() - 8_000..]));
    out
}

/// The thread's user messages and final answers in the order the engine got them (v1 reads its
/// user and assistant messages), read in bounded pages: a person's input counts once it was
/// delivered (`input.delivered` accepted), with the edits made while it was queued; a cancelled
/// or still queued input never counts. Pages are read backward from `end` until no older
/// message of either role could still be picked by v1's selection (`min_cost`), then the first
/// person message is found forward. Texts are cut by `cut_ends`.
pub fn title_messages<E: From<std::io::Error>>(
    mut read_page: impl FnMut(u64, usize) -> Result<(Vec<goat2_contracts::LogLine>, bool), E>,
    mut read_blob: impl FnMut(&goat2_contracts::BlobRef) -> Result<Vec<u8>, E>,
    end: u64,
) -> Result<Vec<TitleMessage>, E> {
    use goat2_contracts::{DeliveryOutcome, InputId};
    use std::collections::HashMap;
    let mut text_of =
        |blob: Option<&goat2_contracts::BlobRef>, text: String| -> Result<String, E> {
            Ok(cut_ends(match blob {
                Some(blob) => String::from_utf8(read_blob(blob)?)
                    .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?,
                None => text,
            }))
        };
    let mut found: Vec<(u64, TitleMessage)> = Vec::new();
    let mut delivered: HashMap<InputId, u64> = HashMap::new();
    let mut edits: HashMap<InputId, String> = HashMap::new();
    let (mut users, mut assistants) = (0i64, 0i64);
    let mut before = end;
    let mut reached_start = false;
    let mut oldest_read = end;
    for _ in 0..MAX_PAGES {
        let (lines, more) = read_page(before, PAGE)?;
        let Some(first) = lines.first() else {
            reached_start = true;
            break;
        };
        before = first.seq;
        oldest_read = first.seq;
        for line in lines.into_iter().rev() {
            match line.event {
                LogEvent::InputDelivered(d) if d.outcome == DeliveryOutcome::Accepted => {
                    delivered.entry(d.input_id).or_insert(line.seq);
                }
                LogEvent::InputChanged(change) => {
                    if let Some(text) = change.text
                        && delivered.contains_key(&change.input_id)
                    {
                        edits.entry(change.input_id).or_insert(text);
                    }
                }
                LogEvent::InputAccepted(input) if input.from.is_human() => {
                    if let Some(at) = delivered.remove(&input.input_id) {
                        let text = cut_ends(edits.remove(&input.input_id).unwrap_or(input.text));
                        users += min_cost(Role::User, &text, !input.attachments.is_empty());
                        found.push((
                            at,
                            TitleMessage {
                                role: Role::User,
                                text,
                                attachments: input
                                    .attachments
                                    .into_iter()
                                    .map(|a| crate::media_turn::format_attachment_descriptor(&a))
                                    .collect(),
                            },
                        ));
                    }
                }
                LogEvent::ItemCompleted(done) => {
                    if let TurnItemBody::AssistantMessage {
                        text,
                        streaming: false,
                        ..
                    } = done.item.body
                    {
                        let text = text_of(done.blob.as_ref(), text)?;
                        assistants += min_cost(Role::Assistant, &text, false);
                        found.push((
                            line.seq,
                            TitleMessage {
                                role: Role::Assistant,
                                text,
                                attachments: Vec::new(),
                            },
                        ));
                    }
                }
                _ => {}
            }
        }
        if !more {
            reached_start = true;
            break;
        }
        // Older messages can no longer be picked once each role's more recent ones would use up
        // the budget, and every delivered input read so far has its text.
        if users >= 8_000 && assistants >= 8_000 && delivered.is_empty() {
            break;
        }
    }
    if !reached_start {
        // The first person message (v1 always keeps it), read forward from the start.
        let mut queued: HashMap<InputId, TitleMessage> = HashMap::new();
        // Windows of PAGE sequence numbers from the start. The store reads backward and may return
        // fewer lines than asked (its byte limit), so each window is read backward until it
        // reaches the window's start, then handled in order.
        let mut lo = 0u64;
        let mut reads = 0;
        'pages: for _ in 0..FIRST_PAGES {
            if lo > oldest_read {
                break;
            }
            let hi = lo + PAGE as u64;
            let mut window: Vec<goat2_contracts::LogLine> = Vec::new();
            let mut before = hi;
            loop {
                reads += 1;
                if reads > FIRST_PAGES * 4 {
                    break 'pages;
                }
                let (lines, more) = read_page(before, PAGE)?;
                let Some(first) = lines.first().map(|l| l.seq) else {
                    break;
                };
                let earlier: Vec<_> = lines.into_iter().filter(|l| l.seq >= lo).collect();
                window.splice(0..0, earlier);
                if first <= lo || !more {
                    break;
                }
                before = first;
            }
            for line in window {
                match line.event {
                    LogEvent::InputAccepted(input) if input.from.is_human() => {
                        queued.insert(
                            input.input_id,
                            TitleMessage {
                                role: Role::User,
                                text: cut_ends(input.text),
                                attachments: input
                                    .attachments
                                    .into_iter()
                                    .map(|a| crate::media_turn::format_attachment_descriptor(&a))
                                    .collect(),
                            },
                        );
                    }
                    LogEvent::InputChanged(change) => {
                        if let (Some(m), Some(text)) =
                            (queued.get_mut(&change.input_id), change.text)
                        {
                            m.text = cut_ends(text);
                        }
                    }
                    LogEvent::InputDelivered(d) if d.outcome == DeliveryOutcome::Accepted => {
                        if let Some(first) = queued.remove(&d.input_id) {
                            // v1's first user section: blank messages (no text, no attachments)
                            // are not sections, so the search goes on past them.
                            if first.text.trim().is_empty() && first.attachments.is_empty() {
                                continue;
                            }
                            if !found.iter().any(|(seq, _)| *seq == line.seq) {
                                found.push((line.seq, first));
                            }
                            break 'pages;
                        }
                    }
                    _ => {}
                }
            }
            lo = hi;
        }
    }
    found.sort_by_key(|(seq, _)| *seq);
    Ok(found.into_iter().map(|(_, m)| m).collect())
}
