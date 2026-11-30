//! Bounded text for portable forks and later fork-to-parent context transfers.

use goat2_contracts::text::clamp_bytes;
use std::collections::HashSet;

use goat2_contracts::{
    AssistantMessagePhase, ForkedFrom, ItemCompleted, LogEvent, LogLine, ThreadId, TurnItemBody,
};

use crate::api::commands::Reason;
use crate::store::ThreadStore;

use super::{ForkResult, command_error};

pub(crate) const PORTABLE_CONTEXT_MAX_BYTES: usize = 64_000;
const TRUNCATED: &str = "\n[history truncated]";
const MAX_ANCESTORS: usize = 64;

fn bounded(text: &str, budget: usize) -> String {
    if text.len() <= budget {
        return text.to_owned();
    }
    if budget <= TRUNCATED.len() {
        return clamp_bytes(TRUNCATED.trim_start(), budget);
    }
    let mut out = clamp_bytes(text, budget - TRUNCATED.len());
    out.push_str(TRUNCATED);
    out
}

/// Render selected lines in sequence order. Callers can pass only lines in their desired range,
/// for example `1 < seq && seq <= selected` when merging a fork back to its parent.
/// Oversized blob references are not opened, so their backing files are not validated.
#[cfg(test)]
pub(crate) fn render_items(
    store: &dyn ThreadStore,
    thread_id: &ThreadId,
    lines: &[LogLine],
    budget: usize,
) -> ForkResult<String> {
    let mut lines: Vec<_> = lines.iter().collect();
    lines.sort_by_key(|line| line.seq);
    let mut renderer = Renderer::new(budget);
    for line in lines {
        let LogEvent::ItemCompleted(completed) = &line.event else {
            continue;
        };
        renderer.item(store, thread_id, completed)?;
    }
    Ok(renderer.out)
}

struct Renderer {
    out: String,
    budget: usize,
    omission_markers: Vec<String>,
    has_items: bool,
}

impl Renderer {
    fn new(budget: usize) -> Self {
        Self {
            out: String::new(),
            budget,
            omission_markers: Vec::new(),
            has_items: false,
        }
    }

    fn item(
        &mut self,
        store: &dyn ThreadStore,
        thread_id: &ThreadId,
        completed: &ItemCompleted,
    ) -> ForkResult<()> {
        let (role, head) = match &completed.item.body {
            TurnItemBody::UserMessage { text, .. } => ("User", text),
            TurnItemBody::AssistantMessage {
                phase: Some(AssistantMessagePhase::FinalAnswer),
                text,
                ..
            } => ("Assistant", text),
            _ => return Ok(()),
        };
        self.has_items = true;
        let prefix = format!("{role}: ");
        let remaining = self
            .budget
            .saturating_sub(self.out.len() + prefix.len() + 1);
        let mut omission = None;
        let text = if let Some(blob) = &completed.blob {
            if blob.size_bytes <= remaining as u64 {
                let bytes = store.read_blob(thread_id, blob).map_err(|err| {
                    command_error(
                        Reason::Internal,
                        format!("cannot read fork history blob {}: {err}", blob.path),
                    )
                })?;
                if bytes.len() as u64 != blob.size_bytes {
                    return Err(command_error(
                        Reason::Internal,
                        format!("fork history blob {} has incorrect size", blob.path),
                    ));
                }
                String::from_utf8(bytes).map_err(|_| {
                    command_error(
                        Reason::Internal,
                        format!("fork history blob {} is not UTF-8", blob.path),
                    )
                })?
            } else {
                omission = Some(format!("[full message omitted: {} bytes]", blob.size_bytes));
                head.clone()
            }
        } else {
            head.clone()
        };
        let redacted = crate::secrets::redact::redact_text(&text);
        let compact = redacted.split_whitespace().collect::<Vec<_>>().join(" ");
        if let Some(marker) = omission {
            // If history has filled the budget, retain every omission marker and drop
            // earlier content. A budget too small for the markers cannot represent the
            // omitted blobs faithfully, so fail rather than send a misleading handoff.
            let required = self
                .omission_markers
                .iter()
                .map(|s| s.len() + 1)
                .sum::<usize>()
                + marker.len();
            if required > self.budget {
                return Err(command_error(
                    Reason::PayloadTooLarge,
                    "fork history budget is too small for blob omission markers",
                ));
            }
            let available = self.budget.saturating_sub(self.out.len());
            let fixed = prefix.len() + marker.len() + 2;
            if available < fixed {
                self.out.clear();
                for previous in &self.omission_markers {
                    self.out.push_str(previous);
                    self.out.push('\n');
                }
                if self.budget - required > TRUNCATED.len() {
                    self.out.push_str(TRUNCATED.trim_start());
                    self.out.push('\n');
                }
                self.out.push_str(&marker);
            } else {
                let head_budget = available - fixed;
                self.out.push_str(&prefix);
                self.out.push_str(&clamp_bytes(&compact, head_budget));
                self.out.push(' ');
                self.out.push_str(&marker);
                self.out.push('\n');
            }
            self.omission_markers.push(marker);
            return Ok(());
        }
        let rendered = format!("{prefix}{compact}\n");
        if self.out.len() + rendered.len() > self.budget {
            if self.omission_markers.is_empty() {
                self.out.push_str(&rendered);
                self.out = bounded(&self.out, self.budget);
            } else if self.out.len() + TRUNCATED.len() <= self.budget {
                self.out.push_str(TRUNCATED);
            }
        } else {
            self.out.push_str(&rendered);
        }
        Ok(())
    }
}

