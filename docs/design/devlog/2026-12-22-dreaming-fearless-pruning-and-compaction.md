# Dreaming Fearless Pruning & Compaction ("Aside 이상급") — Design & Devlog

- **Date:** 2026-12-22
- **Branch:** `feat/dreaming-fearless-pruning-and-compaction`
- **Base SHA:** `5c96095c4fe` (`origin/goat2`)
- **Work Class:** C3 (Shared memory dreaming safety gates, archival storage, agentic patch tools, prompts & telemetry)
- **Status:** Phase B (Implementing after 2-round Phase A Terra audit; all R1 & R2 P1 blockers incorporated)

---

## 1. Problem Diagnosis (Observed Live Symptoms vs Aside Ground Truth)

### Live GOAT 2 Bloat Symptoms (Read-Only Inspection of Local Store)
- Live Dreaming run (`dream-3d9d0c408527`): `+16 facts added, 0 moved to History, 0 removed · 2 files`.
- `MEMORY.md` stuck at **7,928 bytes** vs its **2,500-char** prompt slot budget (over 3× budget because non-`dream:l1` bullets cannot be pruned or demoted).
- Project page family `projects/38ad751d-...` sprawled to **58 files (`part-2.md`..`part-58.md`)**, with Dreaming only appending to the tail part and never defragmenting or retiring redundant parts.
- Five stacked append-only handcuffs caused this:
  1. **`claim_gate.rs`**: Blocked >50% shrink (`ShrinkGate`), blocked ANY non-lossless `## Current` deletion (`SilentCurrentDrop`), blocked ANY non-bullet/prose deletion (`TopicContentDeleted`), blocked ANY non-`dream:l1` L1 deletion (`L1ContentDeleted`), and blocked ANY `## History` trimming (`HistoryLineDeleted`).
  2. **`anti_wipeout.rs`**: Blocked >65% single-file char drops (`>= 256` chars), >=60% L2 bullet drops, >=50% L1 bullet drops, >40% batch char drops, >=50% batch bullet drops, ANY `## History` drop (`HistoryTruncation`), and emptying a redundant `part-<n>.md` page (`EmptyOrHeadingOnlyReplacement`).
  3. **Commit & Approval Shrink Refusals + Hardcoded `0 removed`**:
     - `transaction/agentic.rs` hardcoded `allow_shrink: false` on every agentic `CandidateFilePlan`.
     - `recovery.rs` (`approve_pending_l1_inner`) refused L1 shrink unless `archived_demoted_keys` or `cleanup_migration` was set.
     - `agentic_telemetry.rs` hardcoded `", 0 removed"` in `format_dream_history_summary` and `count_agentic_fact_deltas` returned only `(added, moved)`; `transaction/gate.rs` and `transaction/commit.rs` hardcoded `facts_removed: 0`.
  4. **Append-Only Prompts & Missing Delete Patch Op**:
     - `memory_edit` had no `remove_lines` patch field.
     - `agentic_telemetry.rs` and `agentic_mcp.rs` prompts explicitly warned the model to avoid `SilentCurrentDrop` and "preserve prior facts and `## History`" instead of pruning & compressing.
  5. **Missing `.archive/` History Offload & Part-Family Compaction Sweep**:
     - Aside (`TAXONOMY.md`) keeps only the newest **10** `## History` entries per active page and automatically moves older entries to device-local `.archive/<path>` (unsynced, not recalled, auditable). GOAT 2 had no `.archive/` offload and no compaction/part-retirement sweep.
  6. **Bonus Bug Found**: `bullets.rs::is_bullet_pinned` did not recognize `<!-- dream:pin -->` (even though `trust_gate.rs` and `claim_gate.rs` referenced it).

### Comparative Matrix: GOAT 2 Before → Aside → GOAT 2 After ("Aside 이상급")

