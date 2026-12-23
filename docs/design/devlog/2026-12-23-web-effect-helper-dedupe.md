# Web effect and helper dedupe (foundation lane, react-effect-hooks 139 -> 126)

## Goal
Cut duplicated helper logic and unjustified `useEffect` hooks in `apps/web/src` with no visual or behavioral change,
and lower the `react-effect-hooks` ratchet to the count actually reached.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `612f3c7dc0` (2026-12-23). `react-effect-hooks` 139, `react-effect-hooks-justified` 395
  (observed with `measureRepoRatchets` from `scripts/lib/ratchets.ts`).
- Off limits (observed, `gh api repos/goat-si/goat/pulls/<n>/files`): every file of open PRs #7057, #7075, #7082, #7067
  (in `apps/web` only #7075's, including `apps/web/src/surfaces.shell.ts` and `apps/web/v1-lift-manifest.json`), and
  every file the sibling Bloat-1 lane's ratchets flag (`manual-memo-hooks`, `deep-relative-package`,
  `unwired-stub-placeholders`). 114 of the 139 effects sat in files this lane may touch.
- Audit (inferred from reading each of the 114 effects): most are real external syncs (host `watch*` / `install*`
  ports with cleanup, fetches with cancellation, timers, DOM measurement, focus restore, store publishes). Removing
  them without a behavior change caps out near 15-20; reaching <= 100 would need generic "run while mounted" wrappers
  that only rename `useEffect`.

## Decisions
- Ship only behavior-preserving removals and lower the ceiling to what is reached (origin thread approved 2026-12-23,
  after the audit above). No generic effect wrapper hooks.
- Listener effects move onto one hook, `apps/web/src/hooks/useGlobalListener.ts` (`useWindowListener`,
  `useDocumentListener`), only where the old effect had empty or enabled-only dependencies or a handler that does not
  call `preventDefault`/`stopImmediatePropagation`, so registration order among window listeners is unchanged.
  Effects that re-registered on changing dependencies and stop propagation stay (composer stash drawer, expanded image
  dialog, rail more popover, thread find, command palette guard).
- Files #7075 owns are not edited. `apps/web/v1-lift-manifest.json` must keep naming real files
  (`apps/web/scripts/check-web-flat.mjs`), so `forge/pullRequestAnchor.ts` and
  `components/device/useDocumentVisible.ts` stay as one-line re-exports instead of being deleted.
- `host/steerHandoff.ts` keeps its timer effect. Moving it to `useDeadlinePassed` (`9aac5d38ef`) broke
  `src/threads/steerFlash.test.tsx` (7/7 runs, reported by a remote verification run): when the grace ends,
  the forced re-render reads the next deadline's store, whose snapshot is `false` like the last one, so React bails out
  and drops the render that moves the steer to the queue banner. Reverted in `4f57487a1a`.
- `@goat2/client` exports `findPane` only internally, so the two `containsPane` copies stay (the package is not edited).

## What changed (13 effects removed)
| Change | Effects |
|---|---|
| Window/document listeners onto `useWindowListener` / `useDocumentListener` (V1ThreadTerminal, PersistentThreadTerminals, RightPanelEmptyState, projectScripts, ThreadMode x2, SettingsNav, ComposerTriggerMenu outside click, useSidebarListProps visibility), one effect kept in the hook | -9 +1 |
| Keep-awake capability through `useHostCapability` (GeneralSettingsScreen) | -1 |
| Latest-props layout effect replaced by `useLatestRef` (sidebar/useSidebarListProps.ts) | -1 |
| Same-dependency effects merged (sideChat/sideChatPort.ts `[client]`, app/Workspace.tsx `[setUi]` navigators) | -2 |
| Two identical `registry.keep` layout effects into one local hook (components/PersistentThreadTerminals.tsx) | -1 |

