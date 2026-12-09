# PART_HOT W4 lane R: ratchets for Inner, host-core, the forge-helper v1 copy and the web v1 seam

## Goal
Eight downward-only ratchets from `docs/lanes/PART_HOT_W4.md` §7 run in `pnpm check:ratchets` with ceilings at today's
counts, so the A, B, F and W slices cannot regress while they land. The desk lowers them with
`node scripts/check-ratchets.ts --lower` after each train; slices never edit `scripts/ratchets.json`.

## Baseline & Audit Evidence
Baseline `origin/goat2` `425f1a2512` (2026-12-09), which includes A0 (#4644, `3f72576525`), B0 (#4636, `9d21f14d2d`) and
the W1 seam entries (#4638). Observed now with `python3 docs/lanes/PART_HOT_W4_measure.py inner|deps|forge|seam|modules`:
156 Inner fields, 61 Mutex/RwLock, 0 `pub` (80 private, 76 `pub(crate)`), 36 internal deps, 315 helper v1 files,
53 inward files (main.tsx among them), 10 outward files (`v1/i18n/locales.ts` among them), 172,919 host-core production lines.

## Decisions
- The counters live in `scripts/lib/ratchet-part-hot-w4.ts`; `scripts/lib/ratchets.ts` only spreads their ids,
  descriptions and findings in (it stays at 990 of its 1,000-line budget).
- Inner fields, locks, `pub` fields, internal deps, forge files and both seam counts use the measure script's rule and
  match it exactly. Seam counts are files, not import statements; browser tests that import the v1 stylesheets
  (`shell/overlayScrollbars.browser.test.ts`, `bot-home/BotReadReceipt.browser.test.tsx`,
  `bot-home/BotChatGrokRhythm.browser.test.tsx`) count, as they do in the measure script; only `main.tsx` is allowed.
  The pdfjs `import.meta.glob` calls in `v1/components/files/pdf/pdfEngine.ts` are not import statements under this rule,
  so they need no allow-list entry.
- `host-core-src-lines` uses the repo's Rust rule (`isProductionRust` files, each `#[cfg(test)]`/`#[test]` item dropped
  wherever it sits, via `rustTestItemSpans` shared with `rustProductionMask`) plus the measure script's `test_*` file rule.
  It measures 172,817, 102 below the measure script's 172,919: the script cuts each file at its first
  `#[cfg(test)] mod` (so `bot/waits.rs`, tests at line 3, counts 1 line instead of 1,963) and misses test items with a
  comment or attribute between `#[cfg(test)]` and the item (`gateway/mod.rs`, `gate_log.rs`).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w4_lane_r_ratchets` | PART_HOT W4 lane R | `scripts/lib/ratchet-part-hot-w4.ts`, `scripts/lib/ratchet-source.ts`, `scripts/lib/ratchets.ts`, `scripts/ratchets.json` | see the PR (2026-12-09) |

## Verification Proofs
- `pnpm check:ratchets` -> exit 0; the eight new ratchets PASS at 156, 61, 0, 36, 172,817, 315, 52, 9.
- `node --test scripts/lib/ratchet-part-hot-w4.test.ts` -> 4 pass, 0 fail (field parsing, deps, nested test items, seam directions).
- Ceilings lowered by one in a scratch copy of `ratchets.json` -> `node scripts/check-ratchets.ts` exit 1 listing the findings.
- `tsc --noEmit --strict --noUncheckedIndexedAccess` (5.9.3) on the changed scripts -> exit 0.

## Open Gaps
- The W4 table targets 0 for `web-v1-inward-imports`, but slices W2-W6 change production call sites only; of the 52 files
  counted, 33 are production and 19 are tests (3 of them stylesheet imports in browser tests), which need their own slice
  or an allow-list decision.
- 2026-12-09, after merging `origin/goat2` `a7fdfe167a` (A1 #4650, W2-W6 #4649, F1 #4646): ceilings re-measured at
  143 fields, 54 locks, 172,923 production lines (A1 added 106) and 4 inward files. The 4 left are
  `host/client/forge.ts` (slice W5's forge port types) and the three browser tests that import the v1 stylesheets
  (`bot-home/BotChatGrokRhythm.browser.test.tsx`, `bot-home/BotReadReceipt.browser.test.tsx`,
  `shell/overlayScrollbars.browser.test.ts`): they need an allow-list decision like `main.tsx` or a shared stylesheet entry.

## 2026-12-09 final lock-in (lane R, after A0..A8, B0/B1b/B1c, F1/F2, W1..W7)
Branch `goat2_w4_final_ratchet_lockin`, base `origin/goat2` `095b8a9e96` (A8 #4670). Observed now with
`node scripts/check-ratchets.ts --lower`, which lowered six ceilings in `scripts/ratchets.json`:

| Ratchet | Before | After |
|---|---|---|
| `host-core-inner-fields` | 143 | 61 |
| `host-core-inner-locks` | 54 | 29 |
| `host-core-src-lines` | 172,923 | 170,313 |
| `web-v1-inward-imports` | 4 | 3 |
| `web-v1-lift-outward-imports` | 9 | 0 |
| `rust-file-lines-over-1000` | 231 | 230 |

`host-core-inner-pub-fields` (0), `host-core-internal-deps` (36) and `forge-helper-v1-files` (0) were already at their
counts. `node scripts/audit-unwired-seams.ts --update-baseline` locked two wired items (320 -> 318:
`resetAgentCursorSettingsForTests`, `reloadPersonHoldsForTests`). `isBudgetedFile` in `scripts/lib/ratchet-source.ts`
no longer exempts `apps/forge-helper/v1/`: the folder is gone (0 tracked files, `apps/forge-helper/scripts/check-v1.ts`
fails if it exists), so a copy brought back counts in every code budget as well as in `forge-helper-v1-files`.

The 3 inward files left are the browser tests that import the v1 stylesheets
(`bot-home/BotChatGrokRhythm.browser.test.tsx`, `bot-home/BotReadReceipt.browser.test.tsx`,
`shell/overlayScrollbars.browser.test.ts`); reaching the §7 target of 0 still needs the allow-list or stylesheet-entry
decision recorded above.

Proofs on the lock-in commit: `pnpm check:ratchets` exit 0 with no LOWERABLE line; `node scripts/audit-unwired-seams.ts`
exit 0 (318 / 318); `pnpm --filter @goat2/web typecheck` exit 0; `pnpm --filter @goat2/web test src/lib/ratchets.test.ts`
8 pass; `node --test scripts/lib/ratchets.test.ts` 15 pass; `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
NOT RUN: macOS or Windows recount of `host-core-src-lines` (Linux only); full CI.
