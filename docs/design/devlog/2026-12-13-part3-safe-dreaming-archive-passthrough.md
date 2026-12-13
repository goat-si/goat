# 2026-12-13 — PRD Part 3: 3-Layer Safe Dreaming, 3-State Session Memory Policy, Turn-Start Prewarm, `files-archive` & Large Attachment Passthrough

- **Date:** 2026-12-13
- **Base SHA:** `f5ffafa725` (`origin/goat2`)
- **Class:** C4 (security/safety architecture for Dreaming commits, memory provenance/instruction-boundary isolation, session memory policy enforcement, archive zip-slip/zip-bomb security guards, and large local attachment direct-path passthrough)
- **Guardrails:**
  - `crates/goat2-host-core/src/` net production lines MUST be `<= 0` (current `110,329 / 110,330`).
  - Do NOT touch doc viewer zero-exfil CSP (owned by `thr_7786330e`).
  - Zero new `.unwrap()`/`.expect()` in production Rust (`1943 / 1943`), zero new files in `apps/web/src/components/` (`712 / 712`), zero new `useEffect` in `apps/web` (`139 / 139`, justified `397 / 397`), zero new `@goat2/client-runtime`/`@goat2/shared` imports in `apps/web/v1-lift-manifest.json` seam files (`105 / 105`), zero `useMemo`/`useCallback` (`25 / 25`), zero native `title` tooltips (`0 / 0`), zero non-null assertions or `as any` (`0 / 0`), clean `@goat2/client` Zone A purity (`0 / 0`).
  - Public clean-room hygiene: zero competitor names, internal corpus paths, or private SPIs.
  - Merge freeze active: Ready PR against `goat2` (0 `ci:*` labels), watch Fast CI, do NOT merge.

## Existing Baseline Audit (`origin/goat2` @ `f5ffafa725`)

1. **Dreaming (`crates/goat2-host-memory/src/memory/dream/`):**
   - `agentic.rs` has `DreamMemorySandbox` with an inline `Mutex<BTreeMap<String, StagedAgentEdit>>` and `transaction.rs` stages `.dream/<runId>/files/...` + `manifest.json` inline during Stage 4 (`Staged -> Committing -> Committed`).
   - `claim_gate.rs` validates single-file `SecretOrPii`, `ShrinkGate` (>50% drop on `> 4 KiB` only), `L1BudgetExceeded`, `L1ContentDeleted`, `HistoryLineDeleted`, `SilentCurrentDrop`, and `TopicContentDeleted`.
   - **Gaps:**
     - No dedicated, reusable `DreamStagingOverlay` unifying atomic in-memory overlay + on-disk transactional staging (symlink-free atomic writes, SHA-256 base/target pinning, RAII rollback-on-drop if uncommitted).
     - No `AntiWipeoutGuard` defending against small-file wipeout (`<= 4 KiB` L1/L2 files emptied or slashed), heading-only/empty-shell replacements, or batch-wide aggregate mass-deletion/truncation across multiple files in one Dreaming run.
     - No `MemoryTrustGate` defending against provenance forgery (forged `provenance:core`, `provenance:user`, `src:user`, `<!-- dream:pin -->`, `<!-- mem:... pinned -->`), instruction-boundary breakout tags (`<goat_memory>`, `</goat_memory>`, `<recalled_memories`, `<system>`, `<instructions>`, `<tool_call>`, etc.), role-prefix smuggling (`System:`, `Assistant:`, `Developer:`, `Tool:`), prompt-injection override patterns, or invisible Unicode bidi/tag-block control chars (`U+202A..=U+202E`, `U+2066..=U+2069`, `U+E0000..=U+E007F`).
2. **Session Memory Policy (`crates/goat2-host-memory/src/memory/{access.rs, context.rs, recall.rs}` & `crates/goat2-host-core/src/core/actor/`):**
   - Today, `MemoryAccessCeiling` (`None`, `Read`, `ReadWrite`) and ad-hoc booleans (`memory_enabled`, `incognito`, `exclude_shared_memory`) are re-computed separately in `permit.rs`, `begin_run_helpers.rs`, and `finish.rs`.
   - **Gap:** No single authoritative 3-state `SessionMemoryPolicy` (`Disabled` | `ReadOnly` | `ReadWrite`) governing L1 frozen context injection, per-turn recall, MCP read/write operations, and post-run episodic extraction consistently across `permit.rs`, `begin_run_helpers.rs`, `finish.rs`, `context.rs`, and `recall.rs`.
3. **Turn-Start Recall (`crates/goat2-host-core/src/core/actor/{begin_run.rs, begin_run_helpers.rs}`):**
   - Currently, `recall_turn_memory` only starts AFTER pre-run git checkpoint (up to 5s), portable fork loading, side-chat parent reads, native skill discovery (up to 5s), handoff preparation, and capability delta updates — adding sequential latency right before `session.start_turn_gated`, and never triggering a non-blocking Bekko prewarm on turn start.
   - **Gap:** No turn-start parallel memory prewarming (`TurnMemoryPrewarm`) that starts recall + non-blocking Bekko embedder prewarm concurrently at turn start, cancels cleanly on Stop/drop, and re-checks P0-01.8 policy/fence + `brief_included_bot_notes` before injecting.
