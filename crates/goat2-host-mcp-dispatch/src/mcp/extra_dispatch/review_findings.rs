//! The review findings ledger: record and export.
//!
//! Split out of `extra_dispatch.rs` (PART_HOT W3 slice 5); items keep their `extra_dispatch::` paths.

use goat2_contracts::{ReviewEvidence, ReviewEvidenceKind};
use goat2_host_kit::harness::{
    CheckRun, ProofReceipt, ReceiptRefusal, WorkspaceStamp, verify_receipt,
};

use super::*;

/// The receipt of one entry's command evidence and why it proves nothing, if so.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ReviewProof {
    receipt: ProofReceipt,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) refusal: Option<ReceiptRefusal>,
}

/// The folder the caller works in, and how many other threads run in it right now.
fn workspace_of(host: &Host, caller: &Caller) -> WorkspaceStamp {
    let store = host.store();
    let folder = store
        .card(&caller.thread_id)
        .map(|card| card.resolved_cwd().to_owned())
        .unwrap_or_default();
    let others = store
        .cards()
        .iter()
        .filter(|card| {
            card.id != caller.thread_id
                && card.active_run_id.is_some()
                && card.resolved_cwd() == folder
        })
        .count();
    WorkspaceStamp::of_folder(&folder, None, u32::try_from(others).unwrap_or(u32::MAX))
}

/// The proof of a passing command. A command that ends with 0 whatever its check did is refused; any
/// other doubt is only recorded, because honest evidence is often written as several commands.
pub(super) fn command_proof(
    evidence: Option<&ReviewEvidence>,
    workspace: &WorkspaceStamp,
) -> Result<Option<ReviewProof>, String> {
    let Some(evidence) = evidence.filter(|e| e.kind == ReviewEvidenceKind::Command) else {
        return Ok(None);
    };
    let Some(exit_code) = evidence.exit_code.map(|code| code.0) else {
        return Ok(None);
    };
    let check = CheckRun {
        command: evidence.reference.0.clone(),
        exit_code,
    };
    let receipt = ProofReceipt::new(vec![check], workspace.clone());
    if exit_code == 0
        && let Some((_, mask)) = receipt.masked_check()
    {
        return Err(format!(
            "The evidence command proves nothing: {}. Record the entry again with the real exit code.",
            mask.advice()
        ));
    }
    let refusal = verify_receipt(&receipt, workspace).err();
    Ok(Some(ReviewProof { receipt, refusal }))
}

impl PersistedReviewLedger {
    pub(super) fn record_applied_request(
        &mut self,
        req_id: String,
        entries: Vec<ReviewEntryInput>,
    ) {
        let mut seen = HashSet::with_capacity(self.applied_request_order.len());
        self.applied_request_order
            .retain(|k| self.applied_requests.contains_key(k) && seen.insert(k.clone()));

        let missing: Vec<String> = self
            .applied_requests
            .keys()
            .filter(|k| !seen.contains(*k))
            .cloned()
            .collect();
        for key in missing {
            self.applied_request_order.push_back(key);
        }

        self.applied_request_order.retain(|k| k != &req_id);
        self.applied_requests.insert(req_id.clone(), entries);
        self.applied_request_order.push_back(req_id);

        while self.applied_requests.len() > MAX_APPLIED_REVIEW_REQUESTS {
            if let Some(oldest) = self.applied_request_order.pop_front() {
                self.applied_requests.remove(&oldest);
            } else {
                let _ = self.applied_requests.pop_first();
            }
        }

        self.applied_request_order
            .retain(|k| self.applied_requests.contains_key(k));
    }
}

/// Validate `task_id` has no path traversal or unsafe characters and map `task_id` to a
/// collision-free, case-safe JSON filename shared across authorized readers and the UI.
pub(crate) fn safe_review_task_filename(task_id: &str) -> Result<String, Box<SurfaceError>> {
    let trimmed = task_id.trim();
    if trimmed.is_empty()
        || trimmed.len() > 256
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
        || trimmed.contains("..")
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
    {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "taskId must be 1 to 256 safe identifier characters without path separators or '..'.",
            false,
        )));
    }
    Ok(format!(
        "{}.json",
        crate::util::stable_id(&["review_findings", trimmed])
    ))
}

