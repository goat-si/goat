# GOAT v1 memory: schema and export research

Pin: `916b5ccc1b2` in `~/Developer/goat`. This is a read-only reconstruction, not an executed export. The effective schema below incorporates the named migrations through 187. `TEXT` JSON is JSON-encoded text, not a SQLite JSON type; nullable columns are marked `?`. IDs and timestamps are not globally interchangeable. Column grouping is only for compactness; each comma-separated name is a separate column.

## Database and consistency

The configured database is `<baseDir>/userdata/statev2.sqlite`; an implicit development base uses `<baseDir>/dev/statev2.sqlite` instead (`apps/server/src/config.ts:143-153`). Desktop stable and nightly examples are `~/.goat/desktop/userdata/statev2.sqlite` and `~/.goat/desktop-nightly/userdata/statev2.sqlite` (`apps/server/src/otherGoatHomes.test.ts:109-110`). Export all queries from one SQLite read transaction/snapshot, including WAL state; copying just the main database while it is live is not an established consistent export procedure.

## Effective tables and columns

Common notation: `T` = TEXT, `I` = INTEGER, `J` = JSON in TEXT, `?` = nullable, `PK` = primary key. Descriptions of opaque JSON beyond the cited contracts are explicitly UNVERIFIED. SQL constraints and defaults below are material; indexes/triggers are not exhaustively enumerated.

### Current items, revisions and payloads

`memory_items` (`apps/server/src/persistence/Migrations/098_Memory.ts:45-69`, `apps/server/src/persistence/Migrations/099_MemoryHubSync.ts:563-565`, `apps/server/src/persistence/Migrations/100_MemorySearchCounters.ts:7-8`):

- `rowid I PK` internal row identity; `space T, memory_id T` unique address.
- `scope_json J` current scope; `scope_key T` derived lookup key; `heads_json J` current revision ID array; `status T` one of `active`, `quarantined`, `forgotten`, `blocked`.
- `payload_ref T?` selected current payload; `projection_watermark I` nonnegative projection watermark; `item_json J` serialized item projection; `availability_json J` local availability.
- `scanner_policy_version I` default 0, `scanner_rules_json J` default `[]`, `scanned_at I?`: scanner version, rule IDs and scan time.
- `index_state T` default `pending`, values `pending|held|ready`; `indexed_revision T?`, `indexed_generation I?`, `indexed_bytes I` default 0, `generation I` default 0: index revision, generation, size and current generation.
- `cleanup_pending I`, `report_pending I` boolean integers default 0; `deferred_json J` default `[]`: deferred work; `processing_oldest_at T?` generated virtual oldest deferred time; `search_counted I` and `search_text_bytes I` default 0: search accounting.

`memory_revisions` (`apps/server/src/persistence/Migrations/098_Memory.ts:20-32`, `apps/server/src/persistence/Migrations/115_MemoryRevisionCheckpointSize.ts:12-18`, `apps/server/src/persistence/Migrations/162_MemoryScopeVersion.ts:7`): `space T, revision_id T` composite PK; `memory_id T` owning item; `operation_id T`; `parents_json J` revision IDs; `scope_json J`; `assertion_kind T` `fact|inference`; `provenance_json J`; `payload_ref T?`; `created_at I` nonnegative milliseconds; `checkpoint_bytes I?` cached encoded size; `scope_move_held I` boolean default 0. Null payload ref is decoded as revision ID by history, but the SQL body join uses the stored ref (`apps/server/src/memory/store/StoreCodecs.ts:369-400`, `apps/server/src/memory/store/History.ts:199-211`).

`memory_payloads` (`apps/server/src/persistence/Migrations/098_Memory.ts:33-44`, `apps/server/src/persistence/Migrations/099_MemoryHubSync.ts:62`): `space T, payload_ref T` composite PK; `memory_id T` owner; `body_json J` payload; `dependencies_json J` dependency data (exact shape UNVERIFIED); `replaced_at I?`, `resolved_at I?`, `purge_eligible_after I?`, `revert_deadline I?` lifecycle times; `checkpoint_stage_id T?` staging identity.

