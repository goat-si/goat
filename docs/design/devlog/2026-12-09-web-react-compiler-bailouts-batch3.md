# Web: React Compiler bailouts, batch 3 (45 -> 0)

## Goal

Make every remaining component and hook in `apps/web/src` that React Compiler leaves uncompiled compile, with the same
runtime behavior, and lock `react-compiler-bailouts` at the new count (target 0) in `scripts/ratchets.json` and
`scripts/react-compiler-bailouts.json`. No new `react-effect-hooks` or `manual-memo-hooks` findings, no casts to
`any`. Owner scope (Part 3): all of `apps/web/src` except `apps/web/src/planned/`, `apps/web/src/onboarding/`,
`apps/web/src/settings/MachinesSettingsPage*` and `apps/web/src/v1/seam/goat2/pullRequests*` (other lanes); none of
the 45 lives there.

## Baseline

`origin/goat2` `3676f7f336` (2026-12-09): `node scripts/react-compiler-bailouts.ts` prints 45 bailouts in 4383 files,
the 45 entries of `scripts/react-compiler-bailouts.json`. Batch 2
([2026-12-09-web-react-compiler-bailouts-batch2.md](./2026-12-09-web-react-compiler-bailouts-batch2.md)) left them because
compiling them would cache a render-time read of state React does not track (ref, clock, module cache, client
snapshot, port capability) on fewer inputs, or because they sit in pinned GOAT 1 lifts.

## Plan

Compiler facts, checked on probe files with `oxc-transform-react` (the compiler apps/web ships):

1. A call to a `use*` function that calls no hook is never cached, and its result is a reactive value: everything
   derived from it is recomputed when it changes. A closure passed to it may read and write refs without a diagnostic.
   The compiler compiles only functions that call hooks or return JSX, so such a function is left as written.
2. A call such as `fmt(x, now())` in a compiled component is cached on `x` alone; a value read through rule 1 is a key.
3. `try/finally` and a `throw` statement inside `try` block a whole function; a call that throws (`raise`) does not.
4. `.current` on a binding whose name does not end in `Ref` is treated as a plain value (frozen when it comes from
   props or a hook).

Rewrite rules:

- **Render-time reads and writes that must stay per render** go through `useRenderPhase(run)`
  (new `apps/web/src/lib/renderPhase.ts`, rule 1): render-time ref caches and writes (scope epochs, latest-value refs
  read in render), clock reads (passed as `nowMs`), module caches (`uncertainMerges`, PR people/milestone entry caches),
  client snapshot and host flag reads, forge port capability calls (`supports*()`, which read mutable sets while the
  port keeps one identity) and `document.documentElement.lang`. The closure holds only those reads and writes, and
  returns values whose identity changes when their contents do (a mutable entry is copied to a fresh object).
  This keeps exactly the uncompiled reads, so a discarded render behaves as before (batch 2's `useLatestRef` attempt
  failed a test on that point).
- **try/finally** moves into a module function. Where the cleanup is a guard another queued microtask could read
  (`useForkPaletteItems` `inFlightRef`, the device actions), the handler body moves statement for statement (same
  microtask). Where the cleanup only resets React state or a guard checked by later user events or timers, the handler
  uses `runThenCleanup(work, cleanup)` (new `apps/web/src/lib/runThenCleanup.ts`): cleanup runs one microtask later.
- **throw inside try** becomes `raise(error)` (existing `apps/web/src/lib/raise.ts`).
- **Frozen-value mutation**: rename a ref binding so it ends in `Ref` (rule 4), replace a mutated gesture object with a
  fresh one in its ref, or move entry mutations into module functions.
- **Use before declaration**: move the `useEffectEvent`/handler above the effect that calls it, or the effects below it,
  keeping effect order.
- **Pinned GOAT 1 lifts**: edit the adapted file and record its new SHA-256 in its `scripts/v1-lift.d/*.txt` line (the
  documented adaptation path); palette `split:` folder pin updated the same way.
- Suppression comments, manual memo and the sidebar render caches follow the same rules case by case; each case is
  written below under Decisions.

Safety check for every function that starts compiling: read its compiled output (probe script on the oxc compiler) and
confirm no render-time read of state outside React is cached on fewer inputs, every effect keeps its dependency array,
and no hook moved behind an early return.

## Verification Plan

`pnpm --filter @goat2/web typecheck`; `pnpm check:ratchets` exit 0 with `react-compiler-bailouts` at the new max,
`react-compiler-unlisted-bailouts` 0/0 and `react-effect-hooks`/`manual-memo-hooks` not higher;
`python3 scripts/v1-lift.py --check` 0 problems; `node scripts/check-discipline.ts origin/goat2 HEAD`. Focused vitest
for every touched component in the `unit` and `unit-compiled` projects and the browser project where a browser test
exists. New unit tests for the two helpers and a compiled-path test that pins the per-render semantics
(a render-time read changes without a prop change and the compiled component shows it).

## Audit

A-Gate plan audit: Grok 4.7 xhigh (owner directive 2026-12-09), round 1 pending.

NOT RUN: (filled at the end)
