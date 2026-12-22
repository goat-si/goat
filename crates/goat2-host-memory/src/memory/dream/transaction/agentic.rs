//! Per-session outputs stay in memory until all scopes have finished successfully.
use super::*;

pub(in crate::memory::dream) struct AgenticBatch {
    pub plans: Vec<CandidateFilePlan>,
    pub pending_l1: Vec<PendingL1Approval>,
    pub bindings: BTreeMap<String, Option<String>>,
    pub targets: BTreeMap<String, Vec<String>>,
    pub deferred: BTreeSet<String>,
    pub facts: u32,
    pub tier: DreamExecutionTier,
    pub telemetry: AgenticRunTelemetry,
    pub usage: AgenticDreamOutput,
    pub reason: Option<String>,
}

impl Default for AgenticBatch {
    fn default() -> Self {
        Self {
            bindings: BTreeMap::new(),
            plans: Vec::new(),
            pending_l1: Vec::new(),
            targets: BTreeMap::new(),
            deferred: BTreeSet::new(),
            facts: 0,
            tier: DreamExecutionTier::Tier0Deterministic,
            telemetry: AgenticRunTelemetry::default(),
            usage: AgenticDreamOutput::default(),
            reason: None,
        }
    }
}

impl AgenticBatch {
    pub fn accept(
        &mut self,
        req: &AgenticDreamRequest,
        mut out: AgenticDreamOutput,
        at: &str,
        approval: bool,
        tombstones: &[ForgetTombstone],
    ) {
        let mut telemetry = req.sandbox.snapshot_telemetry();
        let touched: Vec<_> = out.staged_edits.iter().map(|e| e.path.clone()).collect();
        for entry in &req.entries {
            self.facts += entry.bullets.len() as u32;
            if touched.is_empty() && telemetry.has_rejections_or_errors() {
                self.deferred.insert(entry.entry_id.clone());
            }
            self.targets.insert(entry.entry_id.clone(), touched.clone());
        }
        let memory_root = req.sandbox.service.memory_root();

        for edit in out.staged_edits.drain(..) {
            self.bindings.insert(
                edit.path.clone(),
                req.sandbox.project_key().map(str::to_owned),
            );
            // Defer L1 history capping & archival to `approve_pending_l1_inner` when L1 approval
            // is required so overflow entries are never dropped before the user approves!
            if edit.is_l1 && approval {
                self.pending_l1.push(PendingL1Approval {
                    run_id: req.run_id.clone(),
                    at: at.to_owned(),
                    unified_diff: build_simple_unified_diff(
                        &edit.path,
                        &edit.base_content,
                        &edit.new_content,
                    ),
                    path: Some(edit.path),
                    base_sha256: edit.base_sha256,
                    proposed_content: edit.new_content,
                });
                continue;
            }
            let retire = is_emptied_part_page(&edit.path, &edit.new_content);
            let (capped_content, archive_entries) = if retire {
                (
                    String::new(),
                    goat2_memory::archive::extract_removed_history_entries(
                        &edit.base_content,
                        "",
                        tombstones,
                        &edit.path,
                    ),
                )
            } else {
                prepare_history_archival(
                    memory_root,
                    &edit.path,
                    &edit.base_content,
                    &edit.new_content,
                    tombstones,
                )
            };
            let (added, moved, removed) =
                count_agentic_fact_deltas(&edit.base_content, &capped_content);
            self.plans.push(CandidateFilePlan {
                path: edit.path,
                is_l1: edit.is_l1,
                base_content: edit.base_content,
                base_revision: edit.base_revision,
                base_sha256: edit.base_sha256,
                new_content: capped_content,
                facts_added: added,
                facts_moved_to_history: moved,
                facts_removed: removed,
                family: None,
                family_order: if retire { 100 } else { 1 },
                gate: None,
                allow_shrink: true,
                archived_demoted_keys: BTreeSet::new(),
                archive_deps: BTreeSet::new(),
                archive_entries,
                retire,
            });
        }
        self.bind_retiring_families();
        self.tier = req.tier.clone();
        self.usage.turns += out.turns.max(1);
        self.usage.duration_ms += out.duration_ms;
        self.usage.tool_calls += out.tool_calls;
        for (total, n) in [
            (&mut self.usage.input_tokens, out.input_tokens),
            (&mut self.usage.output_tokens, out.output_tokens),
        ] {
            if let Some(n) = n {
                *total = Some(total.unwrap_or_default().saturating_add(n));
            }
        }
        for (tool, n) in telemetry.tool_counts {
            *self.telemetry.tool_counts.entry(tool).or_default() += n;
        }
        self.telemetry.permission_denials += telemetry.permission_denials;
        // Project summaries and error details may quote project facts. Keep them out of global history.
        if req.sandbox.project_key().is_some() {
            if !telemetry.tool_rejections.is_empty() {
                self.telemetry
                    .record_rejection("project", "tool request rejected");
            }
        } else {
            self.telemetry
                .tool_rejections
                .append(&mut telemetry.tool_rejections);
            self.telemetry.agent_summary = out
                .summary
                .as_deref()
                .map(|s| sanitize_summary_fragment(s, 240))
                .filter(|s| !s.is_empty());
        }
    }

