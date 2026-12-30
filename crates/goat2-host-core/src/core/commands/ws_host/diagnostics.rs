//! Diagnostics snapshot and redacted problem-report builders for [WsHost].

use super::*;
use crate::diagnostics::{
    HostDiagnosticsOptions, HostDiagnosticsSnapshot, PrivateLiterals, ProblemReportBundle,
    ProblemReportInput, ProblemReportRequest,
};

impl Host {
    pub(super) async fn ws_diagnostics_snapshot(
        &self,
        opts: HostDiagnosticsOptions,
    ) -> Option<HostDiagnosticsSnapshot> {
        let diag = self.inner.diagnostics.as_ref()?;
        let (pressure, disk, admission, folders_not_responding) = match WsHost::host_status(self) {
            Some(s) => (
                Some(s.pressure),
                Some(s.disk),
                Some(s.admission),
                s.folders_not_responding,
            ),
            None => (None, None, None, Vec::new()),
        };
        let mut snapshot = diag
            .collect_snapshot(opts, pressure, disk, admission, Some(&self.inner.stall))
            .await;
        snapshot.folders_not_responding = folders_not_responding;
        snapshot.memory_withdrawals = Some(self.memory_withdrawals());
        snapshot.mcp_servers = Some(self.mcp_telemetry_snapshot().await);
        snapshot.forge_quota = crate::diagnostics::forge_quota_diagnostics(
            &self.inner.forge.host().forge_quota_with_spend().await,
        );
        Some(snapshot)
    }

    pub(super) async fn ws_build_problem_report(
        &self,
        request: ProblemReportRequest,
    ) -> Option<ProblemReportBundle> {
        let mut literals = PrivateLiterals::default();
        literals
            .paths
            .push(self.options().data_dir.to_string_lossy().into_owned());
        for key in ["HOME", "USERPROFILE"] {
            if let Ok(val) = std::env::var(key) {
                literals.paths.push(val);
            }
        }
        for key in ["USER", "USERNAME", "HOSTNAME"] {
            if let Ok(val) = std::env::var(key) {
                literals.identifiers.push(val);
            }
        }
        let diagnostics = if request.include_diagnostics {
            let snap = WsHost::diagnostics_snapshot(
                self,
                HostDiagnosticsOptions {
                    include_logs: true,
                    log_limit: 80,
                    min_log_level: None,
                    log_category: None,
                    rescan_strays: false,
                    rescan_storage: false,
                    probe_wsl: false,
                },
            )
            .await;
            if let Some(ref s) = snap {
                for fq in &s.forge_quota {
                    if let Some(ref acct) = fq.account {
                        literals.identifiers.push(acct.clone());
                    }
                }
            }
            snap.and_then(|s| serde_json::to_value(s).ok())
        } else {
            None
        };
        let (thread_outline, transcript_turns) = if let Some(ref raw_tid) = request.thread_id
            && (request.include_thread_outline || request.include_redacted_transcript)
        {
            let tid = ThreadId::new(raw_tid.trim());
            literals.identifiers.push(tid.as_str().to_owned());
            if let Some(card) = self.store().card(&tid) {
                if let Some(ref ws) = card.workspace {
                    if !ws.root.is_empty() {
                        literals.paths.push(ws.root.clone());
                    }
                    if let Some(ref wt) = ws.worktree_path {
                        literals.paths.push(wt.clone());
                    }
                }
                let last = self.store().last_seq(&tid).unwrap_or(0);
                // Strictly ONE bounded tail page (never read_after(thread, 0)).
                let lines = self
                    .store()
                    .read_page(&tid, last.saturating_add(1), 200)
                    .map(|(l, _)| l)
                    .unwrap_or_default();
                let (outline, turns) =
                    crate::diagnostics::extract_thread_report_data(card.kind.as_str(), &lines);
                (
                    request.include_thread_outline.then_some(outline),
                    if request.include_redacted_transcript {
                        turns
                    } else {
                        Vec::new()
                    },
                )
            } else {
                (None, Vec::new())
            }
        } else {
            (None, Vec::new())
        };
        Some(crate::diagnostics::build_problem_report(
            ProblemReportInput {
                request,
                diagnostics,
                thread_outline,
                transcript_turns,
                private_literals: literals,
            },
        ))
    }
}