### Deletion and binding

`memory_tombstones` (`apps/server/src/persistence/Migrations/098_Memory.ts:70-86`): `space T, memory_id T` PK; `delete_operation_id T`, `deleting_environment_id T`, `deleted_at I`; `suppressed_source_keys_json J`, `suppressed_content_json J`, `source_exclusions_json J`: arrays described below; `fragment_status T?` `accepted|rejected`; `fragment_operation_id T?`, `fragment_operation_digest T?`, `fragment_digest T?`, `fragment_keys I?`, `fragment_bytes I?` fragment receipt metadata (full semantics UNVERIFIED).

`memory_pending_forget_intents` (`apps/server/src/persistence/Migrations/098_Memory.ts:298-308`): `space T, memory_id T` PK; `operation_id T`; `requested_at_utc T` UTC string; `attempts I` 0..2147483647; `last_failure_code T?`; `operation_digest T?`; `submission_state T` `unsubmitted|uncertain|rejected`.

`memory_project_bindings` (`apps/server/src/persistence/Migrations/098_Memory.ts:222-231`): `memory_space_id T, environment_id T, project_id T` PK; `project_key_json J?` project key; `repository_key_json J?` repository key (exact structure UNVERIFIED); `version I` nonnegative; `updated_at I` update time.

### Suggestions and imports

`memory_save_suggestions` (`apps/server/src/persistence/Migrations/160_MemorySaveSuggestions.ts:10-26`): `id T PK`, `space T`, `origin_environment_id T`, `origin_thread_id T`, `text T`, `scope_json J`, `derived_json J` derived revision information (exact shape UNVERIFIED), `lineage_complete I` boolean, `reason T`, `forget_generation I`, `created_at I`, `expires_at I`, `state T` default `pending`, values `pending|accepting`; `attempt I` default 0; `accept_operation_id T?`. Suggestions expire after seven days (`packages/contracts/src/memorySuggestions.ts:6`, `apps/server/src/memory/MemorySaveSuggestions.ts:118-130`).

`memory_import_lineage` (`apps/server/src/persistence/Migrations/102_MemoryImportLineage.ts:5-13`): `space T, memory_id T, kind T, key T` composite PK; kind `sourceKey|content`; `record_json J` valid JSON lifetime evidence. The source-key and content records generated from a revision include both original and alias/fingerprint identities (`apps/server/src/memory/store/StoreCodecs.ts:337-363`).

`memory_import_receipts` (`apps/server/src/persistence/Migrations/098_Memory.ts:173-201`, `apps/server/src/persistence/Migrations/103_MemoryCheckpointAccounting.ts:15`): `receipt_id T PK`; `space T`, `environment_id T`; `record_kind T` `source|batch|item`; nullable `source_id T?`, `format T?`, `source_locator T?`, `source_item_key T?`, `parser_version T?`, `scope_json J?`; `accepted_source_fingerprint T?`, `accepted_content_fingerprints_json J?`, `observed_rejected_fingerprint T?`; `memory_id T?`, `accepted_revision_id T?`, `batch_operation_id T?`, `request_digest T?`, `completed_items_json J?`, `outcome T?`, `issue T?`; `observed_at_utc T` UTC text; `suppressed I` boolean default 0; `source_aliases_json J?`, `registration_json J?`, `result_ref T?`. Batch operation is present exactly for batch rows; source rows require source ID and no item key; item rows require both. Registration and batch codec structures are in `apps/server/src/memory/store/StoreCodecs.ts:90-155`; `result_ref` semantics UNVERIFIED.

### Thread lineage, marks and policy

`memory_thread_lineages` (`apps/server/src/persistence/Migrations/159_MemoryThreadLineage.ts:31-38`): `environment_id T, thread_id T` PK; `space T`; `state T` `tracked|unknown|overflow`; `count I` 0..1000. The ordered members are in `memory_thread_lineage_revisions`: `environment_id T, thread_id T, ordinal I` PK, `revision_id T`; unique environment/thread/revision, FK to lineage (`apps/server/src/persistence/Migrations/159_MemoryThreadLineage.ts:39-50`). Export both tables, not the count alone.