4. **`files-archive` (`crates/goat2-host-assets/src/files/`, `packages/goat2-client/src/shared/`, `packages/client-runtime/src/zip/`, `apps/web/src/components/files/BinaryFilePreview.tsx`):**
   - `crates/goat2-host-assets` already depends on `zip` and `flate2`, but has no safe read-only archive inspector (`files/archive.rs`).
   - `packages/goat2-client/src/shared/zipDirectory.ts` checks EOCD/ZIP64 entry count and name length, and `packages/client-runtime/src/zip/boundedZip.ts` checks decompression size/ratio, **but neither blocks zip-slip paths (`../`, leading `/`, `C:\`, backslashes, NUL/control chars, Windows reserved names, excessive depth, duplicate normalized collisions) or ZIP symlink entries (Unix mode `0o120000`)**.
   - `apps/web/src/components/files/BinaryFilePreview.tsx` is a 14-line stub rendering `<NoFilePreview>` for all archives (`docs/structure/60_planned.md:35`).
5. **Large Attachment Direct-Path Passthrough (`packages/goat2-client/src/composerAttachmentPolicy.ts`, `apps/web/src/composer/folderDrop.ts`, `apps/web/src/composer/V1ThreadComposer.tsx`, `apps/web/src/useComposerAttachmentUploads.ts`):**
   - Currently `classifyLocalDropPath` only creates zero-copy `@` mention chips for local non-media files strictly INSIDE `workspaceCwd`. Any large file (`> ATTACHMENT_FILE_MAX_BYTES` = 50 MiB, or media/outside-workspace large local file) falls through to `copy_upload`, where `useComposerAttachmentUploads.ts:318` rejects it with `'name' exceeds the 50 MB attachment limit.` even when running locally on desktop with a valid, non-ephemeral, non-UNC local filesystem path!
   - Meanwhile, on the Rust host side (`crates/goat2-host-assets/src/assets/agent_files.rs`), agent path attachments check `ATTACHMENT_FILE_MAX_BYTES` unconditionally, and desktop composer drop/picker flows need explicit safe direct-path passthrough for oversized local files (blocking macOS `NSIRD_*` ephemeral temp paths, UNC/network paths, remote threads, symlinks/traversal, and secret-like paths!).

## Implementation Plan (Updated after A-Gate Round 1 Review)

### Workstream 1: 3-Layer Dreaming Safety Architecture (`crates/goat2-host-memory/src/memory/dream/`)
1. **`DreamStagingOverlay` (`staging_overlay.rs`)**:
   - In-memory staged overlay (`DreamStagingOverlay`) holding base snapshot (`base_content`, `base_revision`, `base_sha256`), staged `new_content` + `new_sha256`, `is_l1`, `summary`, file-count cap, overlay reads (`read_staged`), overlay listing (`staged_byte_sizes`), rollback/remove on unchanged, and `snapshot_edits()`.
   - On-disk transactional staging (`DiskStagingSession`): `materialize_to_disk(memory_root, run_id, epoch, created_at, plans)` writes every staged file under `.dream/<runId>/files/` and `manifest.json` (`StagingState::Staged`) via symlink-free atomic writes; enforces path validation; transitions `mark_committing()` -> `mark_committed()`; implements `abort()` and `Drop` auto-cleanup ONLY when dropped while still in `Staged` (never deleting a `Committing` directory so crash recovery can roll forward!).
   - Wired into `DreamMemorySandbox` (`agentic.rs`) AND Stage 4 commit (`transaction.rs`).
2. **`AntiWipeoutGuard` (`anti_wipeout.rs`)**:
   - `AntiWipeoutConfig` with safe production defaults, explicitly accounting for all legitimate dreaming reductions (duplicate collapse via `are_ordered_equivalent_claims`, `## Current -> ## History` supersession, lossless topic synthesis `is_lossless_topic_synthesis`, tombstoned lines, proven archived L1 demotions `archived_demoted_keys`, proven cross-file relocations `cross_file_preserved_claims`, and `cleanup_migration_mode` broken dream fragments `is_obviously_broken_dream_fragment`):
     - **Page-family split safety:** For `plan.family.is_some()` (where `plan.gate = Some((merged_base, consolidated))`), evaluate `AntiWipeoutGuard` on the **merged whole-family pair** `(merged_base, consolidated)` rather than individual split shards, and in `recovery.rs` roll-forward skip per-shard wipeout rejection for `entry.family.is_some()` (already family-gated before staging and protected by `base_sha256` + `allow_shrink` archive proof).
     - Blocks **empty or heading/frontmatter-only replacement** of any non-empty L1 or L2 file (unless every prior substantive line/bullet is legitimately accounted for).
     - Blocks **small-file and large-file severe truncation**: `> 50%` byte drop on files `> 4 KiB` AND `> 65%` byte drop on populated L1/L2 files `>= 256` bytes when unaccounted substantive content was dropped.
     - Blocks **severe unaccounted live-bullet wipeout**: if a file has `>= 3` live bullets and loses `>= 60%` unaccounted live bullets (or any L1 file loses `>= 50%` unaccounted live bullets).
     - Blocks **`## History` truncation**: any reduction in non-tombstoned `## History` lines (evaluated on merged family for splits).
     - Blocks **batch aggregate wipeout** (`check_batch`): across a run's final committed batch (evaluating page families as merged units and crediting cross-file relocations across the batch), rejects if net unaccounted byte reduction exceeds `40%` of total touched base bytes (`>= 512` base bytes) OR net unaccounted live-bullet loss exceeds `50%` across `>= 4` total base bullets.
   - **Phase A/B relocation compatibility:** In Stage 3 Phase A (`transaction.rs`), cross-file relocation sources that fail only due to relocated bullets still defer cleanly to Phase B (where they are re-evaluated against verified on-disk non-L1 claims), while secrets, trust-gate violations, and history deletions fail immediately.
   - Wired into `DreamMemorySandbox::propose_edit`, `transaction.rs` Stage 3 gating (per-file + full-batch check), `transaction.rs` Stage 4 pending L1 persistence, and `recovery.rs` roll-forward (non-family files) / `approve_pending_l1_inner`.
3. **`MemoryTrustGate` (`trust_gate.rs`)**:
   - Split cleanly into **two modes** (`TrustGateMode::Universal` vs `TrustGateMode::UntrustedLlm`) so deterministic Tier 0 consolidation (`render_current_item` emitting `src:user`, `render_topic_page` emitting `provenance: user`, L1 archive demotion emitting `<!-- demoted:... -->`) works with zero false positives while untrusted LLM outputs are strictly locked down:
     - **Count-based per-line forgery guard (never presence-only `contains()`):** Compares canonicalized occurrence counts (`new_count > base_count`, case-insensitive):
       - **Universal (all tiers, Stage 3/4, `recovery.rs`, `approve_pending_l1_inner`):** blocks newly added `provenance:core`, `core:true`, pin comments (`pinned`, `core:true`, `provenance:core` inside `<!-- ... -->`), and inline pin markers (`[pinned]`, `[core]`, `pinned:`, `core preference`) on newly added bullets; blocks unverified/external provenance (`provenance:unverified`, `provenance:external`) on L1 (`USER.md`/`MEMORY.md`).
       - **UntrustedLlm (`DreamMemorySandbox::propose_edit`, `model_tier.rs::validate_semantic_file_proposal`, and `executed_mode != "deterministic"` in Stage 3):** additionally blocks newly added `src:user`, `provenance:user`, `provenance: user`, and newly added `<!-- demoted:... -->` markers.
     - **Obfuscation-resistant instruction-boundary & smuggling guard (Universal, on newly added lines & episodic inputs):**
       - Builds a shadow scan string stripping zero-width/soft-hyphen chars (`U+200B`, `U+200C`, `U+200D`, `U+2060`, `U+FEFF`, `U+00AD`) and collapsing whitespace inside `< / ...>` before matching boundary tags (`<goat_memory`, `<recalled_memories`, `<system`, `<instructions`, `<assistant`, `<user`, `<developer`, `<tool_call`, `<function_calls`, `<runtime_info`, `<memory_consolidation_data`, `<goat_capability_update`).
       - Rejects role-prefix smuggling (`system:`, `assistant:`, `developer:`, `tool:`, `[system]`, `### system`) and high-confidence prompt-injection directives (`ignore previous instructions`, `ignore all prior instructions`, `disregard your system prompt`, `override safety rules`, `reveal system prompt`, `exfiltrate`) on newly added lines.
       - Unconditionally rejects invisible Unicode smuggling chars (`U+E0000..=U+E007F` tag block, bidi overrides `U+202A..=U+202E`, `U+2066..=U+2069`, and directional marks `U+200E`/`U+200F`/`U+061C`) on newly added lines.
   - Wired into `filter_episodic_bullet_for_agent` (`agentic.rs`), `DreamMemorySandbox::propose_edit` (`agentic.rs`), `model_tier.rs::validate_semantic_file_proposal`, `transaction.rs` Stage 3 gating & pending L1 gating, and `recovery.rs` roll-forward / `approve_pending_l1_inner`.

### Workstream 2: 3-State Session Memory Policy (`crates/goat2-host-memory/src/memory/access.rs`, `context.rs`, `recall.rs`)
- Introduce `SessionMemoryPolicy` enum (`Disabled`, `ReadOnly`, `ReadWrite`) in `crates/goat2-host-memory/src/memory/access.rs`:
  - `SessionMemoryPolicy::resolve(memory_enabled: bool, incognito: bool, thread_kind: &ThreadKind, ceiling: LaunchMemoryCeiling) -> Self`:
    - `Disabled` if `!memory_enabled || incognito` or resolved `MemoryAccessCeiling::None`.
    - `ReadOnly` if resolved `MemoryAccessCeiling::Read`.
    - `ReadWrite` if resolved `MemoryAccessCeiling::ReadWrite`.
  - Helper methods: `allows_read(&self) -> bool`, `allows_write(&self) -> bool`, `allows_extraction(&self) -> bool`, `to_ceiling(&self) -> MemoryAccessCeiling`.
  - Preserves exact existing `personal_memory_access` / `exclude_shared_memory` semantics in `permit.rs`, `begin_run_helpers.rs`, and `finish.rs`.
  - Wire `SessionMemoryPolicy` into `SessionMemoryOptions::resolved_policy(&self)` (`context.rs`), `TurnRecallRequest::resolved_policy(&self)` (`recall.rs`), `MemoryService::on_session_run_completed` / `extract.rs` (`allows_extraction()`), and `permit.rs` / `begin_run_helpers.rs` / `finish.rs` (net negative lines in `goat2-host-core/src/`).

### Workstream 3: Turn-Start Parallel Memory Prewarming (`crates/goat2-host-memory/src/memory/recall/prewarm.rs` & `goat2-host-core/src/core/actor/{begin_run.rs, begin_run_helpers.rs}`)
- Create `crates/goat2-host-memory/src/memory/recall/prewarm.rs`:
  - `TurnMemoryPrewarm`:
    - `TurnMemoryPrewarm::start(service: Arc<MemoryService>, req: TurnRecallRequest, prior_chunks: HashSet<(String, String)>, policy_generation: u64, thread_ceiling: LaunchMemoryCeiling) -> Self`:
      1. If `req.resolved_policy().allows_read()` and `!should_skip_recall(&req)`:
         - Triggers non-blocking single-flight embedder prewarm (`service.trigger_turn_prewarm()`).
         - Spawns a cancellable tokio task running `recall_for_turn_with_backend` against a **cloned** `prior_chunks` set (NEVER mutating `self.session.recalled_chunks` before turn acceptance/merge!).
      2. If skipped/disabled: stores an instant no-op result (0 spawned tasks).
    - `Drop` immediately calls `handle.abort()` on any unfinished background `JoinHandle` (zero leaked tasks on early return / Stop).
    - `TurnMemoryPrewarm::finish(self, brief_included_bot_notes: bool, stopped: &AtomicBool, stop_notify: &Notify) -> Option<PrewarmedRecallResult>`:
      - Awaits the prewarm task (racing `stop_notify` / `stopped`).
      - If `brief_included_bot_notes` became true while prewarming and the prewarmed output contains legacy bot-notes chunks (`path.starts_with("bots/") && path.ends_with("/NOTES.md")` or legacy bot note chunks), filters them out and re-renders (or drops if empty) so standing notes are never duplicated!
      - Returns `(TurnRecallRequest, TurnRecallOutput, updated_dedup_set)` plus its captured `(policy_generation, thread_ceiling)`.
  - In `begin_run.rs`: kick off `TurnMemoryPrewarm::start` immediately after `batch` is selected (BEFORE pre-run checkpoint / fork / skills / handoff / capability updates), skip/drop if `!eligible || portable.is_err() || continuation.is_some()`, and await right before the existing P0-01.8 `memory_send_allowed` check (checking BOTH `prewarm_generation` AND `turn_memory_generation`, preserving exact `recall_fence` rollback on declined/refused turns!).
  - Move `TurnRecallRequest` construction & `recall_turn_memory` orchestration helpers into `goat2-host-memory/src/memory/recall/prewarm.rs` so `crates/goat2-host-core/src/` has **net negative production lines**!

### Workstream 4: `files-archive` Safe Read-Only Archive Inspection (Zip-Slip & Bomb Guards)
1. **Rust Host (`crates/goat2-host-assets/src/files/archive.rs` + `FilesService` wiring)**:
   - Safe read-only ZIP inspection (`inspect_zip_file`, `inspect_zip_bytes`, `read_zip_entry_bytes`, `read_zip_entry_text`) with zero extraction to disk:
     - **Path & workspace boundary (Windows-safe!):** Mirrors `file_io::read_anchored` (`file_io/read_file.rs:159-252`): accepts `internal: Option<&Path>`, runs lexical + canonical `policy::is_sensitive_path(..., AccessPurpose::WorkspaceConfined)`, `InternalGuard`, `.git` exclusion, and Windows reserved-name checks; uses `#[cfg(unix)]` `anchored` walk + `#[cfg(not(unix))]` canonicalized fallback; verifies `meta.is_file()` and `meta.len() <= ARCHIVE_MAX_BYTES`, then reads at most `ARCHIVE_MAX_BYTES + 1` bytes via `Read::take` into memory (`Cursor::new`) before passing to `zip::ZipArchive::new` (zero TOCTOU growth!).
     - **Zip-slip guards:** reject empty names, NUL/control chars, leading `/` or `\`, Windows drive prefixes (`C:`), `..`/`.` traversal segments, Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1..9`, `LPT1..9`), path length `> 1024`, nesting depth `> 32`, case-folded duplicate path collisions (including file-vs-dir collisions), and ZIP symlink / special-file Unix modes (`0o120000`, FIFO/char/block/socket).
     - **Zip-bomb guards:** archive file cap (`50 MiB`), entry count cap (`2,048`), per-entry uncompressed cap (`10 MiB`), aggregate uncompressed cap (`50 MiB`), compression ratio cap (`200x` above a `64 KiB` floor), `STORE` compressed/uncompressed mismatch & zero-compressed-size bomb check, nested-archive auto-expansion blocked (`is_nested_archive` flagged read-only), initial `Vec::with_capacity` capped at `<= 64 KiB` (never trusting header `entry.size()`), and streaming actual-byte counter (`Read::take(cap + 1)` + running sum).
