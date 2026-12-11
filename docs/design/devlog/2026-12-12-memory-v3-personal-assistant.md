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

## Reviews

- A-gate (Terra, high): round 1 FAIL (4 P1), round 2 FAIL (1 P1, Windows identity); all fixed in the plan
  and code (non-Unix refuses external folders).
- C-gate (Terra, high): round 1 FAIL (P1: index pass vs forget/remove race; P2: recall confidence, synthetic
  home paths). Fixed: immediate transaction re-reads suppression and `removed_sources`, SQL filters on
  search/read, `ExternalState.passes` lock with a registry re-check, hook tests for both interleavings;
  external chunks are exact only with >= 2 matched terms; pre-gate name match removed (name probes instead).
  Round 2 PASS; its P2 (index open wrote FTS config every time) fixed.

## Final gates (lidge, Linux, head ec44569353 + this devlog)

- `cargo fmt --all --check`: ok.
- `cargo clippy -p goat2-contracts -p goat2-memory -p goat2-host-memory -p goat2-host-ports -p goat2-host-ws
  -p goat2-host-peer -p goat2-host-api -p goat2-host-mcp-catalog -p goat2-host-core --all-targets -- -D warnings`:
  exit 0.
- `cargo test --no-fail-fast -p goat2-memory -p goat2-host-memory -p goat2-host-ports -p goat2-host-ws
  -p goat2-host-peer -p goat2-host-mcp-catalog -p goat2-host-api`: 1,097 passed, 0 failed.
- `cargo test -p goat2-contracts --no-fail-fast`: 0 failures (generated bindings re-blessed; 4 new frame fixtures).
- `cargo test -p goat2-host-core`: 781 passed, 2 ignored. `cargo test -p goat2-host --test memory_tools`: 3 passed.
  `cargo test -p goat2-host-cli`: 86 passed.
- `cargo metadata --format-version 1 --locked | python3 scripts/check-layers.py`: ok, 54 crates, 0 violations.
- `pnpm -r typecheck`: exit 0. `pnpm run check:ratchets`: exit 0 (React Compiler bailouts 0/0).
  `pnpm run check:i18n`: 9 languages, 0 problems. `node scripts/check-surface-parity.ts`: 0 findings.
  `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Web: 18 memory test files, 104 tests; Playwright `e2e/memory-v3.spec.ts` light + dark: 2 passed.
  Mobile (UI subagent): 8 files, 70 tests; client-runtime memory 8 tests; `@goat2/client` 12 tests.

NOT RUN: iOS simulator capture (lidge is Linux; the Mac Studio and Mac mini have no Xcode; routed to the
origin's GOAT Dev iPhone lane). NOT RUN: Windows refusal test (`external::non_unix_tests` compiles only off
Unix). NOT RUN against base: `goat2-host-mcp-dispatch` headless-browser tests
`headless_host_screen_run_routes_tabs_through_the_headless_browser` and
`disabled_browser_skill_refuses_tab_calls_and_leaves_other_surfaces_alone` fail on lidge with the built-in
browser refusing tabs (`unavailable`); this PR does not touch that code (only struct-literal fields in
`switch_blocker_tests.rs`).

