//! Pressure Dream: L1 slot pressure admission, spacing, Tier 0 only, cursor isolation, pressure-mode
//! demotion, approval races and trigger coalescing.

use super::*;
use std::sync::atomic::AtomicUsize;
use tempfile::TempDir;

fn t0() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-12-09T12:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

fn open_at(dir: &Path) -> Arc<MemoryService> {
    MemoryService::open(dir.to_path_buf(), "test-dev", true, false).expect("open memory service")
}

const DUP: &str = "- I prefer concise bullet summaries.\n";

/// `USER.md` at ~83% of its 2,000-char slot with one ordered duplicate.
fn pressured_user_md() -> String {
    let mut s = String::from("# User Profile\n");
    s.push_str(DUP);
    for i in 0..25 {
        s.push_str(&format!(
            "- Handwritten preference number {i:02} keeps the profile detailed.\n"
        ));
    }
    s.push_str(DUP);
    s
}

fn dup_count(content: &str) -> usize {
    content
        .lines()
        .filter(|l| l.contains("I prefer concise bullet summaries."))
        .count()
}

struct CountingPool(Arc<AtomicUsize>);

impl DreamProviderPool for CountingPool {
    fn list_candidates(&self) -> Vec<DreamProviderCandidate> {
        self.0.fetch_add(1, Ordering::SeqCst);
        vec![DreamProviderCandidate {
            provider_instance_id: "p1".to_owned(),
            driver_kind: "claudeAgent".to_owned(),
            authenticated: true,
            ready: true,
            supports_tool_disabled_isolation: true,
            supports_agentic_sandbox: true,
            models: vec![DreamModelDescriptor {
                id: "chat-mini".to_owned(),
                ..DreamModelDescriptor::default()
            }],
        }]
    }
}

struct CountingConsolidator(Arc<AtomicUsize>);

#[async_trait::async_trait]
impl DreamSemanticConsolidator for CountingConsolidator {
    async fn propose(
        &self,
        _req: DreamSemanticRequest,
    ) -> Result<DreamSemanticProposal, DreamSemanticError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(DreamSemanticProposal::default())
    }
}

fn ran(outcome: PressureDreamOutcome) -> TransactionalDreamResult {
    match outcome {
        PressureDreamOutcome::Ran(res) => *res,
        PressureDreamOutcome::Skipped(reason) => {
            panic!("expected a pressure run, skipped: {reason}")
        }
    }
}

fn skipped(outcome: PressureDreamOutcome) -> &'static str {
    match outcome {
        PressureDreamOutcome::Skipped(reason) => reason,
        PressureDreamOutcome::Ran(res) => panic!("expected a skip, ran: {:?}", res.note),
    }
}

#[tokio::test]
async fn red_first_pressure_dream_admits_over_80_percent_without_idle_gates_or_providers() {
    let dir = TempDir::new().unwrap();
    let svc = open_at(dir.path());
    let root = svc.memory_root().to_path_buf();
    fs::write(root.join("USER.md"), pressured_user_md()).unwrap();
    // Idle gates are closed: dreamed a minute ago, zero completed sessions.
    let cursor_store = svc.dream_engine().cursor_store();
    cursor_store
        .save(&DreamCursor {
            last_dream_at: Some(format_rfc3339(t0() - chrono::Duration::minutes(1))),
            ..DreamCursor::default()
        })
        .unwrap();
    // A fully authorized Tier 1 provider is present: a pressure run must still never touch it.
    let pool_calls = Arc::new(AtomicUsize::new(0));
    let model_calls = Arc::new(AtomicUsize::new(0));
    svc.dream_engine()
        .set_provider_pool(Arc::new(CountingPool(pool_calls.clone())));
    svc.dream_engine()
        .set_semantic_consolidator(Arc::new(CountingConsolidator(model_calls.clone())));
    svc.dream_engine()
        .model_consent_store()
        .grant_provider_egress("p1")
        .unwrap();

    let gated = svc
        .run_transactional_dream_at(TransactionalDreamOptions::default(), t0())
        .await
        .unwrap();
    assert_eq!(gated.note.as_deref(), Some("auto_gate_not_met"));

    let res = ran(svc.run_pressure_dream_if_due(t0()).await.unwrap());
    assert_eq!(res.note.as_deref(), Some("pressure_dream"));
    assert_eq!(res.executed_tier, DreamExecutionTier::Tier0Deterministic);
    assert_eq!(
        res.fallback_reason.as_deref(),
        Some("pressure_dream_tier0_only")
    );
    assert_eq!(pool_calls.load(Ordering::SeqCst), 0, "no provider lookup");
    assert_eq!(model_calls.load(Ordering::SeqCst), 0, "no model call");
    let user = svc
        .read_file("USER.md".into(), false)
        .await
        .unwrap()
        .content;
    assert_eq!(dup_count(&user), 1, "ordered duplicate collapsed:\n{user}");
    assert!(user.contains("Handwritten preference number 24"));
}

