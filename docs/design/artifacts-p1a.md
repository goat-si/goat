# GOAT Artifacts P1-A: private local text artifact store

Status: design for lane ART-A (branch `goat2_artifacts_p1a_store`). Source: the Artifacts PRD
(`prd-src/artifacts/`, `000_prd.md` section 5 "P1-A" plus the round-2 patch of 2026-12-07, and
`70_g7_storage_persistence_offline.md` section 4.1). This page is the contract P1-B..P1-D build on.

## 1. Scope

P1-A adds a private, local-only host store for bounded UTF-8 text artifacts and nothing a person or
an agent can reach yet: no UI, no MCP tool, no sharing, no Pen 2 serving, no attachment or transfer
type. It ships behind the host switch `artifacts_store_enabled` (off), per PART1 rule 6 (split
features ship behind a switch until the last piece lands).

| Piece | Where |
|---|---|
| Wire and disk types | `crates/goat2-contracts/src/artifact.rs` (TS exported to `packages/contracts-rs`) |
| Store | `crates/goat2-host-store/src/artifacts/` (`mod.rs`, `sqlite.rs`, `blobs.rs`, `diff.rs`, `recovery.rs`, `disk.rs`, tests) |
| Switch and wiring | `goat2-host-core` `HostOptions::artifacts_store_enabled`, env `GOAT2_ARTIFACTS_STORE=1`; host test `crates/goat2-host/tests/artifacts_store_switch.rs` |

`goat2-host-store` is layer 1 (`scripts/check-layers.py`); the store adds only external crates
(`rusqlite`, `zstd`, `sha2`, `uuid`, `thiserror`, `libc` on Unix, `windows-sys` on Windows).
GOAT 1 has no durable artifact store (its `html.render` pages are thread blobs and
`ChannelBotArtifacts.ts` reads bot folders), so this is written new; the hardened SQLite opener
follows GOAT 2's `goat2-host-gateway` `gateway/store.rs`.

## 2. Lane AT name split (Checkpoint 1, confirmed 2026-12-07)

Confirmed by lane AT in thread `thr_9d2c590ab2f94281bed3d29c6a4b80f9` (mac-studio):

| Owner | Owns |
|---|---|
| Lane AT (`goat2_agent_attachments`) | message attachments (`attachments` on thread.send/launch/start, task.create, origin.report; `AttachmentUploads`), `goat2-host-assets` `agent_files::admit`, MCP `artifact.pull` / `artifact.push` over `remote_dispatch.artifacts/1` (peer bodies `ArtifactOpen/Read/PutBegin/PutChunk`, args `ArtifactPullArgs/ArtifactPushArgs`), files in `<data>/threads/<thread>/artifacts/<name>`, catalog file `catalog/artifact_transfer.json`, host module `mcp/artifact_transfer.rs`. |
| Durable Artifacts (this lane, then P1-B on) | the `<data>/artifacts/` store, `goat2-contracts` `artifact.rs`, later MCP `artifact.{create,update,read,list,delete,promote}` (P1-B, `catalog/artifact.json`, `mcp/artifacts.rs`) and `artifact.{share,unshare}` (P2). |

AT adds nothing named `artifact*` to `goat2-contracts`, so the names below do not collide.
P1-A does not touch `agent_files.rs` or any per-thread `artifacts/` folder.

## 3. Contracts (`goat2-contracts::artifact`)

- `ARTIFACT_SCHEMA_VERSION: u32 = 1`: the store schema marker (also the SQLite `user_version`).
- `ArtifactId` (`art_<32 hex>`), `ArtifactVersionId` (`artv_<32 hex>`): `string_id!` newtypes.
- `ArtifactKind` (open enum): `html | markdown | svg | mermaid | chart_json | code`.
- `ArtifactStatus` (open enum): `active` (later phases add values; older readers keep `Unknown`).
- `ArtifactCapabilities { ai, storage, offlineSnapshot, share }`, all `false` by default.
- `ArtifactChange` (open enum): `create | patch | replace` (how a version was made).
- `ArtifactRecord { artifactId, title, kind, status, projectId?, threadId?, latestVersion,
  latestVersionId, capabilities, createdAtMs, updatedAtMs }`.