/// Render source history through the lineage boundary, including the source identity in the budget.
pub(crate) fn portable_context(
    store: &dyn ThreadStore,
    lineage: &ForkedFrom,
    lines: &[LogLine],
    max_bytes: Option<usize>,
) -> ForkResult<String> {
    let thread_id = &lineage.thread_id;
    let run_id = lineage
        .run_id
        .as_ref()
        .ok_or_else(|| command_error(Reason::StaleRun, "fork history source run is missing"))?;
    let budget = max_bytes.unwrap_or(PORTABLE_CONTEXT_MAX_BYTES);
    let source_epoch = lineage.epoch.as_ref().ok_or_else(|| {
        command_error(
            Reason::StaleRun,
            format!("fork history source {thread_id} has unknown epoch"),
        )
    })?;
    let source_card = store.card(thread_id).ok_or_else(|| {
        command_error(
            Reason::ThreadNotFound,
            format!("fork history source {thread_id} is missing"),
        )
    })?;
    if &source_card.epoch != source_epoch {
        return Err(command_error(
            Reason::StaleRun,
            format!("fork history source {thread_id} epoch does not match its lineage"),
        ));
    }
    if !lines.iter().any(|line| line.seq == lineage.seq) {
        return Err(command_error(
            Reason::StaleRun,
            format!(
                "fork history source {thread_id} lacks boundary seq {}; history is incomplete or recreated",
                lineage.seq
            ),
        ));
    }

    let header = crate::secrets::redact::redact_text(&format!(
        "Source thread: {thread_id}; run: {run_id}; seq: {}\n",
        lineage.seq
    ));
    let mut segments = vec![(thread_id.clone(), lines.to_vec(), lineage.seq)];
    let mut seen = HashSet::from([thread_id.clone()]);
    let mut ancestor = source_card.forked_from;
    while let Some(link) = ancestor {
        if segments.len() > MAX_ANCESTORS {
            return Err(command_error(
                Reason::InvalidRequest,
                "fork history lineage exceeds 64 ancestors",
            ));
        }
        if !seen.insert(link.thread_id.clone()) {
            return Err(command_error(
                Reason::InvalidRequest,
                format!(
                    "fork history lineage contains a cycle at {}",
                    link.thread_id
                ),
            ));
        }
        let card = store.card(&link.thread_id).ok_or_else(|| {
            command_error(
                Reason::ThreadNotFound,
                format!("fork history ancestor {} is missing", link.thread_id),
            )
        })?;
        let epoch = link.epoch.as_ref().ok_or_else(|| {
            command_error(
                Reason::StaleRun,
                format!("fork history ancestor {} has unknown epoch", link.thread_id),
            )
        })?;
        if &card.epoch != epoch {
            return Err(command_error(
                Reason::StaleRun,
                format!(
                    "fork history ancestor {} epoch does not match its lineage",
                    link.thread_id
                ),
            ));
        }
        let ancestor_lines =
            super::source::read_source_lines(store, &link.thread_id).map_err(|err| {
                command_error(
                    Reason::Internal,
                    format!(
                        "cannot read fork history ancestor {}: {}",
                        link.thread_id, err.message
                    ),
                )
            })?;
        if !ancestor_lines.iter().any(|line| line.seq == link.seq) {
            return Err(command_error(
                Reason::StaleRun,
                format!(
                    "fork history ancestor {} lacks boundary seq {}; history is incomplete or recreated",
                    link.thread_id, link.seq
                ),
            ));
        }
        ancestor = card.forked_from;
        segments.push((link.thread_id, ancestor_lines, link.seq));
    }
    segments.reverse();

    if header.len() > budget {
        return Ok(bounded(&header, budget));
    }

    let mut renderer = Renderer::new(budget - header.len());
    for (segment_id, segment_lines, segment_seq) in segments {
        let mut selected: Vec<_> = segment_lines
            .iter()
            .filter(|line| line.seq <= segment_seq)
            .collect();
        selected.sort_by_key(|line| line.seq);
        for line in selected {
            if let LogEvent::ItemCompleted(completed) = &line.event {
                renderer.item(store, &segment_id, completed)?;
            }
        }
    }
    let mut output = header;
    if !renderer.has_items {
        output.push_str("[empty history]\n");
    } else {
        output.push_str(&renderer.out);
    }
    Ok(bounded(
        &crate::secrets::redact::redact_text(&output),
        budget,
    ))
}