#[tokio::test]
async fn red_first_pressure_dream_below_threshold_or_disabled_is_skipped() {
    let dir = TempDir::new().unwrap();
    let svc = open_at(dir.path());
    let root = svc.memory_root().to_path_buf();
    fs::write(root.join("USER.md"), format!("# User Profile\n{DUP}{DUP}")).unwrap();
    assert_eq!(
        skipped(svc.run_pressure_dream_if_due(t0()).await.unwrap()),
        "below_threshold"
    );
    fs::write(root.join("USER.md"), pressured_user_md()).unwrap();
    svc.update_settings_v2(
        true,
        false,
        MemoryEpisodicRetention::Days90,
        false,
        true,
        false,
    );
    assert_eq!(
        skipped(svc.run_pressure_dream_if_due(t0()).await.unwrap()),
        "dream_disabled"
    );
    let user = svc
        .read_file("USER.md".into(), false)
        .await
        .unwrap()
        .content;
    assert_eq!(dup_count(&user), 2, "nothing ran");
}

#[tokio::test]
async fn red_first_pressure_dream_spacing_survives_restart_and_monotonic_guard_holds() {
    let dir = TempDir::new().unwrap();
    {
        let svc = open_at(dir.path());
        fs::write(svc.memory_root().join("USER.md"), pressured_user_md()).unwrap();
        ran(svc.run_pressure_dream_if_due(t0()).await.unwrap());
        // Same process, wall clock moved +2 h: the in-process monotonic guard still refuses.
        assert_eq!(
            skipped(
                svc.run_pressure_dream_if_due(t0() + chrono::Duration::hours(2))
                    .await
                    .unwrap()
            ),
            "spacing"
        );
        svc.shutdown();
    }
    let svc = open_at(dir.path());
    let stamp = svc
        .dream_engine()
        .cursor_store()
        .load()
        .unwrap()
        .last_pressure_dream_at;
    assert_eq!(stamp, Some(format_rfc3339(t0())), "stamp persisted");
    // Restarted 30 min later: the persisted stamp refuses.
    assert_eq!(
        skipped(
            svc.run_pressure_dream_if_due(t0() + chrono::Duration::minutes(30))
                .await
                .unwrap()
        ),
        "spacing"
    );
    // Clock rolled back before the stamp: fails closed.
    assert_eq!(
        skipped(
            svc.run_pressure_dream_if_due(t0() - chrono::Duration::hours(5))
                .await
                .unwrap()
        ),
        "spacing"
    );
    // Restarted after the hour: admitted again.
    drop(svc);
    let svc = open_at(dir.path());
    ran(svc
        .run_pressure_dream_if_due(t0() + chrono::Duration::minutes(61))
        .await
        .unwrap());
}