- `ArtifactVersionRecord { artifactId, version, versionId, contentSha256, rawBytes, storedBytes,
  pinned, change, createdAtMs }`.
- `ArtifactReference { artifactId, version? }`: a pointer later phases embed (no version = latest).
- `ArtifactErrorCode` (open enum): the stable codes in section 8.
- Limit constants (section 6) as `pub const`.

All additive: no existing type changes. Title: 1..=200 characters after trimming, no control characters.

## 4. Disk layout

```text
<dataDir>/artifacts/                 0o700
  store.lock                          exclusive advisory lock: one process owns the store
  artifacts.sqlite (+ -wal, -shm)     0o600, WAL, synchronous=FULL, auto_vacuum=INCREMENTAL
  blobs/tmp/<intentId>.tmp            in-flight writes only
  blobs/sha256/<ab>/<cd>/<sha>.zst    0o600, immutable, zstd of the raw UTF-8 text
```

`<sha>` is the SHA-256 of the raw UTF-8 text, so identical text dedups across artifacts and
versions. The opener follows the gateway store: symlink refusal on the database and sidecars,
`0o600` files, `0o700` directories, value-free errors.

Tables (schema 1):

```sql
artifacts(artifact_id PK, title, kind, status, project_id NULL, thread_id NULL,
          latest_version, latest_version_id, capabilities_json, created_at_ms, updated_at_ms)
artifact_versions(artifact_id, version, version_id UNIQUE, blob_sha256, raw_bytes, stored_bytes,
          pinned, hold_count, change, created_at_ms, PRIMARY KEY(artifact_id, version))
blobs(blob_sha256 PK, stored_bytes, raw_bytes, ref_count, created_at_ms)
pending_blob_writes(intent_id PK, blob_sha256, stored_bytes, writes_file, created_at_ms)
request_ledger(host_id, caller_scope, op_kind, client_request_id, payload_sha256, result_json,
          created_at_ms, last_used_at_ms, PRIMARY KEY(host_id, caller_scope, op_kind, client_request_id))
```

`hold_count` stands for later share and snapshot holds (P2, P4); P1-A never sets it outside tests.

## 5. Write protocol

Every create and update runs these steps. Only steps 5 and 6 put blob bytes on disk; a failure
before step 5 leaves 0 bytes written.

1. Take a write permit (8 host-wide; the 9th concurrent write gets `busy` at once).
2. Validate (UTF-8, raw <= 1 MiB, title, ids). Check the request ledger (section 7). For a patch,
   read the text of `expectedVersion` (not latest -> `version_conflict`) and apply the exact
   `oldText -> newText` replacement in memory: no match -> `patch_not_found`, more than one
   match -> `patch_ambiguous`. Hash and compress the new text in memory.
3. Free-space floor: the data volume must have >= 512 MiB available, else `disk_space_low`
   (fail closed when free space cannot be read).
4. Transaction A (`BEGIN IMMEDIATE`): recheck the ledger and `expectedVersion`; for create, recheck
   the 2,000 artifact cap. If `blobs` already holds the hash (dedup), insert an intent with
   `stored_bytes = 0, writes_file = 0`; otherwise check the logical quota
   (committed + reserved + this blob <= 2 GiB, else `quota_exceeded`) and insert an intent with the
   compressed size. Commit. The intent is the quota reservation and also pins the hash against GC.
5. If `writes_file`: write `blobs/tmp/<intentId>.tmp` (create-new, `0o600`), `fsync`, rename to
   `blobs/sha256/<ab>/<cd>/<sha>.zst`, `fsync` the directory (Unix). A final file that already
   exists belongs to another live writer or a committed blob with the same content: keep it and
   drop the tmp file.
6. Transaction B (`BEGIN IMMEDIATE`): recheck the ledger, `expectedVersion` and (create) the artifact
   cap. Insert or bump the `blobs` row (`ref_count + 1`), insert the version row, update the
   artifact, apply retention (section 6), write the ledger row, delete the intent. Commit.
   Of two writers with the same `expectedVersion`, exactly one passes this recheck.
7. After commit, GC blobs whose `ref_count` reached 0 (below).