`memory_origins` (`apps/server/src/persistence/Migrations/159_MemoryThreadLineage.ts:57-65`, `apps/server/src/persistence/Migrations/164_MemoryOriginCatchup.ts:6-21`): `space T, memory_id T` PK; `environment_id T, thread_id T` origin; `origin_sequence I` default 0, catch-up order; positive values unique per space.

`memory_revision_marks` (`apps/server/src/persistence/Migrations/159_MemoryThreadLineage.ts:51-56`): `space T, revision_id T` PK, `provenance T` constrained to `unverified`. This extra table is essential to the requested provenance export. Absence of a mark means **no unverified mark**, not independent verification (`apps/server/src/memory/MemoryViewProjection.ts:17-31`). Also retain raw provenance's optional `unverified`.

`turn_memory_receipts` (`apps/server/src/persistence/Migrations/185_TurnMemoryReceipts.ts:6-12`): `id I PK`, `thread_id T`, `run_id T`, `space T`, `kind T` `automatic|recall`, `query_digest T?`, `refs_json J` opaque references (exact shape UNVERIFIED). Query text belongs to transcript; thread deletion deletes receipts (`apps/server/src/persistence/Migrations/185_TurnMemoryReceipts.ts:6-21`). Related failure rows live in `turn_memory_receipt_failures` with PK `(thread_id,run_id,space)` (`apps/server/src/persistence/Migrations/185_TurnMemoryReceipts.ts:13-16`).

`conversation_memory_policy` (`apps/server/src/persistence/Migrations/186_ConversationMemoryPolicy.ts:6-12`): `generation I PK`, `after_sequence I` event boundary, `enabled I` boolean. `conversation_memory_excluded_messages` (`apps/server/src/persistence/Migrations/187_ConversationMemoryExcludedMessages.ts:11-17,23-35`): `thread_id T, message_id T` PK, WITHOUT ROWID; records paused message identities, removed on thread deletion. The migration also adds `channel_inbox.conversation_memory_enabled I NOT NULL DEFAULT 1` (`apps/server/src/persistence/Migrations/186_ConversationMemoryPolicy.ts:15-19`).

## Encodings

Scope and project-key JSON, verbatim type alternatives (`packages/contracts/src/memory.ts:150-165`; `packages/contracts/src/environment.ts:444-448`):

```text
{kind:"user"}
{kind:"project", projectKey:{kind:"repository", groupingKey:string}|{kind:"explicit", sharedProjectId:string}}
{kind:"thread", thread:{environmentId, threadId}, projectKey?:MemoryProjectKey}
```

Lookup key encoding, verbatim (`apps/server/src/memory/store/StoreCodecs.ts:319-325`):

```ts
if (scope.kind === "user") return "user";
if (scope.kind === "thread")
  return `thread:${scope.thread.environmentId.length}:${scope.thread.environmentId}:${scope.thread.threadId}`;
return scope.projectKey.kind === "repository"
  ? `repository:${scope.projectKey.groupingKey}`
  : `explicit:${scope.projectKey.sharedProjectId}`;
```

`body_json` is `{text,evidence,derivedFromMemoryRevisions}`. Evidence entries are `{origin,sourceThread?,watermark?,messageIds,importSourceId?}`, origin `user|thread|import|model`; thread evidence requires thread and watermark, import requires source ID. A watermark is `{fromEventId,toEventId,throughSequence}` (`packages/contracts/src/memory.ts:277-282,321-334,363-371`).

Provenance JSON has required `environmentId`, optional `unverified:true`, `originThreadId`, `upsertRequestDigest`, `providerInstanceId`, `provider`, `requestedModelSelection`, `effectiveModel`, `sourceThread`, `sourceWatermark`, `importSource`. Source thread requires watermark; model selection requires matching provider instance, provider, effective model (`packages/contracts/src/memory.ts:336-361`). `importSource` has `sourceId,format,parserVersion,sourceLocator,sourceItemKey,sourceFingerprint,contentFingerprint,sourceAliases,acceptedContentFingerprints,commitOid?`; locator is a canonical **string**, disallows absolute Unix and Windows paths, not a JSON object (`packages/contracts/src/memory.ts:305-318`).

