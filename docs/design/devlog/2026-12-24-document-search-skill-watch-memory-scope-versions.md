# Document text in search, live skill catalog, memory scope versions (P1-16, W3-L4)

## Goal

1. Searching threads also finds the text inside PDF, DOCX, XLSX and PPTX files a thread carries: a
   file attached to a message, or a file under the thread's folder that a message names.
2. The skill catalog reloads by itself when a skill file is added, edited or removed, and listing an
   unchanged catalog no longer reads and hashes every `SKILL.md`.
3. Receiving the same memory snapshot again changes nothing on disk and rebuilds no index.

## Baseline & Audit Evidence

Baseline `9c54699583` (2026-12-24). Inferred from reading the code:

- `crates/goat2-host-search/src/search/mod.rs` `ops_of` indexes message text only.
  `InputAccepted.attachments` is ignored. The attachment bytes are thread blobs
  (`ChatAttachment.blob`), readable through `ThreadStore::read_blob_bounded`.
- `crates/goat2-host-skills/src/skills/mod.rs` `list_unified_for` reads every root on every call, and
  for each skill reads up to 128 KiB, hashes it and resolves three real paths.
- `crates/goat2-memory/src/store_snapshot.rs` `apply_snapshot_chunk` applied a second time: an equal
  last-write-wins stamp ignores the page, but every conflict page is written again, the full-text
  index is rebuilt, and `crates/goat2-host-memory/src/memory/service/sync.rs` then marks vectors stale.

## Decisions

### D1. Document text (goat2-host-search, `search/documents/`)

- **Process.** `goat2-host --document-text-worker <pdf|docx|xlsx|pptx>`, one short process per
  document, the same self-exec shape as the embedding and speech workers. It gets the document as
  its stdin (an already open file, or a sealed payload file for a blob), never a path, and answers
  one JSON header line and the text on stdout. The environment is empty and the folder is the root.
- **Memory.** Every reader is bounded by counts (table below). On top of that the worker limits
  itself before it reads a byte: `RLIMIT_AS` on Linux, a process memory limit through a job object
  on Windows, a resident-size watchdog on macOS (which does not enforce `RLIMIT_AS`). Unix also
  gets `RLIMIT_CPU`, `RLIMIT_CORE 0` and `RLIMIT_FSIZE 0`. The host kills the worker at its deadline
  and when the host stops.
- **Limits.** Input 32 MiB. Zip: 10,000 entries, 32 MiB per part, 64 MiB in all, ratio 200:1 once a
  part is past 1 MiB, no encrypted entries. XML: 64 KiB per tag, no DTD. PDF: 1,000 pages. XLSX: 256
  sheets, 200,000 cells. PPTX: 1,000 slides. Text: 256 KiB of UTF-8, cut on a character boundary.
- **PDF reader.** `goat2-host-screen/src/direct_cdp/pdf_text` already reads PDF text within bounds,
  but it is private to that crate, which another lane owns. This lane takes a copy under
  `documents/pdf`. Moving both to one shared crate is an open gap.
- **Index.** Text goes into tables of its own with the shape of the message tables (`document_text`,
  `document_search`, `document_pairs`), in pieces of at most 16,000 characters that repeat 200, under
  the message that carries the file and with its time. One query reads either set, each with its own
  limits (2,000 messages, 200 pieces), so a long document never hides an older message. A message
  and its files give one hit, the message's own text first at an equal match. The snippet starts
  with the file name. Neighbouring messages are those of the carrying message.
- **Queue.** `documents` in `search.sqlite` (created in place, no schema bump) holds one row per file
  and message: waiting for delivery, to read, in the index, no text. It is written in the
  transaction that writes the message. Row ids are never used twice, so text that comes back after a
  purge, delete, rebuild or backfill replaced its row is dropped. An attempt is counted before it
  starts, two at most; one the host's stop interrupted does not count. All documents together keep
  at most 256 MiB of text.
- **Time slicing.** One thread (`search-documents`) reads one document at a time at background
  priority, pauses while the load gate says no, and sleeps on a condition variable when there is
  nothing to do. It starts and ends with `SearchingStore`, so a host without a client reads documents
  too. The indexer thread, which searches wait for, never extracts.
- **Files named in messages.** At most 16 per message. The path must resolve inside the thread's
  folder: the real path has to start with the real folder, and on Unix each component is then opened
  with `O_NOFOLLOW` from the folder's descriptor, so a link swapped in later is refused. A thread
  that runs in the home folder, above it, or in `/` has no project folder, so no named file is read.