#[tokio::test]
async fn red_first_pressure_dream_leaves_backlog_cursor_and_episodic_entries_untouched() {
    let dir = TempDir::new().unwrap();
    let svc = open_at(dir.path());
    let root = svc.memory_root().to_path_buf();
    fs::write(root.join("USER.md"), pressured_user_md()).unwrap();
    fs::create_dir_all(root.join("episodic/2026-12-09")).unwrap();
    fs::write(
        root.join("episodic/2026-12-09/dev.md"),
        "# Episodic Log — 2026-12-09 (device: dev)\n\n\
         ## 10:00 UTC · thread:t-p\n\
         <!-- e:01JPRESSURE000000000000001 src:user observed:2026-12-09 scope:shared -->\n\
         - I prefer dark theme in editors.\n",
    )
    .unwrap();
    let before = DreamCursor {
        dream_epoch: 4,
        last_dream_at: Some("2026-12-08T00:00:00.000Z".to_owned()),
        completed_sessions_since_dream: 3,
        backlog_remaining: true,
        consecutive_stalled_runs: 1,
        consecutive_stalled_sweeps: 1,
        next_eligible_at: Some("2026-12-09T13:00:00.000Z".to_owned()),
        last_attempted_sort_key: Some("1|2026-12-01|x".to_owned()),
        ..DreamCursor::default()
    };
    let store = svc.dream_engine().cursor_store();
    store.save(&before).unwrap();

    let res = ran(svc.run_pressure_dream_if_due(t0()).await.unwrap());
    assert_eq!(res.entries_consumed, 0);
    assert_eq!(res.pruned_episodic_shards, 0);
    let after = store.load().unwrap();
    assert!(after.dream_epoch > before.dream_epoch);
    assert_eq!(after.last_pressure_dream_at, Some(format_rfc3339(t0())));
    assert_eq!(after.last_dream_at, before.last_dream_at);
    assert_eq!(after.completed_sessions_since_dream, 3);
    assert!(after.backlog_remaining);
    assert_eq!(after.consecutive_stalled_runs, 1);
    assert_eq!(after.consecutive_stalled_sweeps, 1);
    assert_eq!(after.next_eligible_at, before.next_eligible_at);
    assert_eq!(
        after.last_attempted_sort_key,
        before.last_attempted_sort_key
    );
    assert!(after.consumed_entry_ids.is_empty());
    let user = svc
        .read_file("USER.md".into(), false)
        .await
        .unwrap()
        .content;
    assert!(
        !user.contains("dark theme"),
        "episodic entries are not consumed"
    );
}

/// `USER.md`: 22 hand-written bullets plus 5 dream-owned bullets; ~84% of the slot after metadata
/// comments are filtered, raw under the 2,000-char limit, so a normal dream demotes nothing.
fn user_md_between_80_and_100() -> String {
    let mut s = String::from("# User Profile\n");
    for i in 0..22 {
        s.push_str(&format!(
            "- Handwritten preference number {i:02} keeps the profile detailed.\n"
        ));
    }
    for i in 0..5 {
        s.push_str(&format!(
            "<!-- dream:l1 observed:2026-06-0{} -->\n- Dreamed preference {i:02} about tidy, compact status summaries.\n",
            i + 1
        ));
    }
    s
}

