# Multiplexer slice 1: pure layout engine (Part 7 P1-26, MUX-1)

## Goal
A platform-neutral layout state engine in `@goat2/client` for View Chat's Chat × Terminal multiplexer (Antigravity
multiConvoLayout UX adapted for GOAT): a recursive binary split tree of chat, terminal and launcher panes with presets,
split/move/close/reopen, the Cmd+W cascade, focus by MRU and slot, per-pane render tiers and safe persistence. No UI in
this slice; apps/, crates/ and scripts/ratchets.json are untouched.

## Baseline & Audit Evidence
- Baseline origin/goat2 `97814a7b8c8` (2026-12-10). No Part 7 spec file exists under docs/ (observed with `rg`), so the
  lane brief is the requirement.
- Ratchets that bound the slice (observed in scripts/ratchets.json and scripts/lib): `goat2-client-impure-imports`
  0/0, `file-lines-over-1000` 0/0.

## Decisions
- Files: packages/goat2-client/src/muxLayoutTree.ts (model, tree helpers), muxLayout.ts (reducers), muxLayoutCodec.ts
  (versioned JSON, schema `goat2.mux-layout` v1), named sub-barrel src/exports/mux.ts, one line in src/index.ts.
- Every split has exactly two children; weights are percents summing to 100, each clamped to at least 18 and rounded
  to 0.01. "horizontal" lays children left to right, "vertical" stacks them.
- State adds `nextId` so generated pane and split ids stay deterministic; `focusedPaneId` is never null because the
  tree never empties. A maximized pane is always the focused pane; focusing another pane leaves maximize.
- Cmd+W (`resolveCmdW`), first match wins: 1 close the active PTY tab of a multi-tab terminal; 2 close the focused
  chat's docked drawer; 3 close the pane onto the closed stack; 4 unwrap the split it leaves; 5 restore MRU focus;
  6 protect the last pane (real content resets to a launcher that Cmd+Shift+T can undo; a launcher stays).
- Launchers never go onto the closed stack (nothing to reopen); the stack keeps the last 20 entries.
- Reopen puts a pane back beside its former nearest neighbour with its old id and weight, replaces a launcher there
  (or a focused launcher at the pane cap), and focuses an already reopened chat thread instead of duplicating it.
- Render tiers: focused pane `live_60fps`; other visible panes `visible_1fps`; panes hidden by maximize or narrow
  mode `paused_0fps`.
- Deserialize treats stored data as untrusted: invalid trees (bad shape, duplicate ids, depth > 16, more panes than
  the cap) fall back to a clean layout; repairable bookkeeping (focus, MRU, closed entries, active tab, nextId) is
  repaired.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_mux-1-layout-engine | MUX-1 lane | packages/goat2-client mux engine + tests | see PR (2026-12-10) |

## Verification
Observed on the branch tip:
- `packages/goat2-client` Vitest: 87 files, all passed (57 new tests in src/muxLayout.test.ts).
- `pnpm -r typecheck` passed; `pnpm check:ratchets` passed (`goat2-client-impure-imports` 0/0,
  `file-lines-over-1000` 0/0); `python3 scripts/v1-lift.py --check` 0 problems;
  `node scripts/check-discipline.ts <merge-base> HEAD` 0 findings.
- Independent review (Codex gpt-6.1-terra xhigh, A-Gate + C-Gate) of `db7b0573b14`: P1 restore accepted the same
  chat thread in two panes; P2 `maxPanes` above 6 accepted, huge stored `nextId` could repeat generated ids,
  whitespace pinned bindings restored. All four fixed in the follow-up commit: restore turns repeated threads into
  empty chats, the cap is clamped to 6 everywhere, counters above 1e9 fall back, and restore reuses
  `isValidTerminalBinding`. Each has a regression test that failed on `db7b0573b14` (5 failing, observed) and
  passes now.

NOT RUN: full CI (`scripts/ci-full.sh`), any UI or simulator check (no UI in this slice).

## Open
- MUX-2+: wire the engine into apps/web View Chat (pane chrome, drag zones, keyboard map, persistence port).