pub(super) fn legacy_review_task_filename(owner_thread_id: &str, task_id: &str) -> String {
    format!(
        "{}.json",
        crate::util::stable_id(&[owner_thread_id, task_id])
    )
}

pub(super) fn is_review_task_thread(host: &Host, task_id: &ThreadId) -> Result<bool, String> {
    let lines = host
        .store()
        .read_after(task_id, 0)
        .map_err(|err| err.to_string())?;
    Ok(lines
        .iter()
        .find_map(|line| match &line.event {
            LogEvent::InputAccepted(input) => Some(input.text.as_str()),
            _ => None,
        })
        .is_some_and(|first| first.trim_start().starts_with(REVIEW_ROLE_PROMPT_PREFIX)))
}

pub(super) fn parse_review_bound(raw: &str) -> Result<chrono::DateTime<chrono::Utc>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Timestamp bound must not be empty.".to_owned());
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(trimmed) {
        return Ok(dt.with_timezone(&chrono::Utc));
    }
    if trimmed.len() == 10
        && let Ok(date) = chrono::NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
        && let Some(naive_dt) = date.and_hms_opt(0, 0, 0)
    {
        return Ok(chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(
            naive_dt,
            chrono::Utc,
        ));
    }
    Err(format!(
        "Timestamp bound '{raw}' must be an RFC 3339 timestamp or YYYY-MM-DD date."
    ))
}

pub(super) fn recorded_at_in_window(
    recorded_at: &str,
    from: Option<chrono::DateTime<chrono::Utc>>,
    to: Option<chrono::DateTime<chrono::Utc>>,
) -> bool {
    if from.is_none() && to.is_none() {
        return true;
    }
    let Ok(dt) = chrono::DateTime::parse_from_rfc3339(recorded_at) else {
        return false;
    };
    let utc = dt.with_timezone(&chrono::Utc);
    from.is_none_or(|start| utc >= start) && to.is_none_or(|end| utc < end)
}

pub(super) fn entry_recorded_at(entry: &ReviewRecordedEntry) -> &str {
    match entry {
        ReviewRecordedEntry::Decision(d) => &d.recorded_at,
        ReviewRecordedEntry::Outcome(o) => &o.recorded_at,
    }
}

pub(super) fn materialize_review_findings(entries: &[ReviewRecordedEntry]) -> Vec<ReviewFinding> {
    let mut order: Vec<String> = Vec::new();
    let mut by_id: HashMap<String, ReviewFinding> = HashMap::new();
    for entry in entries {
        match entry {
            ReviewRecordedEntry::Decision(decision) => {
                let key = decision.finding_id.0.clone();
                if let Some(existing) = by_id.get_mut(&key) {
                    existing.decision = decision.clone();
                } else {
                    order.push(key.clone());
                    by_id.insert(
                        key,
                        ReviewFinding {
                            decision: decision.clone(),
                            latest_outcome: None,
                        },
                    );
                }
            }
            ReviewRecordedEntry::Outcome(outcome) => {
                if let Some(existing) = by_id.get_mut(&outcome.finding_id.0) {
                    existing.latest_outcome = Some(outcome.clone());
                }
            }
        }
    }
    order
        .into_iter()
        .filter_map(|key| by_id.remove(&key))
        .collect()
}

pub(super) fn load_review_ledger(
    path: &Path,
    task_id: &str,
) -> std::io::Result<PersistedReviewLedger> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(PersistedReviewLedger {
            task_id: task_id.to_owned(),
            entries: Vec::new(),
            applied_requests: BTreeMap::new(),
            applied_request_order: VecDeque::new(),
            proofs: BTreeMap::new(),
        }),
        Err(err) => Err(err),
    }
}

