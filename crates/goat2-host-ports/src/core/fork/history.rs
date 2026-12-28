//! Bounded text for portable forks and later fork-to-parent context transfers.

use goat2_contracts::text::clamp_bytes;
use std::collections::{HashMap, HashSet};

use goat2_contracts::{
    AssistantMessagePhase, ForkedFrom, InheritedHistory, InheritedHistoryCursor,
    InheritedHistorySegment, InheritedHistoryStatus, ItemCompleted, LogEvent, LogLine, ThreadId,
    TurnItemBody,
};
use sha2::{Digest, Sha256};

use crate::api::commands::Reason;
use crate::store::ThreadStore;

use super::{ForkResult, command_error};

pub const PORTABLE_CONTEXT_MAX_BYTES: usize = 64_000;
const TRUNCATED: &str = "\n[history truncated]";
const MAX_ANCESTORS: usize = 64;

const INCOMPLETE_DETAIL: &str = "Inherited history is unavailable or incomplete";

pub fn pending_history() -> InheritedHistory {
    InheritedHistory {
        status: InheritedHistoryStatus::Pending,
        detail: None,
        segments: vec![],
        next_cursor: None,
    }
}

pub fn incomplete_history() -> InheritedHistory {
    InheritedHistory {
        status: InheritedHistoryStatus::Incomplete,
        detail: Some(INCOMPLETE_DETAIL.into()),
        segments: vec![],
        next_cursor: None,
    }
}

/// The threads `child` continues, nearest first, each with the last line of it that belongs to
/// `child`'s history. Empty for a thread that is no fork; None when a link no longer holds (a thread is
/// gone, was made again, or its boundary line is missing).
pub fn ancestors(store: &dyn ThreadStore, child: &ThreadId) -> Option<Vec<ForkedFrom>> {
    let mut next = store.card(child)?.forked_from;
    let mut seen = HashSet::from([child.clone()]);
    let mut lineage = Vec::new();
    while let Some(link) = next {
        if lineage.len() == MAX_ANCESTORS || !seen.insert(link.thread_id.clone()) {
            return None;
        }
        let source = store.card(&link.thread_id)?;
        if link.epoch.as_ref() != Some(&source.epoch)
            || link.seq == 0
            || link.seq > source.applied_seq
        {
            return None;
        }
        let (boundary, _) = store.read_page(&link.thread_id, link.seq + 1, 1).ok()?;
        if boundary.last().is_none_or(|line| line.seq != link.seq) {
            return None;
        }
        lineage.push(link);
        next = source.forked_from;
    }
    Some(lineage)
}

/// Read one bounded page without modifying the child's log or invoking an engine.
pub fn inherited_page(
    store: &dyn ThreadStore,
    child: &ThreadId,
    cursor: Option<&InheritedHistoryCursor>,
    max_bytes: usize,
    single_line_max_bytes: usize,
    limit: usize,
) -> Result<Option<InheritedHistory>, &'static str> {
    let card = store.card(child).ok_or("thread not found")?;
    if card.forked_from.is_none() {
        return if cursor.is_some() {
            Err("invalid inherited cursor")
        } else {
            Ok(None)
        };
    }
    let Some(mut lineage) = ancestors(store, child) else {
        return Ok(Some(incomplete_history()));
    };
    lineage.reverse();
    let hash = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&lineage).map_err(|_| "cannot encode lineage")?)
    );
    let (mut index, mut through) = if let Some(c) = cursor {
        let index = c.segment as usize;
        if c.v != 1
            || c.thread_id != *child
            || c.epoch != card.epoch
            || c.lineage_hash != hash
            || index >= lineage.len()
            || c.through == 0
            || c.through > lineage[index].seq
        {
            return Err("invalid inherited cursor");
        }
        (index, c.through)
    } else {
        let index = lineage.len() - 1;
        (index, lineage[index].seq)
    };

    loop {
        let source = &lineage[index];
        let (lines, more) =
            match store.read_page(&source.thread_id, through + 1, limit.clamp(1, 500)) {
                Ok(page) => page,
                Err(_) => return Ok(Some(incomplete_history())),
            };
        if lines.is_empty() {
            if more {
                return Ok(Some(incomplete_history()));
            }
            if index == 0 {
                if !lineage_unchanged(store, child, &card.epoch, &lineage) {
                    return Ok(Some(incomplete_history()));
                }
                return Ok(Some(InheritedHistory {
                    status: InheritedHistoryStatus::Resolved,
                    detail: None,
                    segments: vec![],
                    next_cursor: None,
                }));
            }
            index -= 1;
            through = lineage[index].seq;
            continue;
        }
        let mut selected = lines;
        loop {
            let first = selected.first().expect("nonempty page").seq;
            let context =
                match inherited_context(store, &source.thread_id, first, &selected, max_bytes) {
                    Some(context) => context,
                    None if selected.len() > 1 => {
                        selected.remove(0);
                        continue;
                    }
                    None => return Ok(Some(incomplete_history())),
                };
            let next = if first > 1 {
                Some(InheritedHistoryCursor {
                    v: 1,
                    thread_id: child.clone(),
                    epoch: card.epoch.clone(),
                    lineage_hash: hash.clone(),
                    segment: index as u32,
                    through: first - 1,
                })
            } else if index > 0 {
                Some(InheritedHistoryCursor {
                    v: 1,
                    thread_id: child.clone(),
                    epoch: card.epoch.clone(),
                    lineage_hash: hash.clone(),
                    segment: (index - 1) as u32,
                    through: lineage[index - 1].seq,
                })
            } else {
                None
            };
            let answer = InheritedHistory {
                status: InheritedHistoryStatus::Resolved,
                detail: None,
                segments: vec![InheritedHistorySegment {
                    thread_id: source.thread_id.clone(),
                    epoch: source.epoch.clone().expect("validated epoch"),
                    through,
                    context_lines: context,
                    lines: selected.clone(),
                }],
                next_cursor: next,
            };
            let answer_bytes = serde_json::to_vec(&answer)
                .map_err(|_| "cannot encode inherited history")?
                .len();
            if answer_bytes <= max_bytes
                || (selected.len() == 1 && answer_bytes <= single_line_max_bytes)
            {
                if !lineage_unchanged(store, child, &card.epoch, &lineage) {
                    return Ok(Some(incomplete_history()));
                }
                return Ok(Some(answer));
            }
            if selected.len() == 1 {
                return Err("inherited history line exceeds frame limit");
            }
            selected.remove(0);
        }
    }
}