Helpers merged: `lib/records.ts` (`isRecord` x17, `asRecord` x14, `asNonEmptyString` x8), `lib/markdownScan.ts`
(`isLineTerminator` x4, `isAsciiLetter` x2, `hasBefore` x2, `escapeHtml` x2), `lib/browserStorage.ts` (x5),
`lib/cssEscape.ts` (x3), `lib/reducedMotion.ts` (x4), `host/commandResultKinds.ts` (x5), `fleet/fleetType.ts` (x8 text
styles and fonts), `host/useProjectTitles.ts` (x2), `usePaceMark` (x2), `useDeadlinePassed` (x2), document visibility
(x3), `defaultBrowserRandom`, `LaptopGlyph`, `splitsSurrogatePair`, pull request anchors (x2). The two hook merges also
take `react-effect-hooks-justified` from 395 to 393 (ceiling left as is).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `refactor/foundation-web-dedup-effects-1` | foundation web lane | apps/web/src, scripts/ratchets.json | `6979fbee36` (2026-12-23) |

## Verification Proofs
- `pnpm check:ratchets` on `4f57487a1a` (later commits change no effect) -> exit 0; `react-effect-hooks 126 / 126`, `manual-memo-hooks 25 / 25`,
  `deep-relative-package 13 / 13`, `unwired-stub-placeholders 12 / 16` (sibling ratchets unchanged).
- `pnpm check:frontend` -> `check-frontend-layers: ok ... 0 new`.
- `node scripts/check-discipline.ts 612f3c7dc0 HEAD` -> `discipline: 0 finding(s)`.
- `pnpm lint:oxlint` -> exit 0.
- `node apps/web/scripts/check-web-flat.mjs` -> exit 1 with the same two Tailwind findings on the base and the head
  (`ComposerSecretChipStrip.tsx`, `deferredPreviewSessionStack.tsx`, files this change does not touch).
- `cd apps/web && pnpm typecheck` on `6979fbee36` -> exit 0 (remote macOS verification host, Node 22).
- `cd apps/web && pnpm test` on `6979fbee36` -> 9986 passed, 6 failed, 1 skipped (1448 files). The 6 also fail on
  `612f3c7dc0` (same task, earlier run): `developerSettings.test.tsx` x4, `timeline/ProofTimelineCard.test.tsx` x1,
  `voice/liveVoiceV2.test.ts` x1. `threads/steerFlash.test.tsx` passes (it failed 7/7 on `9aac5d38ef`).
- `node apps/web/scripts/check-entry-bundle.mjs`, base `612f3c7dc0` -> head `6979fbee36` (raw / gzip bytes, same
  numbers locally and on the remote host):

  | Measure | Base | Head | Delta |
  |---|---|---|---|
  | entry JS | 4,689,592 / 1,395,786 | 4,688,361 / 1,395,778 | -1,231 / -8 |
  | first frame, bots | 8,238,311 / 2,559,597 | 8,236,302 / 2,559,234 | -2,009 / -363 |
  | first frame, bots with a split thread | 8,549,274 / 2,671,310 | 8,547,099 / 2,670,756 | -2,175 / -554 |
  | first frame, bots with a worker panel | 8,270,975 / 2,570,299 | 8,268,966 / 2,569,938 | -2,009 / -361 |
  | first frame, threads | 9,172,386 / 2,877,967 | 9,170,127 / 2,877,355 | -2,259 / -612 |
  | first frame, threads with a terminal drawer | 9,289,664 / 2,917,101 | 9,286,933 / 2,916,295 | -2,731 / -806 |

  `lib/records.ts` defines `isRecord` through `asRecord`: with `asRecord` calling `isRecord` the entry gzip was 17 B
  over the base.
- Independent review (P0/P1, on `9aac5d38ef`): one P0 (the `cloudAccountCodec` exports, fixed in `5ffe0a6ebb`) and
  one P1 (the steer handoff, reverted in `4f57487a1a`); no other P0/P1, no new import cycles.
- Diff `612f3c7dc0...6979fbee36` in `apps/web/src`: 93 files, +427 / -899 (net -472 lines).
- NOT RUN: browser vitest projects (the remote host lacks Playwright's chromium_headless_shell 1259; the local machine's memory was
  critical), Playwright e2e, a visual comparison. The PR's `ci:web` jobs run the browser projects.
