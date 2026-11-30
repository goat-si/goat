# Lane MEM: memory as files (roadmap track M)

Owner brief 2026-12-01 (Jun). Lead: Claude Opus 5.5 on macmini; implementation, tests, research and reviews go to
`gpt-6.1-terra` subagents with disjoint file sets. Branch `goat2_memory_files`. Heavy Linux gates on lidge, macOS
post-merge on macbookpro2, never pen-linux.

Sources: PRD `prd-src/memory.md`, `injection.md`, `roadmap.md` "M. 메모리 파일화", Paper MEM1-MEM3; GOAT 1 at
`916b5ccc1b2` `apps/server/src/memory/**`, `packages/provider-core/src/server/memoryContext.ts`,
`docs/internals/memory-storage.md`. v1 research notes (with `file:line`) live next to this file in `docs/lanes/mem/`.

## Owner decisions (2026-12-01)

- Start now.
- Keep the automatic summary of ordinary finished threads, as GOAT 1 does, but run it in the nightly consolidation job,
  outside the main thread (replaces `MemoryWorker.catchUp`).
- Forget erases the old content from file history too.
- Size caps: L1 about 8 KB, a topic page about 64 KB. A write over the cap is refused with "shorten and retry"
  (PRD injection.md: never trim silently).
- Out of scope until the bot redesign (Part 7, Jun): merging bot notes (`bots/<botId>/MEMORY.md`) and removing Notes.
  Bot code is not touched.

## Design (lane proposal; rows sent to the owner via lane G)

New crate `crates/goat2-memory`: pure library, no host/engine/store/bot dependency. The host owns caller identity,
permission ceilings, pause, injection, the nightly schedule and the summary model.

```
<dataDir>/memory/
  MEMORY.md  USER.md  TAXONOMY.md   L1 (rebuilt by the nightly job; L1 cap ~8 KB) + filing rules
  projects/<repoKey>.md             project scope; frontmatter bindings
  concepts/ agent/ people/ sites/   topic pages (frontmatter + ## Current + ## History; cap ~64 KB)
  episodic/YYYY-MM-DD.md            dated log, append-only; auto-summaries land here
  threads/<threadId>.md             thread scope (proposed; PRD says threads/<id>/memory.md, owner to decide)
  suggestions/<id>.md               save suggestions, expire after 7 days (v1 memorySuggestions.ts)
  forgotten.jsonl                   forgotten items: source id + exact sentence
  .history/<path>.jsonl             per-file change history: rev, previous rev, time, actor, source, previous text
  .index/fts.sqlite                 search cache, rebuildable
  .migration/v1-map.jsonl           v1 item id -> path + line
```

- **Revision** = `sha256:<hex>` of the file bytes. `memory_edit` carries `baseRevision`; a stale base is refused with
  the current text and revision (PRD: "먼저 고친 사람이 있으면 거절하고 최신본을 돌려줌").
- **Writes** are atomic (temp + fsync + rename + folder fsync), each one appends to `.history/`, refuses secrets
  (v1 `MemorySecretScanner.ts` rules through `goat2-secret-redaction`) and refuses over-cap files.
- **Forget** removes the sentence (or every line citing a source id) from Current, History, episodic, L1, thread and
  suggestion files, rewrites the matching `.history/` entries, drops the index rows, appends `forgotten.jsonl`; the
  nightly job and auto-summary drop any sentence listed there so it never comes back.
- **Search**: exact string scan first, then FTS5 candidates (v1 `SearchText.ts` query builder incl. Hangul particle
  stripping); results carry path, line, excerpt, match kind and `incomplete` with reasons (index not ready, time or
  byte budget hit), because an empty result proves nothing.
- **Tools** (PRD 16 -> 5): `memory_search`, `memory_read` (history option), `memory_edit`, `memory_forget`,
  `memory_source`; plus `memory_status` later.
- **Kept v1 behaviours**: permission ceiling none/read/read_write (v1 `MemoryAccess.ts`), pause per thread with the
  paused interval excluded from summaries, thread scope only in its own thread, project = repository key with
  bindings, Turn memory receipts (paths + line ranges per turn), `provenance: unverified` never auto-injected.

## Slices (each small, merged on its own)

| # | Slice | Review | Depends |
|---|---|---|---|
| M1 | this brief + v1 research notes (docs only) | none | - |
| M2 | goat2-memory core: layout, safe paths, frontmatter/sections, atomic write, revisions, history, caps, secret refusal | full (new crate, storage) | structure rows OK |
| M3 | search: exact scan + FTS5 cache + v1 Hangul query, incomplete marker | full | M2 |
| M4 | forget across files, history and index + forgotten.jsonl | full | M2, M3 |
| M5 | contracts: tool args/results, scope enum, card memory pause, turn memory receipt, settings | full, lane C | M2 |
| M6 | host: the five MCP tools, permission ceiling, pause, thread scope, bindings | full, lane E | M4, M5 |
| M7 | injection: frozen `<goat_memory>` L1 block per engine + per-turn thread memory + receipts | full, lane E | M6 |
| M8 | nightly job: auto-summary (v1 eligibility), merge episodic -> topics, shrink, rebuild L1, expire suggestions | full, lane E | M6 |
| M9 | v1 SQLite -> files import, id map, search comparison report | full | M4 |
| M10 | memory file viewer UI (MEM1-MEM3: tree, rendered markdown, Edit, conflict "Load theirs", Open folder) | light + screenshot/e2e | M6 |

A host capability flag keeps memory off for people until M7 and M10 land (PART1 rule 6: split features ship behind a
switch).