Abort path (a recheck in step 6 fails, or any error after step 4): in one `BEGIN IMMEDIATE`
transaction delete the intent and, if no `blobs` row and no other intent names the hash, unlink
the final file and the tmp file; then commit. The unlink runs inside the transaction, so a crash
leaves the intent (released at startup) and never a committed row without its file.

GC of a blob with `ref_count = 0`: under the exclusive blob gate (below) and in one
`BEGIN IMMEDIATE` transaction, skip it if any intent names the hash, else unlink the file
(already missing is fine) and delete the row. If the unlink fails (a Windows sharing violation) the
row stays, its bytes stay counted, and the next write or startup retries.

Readers take a read permit (16 host-wide), then hold the shared blob gate while they look up the
version row and read the compressed bytes; GC unlinks only while holding the gate exclusively. A
reader therefore either sees no row (not found) or reads the file before GC can remove it.
Decoding happens after the gate is released.

### Startup recovery

At open, with `store.lock` held (no other writer can exist):

1. Delete every file in `blobs/tmp/`.
2. For every `pending_blob_writes` row: if no `blobs` row and no other intent names its hash,
   unlink the final file; delete the intent (one transaction per intent, unlink inside it). Its
   reserved quota is released with it.
3. Delete files under `blobs/sha256/` whose name is a well-formed hash with no `blobs` row
   (orphans, e.g. a crash after rename before commit). A committed or deduplicated blob always has
   a row and is never unlinked. Files with other names are left alone and counted.
4. GC every `ref_count = 0` row.
5. Recompute `ref_count` from `artifact_versions` and repair mismatches.

Each step is idempotent, so a crash during recovery is finished by the next open. The open returns
a `RecoveryReport` with the counts.

## 6. Limits and quotas (logical, with units)

| Limit | Value | Unit and rule |
|---|---|---|
| Inline text | 1 MiB | uncompressed UTF-8 bytes per version (`too_large`) |
| Decode guard | 25 MiB | uncompressed bytes a streaming zstd decode may produce; it stops before growing its buffer past the cap (`decode_limit_exceeded`); zstd window capped at 2^23 |
| Artifacts | 2,000 | active artifact rows per host (`artifact_limit_exceeded`) |
| Host quota | 500 MiB soft / 2 GiB hard | logical compressed stored blob bytes: committed `blobs` rows (deduplicated: a shared blob counts once; pinned blobs and `ref_count = 0` rows awaiting unlink count) plus active reservations. SQLite, WAL and filesystem block overhead are excluded. Hard: `quota_exceeded`; soft: `ArtifactUsage.soft_limit_exceeded` |
| Free space | 512 MiB | available bytes on the data volume before a write (`disk_space_low`) |
| Concurrency | 8 writes / 16 reads | in-process permits per host; over the limit -> `busy` (retryable) |
| Versions | 50 rolling + 25 pinned | per artifact (below) |
| Request ledger | 24 h or 10,000 entries | least recently used evicted first (section 7) |

Totals are derived from durable rows inside the same transaction that changes them, so there is no
separate counter that can drift, and they are exact after a restart. Reservations of a crashed
writer stay counted until recovery releases them.

WAL: `PRAGMA journal_size_limit = 64 MiB` is a target the WAL is truncated to after a checkpoint
resets it. It is not a live-WAL cap: a long reader can block a checkpoint, and the WAL can grow past
it until the reader finishes. The store runs `wal_checkpoint(PASSIVE)` then a non-blocking
`wal_checkpoint(TRUNCATE)` plus `incremental_vacuum(256)` every 64 writes and at open;
`maintain()` reports whether the checkpoint was blocked. SQLite size is bounded by row caps (2,000
artifacts, 75 versions each plus holds, 10,000 ledger rows), not by the byte quota.

Retention per artifact: a version is rolling when it is neither pinned nor held. After a write, the
oldest rolling versions beyond 50 are pruned (the latest version is always kept). Pinned and held
versions are never auto-pruned and do not count toward the 50. At most 25 versions may be pinned:
the 26th pin fails with `pinned_version_limit_exceeded` and changes nothing. Pinning has no host
surface in P1-A; the store exposes `pin_version` / `unpin_version` for P1-B and tests. A write is
therefore never refused for retention: when every older version is pinned or held, the new version
is the only rolling one.