- **Existing indexes.** One pass over the threads already indexed queues their documents, newest
  first, under the same load gate, recorded in `meta` when it ends.

### D2. Skill catalog (goat2-host-skills)

- `GlobalSkills` keeps the parsed skills of each root (`catalog.rs`, at most 128 roots). A listing
  takes a root from memory only when the root's real path and, per folder, device, inode, size, mtime
  and ctime of the link, the folder and `SKILL.md` still match, and none of these times is within two
  seconds of the read (two writes in one clock tick look the same). Windows has no change time in the
  standard library, so there every listing reads the files, as before. Merging, disabled names and
  plugin discovery run per call. Turn text is read when the turn is made and never changes after.
- `catalog_watch.rs` watches the roots, their parents and their skill folders, each non-recursively.
  After 250 ms of quiet, at most 2 s after the first event, it reads the changed roots again and
  tells the listeners. Read events are ignored: a reload opens the files itself. With no events the
  thread blocks in `recv()` with no timeout.
- A folder is watched only when its real path is inside the root's real path, and the root's inside
  its confinement folder. At most 512 folders. On Windows workspace roots are not watched, because a
  watched folder cannot be deleted at once. Everything not watched is seen by the next listing.
- The provider rows hold their own copy of the skills. `Providers::reload_host_skills`
  (goat2-host-engines) lists only the skills again and publishes the rows if one changed; it starts
  no provider process.

### D3. Memory `CommittedScopeVersions` (goat2-host-memory)

- `.sync/committed_scope_versions.json`: per scope (the rules pages, a page with its parts, a bot, a
  thread, the episodic log, the conflict copies) and file, the hash of the content received and of
  the file after the commit, and `scope_version`, the hash over them. Names are kept as hashes.
- Before a snapshot chunk is applied, under the store lock, a scope is left out when both hashes
  match and the store's records agree: a conflict copy is equal, every episodic record is there, an
  ordinary page has a last-write-wins record that is not older. When nothing is left, no new forget
  line came, the version vector covers the snapshot and no rebuild is owed, the store is not called.
- Only a file the store really holds is recorded, so a refused one (size, budget, secret) is offered
  again. A new forget line applies its whole chunk and clears all versions.
- The file is replaced atomically with fsync, before the store is called (rebuild owed) and after.
  A crash in between, an unreadable file or a wrong `scope_version` costs only the shortcut. The
  sync database can lose its last writes in a power loss, which is why its records are asked too.
- Tombstone acknowledgements are saved only when they changed.
- Dreaming and local edits already skip a write whose content hash is unchanged
  (`apply_family_writes`), and remote ops are skipped by sequence number, so snapshots were the only
  repeated path that rewrote files.

### D4. Wiring outside the three crates

`crates/goat2-host/src/main.rs` gets the worker flag and its registration (the composition root is
the only place a self-exec worker can start), `crates/goat2-host/src/server.rs` the listener that
reloads the provider rows, and `crates/goat2-host-engines/src/providers/host_skills.rs` that reload.
The coordinator approved these three places. Nothing in `crates/goat2-host-core/src` changes.

### D5. Plan audit

An independent review of the first plan found no P0 and ten P1, all adopted: row identity at commit,
separate limits for document hits, where the document thread starts, read events of the watcher,
writes within one clock tick, the provider rows, conflict and episodic files without a stamp, refused
files, the sync database after a power loss, and writes of the acknowledgement file.

## Acceptance

| # | Check | How |
|---|---|---|
| A1 | A phrase inside an attached or named document of each format finds the thread | store + index + real worker process test |
| A2 | Zip bomb, too many entries, DTD, encrypted, oversize, truncated file end refused, host alive | worker tests |
| A3 | A hung worker is killed at the deadline and at shutdown; memory limit holds | process tests (Linux) |
| A4 | A link out of the project folder is refused, also one swapped in after the check | unit test |
| A5 | Cancelled input, deleted thread, rebuild leave no document rows | index tests |
| A6 | Add, edit, remove of a skill reloads the catalog without a listing; idle thread takes no wakeups | watcher tests |
| A7 | Second identical snapshot: no file written, no rebuild; local edit, new forget, crash marker: applied | service tests |

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/e2dea42c` | W3-L4 | this entry | in progress (2026-12-24) |

## Verification Proofs

In progress.

## Open Gaps

In progress.
