# GOAT v1 memory research — partial findings

Pinned source: `916b5ccc1b2` in `~/Developer/goat`. **Incomplete: this is not a port-ready specification.** In particular, the full forget cascade, complete response schemas, summary/review prompts, eligibility, migration column inventory and provenance mapping remain unverified. Do not infer their behavior from this note.

## Search

- The FTS5 virtual table is `memory_items_fts` with one `body` column and `tokenize='unicode61'` (`apps/server/src/persistence/Migrations/098_Memory.ts:326`).
- Queries first quote the entire input, doubling embedded quotes. Without Hangul, that quoted phrase is the whole FTS expression. With Hangul, the expression ORs the exact phrase with token clauses extracted using `[\p{L}\p{N}_]+`; multiple clauses are grouped and separated by spaces. Non-Hangul tokens are quoted. Hangul runs have suffixes stripped where permitted; a resulting token of length at least two gets a quoted prefix `*`, while shorter tokens remain exact (`apps/server/src/memory/store/SearchText.ts:70-85`).
- The suffix recognizer requires a Hangul stem of at least two syllables, followed by `님` or `씨` optionally followed by a particle, or by a particle alone. Honorifics are removed directly; particle removal respects final consonants and the ㄹ exception for 로/으로 variants. The exact ordered suffix list and grammatical classes are implementation data and should be copied from the source, not substituted with a generic Korean stemmer (`apps/server/src/memory/store/SearchText.ts:1-69`).
- List and search reject non-integer limits, limits below 1, and limits above 100 with `payload_too_large`; list orders by memory ID and uses an exclusive ID cursor (`apps/server/src/memory/store/Search.ts:48-67,114-124`; `packages/contracts/src/memoryLimits.ts:4`).
- Search coverage backfill advances at most 1,000 rows per request; before it is ready, substring mode fails with `unavailable`, while FTS returns an empty non-exhausted page (`apps/server/src/memory/store/Search.ts:69-96,125-129`).
- Recall first restricts candidates to the newest bounded rowid window of active, ready, current-generation items in requested scope keys; it computes FTS BM25 only for visible items, discards null ranks, sorts ascending rank and then memory ID (`apps/server/src/memory/store/Recall.ts:64-95`). This describes candidate ranking only, not the full recall ranking or related-thread selection.

## Source read authorization

The owner-side relay validates the request, requires a policy port and committed settings, and denies if memory is disabled, the space differs, the source environment is not local, the stamp is absent, credential version is below 1, locator digest differs, hub expiry is in the past or beyond the timeout, requester is absent from the allowlist, or there is no active matching space/owner/requester enrollment (`apps/server/src/memory/MemoryOwnerSourceReader.ts:108-138`). The locator digest is SHA-256 over the encoded request locator without `features` (`apps/server/src/memory/MemoryOwnerSourceReader.ts:40-60`). This is only one layer of authorization; response and subsequent fences need further inspection.

## Write safeguards

- Scanner policy version 1 blocks regex matches for PEM private key headers, OpenAI/Anthropic-style `sk-` and GitHub provider tokens, AWS access-key IDs, and Slack tokens. It returns sorted rule identifiers and UTF-8 inspected byte count, not the inspected string. Recursive object scanning recognizes specific content keys; consult the exact regexes and key traversal semantics before porting (`apps/server/src/memory/MemorySecretScanner.ts:5-53`).
- Locally written text and optional judgment are passed through GOAT credential redaction before operation construction; the source explicitly says received signed operations are not rewritten (`apps/server/src/memory/MemorySecretScanner.ts:56-80`).
- A refused save is not suggested for `source_invalidated`, excessive derived revision count, a scanner failure, or text altered by credential redaction. Inside the transaction it requires permit and sharing, checks forget generation, rejects an existing identity or tombstone, and validates dependencies (`apps/server/src/memory/MemorySaveSuggestions.ts:56-96`). Suggestion expiration is seven days (`packages/contracts/src/memorySuggestions.ts:6`; `apps/server/src/memory/MemorySaveSuggestions.ts:118-130`).