#[tokio::test]
async fn red_first_pressure_mode_demotes_dream_bullets_between_80_and_100_percent() {
    let content = user_md_between_80_and_100();
    assert!(content.chars().count() < USER_L1_MAX_CHARS);

    // A normal forced dream leaves the file alone (below the full slot limit).
    let normal_dir = TempDir::new().unwrap();
    let normal = open_at(normal_dir.path());
    fs::write(normal.memory_root().join("USER.md"), &content).unwrap();
    normal
        .run_transactional_dream_at(
            TransactionalDreamOptions {
                force: true,
                episodic_retention: MemoryEpisodicRetention::Never,
                ..TransactionalDreamOptions::default()
            },
            t0(),
        )
        .await
        .unwrap();
    let normal_user = normal
        .read_file("USER.md".into(), false)
        .await
        .unwrap()
        .content;
    assert!(normal_user.contains("Dreamed preference 00"));

    let dir = TempDir::new().unwrap();
    let svc = open_at(dir.path());
    fs::write(svc.memory_root().join("USER.md"), &content).unwrap();
    let res = ran(svc.run_pressure_dream_if_due(t0()).await.unwrap());
    let user = svc
        .read_file("USER.md".into(), false)
        .await
        .unwrap()
        .content;
    assert!(
        user.chars().count() < USER_L1_MAX_CHARS * 800 / 1000,
        "pressure demotion frees the slot below the 80% trigger ({} chars):\n{user}",
        user.chars().count()
    );
    for i in 0..22 {
        assert!(user.contains(&format!("Handwritten preference number {i:02}")));
    }
    // Hand-written lines alone are just above the 70% target, so every dream-owned bullet moves.
    for i in 0..5 {
        assert!(!user.contains(&format!("Dreamed preference {i:02}")));
    }
    assert!(res.file_changes.iter().any(|f| f.path == "USER.md"));
    let mut archived = false;
    for entry in svc
        .list_files(Some("concepts/".into()), false)
        .await
        .unwrap()
    {
        let page = svc.read_file(entry.path, false).await.unwrap().content;
        if page.contains("## History") && page.contains("Dreamed preference 00") {
            archived = true;
        }
    }
    assert!(archived, "demoted bullet archived in an L2 History section");
}

/// `MEMORY.md` at ~84% with an ordered duplicate (proposals need approval by default).
fn pressured_memory_md() -> String {
    let mut s =
        String::from("# Global Operating Rules\n- Always run the formatter before committing.\n");
    for i in 0..31 {
        s.push_str(&format!(
            "- Operating rule {i:02}: verify the build output before shipping.\n"
        ));
    }
    s.push_str("- Always run the formatter before committing.\n");
    s
}

#[tokio::test]
async fn red_first_pressure_dream_memory_md_stages_approval_instead_of_writing() {
    let dir = TempDir::new().unwrap();
    let svc = open_at(dir.path());
    svc.update_settings_v2(
        true,
        false,
        MemoryEpisodicRetention::Days90,
        true,
        true,
        false,
    );
    let original = pressured_memory_md();
    fs::write(svc.memory_root().join("MEMORY.md"), &original).unwrap();
    let res = ran(svc.run_pressure_dream_if_due(t0()).await.unwrap());
    let pending = res.pending_l1_approval.expect("pending proposal staged");
    let live = svc
        .read_file("MEMORY.md".into(), false)
        .await
        .unwrap()
        .content;
    assert_eq!(live, original, "MEMORY.md waits for approval");
    assert_eq!(
        pending
            .proposed_content
            .matches("Always run the formatter before committing.")
            .count(),
        1
    );
}

#[tokio::test]
async fn pressure_demotion_spares_an_l1_file_whose_own_slot_is_not_pressured() {
    let dir = TempDir::new().unwrap();
    let svc = open_at(dir.path());
    let root = svc.memory_root().to_path_buf();
    fs::write(root.join("USER.md"), pressured_user_md()).unwrap();
    // MEMORY.md: raw size above 80% of its 2,500-char slot only because of metadata comment
    // lines; its filtered prompt occupancy is under half the slot.
    let mut mem = String::from("# Global Operating Rules\n");
    for i in 0..26 {
        mem.push_str(&format!(
            "<!-- dream:l1 observed:2026-06-01 -->\n- Rule {i:02}: keep builds reproducible always.\n"
        ));
    }
    let raw = mem.chars().count();
    assert!(raw > 2_000 && raw < MEMORY_RULES_L1_MAX_CHARS, "raw {raw}");
    fs::write(root.join("MEMORY.md"), &mem).unwrap();
    svc.update_settings_v2(
        true,
        false,
        MemoryEpisodicRetention::Days90,
        true,
        false,
        false,
    );
    let res = ran(svc.run_pressure_dream_if_due(t0()).await.unwrap());
    assert!(res.pending_l1_approval.is_none());
    let live = svc
        .read_file("MEMORY.md".into(), false)
        .await
        .unwrap()
        .content;
    assert_eq!(live, mem, "MEMORY.md is not pressured: nothing demoted");
    let user = svc
        .read_file("USER.md".into(), false)
        .await
        .unwrap()
        .content;
    assert_eq!(dup_count(&user), 1);
}