| Dimension | GOAT 2 (Before) | Aside (Ground Truth) | GOAT 2 (After — "Aside 이상급") |
|---|---|---|---|
| **Delete completed one-off / stale / duplicate bullets** | Blocked (`SilentCurrentDrop`, `TopicContentDeleted`, `L1ContentDeleted`) | Allowed directly | **Allowed directly** (`remove_lines`, `edits`, or full `content` rewrite); `factsRemoved` accurately tracked |
| **Heavy lossy/semantic compression (e.g. 16 KB → 2–3 KB)** | Blocked (`ShrinkGate` >50%, `AntiWipeout` >65%) | Allowed directly | **Allowed cleanly** (up to 95% catastrophic-only floor + `allow_shrink: true` on Dreaming commits) |
| **L1 (`MEMORY.md` / `USER.md`) curation & diet** | Only `owned_by_dream` lines demotable; non-dream lines locked | Small edits, merge duplicates, drop/demote non-pinned | **Active curation on all non-pinned lines** (preserves `<!-- dream:pin -->` + optional L1 approval UI + `allow_shrink: true` on approve) |
| **`## History` cap & archival** | Unbounded on single/agentic pages; `HistoryLineDeleted` blocks trimming | Newest **10** entries on page; older offloaded to `.archive/<path>` (device-local) | **Newest 10 on active page**; older AND agent-trimmed non-tombstoned `## History` entries automatically offloaded losslessly to `.archive/<path>` (+ `forget` scrubs `.archive/`) |
| **Part-family defragmentation (`part-2..N`)** | Append-only tail creation (`part-55+`) | Manual split via `Continued in:` | **Active Compaction Radar + automatic defragmentation & revertible retirement of emptied redundant `part-<n>.md` pages** |
| **Safety net / Reversibility** | Pinned `.history/` pre-image (1-click revert) + TrustGate + Secrets + Tombstones | Git commit history | **All rock-solid invariants KEPT**: pinned `.history/` pre-image (1-click revert), secrets/PII refusal, forget tombstones (+ `.archive/` scrub), `MemoryTrustGate`, `<!-- dream:pin -->` preservation, catastrophic empty-shell wipeout guard on active main/L1 pages |

---

## 2. Four-Layer Vertical Wiring Table

| Layer | Files / Modules | Concrete Changes |
|---|---|---|
| **1. Core Logic (`goat2-memory`)** | `crates/goat2-memory/src/paths.rs`, `crates/goat2-memory/src/archive.rs` *(new)*, `crates/goat2-memory/src/lib.rs`, `crates/goat2-memory/src/forget/purge.rs` | Add `ARCHIVE_DIR = ".archive"` and `MEMORY_ACTIVE_HISTORY_MAX_ENTRIES = 10`; implement symlink-safe atomic `split_history_for_archival`, `extract_removed_history_entries`, `append_entries_to_archive` (deduped, secret-screened), and wire `scrub_archive_for_tombstone` into permanent `forget` purge. Keep `MEMORY_SHRINK_GATE_*` constants unchanged for raw external `EditRequest` callers. |
| **2. Dreaming Safety & Compaction Engine (`goat2-host-memory`)** | `bullets.rs`, `claim_gate.rs`, `anti_wipeout.rs`, `l1_plan.rs`, `maintenance.rs`, `recovery.rs`, `compaction_sweep.rs` *(new)*, `transaction/agentic.rs`, `transaction/gate.rs`, `transaction/commit.rs`, `transaction.rs`, `dream.rs` | (a) Fix `is_bullet_pinned` to honor `<!-- dream:pin -->`. (b) Relax `claim_gate.rs` to enforce secrets/PII, L1 char caps, and pinned-bullet survival (`PinnedContentDeleted`) while permitting direct deletion & heavy compression of non-pinned lines. (c) Loosen `AntiWipeoutConfig` to catastrophic-only floor (95% drop / empty-shell blanking on active main & L1 pages; allow retiring emptied `part-<n>.md`; remove `HistoryTruncation`). (d) Allow L1 demotion of non-pinned bullets when over budget (`l1_plan.rs`, `maintenance.rs`) and set `allow_shrink: true` on Dreaming & L1-approval commits (`agentic.rs`, `recovery.rs`, `commit.rs`). (e) Auto-archive overflow/removed `## History` entries to `.archive/<path>` before live write in `commit.rs` and periodic `compaction_sweep.rs`. (f) Add `compaction_sweep.rs` for Compaction Radar (`CompactionTargets`), automatic >10 `## History` archival, part-family defragmentation, and revertible retirement of emptied redundant `part-<n>.md` pages (updating parent `Continued in:` links). |
| **3. Agentic MCP & Prompts (`goat2-host-memory`)** | `agentic_patch.rs`, `agentic.rs`, `agentic_mcp.rs`, `agentic_mcp_tools.rs` *(new, keeps `agentic_mcp.rs` < 1000L)*, `agentic_telemetry.rs` | (a) Add `remove_lines: Vec<String>` to `MemoryPatchRequest` with strict pin refusal and clean removal of attached non-pinned `<!-- fact:/mem:/dream:l1 -->` metadata comments. (b) Update `memory_edit` schema & descriptions; rewrite global & project-scope system/turn prompts to prioritize fearless pruning, compression, selective `## History`, L1 diet, and part-family defragmentation using `<compaction_targets>`. (c) Compute accurate `facts_removed` in `count_agentic_fact_deltas`, thread `facts_removed` through `CandidateFilePlan` → `DreamRunFileChange` → `MemoryHistoryRunFileDiff`, and render `{total_removed} removed` in `format_dream_history_summary`. |
| **4. Defaults, Tests & Dogfood Proof** | `crates/goat2-host-memory/src/memory/dream/fearless_pruning_tests.rs` *(new)*, `safety_layers_tests.rs`, `tests.rs`, `crates/goat2-memory/src/archive.rs` unit tests | Red → Green regression tests covering: (1) 16 KB → ~3 KB (80%+ shrink) topic compression; (2) direct pruning of non-pinned L1 (`MEMORY.md` 7.9 KB → <= 2,500 chars) & L2 while enforcing `<!-- dream:pin -->`, secrets, tombstones, and catastrophic blanking; (3) `## History` cap at 10 + lossless `.archive/<path>` archival + `forget` scrub; (4) part-family compaction sweep + emptied `part-<n>.md` retirement + parent `Continued in:` cleanup; (5) accurate `factsRemoved > 0` in `DreamRunFileChange` & run summary string. Keep `crates/goat2-host/src/` and `crates/goat2-host-core/src/` net `+0L` and every modified Rust file `< 1,000` lines. |