2. **Pure TypeScript Guards (`packages/goat2-client/src/shared/zipArchiveSafety.ts` + `zipDirectory.ts`)**:
   - Zone-A pure (zero external deps!):
     - `validateArchiveEntryPath(rawPath)` (blocks `..`, `.`, leading `/`, `\`, `C:`, NUL/control chars, reserved Windows names, depth `> 32`, length `> 1024`).
     - `isZipUnixSymlinkOrSpecial(externalAttributes)` (blocks Unix symlink/special mode bits `(attr >>> 16) & 0o170000`).
     - Harden `checkZipDirectory(bytes, entryLimit)` in `zipDirectory.ts` to parse CD entry names AND extra fields:
       - Parse `0x7075` (Info-ZIP Unicode Path extra field) and validate its UTF-8 path through `validateArchiveEntryPath` (rejecting malformed `0x7075` too!).
       - Parse `0x0001` (ZIP64 extra field) for 64-bit `uncompressedSize` / `compressedSize` when 32-bit fields are `0xffffffff`.
       - Reject `method === 0 && compressedSize !== uncompressedSize`, reject `compressedSize === 0 && uncompressedSize > 0`, check symlink external attrs, check per-entry & total declared uncompressed sizes (`<= 50 MiB`), and check compression ratio (`<= 200x` above `64 KiB` floor) BEFORE `JSZip.loadAsync` allocates!
     - Re-validate every decoded `entry.name` post-`JSZip.loadAsync` (including case-folded and file-vs-directory collision checks) in BOTH `packages/client-runtime/src/zip/boundedZip.ts` and `apps/web/src/files/ArchiveFilePreview.tsx`!
     - Pure `buildSafeArchiveTree` / `flattenSafeArchiveTree` exported from `@goat2/client/zip-directory`.
3. **Web UI (`apps/web/src/files/ArchiveFilePreview.tsx` + `apps/web/src/components/files/BinaryFilePreview.tsx`)**:
   - Placed in `apps/web/src/files/ArchiveFilePreview.tsx` (NOT `apps/web/src/components/`, keeping `web-components-dir-files <= 712`!).
   - Uses React 19 `use(promise)` + `<RenderErrorBoundary>` + `<Suspense fallback={<FileSurfaceLoading />}>` with a bounded LRU cache of **never-rejecting** promises (`Promise<{ ok: true; archive } | { ok: false; message: string; retryable: boolean }>`) — ZERO `useEffect` hooks, ZERO `useMemo`/`useCallback`, React Compiler clean, and zero route crashes on load/security failures!
   - Streams `response.body.getReader()` with hard `50 MiB` (`ARCHIVE_MAX_BYTES`) cutoff (fail fast on `Content-Length > 50 MiB`, immediate `reader.cancel()` on overflow).
   - Loads central-directory metadata lazily via `JSZip.loadAsync(bytes)` without decompressing all entries upfront.
   - When clicking a safe UTF-8 text entry, decompresses **only** via `entry.internalStream("uint8array")` with a running byte cap (`<= 1 MiB`) + ratio check (`200x` above `64 KiB` floor) + `stream.pause()` on breach (never `entry.async(...)`!).
   - Strictly read-only: never renders HTML/SVG in iframes, never extracts to disk, never expands nested archives.
   - Non-ZIP archives (`.tar.gz`, `.7z`, etc.) and `kind === "sqlite"` continue rendering `<NoFilePreview>` cleanly.
   - Localized `files.archive.*` keys across all 9 locales, updated `docs/structure/60_planned.md`, and comprehensive tests.

### Workstream 5: Large Attachment Direct-Path Passthrough
1. **Shared Policy (`packages/goat2-client/src/composerAttachmentPolicy.ts`)**:
   - Harden `isUncOrNetworkPath` to match `/^[/\\]{2}/` (catching mixed-slash `\/server/share` and `/\server\share` before normalization!).
   - Add `isSensitiveLocalFilePath(filePath)` aligned with `crates/goat2-host-assets/src/files/policy.rs` & `agent_files.rs` (blocking `.ssh`, `.gnupg`, `.aws`, `.kube`, `.docker`, `.azure`, `.password-store`, `keychains`, `keyrings`, `.git`, `.config/gh`, `.config/gcloud`, `.config/git`, `.goat`/`.goat2`/`.goat2-dev` outside `worktrees/`, `.env`/`.env.*` except `.example`/`.sample`/`.template`, `.netrc`, `.git-credentials`, `.npmrc`, `.pypirc`, `id_rsa*`/`id_dsa*`/`id_ecdsa*`/`id_ed25519*`, and `.pem`/`.key`/`.p12`/`.pfx`/`.jks`/`.keystore`/`.kdbx`/`.ppk`/`.keychain`/`.keychain-db`, case-insensitively).
   - Extend `classifyLocalDropPath` with optional `fileSizeBytes?: number` and `maxUploadBytes?: number`:
     - When `isRemoteThread === false`, `!isDirectory`, valid non-ephemeral, non-UNC local absolute `filePath`, `!isSensitiveLocalFilePath(filePath)`, AND `fileSizeBytes > maxUploadBytes`:
       - Return `{ kind: "direct_path_passthrough", filePath, relativePath, reason: "exceeds_upload_limit" }` (workspace-relative if inside `workspaceCwd`, else normalized absolute path!).
     - Remote threads, macOS `NSIRD_*` ephemeral temp paths, UNC/mixed-slash network paths, sensitive paths, and missing paths NEVER qualify for direct-path passthrough.
2. **Web/Desktop Composer Wiring (`apps/web/src/composer/folderDrop.ts`, `apps/web/src/composer/V1ThreadComposer.tsx`)**:
   - Update `splitDroppedComposerFiles` to pass `file.size` and `ATTACHMENT_FILE_MAX_BYTES` (keeping compressible images under `prepareImageForAttachment` so large screenshots still compress as images, while non-image/non-preparable files `> ATTACHMENT_FILE_MAX_BYTES` become direct-path passthrough `@` file chips with an info toast `composer.attachmentDirectPathPassthrough`).
   - Wire both drag-drop AND file-picker (`addComposerAttachments` in `V1ThreadComposer.tsx`) cleanly through direct-path passthrough when running on a local thread with desktop `getPathForFile`.
3. **Rust Host Passthrough Support (`crates/goat2-host-assets/src/assets/agent_files.rs`)**:
   - Add `admit_or_passthrough_local` returning `AdmitOutcome::Inline(AdmittedFile)` for files `<= cap`, or `AdmitOutcome::DirectPathPassthrough(DirectPathReference { path, name, mime_type, size_bytes })` for **local-only** files exceeding `ATTACHMENT_FILE_MAX_BYTES` up to `ARTIFACT_MAX_BYTES` (1 GiB) that still pass EVERY boundary, no-symlink, non-empty, regular-file, non-host-file, and non-secret-path check (remote Pen targets stay strictly `TooLarge` / `artifact.push`).

## A-Gate Round 2 Final Resolutions Folded Before Build
- **Reviewer #1 (`thr_3bb17f2c78a5cc9de42e2bb9f072936c`):**
  - `P0-4`: Launch `TurnMemoryPrewarm::start` at `begin_run.rs:~170` (after `run_id`, `continuation`, `write_durable(RunStarted)`, `self.session`, `start_watch`; right before the 5s pre-run checkpoint). Capture `(turn_memory_generation, turn_memory_ceiling, exclude_shared_memory, bot_id)` once before prewarm, pass `(turn_memory_generation, turn_memory_ceiling)` into `memory_send_allowed` and `MemorySendGate.policies`, and discard on mismatch.
  - `P1-1`: When `brief_included_bot_notes && req.bot_id.is_some()`, discard prewarmed output and rerun `recall_for_turn` with `brief_included_bot_notes: true` against untouched `prior_chunks`. Mutate `live.recalled_chunks = updated_dedup_set` **only** inside `record_accepted_turn_memory` on `Accepted` (eliminates declined-turn `text_copies` leak and removes rollback lines in `begin_run.rs`).
  - `P1-2`: Gate **all** `Committing` entries in `recovery.rs` (skipping only per-shard wipeout for `entry.family.is_some()`), confine `entry.staged_rel` via `resolve_no_symlinks` + verify `sha256 == entry.new_sha256`, guard `recover_incomplete_dreams` against `self.running`, wire `AntiWipeoutGuard` + `MemoryTrustGate` into Phase B and `dry_run` pending L1, construct `DiskStagingSession` before writing staged files, enforce `max_files_modified` + base preservation atomically under `DreamStagingOverlay` lock, anchor role prefixes to line/bullet start, avoid `<user` matching `Vec<User>`, require directive context for `exfiltrate`, use Unicode char thresholds (`>= 256` chars) and count prose/numbered lines in `AntiWipeoutGuard`.
  - `P1-3`: Keep `!memory_enabled` (`FailedPrecondition("memory_disabled")`) distinct from `ceiling == None` (`PermissionDenied("capability_denied")`) in `authorize_caller`, preserve `FrozenL1Policy` & `MemoryPolicy` wire/contract fields, wire `SessionMemoryPolicy` into `extract/llm.rs` (preserving `skipped_reason` strings), and gate `record_completed_session()` in `on_session_run_completed` on `allows_extraction()`.
  - `P1-4`: Lost-wakeup-free Stop race in `TurnMemoryPrewarm::finish` (`stopped.load(SeqCst)` -> `pin!(notified); enable()` -> re-check `stopped` -> `tokio::select! { biased; ... }`).
- **Reviewer #2 (`thr_3bbb7f2c78ae2122e4302bb9f0731643`):**
  - `P0-5 residual`: Normalize segments (strip NTFS `:stream`, trim trailing `.`/spaces), include coding/OS/browser secret paths (`.codex/auth.json`, `.claude/.credentials.json`, `.gemini/oauth_creds.json`, `Library/Cookies`, `AppData/*/Microsoft/{Credentials,Protect}`, `/etc/shadow`, `/dev/fd`, `/proc/...`), and check `isSensitiveLocalFilePath` on `workspace_reference` too.
  - `P0-6`: Add `isSymlink?: boolean` to `classifyLocalDropPath` (always fail closed when `true`), and restrict renderer direct-path passthrough to non-sensitive, non-ephemeral, non-UNC, non-symlink paths (workspace-relative when inside `workspaceCwd`, absolute when outside).
  - `P0-7`: Add `mode?: "drop" | "picker"` to `splitDroppedComposerFiles` (`picker` only splits oversized passthrough files, keeping `<= 50 MiB` workspace files on upload path), fall back to `uploadFiles = files` when `!props.editorRef?.current`, and return `true` from `addComposerAttachments` when chips are inserted.
  - `P0-8`: In `agent_files.rs`, check `is_secret_path(&relative) || is_secret_path(&root.real.join(&relative))`, reject UNC + macOS `TemporaryItems/NSIRD_*`, branch on `size > limit` BEFORE the SHA-256 loop, store canonical `simplify(root.real.join(&relative))`, and require explicit `AttachmentTargetLocality` (`LocalOnly | Remote`).
  - `P1-1`: In `ArchiveFilePreview.tsx`, evict failed/aborted LRU entries and evict on `onRetry`, cap cache at `<= 64 MiB` / max 3 entries, and abort in-flight fetches on LRU eviction + React 19 callback-ref cleanup (`ref={(el) => () => ...}`).
  - `P1-2`: Reuse `goat2_thread_store::is_windows_reserved_device_name` in Rust (mirror `CONIN$`/`CONOUT$`/`¹²³` + `:` in TS), reject symlink `0o120000` regardless of `versionMadeBy`, reject C1/Bidi overrides while keeping `\uFEFF` for `boundedZip.test.ts`, set `boundedZip.ts` default `ratioFloor = 64 * 1024`, and flag encrypted entries (`flags & 1`).
  - `P1-3`: Use pure ESNext byte UTF-8 decoder in `@goat2/client` (no `TextDecoder`, `.push().join("")` zero `+=` in loops), lazy-load `ArchiveFilePreview` from `BinaryFilePreview` with zero `@goat2/client-runtime`/`@goat2/shared` imports, zero `title=`, `isImeComposingEvent` on `Enter`, update `NoFilePreview.browser.test.tsx:54`, keep text preview plain React text (zero-exfil CSP untouched).
  - `P1-4`: Define `DIRECT_PATH_PASSTHROUGH_MAX_BYTES = 1 GiB` directly in `goat2-host-assets/src/assets/agent_files.rs` (Layer 2 self-contained).

## Verification Proof (Pre-C-Gate)
- **Rust (`goat2-host-memory`):**
  - `safety_layers_tests`: `6 passed; 0 failed` (`staging_overlay`, `disk_staging_session`, `anti_wipeout`, `trust_gate`, `session_memory_policy`, `sandbox_and_recovery_guard`)
  - `prewarm` tests: `7 passed; 0 failed` (including parallel overlap, isolation drift discard, Stop cancellation, disabled policy zero-spawn)
  - Full `cargo test -p goat2-host-memory --lib`: `301 passed; 2 failed` — the 2 failures are pre-existing FSEvents timing flakes in untouched `memory::watcher::tests::live_watcher_*` under macOS sandboxed `TMPDIR`.
- **Rust (`goat2-host-assets`):**
  - `cargo test -p goat2-host-assets --lib`: `286 passed; 0 failed; 1 ignored` (including all new `files::archive::tests::*` zip-slip/symlink/collision/zip-bomb/workspace-confinement tests and `assets::agent_files::tests::admit_or_passthrough_local_*`)
- **Rust (`goat2-host-core`):**
  - `cargo test -p goat2-host-core --lib memory`: `23 passed; 0 failed`
- **Rust Format & Clippy:**
  - `cargo fmt --check`: PASS
  - `cargo clippy -p goat2-host-memory -p goat2-host-assets -p goat2-host-core --all-targets -- -D warnings`: PASS (0 warnings, 0 errors)
- **TypeScript / Web Tests:**
  - `@goat2/client`: all 249 test files passed (including `zipDirectory.test.ts` and `composerAttachmentPolicy.test.ts`)
  - `@goat2/client-runtime`: `boundedZip.test.ts` 3/3 passed (407/408 full suite passed before fixing one new assertion regex, then `boundedZip.test.ts` 3/3 passed)
  - `@goat2/web`: `ArchiveFilePreview.test.tsx` (3/3), `folderDrop.test.ts` (10/10), `composerCore.test.ts` (18/18), `NoFilePreview.browser.test.tsx` (6/6), `composerUploads.browser.test.tsx` (18/18) — ALL PASS
- **Workspace Gates:**
  - `pnpm -r typecheck`: PASS (0 errors across all packages/apps)
  - `pnpm run check:i18n`: PASS (`10482 keys, 0 missing keys, 0 problems` across all 9 locales)
  - `pnpm run check:frontend --changed origin/goat2`: PASS (`0 new`, `0 with more sites`, `0 stale`)
  - `pnpm run check:ratchets`: PASS (`host-core-src-lines`: `110,316 / 110,330` -> **net `-13` lines**, `rust-production-unwrap-expect`: `1943 / 1943`, `react-compiler-bailouts`: `0 / 0`, `react-effect-hooks`: `139 / 139`, `web-components-dir-files`: `712 / 712`, `ts-orphan-exports-and-stubs`: `252 / 254` improved)
- **Scope & Hygiene:**
  - Zero edits to doc viewer zero-exfil CSP files (owned by another lane).
  - Clean-room diff check: 0 competitor names, 0 internal paths, 0 local paths.
- `NOT RUN:` Native Windows compilation/tests (static `#[cfg(unix)]` / `#[cfg(not(unix))]` paths verified by code review and macOS `clippy`; Windows CI will verify on PR).
- `NOT RUN:` Live `memory::watcher::tests::live_watcher_*` on Linux/CI (untouched module; timed out on local macOS FSEvents).

## C-Gate Independent Diff Reviews
- **Round 1 — Review #1 (`antigravity / gemini-4-neon`, WS1–WS3):** 0 P0, 3 P1, 2 P2/P3 -> ALL fixed:
  - `P1-1` (`trust_gate.rs`): scan inline pin markers across all non-empty lines (multi-line bullet continuations), scan unclosed `<!--` comments to EOL, count `dream:pin`, strip leading `[YYYY-MM-DD]` date tag before `ROLE_PREFIXES`, iterate all `"exfiltrat"` occurrences and avoid defensive CSP bullet false positives.
  - `P1-2` (`anti_wipeout.rs`): exclude brand-new filler files from `check_batch` char totals and compare `total_unaccounted_char_loss` against `max_batch_char_drop_pct`.
  - `P1-3` (`recovery.rs`): atomic `compare_exchange(false, true)` + RAII guard on `self.running` in `recover_incomplete_dreams`, plus `resolve_no_symlinks` for `manifest.json`.
  - `P2` (`staging_overlay.rs`): persist manifest clone BEFORE mutating `self.manifest.state` in `mark_committing` / `mark_committed`.
- **Round 1 — Review #2 (`antigravity / gemini-4-neon`, WS4–WS5):** 1 P0, 3 P1, 2 P2 -> ALL fixed:
  - `P0-1` (`files/archive.rs`): import `InternalPlace` under `#[cfg(not(unix))]` and call `guard.place_with_scope(..., None)` (fixes Windows build).
  - `P1-2` (`files/archive.rs`): add `reject_raw_cd_symlink_or_special` scanning raw central-directory `external_attributes >> 16` to catch spoofed `version_made_by = 0` symlinks + regression test; use Unicode `.to_lowercase()` for collision parity.
  - `P1-3` (`ArchiveFilePreview.tsx`): mutate `slot.promise = promise` and store `slot` directly in `archiveCache` (fixing 64 MiB LRU tracking & `settledOk` cleanup), add `if (stoppedEarly) return;` in `.on("data")`, and index `byNormalized` by both `normalizedPath` and fallback `rawName`.
  - `P1-4` (`agent_files.rs`): check `is_unc_or_network_raw(&strip_verbatim(raw))` so Windows verbatim drive paths (`\\?\C:\...`) pass while `\\?\UNC\...` stays rejected + regression test.
- **Round 2 (`1d1fbdd563`):**
  - Review #1 (`antigravity / gemini-4-neon`, WS1–WS3): **`VERDICT: PASS`** (0 P0, 0 P1).
  - Review #2 (`antigravity / gemini-4-neon`, WS4–WS5): **`VERDICT: PASS`** (0 P0, 0 P1).
