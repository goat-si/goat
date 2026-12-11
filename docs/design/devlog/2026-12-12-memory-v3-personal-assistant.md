# 2026-12-12 Memory v3: personal-assistant memory

Design: [docs/design/memory-v3-personal-assistant.md](../memory-v3-personal-assistant.md). Base `origin/goat2`
`ed016bc5e4`. Class C4 (public tool schema, new settings, external folder access). Merge freeze: PR stays open.

## Plan (cycle 1, docs first)

Units, in order: (1) layout + classifier + remember routing in `goat2-memory`; (2) external index in
`goat2-memory`; (3) contracts, settings, commands, host wiring; (4) dreaming + recall in `goat2-host-memory`;
(5) web and mobile UI; (6) gates, review, PR.

## Progress

- Plan written.
- A-gate (Terra, high) round 1: FAIL with 4 P1 + 2 P2. Amended the plan: symlink swap check on the open
  handle (device/inode), deny policy on every walked folder and file, forget covers the new folders and
  the external cache, registry moved out of `HostSettings` into a host-private file changed only by the four
  commands, recall neutralizes external labels and paths, bot-private taxonomy pages are single pages.
- A-gate round 2 (final): the four P1s closed; one new P1 (Windows length/mtime check is swappable).
  Amended: non-Unix hosts refuse external folders (`external_sources_unsupported`). Classifier order puts
  tasks first so a dated commitment that names a known person lands in `tasks/`.

## Built (cycles 2-6)

- `crates/goat2-memory/src/paths.rs`: `entities/`, `work/`, `playbooks/`, `tasks/` and `bots/<id>/<folder>/<slug>.md`;
  `SCOPED_PAGE_DIRS` replaces the copied folder lists in listing, sync paths, purge and the dream archive scan.
- `crates/goat2-memory/src/taxonomy.rs`: classifier (task, known pages and `TAXONOMY.md` routing hints, playbook,
  entity, work), explicit routes, task format and archive, dedup key, page skeleton, default `TAXONOMY.md`,
  `name_phrases` for recall probes.
- `crates/goat2-memory/src/store_remember.rs`: `RememberTaxonomy` routing; `None` keeps the old `MEMORY.md` target.
- `crates/goat2-memory/src/external.rs`: registry, fail-closed validation, deny policy on every walked entry,
  open-handle identity check, incremental FTS5 cache, search, read, suppression, tombstone scrub.
- Host: `memory/service/external.rs` (commands, passes after start and after each dream), `memory/mcp.rs`
  (remember categories and bot-private routing, external hits in search, external read and forget),
  `memory/dream/topics.rs` (classifier before concept routing, entity kind on new pages),
  `memory/service/dreams.rs` (archive resolved tasks), `memory/recall/proactive.rs` (external candidates, name
  match, boosts, tags, neutralized metadata), `memory/recall/backend.rs` (name probes).
- Wire: four `ClientFrame` commands, `CommandValue.memoryExternalSources`, phone policy (list only), remote
  settings forwarding, command lock labels; `SETTINGS_ACCESS.memoryExternalSources` person-only; MCP catalog.
- UI (Terra subagents, then a lead pass): web tree sections and kind filter, External Sources panel, search
  provenance badge, mobile sections and read-only list, nine locales, fake host fixtures.

## Proofs so far (lidge, Linux)

- `cargo test -p goat2-memory --test memory_v3_taxonomy`: 14 passed. `--test memory_v3_external`: 6 passed.
  Unit `external::tests`: 3 passed; the swap test fails with the dev/ino check disabled and passes with it.
- `cargo test -p goat2-memory`: all suites green (no failures).
- `cargo test -p goat2-host-memory --lib`: 257 passed before v3 host tests; v3 host tests (mcp, dream, recall)
  green: remember routing, isolated-bot routing and refusals, external search/read/forget, dream routing into
  the four folders, task archive, entity + task recall within budget, external recall for threads and shared
  bots but never isolated bots, hostile external label/path/text neutralized.
- `cargo test -p goat2-host-ports memory_v3_external`: 2 passed (agent `settings_update` refused; no
  `HostSettings` field; `update_settings` cannot carry it).
- Web: 18 memory test files, 104 tests passed; `pnpm run check:i18n` 0 problems (9 locales).
- Full gate results are recorded below when the run finishes.