---

## 3. Safety Invariant Matrix (What Remains Strictly Enforced)

1. **Secrets & PII Refusal**: `scan_for_secrets_and_pii` runs in `DreamMemorySandbox`, `claim_gate.rs`, `MemoryStore`, and `archive.rs`. Never stores or archives secrets.
2. **Forget Tombstone Anti-Resurrection**: `forgotten.jsonl` checked on every write and agentic edit; permanent `forget` additionally scrubs `.archive/`.
3. **Layer 3 `MemoryTrustGate`**: Count-based provenance forgery, pin escalation (`dream:pin`, `pinned`, `core:true`), prompt injection, invisible Unicode, and unverified L1 promotion remain 100% enforced.
4. **Explicit Pin Preservation**: `<!-- dream:pin -->`, `<!-- mem:... pinned -->`, `[pinned]`, `[core]`, `pinned:`, `core preference`, `core:true`, `provenance:core` cannot be deleted or unpinned by Dreaming (in L1 or L2) unless tombstoned.
5. **Catastrophic Wipeout Guard**: Active main pages and L1 files (`USER.md`, `MEMORY.md`) cannot be blanked to empty / heading-only shells (`EmptyOrHeadingOnlyReplacement`), and catastrophic >=95% unaccounted annihilation of large files / batches remains blocked.
6. **1-Click Revert Safety Net**: Every Dreaming write and every retired `part-<n>.md` removal pins its pre-image in `.history/<pageId>.jsonl` for lossless 1-click revert.
7. **Scope & Symlink Isolation**: Project sessions remain strictly fenced to `projects/<key>.md` and `projects/<key>/part-<n>.md`; `.archive/` writes use `resolve_no_symlinks` + atomic temp-rename.

---

## 4. Phase A Round 1 Audit Resolution (Addressing All 5 P1 Blockers + Additional Checks)

Phase A Round 1 (`codex / gpt-6.1-terra`, `high`) returned `FAIL` with 5 concrete P1 blockers. Every blocker is resolved in the architecture below before entering Phase B:

### P1 #1 — Unified Durable Transaction for Archive, Live Writes, Mixed Runs & Recovery
- **Single serialization choke point (`apply_family_writes` under `self.store` mutex):**
  - Extend `FamilyWrite` (in `crates/goat2-host-memory/src/memory/service.rs`) and `StagedFileEntry` (in `.dream/<runId>/manifest.json`) with:
    - `archive_entries: Vec<Vec<String>>` (`#[serde(default)]` for backwards-compatible manifests),
    - `retire: bool` (`#[serde(default)]`, strictly gated to `FamilyMember::Part(_)` pages).
  - Stage 2/3 computes the final capped active content (`<= 10` non-pinned `## History` entries) and its exact `archive_entries` (both overflow entries beyond newest 10 and any non-tombstoned `## History` entries trimmed by the agent) BEFORE staging so `new_sha256` matches byte-for-byte on disk.
  - Inside `apply_family_writes` (used by normal `write_family_v2`, `write_mixed_dream`, `approve_pending_l1_inner`, `recovery.rs` roll-forward, and `compaction_sweep`):
    1. Verify every member's current SHA-256 upfront (rejecting stale bases before any `.archive/` or live write runs).
    2. For each member in dependency order (receiving files first, retiring parts last), re-verify all previously settled members' SHA-256 on disk.
    3. If `!w.archive_entries.is_empty()`, call `MemoryStore::archive_history_entries(&path, &w.archive_entries)` **under the `self.store` lock**: it re-reads live `forgotten.jsonl` tombstones, drops any tombstoned or secret-bearing entries (fail-closed), and idempotently appends the remaining entries (deduplicated by exact normalized entry key) to `.archive/<path>` via symlink-safe atomic temp-rename BEFORE mutating/retiring the live page.
    4. Execute `write_file_v2` (or `retire_file_for_dream` when `w.retire == true`).
  - Recovery (`recovery.rs`) replays `StagedFileEntry.archive_entries` and `StagedFileEntry.retire` through the exact same `write_family_v2` -> `apply_family_writes` path. Crash before `mark_committing()` leaves zero `.archive/` writes; crash after archive append and before live write replays archive idempotently (0 duplicates) and finishes live write; crash after live write sees `current_sha == new_sha256` (`AlreadyWritten`).

### P1 #2 — Serialized Forget / Remote Tombstone Scrubbing on `.archive/`
- Because `MemoryStore::archive_history_entries` runs under `self.store` mutex and re-reads live `forgotten.jsonl` tombstones immediately before writing, no concurrent `forget` or remote tombstone op can race with an archive append.
- `crates/goat2-memory/src/forget/purge.rs` (`purge_files_and_history_with_bot_scope`, which is called by local `MemoryStore::forget`, remote incremental `MemoryStore::apply_remote_ops` on `MemoryOpKind::Forget`, AND full snapshot `MemoryStore::apply_snapshot_chunk`) invokes `crate::archive::scrub_archive_for_tombstone(root, tombstone, thread_scope, bot_scope)` under `self.store` mutex:
  - Maps `.archive/<rel_path>` back to its original logical `<rel_path>`.
  - Enforces exact `ThreadPurgeScope` (`None` skips `.archive/threads/*`, `OnlyThread(tid)` restricts to `.archive/threads/<tid>.md`) and `BotPurgeScope` (`None` skips `.archive/bots/*`, `OnlyBot(bid)` restricts to `.archive/bots/<bid>/*`).
  - Handles both whole-path tombstones (removes `.archive/<rel_path>`) and selector/sentence tombstones (scrubs matching entries; deletes empty archive files).

### P1 #3 — Explicit Revertible Part Retirement in Manifest, Family Commit, History Run & Recovery
- `retire: true` on `FamilyWrite` / `StagedFileEntry` is validated fail-closed: only valid `FamilyMember::Part(_)` paths (`<dir>/<stem>/part-<n>.md`, `n >= 2`) are accepted; any other path fails with `MemoryError::InvalidRequest`.
- In family write ordering: receiving files (main page + earlier surviving parts + updated `Continued in:` links) get lower `family_order` and commit FIRST; retiring parts get higher `family_order` and execute ONLY after `apply_family_writes` re-verifies every settled receiver's `new_sha256` on disk!
- `MemoryStore::retire_file_for_dream(&mut self, path, actor)`:
  - Pins pre-image in `.history/<pageId>.jsonl`,
  - Atomically removes file from disk, removes from FTS5 & vector index, emits Pen 2 `Delete` sync op (for synced kinds),
  - Returns `(page_id, before_revision)` without writing a separate standalone run, so `dreams.rs` includes the retired part (`before_revision: Some(prev_rev), after_revision: None`, `facts_removed`, `unified_diff`) inside the SINGLE revertible `MemoryHistoryRun` (`kind: Dreaming`, `revertible: true`)!
