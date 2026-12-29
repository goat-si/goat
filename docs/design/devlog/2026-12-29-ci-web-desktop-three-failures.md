# Web & Desktop and Web browser failures of the full run on 2861c220c9

## Goal

The three web and desktop tests that failed in the `lane=full` run 52424886561 pass, with their timeouts, limits and expected values unchanged.

## Baseline & Audit Evidence

Failing head `2861c220c9` (2026-12-29), fix based on `ea5e95304c`. The job logs and local runs on a 4-core Linux machine are observed. The slowdown of the runner is inferred from the test times in its log.

| Failing test | Root cause | Fix |
|---|---|---|
| `apps/web/src/timeline/threadRenderProbe.performance.browser.test.tsx`, 3017 instead of 3029 | #7418 publishes cards every 150 ms (`CARD_PUBLISH_MS`) and `getSnapshot()` no longer publishes a waiting batch. The test read the last value six frames (about 100 ms) after it was sent. It fails on an idle machine too. | The test waits until the client shows 3029. |
| `apps/web/src/timeline/checkpointRollback.guards.test.tsx`, over 5000 ms | The test draws all 12 turns about 28 times, 2.8 s on an idle machine. Part of that is #7306: without the desktop bridge, `uiTimeLocale` built an `Intl.DateTimeFormat` on every call to learn the system's language, and every timestamp calls it. | `timestampFormat.ts` reads the system's language once. The test goes from one message's editor straight to the next, without a cancel in between. |
| `apps/desktop/src/screen/ScreenTabPdf.test.ts`, `bounded time: 2393ms` | The CMap test asserts at most 2 s of wall-clock time. The extraction stops at its budget of a million mappings after about 0.2 s of CPU. The rest was time the runner gave to other jobs. | The PDF bound tests measure the CPU time of the process. |

## Decisions

- No timeout, limit, budget or product constant changed.
- The CPU measure replaces the wall clock in every PDF bound check, also in `PdfTextBounds.test.ts`: they share the cause, and some use four times the CPU of the one that failed.
- The system's language is now fixed when the module loads, like `timestampLocale` and `weekStartsOn` beside it. A web tab whose runtime changes its default locale follows after a reload.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `fix/ci-full-web-desktop-three-failures` | Everything above | See the pull request |

## Verification Proofs

Observed on a 4-core Linux machine, before the instruction to finish without further long local runs:

- `threadRenderProbe.performance.browser.test.tsx` in headless Chromium 1260 (Playwright asks for 1259): before, failed once with `expected 3017 to be 3029`; after, passed once.
- `checkpointRollback.guards.test.tsx`: 11 of 11 in every run after the fix. The failing test took 2.8 s before and 1.8 s after.

| Parallel runs of that file | Before | After |
|---|---|---|
| 4 | 4.1-4.5 s, 8 of 8 passed | 3.0-3.4 s, 8 of 8 passed |
| 6 | 6 of 6 timed out at 5 s | 4.1-4.8 s, 6 of 6 passed |

- `timestampFormat.locale.test.ts`, `env.test.ts` and `timeline/timestampFormat.test.tsx` passed. The new formatter test fails without the change (5 formatters built).
- `ScreenTabPdf.test.ts` and `PdfTextBounds.test.ts`: 36 of 36. With the CMap budget raised 15 times (its text budget 100 times), the CMap test fails with `2417ms of CPU`.
- The CMap document under 40 busy loops: 157-248 ms of CPU, 1.5-1.8 s of wall clock.

NOT RUN: full web, desktop and `browser-perf` suites, repeated runs of the Chromium test, the changed desktop tests under load, Rust tests (no Rust change).

## Open Gaps

- The tail-window test passes at six parallel runs on four cores with 0.2 s to spare. A runner slower than that can still reach the timeout.
- Opening or closing one message editor still renders every mounted user message, because the open editor is part of the shared branch context (`branchActions.ts`). The list on screen is virtualized, so few rows are mounted. The test has no virtualization and pays for all 12.
