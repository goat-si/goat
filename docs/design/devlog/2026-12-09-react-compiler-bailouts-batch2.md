# React Compiler bailouts, batch 2 (agents, bot-home, fleet, notifications, devices, threads, ui-state)

## Goal
apps/web components and hooks outside the paths held by open PRs compile under React Compiler with no observable
behavior change, and the `react-compiler-bailouts` ceiling drops to the new count.

## Baseline & Audit Evidence
- Baseline `origin/goat2` f218e68581 (2026-12-09): `scripts/react-compiler-bailouts.json` holds 102 entries.
- Excluded by the lane brief (open PRs or other lanes): `host/**`, `v1/**`, `settings/machines/**`,
  `threads/ThreadMode*`, `threads/cardSelectors*`, `bot-home/botCodingFold*`, `sidebar/cardShell*`, `entities/**`,
  `decisions/**`. They hold 86 of the 102 entries, so 16 are in scope and the floor for this batch is 86.
- In scope, observed with `node scripts/react-compiler-bailouts.ts <files>`: 9 `try/finally` (AgentDetail x2,
  AgentTimelineSection, BotModelDock, BotStallDock, MachineConnection, WorktreeHandoff, useThreadComputerUse,
  useThreadRunControls), 3 ref access in render (ThreadNotifications, DevicesSection, useSidebarCards), 1 manual memo not
  preservable (ThreadSidebarCards), 1 react-hooks lint suppression (useThreadModes), 1 `++` on a module global
  (usePersistentComposerStop), 1 `useCallback(store.set)` (useUi).

## Decisions
- Audit round 1 (codex gpt-6.1-terra xhigh) failed batch 1's `(async () => {...})().finally(cleanup)` shape here: its
  cleanup runs one promise reaction later than `finally`. So the cleanup stays inline at the same moment:
  - a `catch` that only reports: `try { A } catch { try { B } catch (e) { C; throw e } } C` (BotStallDock,
    MachineConnection, WorktreeHandoff, AgentDetail send), so `C` also runs when reporting throws (C-gate P2);
  - no `catch`: `try { A } catch (error) { C; throw error } C` (AgentTimelineSection, BotModelDock,
    useThreadComputerUse, useThreadRunControls x3, AgentDetail return-to-bot); early `return`s inside `A` became
    `if/else` so every path reaches `C` once.
- usePersistentComposerStop: `nextStopToken++` moves into a module function `takeStopToken()`.
- useUi returns `store.set` (a class-field arrow, one identity per store) instead of `useCallback(store.set, [store])`.
- ThreadSidebarCards: the manual `useMemo` goes. `project` gets the four read-state fields it reads (`ListReadState`,
  built by `listReadState`). Compiled output checked: the projection's cache key is exactly the old dependency list
  (cards, client, project, the four fields, manualUnread, showBotConversations, botFoldKeys), and
  `client.getSnapshot()` runs only inside that cache miss, as before.
- useThreadModes: the effect keyed on `newTarget.modelKey` calls a `useEffectEvent` that applies the project's model,
  replacing the `exhaustive-deps` suppression; it still runs only when the key changes.
- ThreadNotifications: the live region is created with `useState(() => createLiveRegion())` (v1 `useLiveRegion` does the
  same) and its `attach` callback is destructured before the JSX; one region per mount, as before.
- DevicesSection: `openInviteRef` is `useLatestRef` (published in an insertion effect, before layout effects, effects
  and handlers read it; it joins `cancelInvite`'s dependency list with one identity per mount). The pairing ids this
  view showed are recorded in an effect declared before the ending-note effect, so in a commit where a pairing shows
  and ends, the id is recorded before the note check, as before.
- useSidebarCards stays listed: it compares the inputs against the last committed render during render (PERF-P0-05),
  and a compiled version would let the compiler cache `store.forProps()`, which reads live host state.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_perf_react_compiler_bailouts_batch2 | perf react-compiler lane | 15 of 16 in-scope bailouts | see PR (2026-12-09) |

## Verification Proofs
- `node scripts/react-compiler-bailouts.ts` on the 15 touched files -> only `useSidebarCards` left.
- `pnpm check:ratchets` -> exit 0; react-compiler-bailouts 87 / 87, react-compiler-unlisted-bailouts 0 / 0,
  react-effect-hooks 194 / 194, casts-to-any 0 / 0, suppression-without-reason 0 / 0; manual-memo-hooks 166 / 169
  (ceiling left as is).
- `pnpm --filter @goat2/web typecheck` -> exit 0.
- `vitest run --project unit --maxWorkers=2` on the 57 test files naming a touched component or hook -> 441 passed.
- `vitest run --project browser --maxWorkers=2` on AgentTimelineSection, AgentDetailRender, SidebarOpenSubagent,
  threadsScreenRenders and remoteReadSync -> 5 files, 29 tests passed (both projects build with the React Compiler).
- NOT RUN: Playwright e2e and a manual pass in the packaged app (compiler-only refactor; no layout change).
- C-gate review (codex gpt-6.1-terra xhigh) on b7965d755f: PASS, no P0/P1. Its P2 on a throwing `catch` body is fixed
  above. Its P2 on the DevicesSection `ratchet-allow react-effect-hooks` line: that is the effect budget's required
  justification for the one new effect (react-effect-hooks stays 194, suppression-without-reason stays 0), not a lint
  or type suppression.

## Open Gaps
- 86 bailouts remain in the excluded paths above, plus useSidebarCards.