- `MemoryStore::revert_run` (`store_history.rs:470-625`) already supports restoring files with `before_revision: Some(rev), after_revision: None` alongside reverting the modified receiving main page in one atomic revert!
- For retired files, `new_sha256 == sha256_hex(b"")` (matching `current_sha` of a non-existent file), so crash recovery after deletion sees `AlreadyWritten` and completes cleanly, while crash before deletion rolls forward the retirement after confirming receivers are settled.

### P1 #4 — Honest `.history/` Retention Bound & `.archive/` Per-File Cap
- **Honest Retention Contract (no false "indefinite" claim):** `enforce_global_history_cap` (`crates/goat2-memory/src/history/cap.rs`) enforces a `16 MiB` global `.history/` cap (evicting unpinned records first, then oldest `runs.jsonl` entries, then oldest pinned records as last resort). Therefore, 1-click revert of Dreaming edits and retired part pages is guaranteed **within the 16 MiB `.history/` retention budget**, not indefinitely.
- **`.archive/` Bound & Isolation:** `.archive/` is dot-prefixed (excluded from `list_files`, FTS/vector search, `total_memory_files_bytes`, Pen 2 sync, and watcher self-echo) and enforces a per-file cap (`ARCHIVE_FILE_MAX_BYTES = 512 KiB`, dropping oldest archived entries first when exceeded) so device-local archives stay bounded too.

### P1 #5 — Atomic Pin Preservation Contract Across Every Mutation & Recovery Path
- Fix `bullets.rs::is_bullet_pinned` so `<!-- dream:pin -->` (both in comment and inline) is recognized alongside `pinned`, `core:true`, `provenance:core`, `[pinned]`, `[core]`, `pinned:`, `core preference`.
- Add one canonical `validate_pinned_items_preserved(path, base_content, new_content, tombstones, cross_file_preserved_pins)` in `claim_gate.rs` that extracts every pinned unit atomically:
  - Pinned bullets with attached or immediately preceding comment (`<!-- dream:pin -->`, `<!-- mem:... pinned -->`, etc.),
  - Multi-line pinned bullets (all continuation lines),
  - Non-bullet pinned lines (prose/headings/numbered items carrying inline pin markers or preceded by `<!-- dream:pin -->`),
  - Pinned lines inside `## History` (which are also NEVER rotated into `.archive/` by `split_history_for_archival`!).
  - Enforces multiset/count-preserving survival (including duplicate pinned items!) with pin marker intact unless matched by a forget tombstone or proven preserved WITH pin marker in `cross_file_preserved_pins`.
- Enforced uniformly in: `DreamMemorySandbox` (`propose_edit` + `propose_patch`/`remove_lines`), `validate_claim_level_diff_gate_with_cleanup`, `approve_pending_l1_inner`, `recover_incomplete_dreams_inner` (**including** family entries!), and `compaction_sweep.rs`.

### Additional Phase A Checks Addressed
- **`PageFamily::split` (`history.md`) vs `.archive/<path>` boundary:** If a family already has a synced `<stem>/history.md` (Tier 0 family mode), `PageFamily::split` keeps managing it (`family_tests.rs` intact) and `compaction_sweep` does not double-archive its history. For all single pages, L1 files, agentic edits, and families without `history.md`, `.archive/<path>` is the single archival store for non-pinned `## History` entries beyond the newest 10.
- **L1 Approval On/Off Parity:** Both `require_l1_approval = true` (staged + `approve_pending_l1_inner`) and `require_l1_approval = false` run identical `MemoryTrustGate`, `validate_claim_level_diff_gate` (secrets + L1 char cap + atomic pin preservation), `AntiWipeoutGuard`, `archive_entries` under store lock, `allow_shrink: true`, and stale-SHA rejection.
- **`remove_lines` precision & `factsRemoved` accuracy:** `remove_lines` requires an exact unique match outside `## History`, rejects ambiguous/duplicate matches, refuses pinned lines, and removes attached multi-line continuations + immediately preceding non-pinned metadata comments (`<!-- fact:/mem:/dream:l1 -->`). `facts_removed` counts active removed bullets minus `facts_moved_to_history` (never double-counting moves as removals).
- **File-line ratchets:** Extract `DreamSandboxMcpServer` tool definitions/dispatch into `agentic_mcp_tools.rs` so `agentic_mcp.rs` stays well under 1,000 lines; keep all new and modified production Rust files `< 1,000` lines and `crates/goat2-host{,-core}/src/` net `+0L`.