async fn race_pending_during_gate(replace: bool) {
    let dir = TempDir::new().unwrap();
    let svc = open_at(dir.path());
    svc.update_settings_v2(
        true,
        false,
        MemoryEpisodicRetention::Days90,
        true,
        true,
        false,
    );
    let root = svc.memory_root().to_path_buf();
    fs::write(root.join("MEMORY.md"), pressured_memory_md()).unwrap();
    let engine = Arc::clone(svc.dream_engine());
    let fired = Arc::new(AtomicBool::new(false));
    let hook_root = root.clone();
    let hook_fired = fired.clone();
    svc.set_after_blocking_hook(Some(Arc::new(move || {
        if engine.current_stage() == Some(DreamStage::Gate)
            && !hook_fired.swap(true, Ordering::SeqCst)
        {
            if replace {
                // A newer proposal appears between stage and commit (another run won the slot).
                let newer = serde_json::json!({
                    "runId": "dream-newer",
                    "proposedContent": "# Global Operating Rules\n- newer\n",
                    "baseSha256": "x",
                    "unifiedDiff": "",
                    "at": "2026-12-09T12:00:00.000Z"
                });
                fs::write(
                    hook_root.join(".dream/pending_l1_approval.json"),
                    serde_json::to_vec(&newer).unwrap(),
                )
                .unwrap();
            } else {
                // An approval lands between stage and commit: MEMORY.md changes underneath.
                let mut live = fs::read_to_string(hook_root.join("MEMORY.md")).unwrap();
                live.push_str("- Approved rule added concurrently.\n");
                fs::write(hook_root.join("MEMORY.md"), live).unwrap();
            }
        }
    })));
    let res = ran(svc.run_pressure_dream_if_due(t0()).await.unwrap());
    svc.set_after_blocking_hook(None);
    assert!(fired.load(Ordering::SeqCst), "race window reached");
    assert!(res.pending_l1_approval.is_none(), "stale proposal dropped");
    let on_disk = fs::read_to_string(root.join(".dream/pending_l1_approval.json")).ok();
    if replace {
        assert!(
            on_disk.unwrap().contains("dream-newer"),
            "newer proposal kept"
        );
    } else {
        assert!(on_disk.is_none(), "no proposal against a moved base");
        let live = fs::read_to_string(root.join("MEMORY.md")).unwrap();
        assert!(live.contains("Approved rule added concurrently."));
    }
}

#[tokio::test]
async fn pressure_dream_never_overwrites_a_newer_pending_proposal() {
    race_pending_during_gate(true).await;
}

#[tokio::test]
async fn pressure_dream_drops_its_proposal_when_an_approval_moves_memory_md() {
    race_pending_during_gate(false).await;
}