Tombstone JSON arrays contain source keys `{environmentId,sourceId,sourceItemKey}`, content suppressions `{scope,assertionKind,contentFingerprint}`, and source exclusions `{sourceThread,sourceWatermark,messageIds}` (`packages/contracts/src/memory.ts:284-303,395-410`). Preserve all three even if payload has been deleted.

## Export SQL

The following is proposed exact SQLite SQL for extraction, not a claim that v1 itself has an exporter. Run all statements in the same read snapshot. It selects every active projection including held ones; use the separate audit query for non-active and missing-payload cases. `item_json.revision.revisionId` identifies the projected revision; joining every head would duplicate rows and can misrepresent conflicts. v1 reads the selected body through item `payload_ref` (`apps/server/src/memory/store/CoreReads.ts:162-205`); its projection contains revision metadata (`apps/server/src/memory/store/StoreCodecs.ts:263-275`).

```sql
BEGIN;
SELECT i.space, i.memory_id, i.status, i.scope_json, i.scope_key, i.heads_json,
       json_extract(i.scope_json,'$.projectKey') AS project_key_json,
       json_extract(i.scope_json,'$.thread.environmentId') AS scope_environment_id,
       json_extract(i.scope_json,'$.thread.threadId') AS scope_thread_id,
       i.item_json, i.availability_json, i.payload_ref,
       json_extract(p.body_json,'$.text') AS current_text, p.body_json,
       r.revision_id, r.operation_id, r.assertion_kind, r.provenance_json,
       r.created_at AS current_revision_created_at_ms,
       json_extract(r.provenance_json,'$.sourceThread.environmentId') AS source_environment_id,
       json_extract(r.provenance_json,'$.sourceThread.threadId') AS source_thread_id,
       json_extract(r.provenance_json,'$.sourceWatermark') AS source_watermark_json,
       o.environment_id AS origin_environment_id, o.thread_id AS origin_thread_id,
       m.provenance AS revision_mark,
       (SELECT min(created_at) FROM memory_revisions h
        WHERE h.space=i.space AND h.memory_id=i.memory_id) AS earliest_retained_revision_ms,
       (SELECT max(created_at) FROM memory_revisions h
        WHERE h.space=i.space AND h.memory_id=i.memory_id) AS latest_retained_revision_ms,
       EXISTS(SELECT 1 FROM memory_tombstones t WHERE t.space=i.space AND t.memory_id=i.memory_id) AS has_tombstone,
       EXISTS(SELECT 1 FROM memory_pending_forget_intents f WHERE f.space=i.space AND f.memory_id=i.memory_id) AS has_pending_forget
FROM memory_items i
LEFT JOIN memory_payloads p ON p.space=i.space AND p.payload_ref=i.payload_ref
LEFT JOIN memory_revisions r ON r.space=i.space AND r.memory_id=i.memory_id
  AND r.revision_id=json_extract(i.item_json,'$.revision.revisionId')
LEFT JOIN memory_origins o ON o.space=i.space AND o.memory_id=i.memory_id
LEFT JOIN memory_revision_marks m ON m.space=r.space AND m.revision_id=r.revision_id
WHERE i.status='active'
ORDER BY i.space,i.memory_id;

-- Retained revision history for all items; NULL bodies can mean missing/purged.
SELECT r.*, p.body_json, p.dependencies_json, p.replaced_at, p.resolved_at,
       p.purge_eligible_after, p.revert_deadline, m.provenance AS revision_mark,
       o.environment_id AS origin_environment_id, o.thread_id AS origin_thread_id
FROM memory_revisions r
LEFT JOIN memory_payloads p ON p.space=r.space AND p.payload_ref=r.payload_ref
LEFT JOIN memory_revision_marks m ON m.space=r.space AND m.revision_id=r.revision_id
LEFT JOIN memory_origins o ON o.space=r.space AND o.memory_id=r.memory_id
ORDER BY r.space,r.memory_id,r.rowid;

SELECT * FROM memory_tombstones ORDER BY space,memory_id;
SELECT * FROM memory_pending_forget_intents ORDER BY space,memory_id;
SELECT * FROM memory_items WHERE status <> 'active' OR payload_ref IS NULL
   OR NOT EXISTS (SELECT 1 FROM memory_payloads p WHERE p.space=memory_items.space AND p.payload_ref=memory_items.payload_ref)
 ORDER BY space,memory_id;
SELECT * FROM memory_project_bindings ORDER BY memory_space_id,environment_id,project_id;
SELECT * FROM memory_save_suggestions ORDER BY space,id;
SELECT * FROM memory_import_lineage ORDER BY space,memory_id,kind,key;
SELECT * FROM memory_import_receipts ORDER BY receipt_id;
SELECT * FROM memory_thread_lineages ORDER BY environment_id,thread_id;
SELECT * FROM memory_thread_lineage_revisions ORDER BY environment_id,thread_id,ordinal;
SELECT * FROM memory_origins ORDER BY space,memory_id;
SELECT * FROM memory_revision_marks ORDER BY space,revision_id;
SELECT * FROM turn_memory_receipts ORDER BY id;
SELECT * FROM turn_memory_receipt_failures ORDER BY thread_id,run_id,space;
SELECT * FROM conversation_memory_policy ORDER BY generation;
SELECT * FROM conversation_memory_excluded_messages ORDER BY thread_id,message_id;
COMMIT;
```