### Phase A Round 2 P1 Resolutions (Incorporated into Phase B)
1. **Whole-group recovery validation (`recovery.rs`)**: Validate all members of a dependency group (staged files, hashes, `MemoryTrustGate`, `AntiWipeoutGuard`, `validate_pinned_items_preserved`, `retire` part-only check) BEFORE applying any write in the group; skip the entire group on any invalid/missing staged file and retain the manifest on transient I/O errors.
2. **Crash-durable revertible run publication (`recovery.rs` + `service/dreams.rs`)**: Include retired part diffs (`before_revision: Some(rev), after_revision: None`) in the single revertible `Dreaming` `MemoryHistoryRun`, and have `recovery.rs` idempotently publish a `Dreaming` `MemoryHistoryRun` for rolled-forward writes/retirements if `manifest.run_id` is absent from `.history/runs.jsonl`.
3. **Lossless `.archive/` offload (`archive.rs`)**: Never silently drop newly-archived entries; enforce a fail-closed per-file ceiling (`ARCHIVE_FILE_MAX_BYTES = 2 MiB`) that refuses/defers the live write with `MemoryError::FileTooLarge` instead of losing history.
4. **Commit-time pin proof under store lock (`apply_family_writes`)**: Pin preservation is strictly per-file by default; when a `retire: true` part transfers pinned items to a receiver in the same family group, `apply_family_writes` verifies under `self.store` mutex that every earlier settled receiver still matches its `new_sha256` on disk before retiring the part.

### C-Gate Round 1 P1 Resolutions (2026-12-22)
1. **Pending L1 approval preserves History overflow until approval (`transaction/agentic.rs`, `recovery.rs`):** When `edit.is_l1 && require_l1_approval`, `AgenticBatch::accept` defers `prepare_history_archival` and stores the uncapped proposal in `PendingL1Approval.proposed_content`. `approve_pending_l1_inner` then computes the newest-10 cap + `archive_entries` once against the original proposal and writes both atomically under the store lock.
2. **Crash-durable revertible run publication + `AlreadyWritten` reconstruction + staged compaction sweep (`dream.rs`, `staging_overlay.rs`, `recovery.rs`, `transaction/commit.rs`, `compaction_sweep.rs`, `service/dreams.rs`):**
   - `StagedFileEntry` now persists `before_rel` (staged pre-image snapshot) and `base_revision`.
   - `commit_dream` publishes the revertible `Dreaming` `MemoryHistoryRun` into `.history/runs.jsonl` BEFORE `mark_committed()` / `cleanup_committed()`, retaining the `Committing` manifest on ledger error.
   - `recover_incomplete_dreams_inner` keeps family members contiguous in sort order, reconstructs exact `MemoryHistoryRunFileDiff` entries even for `FamilyWriteOutcome::AlreadyWritten` writes and retirements, and sets `transient_io_failure = true` (retaining the manifest for retry) if `append_history_run` fails.
   - `run_compaction_and_archive_sweep` now stages all history-archival writes and part-retirement families via `DiskStagingSession` (`dream-sweep-*`), commits through `write_family_v2`, and publishes its own crash-durable revertible `Dreaming` run before manifest cleanup.