## Schema discovery (not a migration specification)

The following are source locations containing memory table declarations and alterations. They are a discovery index, not a substitute for reconstructing the effective schema and exporter semantics across migrations.

```text
916b5ccc1b2:apps/server/src/persistence/Migrations/098_Memory.ts:6:  yield* sql`CREATE TABLE IF NOT EXISTS memory_events (
916b5ccc1b2:apps/server/src/persistence/Migrations/098_Memory.ts:20:  yield* sql`CREATE TABLE IF NOT EXISTS memory_revisions (
916b5ccc1b2:apps/server/src/persistence/Migrations/098_Memory.ts:33:  yield* sql`CREATE TABLE IF NOT EXISTS memory_payloads (
916b5ccc1b2:apps/server/src/persistence/Migrations/098_Memory.ts:45:  yield* sql`CREATE TABLE IF NOT EXISTS memory_items (
916b5ccc1b2:apps/server/src/persistence/Migrations/098_Memory.ts:70:  yield* sql`CREATE TABLE IF NOT EXISTS memory_tombstones (
916b5ccc1b2:apps/server/src/persistence/Migrations/098_Memory.ts:87:  yield* sql`CREATE TABLE IF NOT EXISTS memory_conflicts (
916b5ccc1b2:apps/server/src/persistence/Migrations/098_Memory.ts:98:  yield* sql`CREATE TABLE IF NOT EXISTS memory_resolutions (
916b5ccc1b2:apps/server/src/persistence/Migrations/098_Memory.ts:117:  yield* sql`CREATE TABLE IF NOT EXISTS memory_revert_intents (
916b5ccc1b2:apps/server/src/persistence/Migrations/098_Memory.ts:131:  yield* sql`CREATE TABLE IF NOT EXISTS memory_outbox (
916b5ccc1b2:apps/server/src/persistence/Migrations/098_Memory.ts:145:  yield* sql`CREATE TABLE IF NOT EXISTS memory_inbox_pending (
916b5ccc1b2:apps/server/src/persistence/Migrations/098_Memory.ts:161:  yield* sql`CREATE TABLE IF NOT EXISTS memory_sync_cursors (
916b5ccc1b2:apps/server/src/persistence/Migrations/098_Memory.ts:173:  yield* sql`CREATE TABLE IF NOT EXISTS memory_import_receipts (
916b5ccc1b2:apps/server/src/persistence/Migrations/098_Memory.ts:202:  yield* sql`CREATE TABLE IF NOT EXISTS memory_report_outbox (
916b5ccc1b2:apps/server/src/persistence/Migrations/098_Memory.ts:222:  yield* sql`CREATE TABLE IF NOT EXISTS memory_project_bindings (
916b5ccc1b2:apps/server/src/persistence/Migrations/098_Memory.ts:232:  yield* sql`CREATE TABLE IF NOT EXISTS memory_quota_counters (
916b5ccc1b2:apps/server/src/persistence/Migrations/098_Memory.ts:239:  yield* sql`CREATE TABLE IF NOT EXISTS memory_identity_ledger (
916b5ccc1b2:apps/server/src/persistence/Migrations/098_Memory.ts:248:  yield* sql`CREATE TABLE IF NOT EXISTS memory_compact_receipts (
916b5ccc1b2:apps/server/src/persistence/Migrations/098_Memory.ts:260:  yield* sql`CREATE TABLE IF NOT EXISTS memory_import_keys (
916b5ccc1b2:apps/server/src/persistence/Migrations/098_Memory.ts:268:  yield* sql`CREATE TABLE IF NOT EXISTS memory_compaction_state (
916b5ccc1b2:apps/server/src/persistence/Migrations/098_Memory.ts:278:  yield* sql`CREATE TABLE IF NOT EXISTS memory_fts_maintenance_state (
916b5ccc1b2:apps/server/src/persistence/Migrations/098_Memory.ts:290:  yield* sql`CREATE TABLE IF NOT EXISTS memory_storage_samples (
916b5ccc1b2:apps/server/src/persistence/Migrations/098_Memory.ts:298:  yield* sql`CREATE TABLE IF NOT EXISTS memory_pending_forget_intents (
916b5ccc1b2:apps/server/src/persistence/Migrations/098_Memory.ts:326:  yield* sql`CREATE VIRTUAL TABLE IF NOT EXISTS memory_items_fts USING fts5(body, tokenize='unicode61')`.pipe(
916b5ccc1b2:apps/server/src/persistence/Migrations/099_MemoryHubSync.ts:6:  yield* sql`CREATE TABLE memory_hub_members (
916b5ccc1b2:apps/server/src/persistence/Migrations/099_MemoryHubSync.ts:12:  yield* sql`CREATE TABLE memory_hub_operations (
916b5ccc1b2:apps/server/src/persistence/Migrations/099_MemoryHubSync.ts:19:  yield* sql`CREATE TABLE memory_hub_leases (
916b5ccc1b2:apps/server/src/persistence/Migrations/099_MemoryHubSync.ts:23:  yield* sql`CREATE TABLE memory_hub_source_reads (
916b5ccc1b2:apps/server/src/persistence/Migrations/099_MemoryHubSync.ts:32:  yield* sql`CREATE TABLE memory_hub_retention (
916b5ccc1b2:apps/server/src/persistence/Migrations/099_MemoryHubSync.ts:39:  yield* sql`ALTER TABLE memory_outbox ADD COLUMN sync_version INTEGER NOT NULL DEFAULT 0 CHECK(sync_version>=0)`;
916b5ccc1b2:apps/server/src/persistence/Migrations/099_MemoryHubSync.ts:40:  yield* sql`ALTER TABLE memory_outbox ADD COLUMN operation_digest TEXT`;
916b5ccc1b2:apps/server/src/persistence/Migrations/099_MemoryHubSync.ts:41:  yield* sql`ALTER TABLE memory_outbox ADD COLUMN frozen_claim_json TEXT`;
916b5ccc1b2:apps/server/src/persistence/Migrations/099_MemoryHubSync.ts:42:  yield* sql`ALTER TABLE memory_outbox ADD COLUMN ticket_json TEXT`;
916b5ccc1b2:apps/server/src/persistence/Migrations/099_MemoryHubSync.ts:43:  yield* sql`ALTER TABLE memory_outbox ADD COLUMN admin_json TEXT`;
916b5ccc1b2:apps/server/src/persistence/Migrations/099_MemoryHubSync.ts:50:  yield* sql`ALTER TABLE memory_outbox ADD COLUMN terminal_at INTEGER`;
916b5ccc1b2:apps/server/src/persistence/Migrations/099_MemoryHubSync.ts:51:  yield* sql`ALTER TABLE memory_outbox ADD COLUMN hold_class TEXT CHECK(hold_class IN ('authorization','protocol','identity','availability'))`;
916b5ccc1b2:apps/server/src/persistence/Migrations/099_MemoryHubSync.ts:58:  yield* sql`ALTER TABLE memory_outbox ADD COLUMN failure_code TEXT CHECK(length(failure_code)<=64)`;
916b5ccc1b2:apps/server/src/persistence/Migrations/099_MemoryHubSync.ts:60:  yield* sql`ALTER TABLE memory_sync_cursors ADD COLUMN pull_retry_json TEXT CHECK(length(CAST(pull_retry_json AS BLOB))<=512)`;
916b5ccc1b2:apps/server/src/persistence/Migrations/099_MemoryHubSync.ts:61:  yield* sql`ALTER TABLE memory_sync_cursors ADD COLUMN checkpoint_page_count INTEGER NOT NULL DEFAULT 0 CHECK(checkpoint_page_count>=0)`;
916b5ccc1b2:apps/server/src/persistence/Migrations/099_MemoryHubSync.ts:62:  yield* sql`ALTER TABLE memory_payloads ADD COLUMN checkpoint_stage_id TEXT`;
916b5ccc1b2:apps/server/src/persistence/Migrations/099_MemoryHubSync.ts:563:    `ALTER TABLE memory_items ADD COLUMN processing_oldest_at TEXT GENERATED ALWAYS AS (nullif(min(${deferredTimes}),'${noDeferred}')) VIRTUAL`,
916b5ccc1b2:apps/server/src/persistence/Migrations/100_MemorySearchCounters.ts:7:  yield* sql`ALTER TABLE memory_items ADD COLUMN search_counted INTEGER NOT NULL DEFAULT 0`;
916b5ccc1b2:apps/server/src/persistence/Migrations/100_MemorySearchCounters.ts:8:  yield* sql`ALTER TABLE memory_items ADD COLUMN search_text_bytes INTEGER NOT NULL DEFAULT 0`;
916b5ccc1b2:apps/server/src/persistence/Migrations/100_MemorySearchCounters.ts:9:  yield* sql`CREATE TABLE memory_search_backfill (singleton INTEGER PRIMARY KEY CHECK(singleton=1), after_rowid INTEGER NOT NULL, ready INTEGER NOT NULL)`;
916b5ccc1b2:apps/server/src/persistence/Migrations/100_MemorySearchCounters.ts:11:  yield* sql`CREATE TABLE memory_search_counters (space TEXT NOT NULL, scope_key TEXT NOT NULL, eligible INTEGER NOT NULL DEFAULT 0, indexed INTEGER NOT NULL DEFAULT 0, text_bytes INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(space,scope_key))`;
916b5ccc1b2:apps/server/src/persistence/Migrations/101_MemoryTaskGrantCeiling.ts:9:    ALTER TABLE scheduled_tasks ADD COLUMN memory_grant_ceiling TEXT NOT NULL DEFAULT 'none'
916b5ccc1b2:apps/server/src/persistence/Migrations/101_MemoryTaskGrantCeiling.ts:13:    ALTER TABLE remote_dispatches ADD COLUMN memory_grant_ceiling TEXT NOT NULL DEFAULT 'none'
916b5ccc1b2:apps/server/src/persistence/Migrations/102_MemoryImportLineage.ts:8:  yield* sql`CREATE TABLE memory_import_lineage (
916b5ccc1b2:apps/server/src/persistence/Migrations/103_MemoryCheckpointAccounting.ts:9:  yield* sql`CREATE TABLE memory_import_noop_results (
916b5ccc1b2:apps/server/src/persistence/Migrations/103_MemoryCheckpointAccounting.ts:15:  yield* sql`ALTER TABLE memory_import_receipts ADD COLUMN result_ref TEXT`;
916b5ccc1b2:apps/server/src/persistence/Migrations/104_MemoryReportLifecycle.ts:8:  yield* sql`ALTER TABLE memory_report_outbox ADD COLUMN automatic_attempts INTEGER NOT NULL DEFAULT 0 CHECK(automatic_attempts BETWEEN 0 AND 10)`;
916b5ccc1b2:apps/server/src/persistence/Migrations/104_MemoryReportLifecycle.ts:9:  yield* sql`ALTER TABLE memory_report_outbox ADD COLUMN report_kind TEXT NOT NULL DEFAULT 'unknown' CHECK(report_kind IN ('resolve','revert','conflict_failure','summary','consolidate','unknown'))`;
916b5ccc1b2:apps/server/src/persistence/Migrations/104_MemoryReportLifecycle.ts:10:  yield* sql`ALTER TABLE memory_report_outbox ADD COLUMN report_approved INTEGER NOT NULL DEFAULT 0 CHECK(report_approved IN (0,1))`;
916b5ccc1b2:apps/server/src/persistence/Migrations/104_MemoryReportLifecycle.ts:11:  yield* sql`ALTER TABLE memory_report_outbox ADD COLUMN next_attempt_at INTEGER NOT NULL DEFAULT 0`;
916b5ccc1b2:apps/server/src/persistence/Migrations/104_MemoryReportLifecycle.ts:12:  yield* sql`ALTER TABLE memory_report_outbox ADD COLUMN attempts_known INTEGER NOT NULL DEFAULT 0 CHECK(attempts_known IN (0,1))`;
916b5ccc1b2:apps/server/src/persistence/Migrations/106_MemoryRevertResults.ts:14:  yield* sql`ALTER TABLE memory_resolutions ADD COLUMN revert_result_json TEXT
916b5ccc1b2:apps/server/src/persistence/Migrations/108_MemoryLastReadySpace.ts:7:  yield* sql`CREATE TABLE memory_last_ready_space (
916b5ccc1b2:apps/server/src/persistence/Migrations/109_MemoryHubAdministered.test.ts:14:      yield* sql`CREATE TABLE memory_outbox(kind TEXT)`;
916b5ccc1b2:apps/server/src/persistence/Migrations/109_MemoryHubAdministered.test.ts:15:      yield* sql`CREATE TABLE memory_import_keys(key_kind TEXT)`;
916b5ccc1b2:apps/server/src/persistence/Migrations/109_MemoryHubAdministered.test.ts:16:      yield* sql`CREATE TABLE memory_hub_members(environment TEXT)`;
916b5ccc1b2:apps/server/src/persistence/Migrations/109_MemoryHubAdministered.test.ts:17:      yield* sql`CREATE TABLE memory_last_ready_space(space TEXT)`;
916b5ccc1b2:apps/server/src/persistence/Migrations/109_MemoryHubAdministered.ts:6:  yield* sql`CREATE TABLE memory_hub_administration_state (
916b5ccc1b2:apps/server/src/persistence/Migrations/110_MemoryCheckpointLifecycle.test.ts:18:  yield* sql`CREATE TABLE memory_quota_counters (
916b5ccc1b2:apps/server/src/persistence/Migrations/115_MemoryRevisionCheckpointSize.ts:14:    yield* sql`ALTER TABLE memory_revisions ADD COLUMN checkpoint_bytes INTEGER CHECK(checkpoint_bytes>=0)`;
916b5ccc1b2:apps/server/src/persistence/Migrations/159_MemoryThreadLineage.ts:31:  yield* sql`CREATE TABLE memory_thread_lineages (
916b5ccc1b2:apps/server/src/persistence/Migrations/159_MemoryThreadLineage.ts:39:  yield* sql`CREATE TABLE memory_thread_lineage_revisions (
916b5ccc1b2:apps/server/src/persistence/Migrations/159_MemoryThreadLineage.ts:51:  yield* sql`CREATE TABLE memory_revision_marks (
916b5ccc1b2:apps/server/src/persistence/Migrations/159_MemoryThreadLineage.ts:57:  yield* sql`CREATE TABLE memory_origins (
916b5ccc1b2:apps/server/src/persistence/Migrations/159_MemoryThreadLineage.ts:66:  yield* sql`CREATE TABLE memory_space_features (
916b5ccc1b2:apps/server/src/persistence/Migrations/160_MemorySaveSuggestions.ts:6:  yield* sql`CREATE TABLE memory_space_counters (
916b5ccc1b2:apps/server/src/persistence/Migrations/160_MemorySaveSuggestions.ts:10:  yield* sql`CREATE TABLE memory_save_suggestions (
916b5ccc1b2:apps/server/src/persistence/Migrations/161_MemoryHubFloor.ts:6:  yield* sql`ALTER TABLE memory_hub_members ADD COLUMN advertised_features_json TEXT`;
916b5ccc1b2:apps/server/src/persistence/Migrations/161_MemoryHubFloor.ts:7:  yield* sql`ALTER TABLE memory_hub_members ADD COLUMN advertised_credential_version INTEGER`;
916b5ccc1b2:apps/server/src/persistence/Migrations/161_MemoryHubFloor.ts:8:  yield* sql`ALTER TABLE memory_sync_cursors ADD COLUMN hub_upgrade_blockers_json TEXT`;
916b5ccc1b2:apps/server/src/persistence/Migrations/161_MemoryHubFloor.ts:9:  yield* sql`ALTER TABLE memory_space_counters ADD COLUMN last_forget_sequence INTEGER NOT NULL DEFAULT 0`;
916b5ccc1b2:apps/server/src/persistence/Migrations/162_MemoryScopeVersion.ts:6:  yield* sql`ALTER TABLE memory_identity_ledger ADD COLUMN scope_version INTEGER NOT NULL DEFAULT 0 CHECK(scope_version>=0)`;
916b5ccc1b2:apps/server/src/persistence/Migrations/162_MemoryScopeVersion.ts:7:  yield* sql`ALTER TABLE memory_revisions ADD COLUMN scope_move_held INTEGER NOT NULL DEFAULT 0 CHECK(scope_move_held IN (0,1))`;
916b5ccc1b2:apps/server/src/persistence/Migrations/164_MemoryOriginCatchup.ts:6:  yield* sql`ALTER TABLE memory_origins ADD COLUMN origin_sequence INTEGER NOT NULL DEFAULT 0`;
916b5ccc1b2:apps/server/src/persistence/Migrations/164_MemoryOriginCatchup.ts:7:  yield* sql`ALTER TABLE memory_space_counters ADD COLUMN origin_update_sequence INTEGER NOT NULL DEFAULT 0`;
916b5ccc1b2:apps/server/src/persistence/Migrations/164_MemoryOriginCatchup.ts:8:  yield* sql`ALTER TABLE memory_sync_cursors ADD COLUMN after_origin_sequence INTEGER NOT NULL DEFAULT 0`;
916b5ccc1b2:apps/server/src/persistence/Migrations/185_TurnMemoryReceipts.ts:7:  yield* sql`CREATE TABLE turn_memory_receipts (
916b5ccc1b2:apps/server/src/persistence/Migrations/185_TurnMemoryReceipts.ts:13:  yield* sql`CREATE TABLE turn_memory_receipt_failures (
916b5ccc1b2:apps/server/src/persistence/Migrations/186_ConversationMemoryPolicy.ts:6:  yield* sql`CREATE TABLE conversation_memory_policy (
916b5ccc1b2:apps/server/src/persistence/Migrations/186_ConversationMemoryPolicy.ts:19:      yield* sql`ALTER TABLE channel_inbox ADD COLUMN conversation_memory_enabled INTEGER NOT NULL DEFAULT 1`;
916b5ccc1b2:apps/server/src/persistence/Migrations/187_ConversationMemoryExcludedMessages.ts:13:  yield* sql`CREATE TABLE conversation_memory_excluded_messages (
```

## Port notes for GOAT 2 files design

- Direct candidates: preserve the tested Korean query construction and secret-scanning semantics where compatible; keep source authorization as a separate checked boundary. The findings above are not sufficient to claim behavioral equivalence.
- Changes: the supplied GOAT 2 memory PRD proposes markdown as the authoritative store and a rebuildable FTS index, with project bindings in frontmatter and thread memories under thread directories. Those are design proposals, not verified v1 behavior.
- Open questions: exact deletion and anti-resurrection guarantees across files and derived summaries; complete SQLite export including revisions, tombstones and provenance; visibility and permission fences for raw source; automatic summary and daily review prompts, schedules, eligibility and model selection; complete recall result and ranking semantics. Each needs source-by-source verification before implementation.