async fn wait_for_stamp(svc: &MemoryService) -> Option<String> {
    for _ in 0..100 {
        if let Some(stamp) = svc
            .dream_engine()
            .cursor_store()
            .load()
            .unwrap()
            .last_pressure_dream_at
        {
            return Some(stamp);
        }
        // discipline-allow: test-fixed-sleep bounded 10 s poll for the stamp, no child process
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    None
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn red_first_pressure_trigger_needs_the_scheduler_and_retries_after_a_busy_dream() {
    let dir = TempDir::new().unwrap();
    let svc = open_at(dir.path());
    fs::write(svc.memory_root().join("USER.md"), pressured_user_md()).unwrap();

    // Without the automatic dream scheduler, triggers are ignored.
    svc.maybe_trigger_pressure_dream();
    assert!(
        !svc.pressure_trigger_armed(),
        "no worker spawned, nothing pending"
    );

    let handle = svc.start_transactional_dream_scheduler(Duration::from_secs(3_600));
    // Another dream holds the single-flight slot when the trigger fires.
    svc.dream_engine().running.store(true, Ordering::SeqCst);
    svc.maybe_trigger_pressure_dream();
    svc.maybe_trigger_pressure_dream();
    // discipline-allow: test-fixed-sleep negative window: nothing may run while the slot is held, however slow the machine
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        svc.pressure_trigger_armed(),
        "the coalesced request is kept"
    );
    assert!(
        svc.dream_engine()
            .cursor_store()
            .load()
            .unwrap()
            .last_pressure_dream_at
            .is_none()
    );
    // The slot frees: the coalesced trigger runs without any new event.
    svc.dream_engine().running.store(false, Ordering::SeqCst);
    assert!(
        wait_for_stamp(&svc).await.is_some(),
        "pressure dream ran after the busy dream"
    );
    handle.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn red_first_l1_write_triggers_a_pressure_dream() {
    let dir = TempDir::new().unwrap();
    let svc = open_at(dir.path());
    let handle = svc.start_transactional_dream_scheduler(Duration::from_secs(3_600));
    svc.write_file(EditRequest {
        path: "USER.md".to_owned(),
        content: pressured_user_md(),
        base_revision: None,
        require_base_if_exists: false,
        allow_shrink: false,
        actor: "test".to_owned(),
        source: None,
    })
    .await
    .unwrap();
    assert!(
        wait_for_stamp(&svc).await.is_some(),
        "L1 write admitted a pressure dream"
    );
    // The stamp is written at admission, before the dream works, so wait for its write.
    let mut dups = usize::MAX;
    for _ in 0..100 {
        let user = svc
            .read_file("USER.md".into(), false)
            .await
            .unwrap()
            .content;
        dups = dup_count(&user);
        if dups == 1 {
            break;
        }
        // discipline-allow: test-fixed-sleep bounded 10 s poll for the dream's write, no child process
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(dups, 1, "the pressure dream merged the duplicates");
    handle.shutdown();
}

#[test]
fn red_first_settlement_during_a_pressure_stamp_keeps_both() {
    let dir = TempDir::new().unwrap();
    let store = DreamCursorStore::new(dir.path().to_path_buf());
    store.save(&DreamCursor::default()).unwrap();
    let threads: Vec<_> = (0..8)
        .map(|i| {
            let store = store.clone();
            std::thread::spawn(move || {
                if i == 0 {
                    store
                        .update(|c| {
                            c.last_pressure_dream_at = Some(format_rfc3339(t0()));
                        })
                        .unwrap();
                } else {
                    store.record_completed_session().unwrap();
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    let c = store.load().unwrap();
    assert_eq!(c.completed_sessions_since_dream, 7);
    assert_eq!(c.last_pressure_dream_at, Some(format_rfc3339(t0())));
}

#[test]
fn red_first_session_counted_during_a_stalled_run_survives_commit() {
    let dir = TempDir::new().unwrap();
    let store = DreamCursorStore::new(dir.path().to_path_buf());
    store
        .save(&DreamCursor {
            completed_sessions_since_dream: 2,
            backlog_remaining: true,
            ..DreamCursor::default()
        })
        .unwrap();
    // A dream loads the cursor, then a session settles while it runs.
    let mut run_cursor = store.load().unwrap();
    store.record_completed_session().unwrap();
    // The run stalls (no progress, backlog left): it keeps its own count (2) and must also keep the
    // session settled in flight.
    run_cursor.record_run_progress(Utc::now(), 0, true, false, None, None);
    commit_cursor_snapshot(&store, &run_cursor, 2).unwrap();
    assert_eq!(store.load().unwrap().completed_sessions_since_dream, 3);
}