3. **Agentic part retirement bound to receiving page family (`transaction/agentic.rs`, `transaction/gate.rs`, `recovery.rs`):** Every staged edit in a family with a retiring part is tagged with `family: Some(page_family_root)` and ordered receivers-first (`family_order: 1`), retirements-last (`family_order: 100`). Any receiver failure or concurrent-edit conflict drops the entire family in `gate_dream`, `commit_dream`, `apply_family_writes`, and `recover_incomplete_dreams_inner`.
4. **Synced with `origin/goat2` (`ff804e60e6c` / PR #7009):** Merged `origin/goat2` into the feature branch so `crates/goat2-host-service/src/service/systemd/manager.rs` carries zero diff against `origin/goat2`.

### C-Gate Round 2 P1 Resolutions (2026-12-22)
1. **Synced with latest `origin/goat2`:** Merged latest `origin/goat2` into the feature branch so `git diff origin/goat2...HEAD` (and `origin/goat2..HEAD`) contains strictly the dreaming/memory changes.
2. **No partial run publication during transient recovery I/O errors (`recovery.rs`):** `recover_incomplete_dreams_inner` now publishes the `Dreaming` `MemoryHistoryRun` ONLY when `!transient_io_failure && !recovered_diffs.is_empty()`, retaining the manifest until every remaining entry resolves so a subsequent retry publishes the full run cleanly without being blocked by an earlier partial run record.
3. **Permanent `forget` scrubs `.dream/` staging pre-images, proposals, manifests & pending L1 approvals + commit-time tombstone re-check (`archive.rs`, `forget/purge.rs`, `service.rs`):** `purge_files_and_history_with_bot_scope` now invokes `scrub_dream_staging_for_tombstone` under the `self.store` mutex (covering local `forget`, remote incremental `MemoryOpKind::Forget`, and remote snapshot `forget`), removing matching `files/*-base-*.md`, `files/*.md`, manifest entries (and any retiring parts whose receiver was scrubbed), and matching `pending_l1_approval.json` items. `apply_family_writes` also fail-closed re-checks live `forgotten.jsonl` tombstones under `self.store` mutex before writing.
4. **Cross-session family binding (`transaction/agentic.rs`, `transaction.rs`):** Added `AgenticBatch::bind_retiring_families()` called across all accepted sessions in the batch so receiving edits and retiring parts produced in separate sessions still bind into one atomic family group.

### C-Gate Round 3 P1 Resolutions (2026-12-22)
1. **Store-lock serialization of staging materialization & pending L1 publication (`store_ops.rs`, `staging_overlay.rs`, `transaction/commit.rs`, `compaction_sweep.rs`):** Both `DiskStagingSession::materialize_to_disk` and `write_pending_l1_approvals` now execute inside `service.run_under_store_lock(...)` (holding the exact same `self.store` mutex as `forget`) and filter plans / pending approvals against fresh live `forgotten.jsonl` tombstones immediately before writing any staged bytes.
2. **Fail-closed staging scrub + orphan sweep (`crates/goat2-memory/src/archive.rs`):** `scrub_dream_staging_for_tombstone` propagates read, parse, and file/dir deletion errors fail-closed (never ignoring remove errors or corrupt manifests) and sweeps unreferenced orphan files under `<run_dir>/files/`.
3. **No partial run publication or manifest deletion on unresolved recovery groups (`recovery.rs`):** `recover_incomplete_dreams_inner` tracks `unresolved_groups` alongside `transient_io_failure` (propagating non-`NotFound` staged/before read errors as transient), retaining the manifest and deferring run publication whenever any group fails validation or hits transient I/O.

---

## 5. Verification (Phase C)

- `cargo fmt --check`
- `CARGO_BUILD_JOBS=6 cargo clippy -p goat2-memory -p goat2-host-memory --all-targets -- -D warnings`
- `TMPDIR=/tmp CARGO_BUILD_JOBS=6 RUST_TEST_THREADS=4 cargo test -p goat2-memory`
- `TMPDIR=/tmp CARGO_BUILD_JOBS=6 RUST_TEST_THREADS=4 cargo test -p goat2-host-memory`
- `node scripts/check-discipline.ts origin/goat2 HEAD`
- `pnpm check:ratchets`
- Independent C-Gate diff review with `codex / gpt-6.1-terra` (`reasoningEffort: high`) via `continueFrom`.
- `NOT RUN:` Full workspace `cargo test --workspace` outside `goat2-memory` / `goat2-host-memory`, live LLM E2E against a live provider, and GitHub Actions CI (until branch push & PR creation).