## 7. Idempotency (`clientRequestId`)

Key: `(hostId, callerScope, opKind, clientRequestId)`. `hostId` is the requesting host (local
calls pass the store's own host id), `callerScope` the caller (a thread id, `owner`, ...), `opKind`
`create` or `update`. `clientRequestId` is 1..=128 characters of `[A-Za-z0-9._:-]` and optional.

The ledger stores `payload_sha256`: SHA-256 over a canonical encoding of every input field (for
update: artifact id, expected version and the edit; text by its hash). Same key and payload: the
original result (artifact and version records as committed) comes back with `replayed = true`,
even if newer versions exist or that version was pruned since. Same key, different payload:
`idempotency_conflict`. The ledger is checked before `expectedVersion`, so a retry of a committed
update with its now stale version replays. Only committed writes are recorded, so a failed request
can be retried with the same key. Entries live 24 h; past 10,000 entries the least recently used go.

## 8. Errors

`invalid_request`, `not_found`, `version_conflict`, `patch_not_found`, `patch_ambiguous`,
`idempotency_conflict`, `too_large`, `artifact_limit_exceeded`, `quota_exceeded`,
`pinned_version_limit_exceeded`, `disk_space_low`, `busy`, `decode_limit_exceeded`,
`corrupt`, `schema_too_new`, `locked`, `io_error`, `sqlite_error`. Messages are value-free
(no artifact text, titles or content paths).

## 9. Thread detach, migration, disable path

- `detach_thread(threadId)` sets `thread_id = NULL` on that thread's artifacts and keeps everything
  else. The host calls it when a thread is deleted permanently, only with the switch on.
- Migration is forward-only by `user_version`, each step in one transaction. A database newer than
  this build (`user_version > ARTIFACT_SCHEMA_VERSION`) is refused with `schema_too_new` and left
  untouched.
- Disable path: with the switch off the host never opens or creates `<dataDir>/artifacts`; data
  written while it was on stays on disk untouched and is used again when it is turned back on. If
  the store fails to open (locked, too new, I/O), the host logs a value-free warning and runs
  without the store.

## 10. Switch

`HostOptions::artifacts_store_enabled: Option<bool>`; `None` reads `GOAT2_ARTIFACTS_STORE` (on only
when `1`), read once when the host is made. P1-A advertises no capability string to clients
(there is nothing to call yet); P1-B adds `artifacts/1` together with its MCP tools.

## 11. Tests (acceptance map)

| Acceptance | Test |
|---|---|
| create / read / update(patch, replace) | store unit tests |
| stale `expectedVersion` | `version_conflict`, nothing written |
| missing / ambiguous `oldText` | `patch_not_found` / `patch_ambiguous`, blob dir and quota unchanged |
| duplicate `clientRequestId` | replay returns the original; different payload -> `idempotency_conflict`; 24 h and LRU eviction |
| concurrent same-`expectedVersion` writers | N threads, exactly one commits, the others get `version_conflict`, no leftover bytes |
| two writers sharing a hash | both commit (different artifacts), one blob counted once; one aborting keeps the other's blob |
| crash points | in-process fail points (before tmp, before rename, after rename before commit, after commit before GC, dedup conflict rollback) and child-process crashes (`std::process::exit` at the fail point) after rename and during recovery; reopen -> exact totals equal the sum of blob files on disk |
| decompression bomb | a crafted blob expanding past 25 MiB -> `decode_limit_exceeded` |
| caps fail closed and survive restart | 1 MiB, 2,000 artifacts and 2 GiB (lowered limits in tests), 25 pins, free-space floor; reopen and retry |
| WAL | a blocked checkpoint (open reader) keeps writes working and reports blocked; after release the WAL truncates |
| migration / disable | too-new schema refused and untouched; switch off creates nothing |
| switch | host-handler test: off -> no store and no directory; on -> store opened, recovery ran, `0o600` database; detach on permanent delete |

Crash and concurrency tests get a 50-run proof under CPU load on lidge (Linux); macOS (mac-studio
or macmini) and Windows (PC1) run the store tests after merge.