    /// Binds every plan across ALL accepted sessions that belongs to a page family with at least
    /// one retiring part into one atomic dependency group (`family: Some(root)`, receivers first,
    /// retirements after). Safe to call incrementally after each session or once over the whole
    /// batch so cross-session receiver + retirement plans never split apart.
    pub fn bind_retiring_families(&mut self) {
        let retiring_families: BTreeSet<String> = self
            .plans
            .iter()
            .filter(|p| p.retire)
            .map(|p| goat2_memory::parts::page_family_root(&p.path))
            .collect();
        if retiring_families.is_empty() {
            return;
        }
        for plan in &mut self.plans {
            let root = goat2_memory::parts::page_family_root(&plan.path);
            if retiring_families.contains(&root) {
                plan.family = Some(root);
                plan.family_order = if plan.retire { 100 } else { 1 };
            }
        }
    }
}

// A cleanup pass may run without digests, so keep origin bindings independently
// of entry-to-path cursor accounting. Never infer L1 eligibility from edit flags.
impl DreamRun {
    pub(super) fn verify_bindings<'a>(
        &self,
        plans: impl Iterator<Item = &'a CandidateFilePlan>,
        pending: &[PendingL1Approval],
    ) -> Result<(), MemoryError> {
        let Some(bindings) = &self.agentic_bindings else {
            return Ok(());
        };
        let targets = plans.map(|p| (p.path.as_str(), p.is_l1)).chain(
            pending
                .iter()
                .map(|p| (p.path.as_deref().unwrap_or("MEMORY.md"), true)),
        );
        for (path, is_l1) in targets {
            let allowed = match bindings.get(path) {
                Some(Some(key)) => !is_l1 && project_target(key, path),
                Some(None) => {
                    !path.starts_with("projects/")
                        && is_l1 == matches!(path, "USER.md" | "MEMORY.md")
                }
                None => false,
            };
            if !allowed {
                return Err(MemoryError::InvalidRequest(
                    "dream target outside session scope".into(),
                ));
            }
        }
        Ok(())
    }
}

pub(super) fn same_scope(a: &str, b: &str) -> bool {
    match (a.starts_with("projects/"), b.starts_with("projects/")) {
        (false, false) => true,
        (true, true) => goat2_memory::parts::same_page_family(a, b) && !b.ends_with("/history.md"),
        _ => false,
    }
}

impl MemoryDreamEngine {
    pub(super) fn agentic_failure(
        &self,
        run_id: &str,
        ts: &str,
        epoch: u64,
        scanned: u32,
        reason: String,
        dry_run: bool,
    ) -> TransactionalDreamResult {
        let mut report = failed_report(run_id.to_owned(), ts);
        report.fallback_reason = Some(reason.clone());
        report.executed_tier = Some("agentic".into());
        report.turns_scanned = scanned;
        if !dry_run {
            self.store_last_report(report.clone());
        }
        TransactionalDreamResult {
            report,
            cancelled: false,
            note: Some(reason.clone()),
            executed_mode: "agentic".into(),
            fallback_reason: Some(reason),
            ..cancelled_transactional_result(run_id.to_owned(), ts, epoch)
        }
    }
}