`created_at` and `updated_at` on the item itself: **UNVERIFIED / no such columns in `memory_items`**. The two aggregate times above are explicitly earliest/latest *retained revision* timestamps, not authoritative item creation/update times; compaction can remove history (`apps/server/src/memory/store/CoreReads.ts:121-150`). Revision times are epoch milliseconds converted to ISO UTC by v1 (`apps/server/src/memory/store/StoreCodecs.ts:366-367,380-390`). Source watermark supplies event IDs and sequence, not source timestamps; source message timestamps require transcript lookup, **UNVERIFIED**. `memory_project_bindings.updated_at` is binding update time, not item update time.

Raw history SQL above deliberately exposes retained bodies for migration; v1's user-facing history only includes bodies when local exposure is visible and `scope_move_held=0`, and lists by rowid (`apps/server/src/memory/store/History.ts:213-217,247-255,276-285`). If active payload is absent, v1 treats it as blocked/source-invalidated rather than a valid text item (`apps/server/src/memory/store/CoreReads.ts:174-205`). Raw SQL output must not be mistaken for authorized display or injection.

## Port notes

- Preserve scope and distinct project identities, revision DAG and current head selection, origin and revision marks, local availability, source watermark and import provenance. Missing unverified mark is not a positive verification result. Preserve pending forget and tombstone suppression data to prevent resurrection; preserve paused message exclusions and lineage members.
- Payloads and revisions can be missing or compacted; exported history is retained history, not necessarily complete history. Exact-copy imported revisions can share a parent's payload (`packages/contracts/src/memory.ts:373-392`). Export cannot invent missing text or timestamps.
- Markdown layout and derived indexes may change, but replacing transactional deletion, visibility gates, concurrent snapshot guarantees or provenance with plain text alone needs an explicit design. The database fields are not by themselves proof the file port supplies those guarantees.
- Open / UNVERIFIED: full `dependencies_json`, binding repository key, receipt refs and fragment encodings; authoritative creation/update and source-message timestamps; complete conflict/resolution/revert/receipt and compaction-state migration; actual execution on a migrated database and schema introspection. For full fidelity also inspect `memory_identity_ledger`, `memory_conflicts`, `memory_resolutions`, `memory_compact_receipts`, and outbox/inbox before claiming a complete migration (`apps/server/src/persistence/Migrations/098_Memory.ts:87-159,239-258`, `apps/server/src/memory/store/History.ts:247-266`).
