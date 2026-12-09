# v1-lift wave 7: host capacity numbers, thread find counts and clipboard paths off packages/v1 (2026-12-10)

Part 3 `v1-lift`, after #4997 (wave 5). Base `origin/goat2` @ `90f815bf78`. #5002 (wave 6) and #5004 are open; none of
their files are touched here. `docs/PROVENANCE.md` is left alone so this PR cannot conflict with them; the provenance
rows for this wave are recorded below instead.

## What

Three GOAT 2 seam files stop importing three packages/v1 modules and import seam-local pure copies:

| Seam consumer | New local module | GOAT 1 source @ `916b5ccc1b2` |
|---|---|---|
| `fleet/FleetAnalysis.tsx` | `fleet/hostMetrics.ts` | `packages/client-runtime/src/state/host-metrics.ts` (`cpuPercent`, `memoryPercent`, `loadPerCore`) |
| `timeline/ThreadFind.tsx` | `timeline/threadSearchOccurrences.ts` | `packages/shared/src/threadSearch.ts` (`countThreadSearchOccurrences`) |
| `rightPanel/V1ThreadRightPanel.tsx` | `rightPanel/clipboardPath.ts` | `packages/client-runtime/src/mediaActions.ts` (`formatFilePathForClipboard`) |

All paths are under `apps/web/src/v1/seam/goat2/`. The three v1 files (and `packages/v1/shared/src/path.ts`) are
byte-identical to GOAT 1 at `916b5ccc1b2` (checked with `cmp`). Function bodies are unchanged except one: in
`threadSearchOccurrences.ts` the shared scanner's body becomes `countThreadSearchOccurrences` itself, without the
offset list that only `findThreadSearchOccurrences` reads. `diskPercent`, `findThreadSearchOccurrences` and the
`MediaActionId` type are left out because the seam does not use them. `clipboardPath.ts` reuses the Windows path check of wave 5's
`pathLinkTarget.ts`, which now exports `isWindowsAbsolutePath` (the same body as `path.ts`). `hostMetrics.ts` keeps a
type-only import of `HostStatusMetrics` from `@goat/contracts`, erased at build time, so the signatures stay identical.
After the change no non-test seam file imports `@goat/client-runtime/state/host-metrics`, `@goat/shared/threadSearch` or
`@goat/client-runtime/media-actions` (`rg` finds only the provenance comments).

### Provenance rows (for a later PROVENANCE.md sweep)

| GOAT 2 file | GOAT 1 source @ `916b5ccc1b2` | Lines | Kind |
|---|---|---|---|
| `apps/web/src/v1/seam/goat2/fleet/hostMetrics.ts` | `packages/client-runtime/src/state/host-metrics.ts` | 1-24, 32-38 | copy (comments rewritten) |
| `apps/web/src/v1/seam/goat2/timeline/threadSearchOccurrences.ts` | `packages/shared/src/threadSearch.ts` | 1-37 | copy, scanner inlined into the count, offset list dropped (comments rewritten) |
| `apps/web/src/v1/seam/goat2/rightPanel/clipboardPath.ts` | `packages/client-runtime/src/mediaActions.ts` | 1-6 | copy (comments rewritten) |
| `apps/web/src/v1/seam/goat2/pathLinkTarget.ts` (`isWindowsAbsolutePath` now exported) | `packages/shared/src/path.ts` | 23-25 | already recorded by wave 5 |

## Why these domains

The audit covered every `@goat/shared`, `@goat/client-runtime` and relative `packages/v1` import in non-test seam
files. Left out: files of #5002 and #5004, the digest-pinned `split:` folders (`timeline/messages-timeline/`, which
holds the `claudeCompaction`, `line-counts`, `command-label`, `toolActivity`, `htmlRender` and `user-message`
consumers, and `palette/command-palette/`), Schema or Atom modules (`state/thread-search`, `provider-instance-display`),
modules that pull in many other v1 modules (`fleet-heat`, `threadFindText`, `usageLimits`, `terminalOutput`), and
modules shared with many lifted files (`keybindings`, `themePalettes`). The three chosen are pure functions with no
I/O, settings, Schema or locale state, and none of their consumers is pinned in `scripts/v1-lift.d`.
`diff-count` was a candidate but is a one-line `Intl.NumberFormat` wrapper whose output depends on the runtime locale.

## Verification

See the PR for the final head and review results. Tests:

- New tests (`fleet/hostMetrics.test.ts`, `timeline/threadSearchOccurrences.test.ts`, `rightPanel/clipboardPath.test.ts`):
  exact values at rounding and clamping edges, null, zero, negative and NaN samples; GOAT 1's find cases as counts plus
  sigma, curly quote, dotted I, ß, ligature and emoji edges; drive, UNC, forward-slash and malformed host paths and the
  default host path. Parity sweeps compare with the v1 modules over 684 metric inputs, 4,000 seeded find pairs and
  486 clipboard pairs. Mutation checks (sigma fold, dotted I drop, overlap step, rounding, the two `> 0` guards,
  `replaceAll`, host path argument) each failed the tests.