pub(super) async fn handle_review_findings_record(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let input: ReviewFindingsRecordMcpInput = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let (task_card, filename) = match validate_review_findings_record(host, caller, &input).await {
        Ok(v) => v,
        Err(res) => return res,
    };
    if let Err(res) = enforce_extra_write_approval(host, caller, "review_findings.record").await {
        return res;
    }
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    let task_id_str = task_card.id.to_string();
    let ledger_dir = host.options().data_dir.join(REVIEW_FINDINGS_DIR);
    let ledger_path = ledger_dir.join(filename);
    let legacy_ledger_path = ledger_dir.join(legacy_review_task_filename(
        caller.thread_id.as_str(),
        task_card.id.as_str(),
    ));
    let run_id = caller.run_id.to_string();
    let workspace = workspace_of(host, caller);

    let result = tokio::task::spawn_blocking(
        move || -> Result<(ReviewFindingsRecordMcpResult, Vec<ReviewRecordedEntry>), Box<SurfaceResult>> {
            let _guard = file_lock().lock().unwrap_or_else(|e| e.into_inner());
            let read_path = if ledger_path.exists() {
                &ledger_path
            } else if legacy_ledger_path.exists() {
                &legacy_ledger_path
            } else {
                &ledger_path
            };
            let mut ledger = load_review_ledger(read_path, &task_id_str).map_err(|err| {
                Box::new(SurfaceResult::err(
                    ErrorCode::Internal,
                    "storage_failed",
                    format!("Failed to load review findings ledger: {err}"),
                    true,
                ))
            })?;

            if let Some(ref req_id) = input.client_request_id
                && let Some(previous) = ledger.applied_requests.get(&req_id.0)
            {
                if previous == &input.entries {
                    let findings = materialize_review_findings(&ledger.entries);
                    return Ok((
                        ReviewFindingsRecordMcpResult {
                            task_id: input.task_id,
                            review_ledger: ledger.entries,
                            findings,
                        },
                        Vec::new(),
                    ));
                }
                return Err(Box::new(SurfaceResult::err(
                    ErrorCode::Conflict,
                    "idempotency_mismatch",
                    "clientRequestId was already used with different review finding entries.",
                    false,
                )));
            }

            // Track known decisions so outcomes can resolve LaterConfirmed vs Unneeded.
            let mut decisions_by_finding: HashMap<String, ReviewDecision> = HashMap::new();
            for existing in &ledger.entries {
                if let ReviewRecordedEntry::Decision(d) = existing {
                    decisions_by_finding.insert(d.finding_id.0.clone(), d.decision);
                }
            }

            let now = crate::util::now_rfc3339();
            let recorded_by_run = Some(ReviewId(run_id));
            let mut appended = Vec::with_capacity(input.entries.len());

            for item in &input.entries {
                let entry_id = ReviewId(crate::util::new_id("rev"));
                match item {
                    ReviewEntryInput::Decision(d) => {
                        let proof = command_proof(d.evidence.as_ref(), &workspace)
                            .map_err(|why| Box::new(invalid_params(why)))?;
                        if let Some(proof) = proof {
                            ledger.proofs.insert(entry_id.0.clone(), proof);
                        }
                        decisions_by_finding.insert(d.finding_id.0.clone(), d.decision);
                        appended.push(ReviewRecordedEntry::Decision(ReviewRecordedDecision {
                            kind: d.kind,
                            finding_id: d.finding_id.clone(),
                            severity: d.severity,
                            cites: d.cites.clone(),
                            summary: d.summary.clone(),
                            decision: d.decision,
                            evidence: d.evidence.clone(),
                            entry_id,
                            recorded_at: now.clone(),
                            recorded_by_run_id: recorded_by_run.clone(),
                        }));
                    }
                    ReviewEntryInput::Outcome(o) => {
                        let Some(prior_decision) =
                            decisions_by_finding.get(&o.finding_id.0).copied()
                        else {
                            return Err(Box::new(invalid_params(format!(
                                "Outcome references unknown findingId '{}'; record a decision first.",
                                o.finding_id.0
                            ))));
                        };
                        let outcome = match prior_decision {
                            ReviewDecision::Rebutted => ReviewOutcome::LaterConfirmed,
                            ReviewDecision::Accepted => ReviewOutcome::Unneeded,
                        };
                        appended.push(ReviewRecordedEntry::Outcome(ReviewRecordedOutcome {
                            kind: o.kind,
                            finding_id: o.finding_id.clone(),
                            link: o.link.clone(),
                            entry_id,
                            recorded_at: now.clone(),
                            recorded_by_run_id: recorded_by_run.clone(),
                            outcome,
                        }));
                    }
                }
            }

            ledger.entries.extend(appended.clone());
            if let Some(ref req_id) = input.client_request_id {
                ledger.record_applied_request(req_id.0.clone(), input.entries);
            }
            atomic_write_json(&ledger_path, &ledger).map_err(|err| {
                Box::new(SurfaceResult::err(
                    ErrorCode::Internal,
                    "storage_failed",
                    format!("Failed to persist review findings: {err}"),
                    true,
                ))
            })?;

            let findings = materialize_review_findings(&ledger.entries);
            Ok((
                ReviewFindingsRecordMcpResult {
                    task_id: input.task_id,
                    review_ledger: ledger.entries,
                    findings,
                },
                appended,
            ))
        },
    )
    .await;

    match result {
        Ok(Ok((payload, newly_appended))) => {
            if !newly_appended.is_empty() {
                let now = crate::util::now_rfc3339();
                let item_run_id = task_card
                    .active_run_id
                    .clone()
                    .unwrap_or_else(|| caller.run_id.clone());
                let summary_text = format!(
                    "Recorded {} review finding {} ({} total findings)",
                    newly_appended.len(),
                    if newly_appended.len() == 1 {
                        "entry"
                    } else {
                        "entries"
                    },
                    payload.findings.len()
                );
                let item = TurnItem {
                    id: ItemId::new(crate::util::new_id("rev_item")),
                    thread_id: task_card.id.clone(),
                    run_id: Some(item_run_id.clone()),
                    provider_thread_id: None,
                    provider_turn_id: None,
                    native_item_ref: None,
                    parent_item_id: None,
                    ordinal: 0,
                    status: TurnItemStatus::Completed,
                    title: Some("Review findings".to_owned()),
                    started_at: Some(now.clone()),
                    completed_at: Some(now.clone()),
                    updated_at: now,
                    body: TurnItemBody::DynamicTool {
                        tool_name: Some("goat_review_findings_record".to_owned()),
                        input: json!({
                            "taskId": &task_card.id,
                            "recordedCount": newly_appended.len(),
                        }),
                        output: Some(json!({
                            "taskId": &task_card.id,
                            "entries": &newly_appended,
                            "findings": &payload.findings,
                        })),
                        output_omitted: None,
                        tool_summary: Some(summary_text),
                        output_meta: None,
                    },
                };
                if let Err(err) = host.append(
                    &task_card.id,
                    vec![LogEvent::ItemCompleted(Box::new(ItemCompleted {
                        run_id: item_run_id,
                        item,
                        engine_locator: None,
                        blob: None,
                        full_item: None,
                    }))],
                ) {
                    tracing::warn!(
                        target: "goat2_host::mcp::extra_dispatch",
                        task_id = %task_card.id,
                        "failed to append UI-visible review findings item: {err}"
                    );
                }
            }
            SurfaceResult::ok(payload)
        }
        Ok(Err(err_res)) => *err_res,
        Err(join_err) => SurfaceResult::err(
            ErrorCode::Internal,
            "internal",
            format!("Review findings task failed: {join_err}"),
            true,
        ),
    }
}

