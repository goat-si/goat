//! Merge-back delta rendering foundation. Admission and source validation are caller responsibilities.

use goat2_contracts::{
    AssistantMessagePhase, ForkedFrom, LogEvent, LogLine, TurnItemBody,
    limits::CHILD_SUMMARY_MAX_BYTES, text::clamp_bytes,
};

use crate::{api::Reason, store::ThreadStore};

use super::{ForkResult, command_error};

const TRUNCATED: &str = "\n[history truncated]";
const EMPTY: &str = "- No user-visible delta items.\n";

/// Render only the source fork's own delta. The caller must validate the selected point and
/// provide complete source lines. Call off the async runtime because blob reads are synchronous.
#[allow(dead_code)] // Foundation until merge-back admission is wired.
pub fn render_merge_summary(
    store: &dyn ThreadStore,
    selected: &ForkedFrom,
    lines: &[LogLine],
) -> ForkResult<String> {
    let run = selected
        .run_id
        .as_ref()
        .ok_or_else(|| command_error(Reason::StaleRun, "merge-back source run is missing"))?;
    let header = format!(
        "Source thread: {}; run: {}; seq: {}\n",
        selected.thread_id, run, selected.seq
    );
    if header.len() + EMPTY.len() > CHILD_SUMMARY_MAX_BYTES {
        return Err(command_error(
            Reason::PayloadTooLarge,
            "merge-back source locator is too large",
        ));
    }
    let budget = CHILD_SUMMARY_MAX_BYTES - header.len();
    let mut ordered: Vec<_> = lines
        .iter()
        .filter(|line| 1 < line.seq && line.seq <= selected.seq)
        .collect();
    ordered.sort_by_key(|line| line.seq);
    let mut body = String::new();
    let mut markers = Vec::new();
    let mut markers_len = 0;
    let mut omitted_markers = 0usize;
    let mut visible = false;
    let mut truncated = false;
    for line in ordered {
        let LogEvent::ItemCompleted(completed) = &line.event else {
            continue;
        };
        let (role, head) = match &completed.item.body {
            TurnItemBody::UserMessage { text, .. } => ("User", text),
            TurnItemBody::AssistantMessage {
                phase: Some(AssistantMessagePhase::FinalAnswer),
                text,
                ..
            } => ("Assistant", text),
            _ => continue,
        };
        visible = true;
        let remaining = budget.saturating_sub(body.len() + role.len() + 3);
        let content = if let Some(blob) = &completed.blob {
            if blob.size_bytes <= remaining as u64 {
                let bytes = store
                    .read_blob_bounded(&selected.thread_id, blob, remaining)
                    .map_err(|_| command_error(Reason::Internal, "cannot read merge-back blob"))?;
                if bytes.len() as u64 != blob.size_bytes {
                    return Err(command_error(
                        Reason::Internal,
                        "merge-back blob has incorrect size",
                    ));
                }
                String::from_utf8(bytes)
                    .map_err(|_| command_error(Reason::Internal, "merge-back blob is not UTF-8"))?
            } else {
                let marker = format!("[full message omitted: {} bytes]", blob.size_bytes);
                if markers_len + marker.len() < budget {
                    markers_len += marker.len() + 1;
                    markers.push(marker);
                } else {
                    omitted_markers += 1;
                }
                head.clone()
            }
        } else {
            head.clone()
        };
        let content = crate::secrets::redact::redact_text(&content);
        // Keep at most one budget of text in memory, even for unusually large inline items.
        let prefix = format!("{role}: ");
        for part in [prefix.as_str(), content.as_str(), "\n"] {
            let available = budget.saturating_sub(body.len());
            if part.len() > available {
                truncated = true;
            }
            body.push_str(&clamp_bytes(part, available));
        }
    }
    if !visible {
        return Ok(clamp_bytes(
            &crate::secrets::redact::redact_text(&(header + EMPTY)),
            CHILD_SUMMARY_MAX_BYTES,
        ));
    }
    let suffix = loop {
        let aggregate = if omitted_markers == 0 {
            String::new()
        } else {
            format!("\n[{omitted_markers} additional full messages omitted]")
        };
        let needs_truncation =
            truncated || omitted_markers > 0 || body.len() + markers_len + aggregate.len() > budget;
        let suffix_len =
            markers_len + aggregate.len() + if needs_truncation { TRUNCATED.len() } else { 0 };
        if suffix_len <= budget {
            let mut suffix = String::new();
            if needs_truncation {
                suffix.push_str(TRUNCATED);
            }
            for marker in &markers {
                suffix.push('\n');
                suffix.push_str(marker);
            }
            suffix.push_str(&aggregate);
            break suffix;
        }
        if let Some(marker) = markers.pop() {
            markers_len -= marker.len() + 1;
            omitted_markers += 1;
        } else {
            return Err(command_error(
                Reason::PayloadTooLarge,
                "merge-back budget is too small for omission markers",
            ));
        }
    };
    body = clamp_bytes(&body, budget - suffix.len());
    Ok(clamp_bytes(
        &crate::secrets::redact::redact_text(&(header + &body + &suffix)),
        CHILD_SUMMARY_MAX_BYTES,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::LaneAStore;
    use goat2_contracts::{
        Actor, AssistantMessagePhase, BlobRef, CreationSource, FollowUpMode, ItemCompleted, ItemId,
        MessageId, RunId, ThreadCard, ThreadCreated, ThreadId, ThreadKind, TurnItem,
        TurnItemStatus, UserMessageInputIntent,
    };

    fn item(seq: u64, text: &str, assistant: bool, blob: Option<BlobRef>) -> LogLine {
        let body = if assistant {
            TurnItemBody::AssistantMessage {
                phase: Some(AssistantMessagePhase::FinalAnswer),
                delivery: None,
                message_id: MessageId::new("message"),
                text: text.into(),
                attachments: None,
                streaming: false,
            }
        } else {
            TurnItemBody::UserMessage {
                created_by: Actor::User,
                creation_source: CreationSource::Web,
                message_id: MessageId::new("message"),
                sender_thread_id: None,
                input_intent: UserMessageInputIntent::TurnStart,
                text: text.into(),
                attachments: vec![],
            }
        };
        LogLine::new(
            seq,
            "2026-01-01T00:00:00Z",
            LogEvent::ItemCompleted(Box::new(ItemCompleted {
                run_id: RunId::new("run"),
                item: TurnItem {
                    id: ItemId::new("item"),
                    thread_id: ThreadId::new("thread"),
                    run_id: Some(RunId::new("run")),
                    provider_thread_id: None,
                    provider_turn_id: None,
                    native_item_ref: None,
                    parent_item_id: None,
                    ordinal: 0,
                    status: TurnItemStatus::Completed,
                    title: None,
                    started_at: None,
                    completed_at: None,
                    updated_at: "2026-01-01T00:00:00Z".into(),
                    body,
                },
                engine_locator: None,
                blob,
                full_item: None,
            })),
        )
    }
    fn selected(seq: u64) -> ForkedFrom {
        ForkedFrom {
            thread_id: ThreadId::new("thread"),
            epoch: None,
            run_id: Some(RunId::new("run")),
            seq,
        }
    }
    #[test]
    fn merge_back_summary_selection_and_empty() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let lines = vec![
            item(4, "later", false, None),
            item(3, "answer", true, None),
            item(1, "creation", false, None),
            item(2, "한국", false, None),
        ];
        let result = render_merge_summary(&store, &selected(3), &lines).unwrap();
        assert!(result.contains("Source thread: thread; run: run; seq: 3"));
        assert!(result.contains("User: 한국\nAssistant: answer"));
        assert!(!result.contains("creation") && !result.contains("later"));
        assert!(
            render_merge_summary(&store, &selected(1), &lines)
                .unwrap()
                .contains(EMPTY)
        );
    }
    #[test]
    fn merge_back_summary_exact_and_unicode_limit() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let header = "Source thread: thread; run: run; seq: 2\n";
        let text = "x".repeat(CHILD_SUMMARY_MAX_BYTES - header.len() - "User: \n".len());
        let exact =
            render_merge_summary(&store, &selected(2), &[item(2, &text, false, None)]).unwrap();
        assert_eq!(exact.len(), CHILD_SUMMARY_MAX_BYTES);
        assert!(!exact.contains(TRUNCATED));
        for text in ["한".repeat(5000), "😀".repeat(5000)] {
            let result =
                render_merge_summary(&store, &selected(2), &[item(2, &text, false, None)]).unwrap();
            assert!(result.len() <= CHILD_SUMMARY_MAX_BYTES && result.contains(TRUNCATED));
        }
    }
    #[test]
    fn merge_back_summary_missing_and_oversized_blobs() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let blob = |size_bytes| {
            Some(BlobRef {
                path: "blobs/missing.txt".into(),
                size_bytes,
            })
        };
        assert!(
            render_merge_summary(&store, &selected(2), &[item(2, "head", false, blob(1))]).is_err()
        );
        let result =
            render_merge_summary(&store, &selected(2), &[item(2, "head", false, blob(9000))])
                .unwrap();
        assert!(result.contains("head") && result.contains("[full message omitted: 9000 bytes]"));
        assert!(result.len() <= CHILD_SUMMARY_MAX_BYTES);
    }

    #[test]
    fn merge_back_summary_hides_paths_and_redacts_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let secret = "Authorization: Bearer abc.def.ghi";
        let result = render_merge_summary(
            &store,
            &selected(2),
            &[item(
                2,
                secret,
                false,
                Some(BlobRef {
                    path: "blobs/private-path-sentinel".into(),
                    size_bytes: 9000,
                }),
            )],
        )
        .unwrap();
        assert!(!result.contains("private-path-sentinel"));
        assert!(!result.contains("abc.def.ghi"));
        assert!(result.len() <= CHILD_SUMMARY_MAX_BYTES);
    }

    #[test]
    fn merge_back_summary_redacts_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let result = render_merge_summary(
            &store,
            &selected(2),
            &[item(2, "Authorization: Bearer abc.def.ghi", false, None)],
        )
        .unwrap();
        assert!(!result.contains("abc.def.ghi"));
    }

    #[test]
    fn merge_back_summary_many_oversized_blobs() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let lines: Vec<_> = (2..302)
            .map(|seq| {
                item(
                    seq,
                    "head",
                    false,
                    Some(BlobRef {
                        path: format!("blobs/{seq}.txt"),
                        size_bytes: 9000,
                    }),
                )
            })
            .collect();
        let result = render_merge_summary(&store, &selected(301), &lines).unwrap();
        assert!(result.len() <= CHILD_SUMMARY_MAX_BYTES);
        assert!(result.contains("additional full messages omitted"));
        assert!(result.contains(TRUNCATED));
    }

    #[test]
    fn merge_back_summary_bounded_blob_reads() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let card: ThreadCard = serde_json::from_str(include_str!(
            "../../../../goat2-contracts/tests/fixtures/thread_card/example.json"
        ))
        .unwrap();
        store
            .create(
                &ThreadId::new("thread"),
                ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::User,
                    title: card.title,
                    project_id: None,
                    bot_id: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    parent: None,
                    launched_by: None,
                    engine: card.engine,
                    follow_up_mode: FollowUpMode::Steer,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
        let blobs = dir.path().join("threads/thread/blobs");
        std::fs::create_dir_all(&blobs).unwrap();
        std::fs::write(blobs.join("valid.txt"), "한국 😀").unwrap();
        std::fs::write(
            blobs.join("large.txt"),
            "😀".repeat(CHILD_SUMMARY_MAX_BYTES),
        )
        .unwrap();
        std::fs::write(blobs.join("invalid.txt"), [0xff]).unwrap();
        let reference = |path: &str, size_bytes| {
            Some(BlobRef {
                path: path.into(),
                size_bytes,
            })
        };
        let result = render_merge_summary(
            &store,
            &selected(2),
            &[item(
                2,
                "head",
                false,
                reference("blobs/valid.txt", "한국 😀".len() as u64),
            )],
        )
        .unwrap();
        assert!(result.contains("User: 한국 😀\n"));
        assert!(result.len() <= CHILD_SUMMARY_MAX_BYTES);
        for blob in [
            reference("blobs/large.txt", 1),
            reference("blobs/valid.txt", 1),
            reference("blobs/invalid.txt", 1),
        ] {
            assert!(
                render_merge_summary(&store, &selected(2), &[item(2, "head", false, blob)])
                    .is_err()
            );
        }
    }
}