fn lineage_unchanged(
    store: &dyn ThreadStore,
    child: &ThreadId,
    epoch: &goat2_contracts::Epoch,
    lineage: &[ForkedFrom],
) -> bool {
    store
        .card(child)
        .is_some_and(|card| &card.epoch == epoch && card.forked_from.as_ref() == lineage.last())
        && lineage.iter().enumerate().all(|(index, link)| {
            store.card(&link.thread_id).is_some_and(|card| {
                link.epoch.as_ref() == Some(&card.epoch)
                    && card.forked_from.as_ref() == index.checked_sub(1).map(|i| &lineage[i])
            })
        })
}

fn inherited_context(
    store: &dyn ThreadStore,
    source: &ThreadId,
    mut before: u64,
    selected: &[LogLine],
    budget: usize,
) -> Option<Vec<LogLine>> {
    let mut lines = Vec::new();
    let mut runs = HashSet::new();
    let mut inputs = HashSet::new();
    for line in selected {
        match &line.event {
            LogEvent::RunStarted(e) => {
                runs.insert(e.run_id.clone());
                inputs.extend(e.input_ids.iter().cloned());
            }
            LogEvent::RunAccepted(e) => {
                runs.insert(e.run_id.clone());
            }
            LogEvent::RunFinished(e) => {
                runs.insert(e.run_id.clone());
            }
            LogEvent::ItemCompleted(e) => {
                runs.insert(e.run_id.clone());
            }
            LogEvent::InputAccepted(e) => {
                inputs.insert(e.input_id.clone());
            }
            LogEvent::InputChanged(e) => {
                inputs.insert(e.input_id.clone());
            }
            LogEvent::InputDelivered(e) => {
                runs.insert(e.run_id.clone());
                inputs.insert(e.input_id.clone());
            }
            LogEvent::InputSteering(e) => {
                runs.insert(e.run_id.clone());
                inputs.insert(e.input_id.clone());
            }
            LogEvent::InputSteerRead(e) => {
                runs.insert(e.run_id.clone());
                inputs.insert(e.input_id.clone());
            }
            LogEvent::RequestOpened(e) => {
                runs.extend(e.run_id.iter().cloned());
            }
            LogEvent::UserNotified(e) => {
                runs.extend(e.run_id.iter().cloned());
            }
            _ => {}
        }
    }
    let mut scanned = 0usize;
    let mut bytes = 0usize;
    while before > 1 {
        let (page, more) = store.read_page(source, before, 128).ok()?;
        let Some(first) = page.first().map(|line| line.seq) else {
            break;
        };
        if first >= before {
            return None;
        }
        for line in page.into_iter().rev() {
            scanned += 1;
            if scanned > 8192 {
                return None;
            }
            let checkpoint = matches!(line.event, LogEvent::Checkpoint(_));
            let needed = match &line.event {
                LogEvent::RunStarted(e) if runs.contains(&e.run_id) => {
                    inputs.extend(e.input_ids.iter().cloned());
                    true
                }
                LogEvent::InputDelivered(e)
                    if runs.contains(&e.run_id) || inputs.contains(&e.input_id) =>
                {
                    inputs.insert(e.input_id.clone());
                    true
                }
                LogEvent::InputAccepted(e) => inputs.contains(&e.input_id),
                LogEvent::InputChanged(e) => inputs.contains(&e.input_id),
                _ => checkpoint,
            };
            if needed {
                bytes += serde_json::to_vec(&line).ok()?.len();
                if bytes > budget {
                    return None;
                }
                lines.push(line);
            }
            if checkpoint {
                lines.reverse();
                return Some(lines);
            }
        }
        before = first;
        if !more {
            break;
        }
    }
    lines.reverse();
    Some(lines)
}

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
pub fn render_items(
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
        let remaining = self.budget.saturating_sub(self.out.len() + role.len() + 3);
        let mut omission = None;
        let text = if let Some(blob) = &completed.blob {
            if blob.size_bytes <= remaining as u64 {
                let bytes = store
                    .read_blob_bounded(thread_id, blob, remaining)
                    .map_err(|_| {
                        command_error(Reason::Internal, "cannot read fork history blob")
                    })?;
                if bytes.len() as u64 != blob.size_bytes {
                    return Err(command_error(
                        Reason::Internal,
                        "fork history blob has incorrect size",
                    ));
                }
                String::from_utf8(bytes).map_err(|_| {
                    command_error(Reason::Internal, "fork history blob is not UTF-8")
                })?
            } else {
                omission = Some(format!("[full message omitted: {} bytes]", blob.size_bytes));
                head.clone()
            }
        } else {
            head.clone()
        };
        self.render_text(role, &text, omission)
    }

    fn render_text(
        &mut self,
        role: &str,
        text: &str,
        mut omission: Option<String>,
    ) -> ForkResult<()> {
        self.has_items = true;
        let prefix = format!("{role}: ");
        let redacted = crate::secrets::redact::redact_text(text);
        let compact = redacted.split_whitespace().collect::<Vec<_>>().join(" ");
        if let Some(marker) = omission.take() {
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

fn render_segment(
    renderer: &mut Renderer,
    store: &dyn ThreadStore,
    segment_id: &ThreadId,
    selected: &[&LogLine],
) -> ForkResult<()> {
    type Accepted<'a> = (
        goat2_contracts::InputSource,
        String,
        Option<&'a goat2_contracts::QuotedMessage>,
    );
    let mut accepted: HashMap<goat2_contracts::InputId, Accepted<'_>> = HashMap::new();
    for line in selected {
        match &line.event {
            LogEvent::InputAccepted(input) => {
                let said = (
                    input.from.clone(),
                    input.text.clone(),
                    input.quoted_message.as_deref(),
                );
                accepted.insert(input.input_id.clone(), said);
            }
            LogEvent::InputChanged(change) => {
                if let Some(text) = &change.text
                    && let Some(accepted) = accepted.get_mut(&change.input_id)
                {
                    accepted.1 = text.clone();
                }
            }
            _ => {}
        }
    }
    let mut delivered_user_texts = HashSet::new();
    for line in selected {
        match &line.event {
            LogEvent::InputDelivered(delivered)
                if delivered.outcome == goat2_contracts::DeliveryOutcome::Accepted =>
            {
                if let Some((source, text, quote)) = accepted.get(&delivered.input_id) {
                    delivered_user_texts.insert((delivered.run_id.clone(), text.clone()));
                    let said = goat2_contracts::transcript_text(*quote, text);
                    let framed = super::super::instructions_framing::with_message_sender_note(
                        &super::super::instructions_framing::MessageSender::from_source(
                            source, &said,
                        ),
                        &said,
                    );
                    renderer.render_text("User", &framed, None)?;
                }
            }
            LogEvent::ItemCompleted(completed) => {
                if let TurnItemBody::UserMessage { text, .. } = &completed.item.body
                    && delivered_user_texts.contains(&(completed.run_id.clone(), text.clone()))
                {
                    continue;
                }
                renderer.item(store, segment_id, completed)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Render source history through the lineage boundary, including the source identity in the budget.
pub fn portable_context(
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
    let mut segments = vec![(
        thread_id.clone(),
        lines.to_vec(),
        lineage.seq,
        Some(run_id.clone()),
    )];
    let source_cleared = lines
        .iter()
        .any(|line| line.seq <= lineage.seq && matches!(line.event, LogEvent::SessionCleared(_)));
    let mut seen = HashSet::from([thread_id.clone()]);
    let mut ancestor = if source_cleared {
        None
    } else {
        source_card.forked_from
    };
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
        let ancestor_cleared = ancestor_lines
            .iter()
            .any(|line| line.seq <= link.seq && matches!(line.event, LogEvent::SessionCleared(_)));
        ancestor = if ancestor_cleared {
            None
        } else {
            card.forked_from
        };
        segments.push((link.thread_id, ancestor_lines, link.seq, link.run_id));
    }
    segments.reverse();

    if header.len() > budget {
        return Ok(bounded(&header, budget));
    }

    let mut renderer = Renderer::new(budget - header.len());
    for (segment_id, segment_lines, segment_seq, segment_run_id) in segments {
        let filtered = crate::core::branch::active_branch_lines_at(
            &segment_lines,
            segment_run_id.as_ref(),
            Some(segment_seq),
        );
        let selected: Vec<&LogLine> = filtered.iter().collect();
        render_segment(&mut renderer, store, &segment_id, &selected)?;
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