pub(super) async fn handle_review_findings_export(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let args: ReviewFindingsExportArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let from_bound = match args.from.as_deref() {
        Some(raw) => match parse_review_bound(raw) {
            Ok(dt) => Some(dt),
            Err(msg) => return invalid_params(msg),
        },
        None => None,
    };
    let to_bound = match args.to.as_deref() {
        Some(raw) => match parse_review_bound(raw) {
            Ok(dt) => Some(dt),
            Err(msg) => return invalid_params(msg),
        },
        None => None,
    };
    if let (Some(f), Some(t)) = (from_bound, to_bound)
        && f >= t
    {
        return invalid_params("from must be strictly before to.");
    }

    let targets: Vec<ThreadCard> = if let Some(ref raw_tid) = args.task_id {
        let trimmed = raw_tid.trim();
        if trimmed.is_empty() {
            return invalid_params("taskId must not be empty.");
        }
        let task_tid = ThreadId::new(trimmed);
        match resolve_thread_target(host, caller, Some(&task_tid)) {
            Ok(card) => vec![card],
            Err(err) => return (*err).into(),
        }
    } else {
        owned_thread_ids(host, caller)
            .into_iter()
            .filter_map(|tid| host.store().card(&tid))
            .collect()
    };

    let data_dir = host.options().data_dir.clone();
    let ledger_dir = data_dir.join(REVIEW_FINDINGS_DIR);
    let mut specs: Vec<(ThreadCard, PathBuf, PathBuf)> = Vec::with_capacity(targets.len());
    for card in targets {
        let filename = match safe_review_task_filename(card.id.as_str()) {
            Ok(name) => name,
            Err(err) => return (*err).into(),
        };
        let path = ledger_dir.join(filename);
        let legacy_path = ledger_dir.join(legacy_review_task_filename(
            caller.thread_id.as_str(),
            card.id.as_str(),
        ));
        specs.push((card, path, legacy_path));
    }

    let single_task_requested = args.task_id.is_some();
    let loaded = tokio::task::spawn_blocking(
        move || -> std::io::Result<Vec<(ThreadCard, PersistedReviewLedger)>> {
            let _guard = file_lock().lock().unwrap_or_else(|e| e.into_inner());
            let mut out = Vec::new();
            for (card, path, legacy_path) in specs {
                let read_path = if path.exists() {
                    &path
                } else if legacy_path.exists() {
                    &legacy_path
                } else {
                    if !single_task_requested {
                        continue;
                    }
                    &path
                };
                let ledger = load_review_ledger(read_path, card.id.as_str())?;
                out.push((card, ledger));
            }
            Ok(out)
        },
    )
    .await
    .unwrap_or_else(|e| Err(std::io::Error::other(e.to_string())));

    let ledgers = match loaded {
        Ok(l) => l,
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::Internal,
                "storage_failed",
                format!("Failed to load review findings ledger: {err}"),
                true,
            );
        }
    };

    let mut all_entries: Vec<ReviewRecordedEntry> = Vec::new();
    let mut all_findings: Vec<ReviewFinding> = Vec::new();
    let mut jsonl_lines: Vec<String> = Vec::new();

    for (card, ledger) in ledgers {
        let parent_tid = card.parent.as_ref().map(|p| p.thread_id.clone());
        let parent_model = parent_tid
            .as_ref()
            .and_then(|pid| host.store().card(pid))
            .map(|p| p.engine.model_selection);
        let materialized = materialize_review_findings(&ledger.entries);
        let outcomes_by_finding: HashMap<&str, &ReviewRecordedOutcome> = materialized
            .iter()
            .filter_map(|f| {
                f.latest_outcome
                    .as_ref()
                    .map(|o| (f.decision.finding_id.0.as_str(), o))
            })
            .collect();

        for entry in &ledger.entries {
            if !recorded_at_in_window(entry_recorded_at(entry), from_bound, to_bound) {
                continue;
            }
            let latest_outcome = match entry {
                ReviewRecordedEntry::Decision(d) => {
                    outcomes_by_finding.get(d.finding_id.0.as_str()).copied()
                }
                ReviewRecordedEntry::Outcome(_) => None,
            };
            let line = json!({
                "taskId": &ledger.task_id,
                "parentThreadId": &parent_tid,
                "role": "review",
                "reviewerModel": &card.engine.model_selection,
                "authorModel": &parent_model,
                "entry": entry,
                "latestOutcome": latest_outcome,
            });
            if let Ok(serialized) = serde_json::to_string(&line) {
                jsonl_lines.push(serialized);
            }
            all_entries.push(entry.clone());
        }

        for finding in materialized {
            let decision_in =
                recorded_at_in_window(&finding.decision.recorded_at, from_bound, to_bound);
            let outcome_in = finding
                .latest_outcome
                .as_ref()
                .is_some_and(|o| recorded_at_in_window(&o.recorded_at, from_bound, to_bound));
            if decision_in || outcome_in {
                all_findings.push(finding);
            }
        }
    }

    let count = all_findings.len();
    let jsonl = jsonl_lines.join("\n");
    SurfaceResult::ok(json!({
        "taskId": args.task_id,
        "from": args.from,
        "to": args.to,
        "reviewLedger": all_entries,
        "findings": all_findings,
        "jsonl": jsonl,
        "count": count,
    }))
}
