# Frontend regression audit of the 2026-12-11 UI PRs

## Goal

Find real user-facing regressions (leaks, layout/CJK overflow, broken reverse paths, i18n/parity) introduced by the
web, mobile and `@goat2/client` parts of #5089, #5094, #5096, #5097, #5100, #5104, #5107, #5109 and #5110, and fix every
confirmed P0/P1 with a RED-first test.

## Baseline & Audit Evidence

Baseline `origin/goat2` 98e8121096 (all nine PRs merged). Seven read-only Terra (`gpt-6.1-terra`, high) audit slices
plus the lead's own reading. Each row says whether the finding was observed (a test ran), or inferred from code.

| PR | Verdict | Evidence |
|---|---|---|
| #5089 mobile socket/outbox/caches | No P0/P1 | Inferred: socket close and subscription cleanup, bounded artifact text and terminal caches. |
| #5094 browser live view | No P0/P1 | Inferred: input gated on `inControl`, wheel listener removed in the stage ref cleanup, unmount releases the host's stream-bound lease (`RemoteBrowserLiveView.tsx`). |
| #5096 hosted pipeline | No P0/P1 | Inferred: `hostedHttp.ts` revokes blobs on clear and LRU eviction; `hostedVersion.ts` stops its interval and visibility listener at zero subscribers. |
| #5097 remote parity | **P1, fixed** | Observed: see below. |
| #5100 tables / ACP | No P0/P1 | Inferred: `MarkdownTable.tsx` scrolls inside a bounded ScrollArea. |
| #5104 sidebar hover cards | No P0/P1 | Inferred: `sidebarHoverSurface.ts` adds document listeners on first claim and removes them on release; `useHoverPreviewIntent.ts` clears timers on unmount. |
| #5107 composer paste chips | No P0/P1 | Inferred: removal and inline unwrap release uploads and revoke object URLs; prompt stash capped at 100; composer.json keys and placeholders match in 9 locales. |
| #5109 motion core | No P0/P1 (one design question) | Inferred: `motionClock.ts` disposes every listener, observer and frame. |
| #5110 parity burn-down | No P0/P1 | Inferred: artifact pin waits for the result and keeps state on failure; PR watch sends the inverse and shows errors. |

Locale placeholder parity (observed, script over all web `translations/<locale>/*.json` and mobile `translations/*.json`):
every difference is a deliberate per-locale `machineNoun` inflection or a word inside an ICU plural branch.

### P1 fixed: mounted timeline images go blank after expiry or eviction (#5097)

#5097 added `inFlightMints` dedupe to `useAssetUrls` and dropped `version` (the cache change counter) from the mint
effect deps. `freshCachedUrls(keys, version)` still recomputes on every cache write, so once a mounted row's entry is
stale (host asset token TTL 1 h, `crates/goat2-host-assets/src/assets/mod.rs:59`) or evicted by the 256-entry LRU, the
next mint of any other asset turns that row's URL to `null` and nothing mints it again. Affected:
`TimelineUserMessageRow`, `TimelineWorkEntryRow`, `TimelineWorkGroupRows`, `screenCellThumbnails`,
`PreviewSessionPicture`. Trigger: a computer-use thread open for over an hour; each new screenshot blanks older images.

## Decisions

- Restore `version` to the effect deps. Re-running the scan is cheap and `inFlightMints` prevents duplicate mints,
  which is what #5097 added the dedupe for (lead).
- Hold the keys mounted consumers show (`useAssetUrls`, `useAssetUrlState`) and let LRU eviction skip them. Terra
  review round 1 (BLOCK, P1) showed that with `version` restored, more than 256 distinct mounted assets make each mint
  evict another mounted asset, which mints again, without end (the same exposure as before #5097). With the hold the
  cache exceeds 256 by at most the number of assets on screen (lead).
- The 20 s idle freeze (#5109) also pauses working spinners and the live tool shine while an agent streams and the user
  does not touch input. It is the documented intent of #5109, so it is left for an owner decision (lead).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fe_audit_1211` | frontend audit lane | `useAssetUrls` re-mint fix + test + this entry | see PR (2026-12-11) |

## Verification Proofs

- `vitest --project unit --project unit-compiled src/v1/seam/assets/assetUrls.remint.test.tsx`: 3 of 3 fail in both
  projects with the 98e8121096 `assetUrls.ts` (expiry: `[null]`; eviction: `[null]`; 257 mounted: `[null]`), and the
  two eviction tests also fail with `version` restored but no hold; all pass with the fix.
- `vitest --project unit --project unit-compiled src/v1/seam/assets/`: 4 files, 10 tests passed.
- `pnpm -r typecheck` exit 0; `pnpm check:ratchets` exit 0; `pnpm check:i18n` 0 problems; `pnpm check:parity` 0 findings;
  `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- NOT RUN: `python scripts/v1-lift.py --check` (crashes on Windows: it passes backslash paths to `git show`; no lifted
  file changed); browser reproduction; full `apps/web` vitest; mobile tests (no mobile change).

## Open Gaps

- P2 (#5096/#5097): `screenCellThumbnails.tsx` keeps a retry-minted URL in local state; on hosted web the 768-entry blob
  LRU in `hostedHttp.ts` can revoke it while the thumbnail stays mounted. Next: drop retained URLs on blob eviction.
- P2 (#5107): `LargePasteStrip.tsx` copy gives no feedback when clipboard access is denied.
- P2 (#5107 mobile): `apps/mobile/src/features/files/AttachmentFileScreen.tsx` paste-inline menu and error text are
  English only (needs a simulator run to change, per the mobile PR rule).
- P2 (pre-existing): `composerDraftStore.ts` quota fallback keeps only the newest draft's text and drops paste chips.
- Owner decision: whether the #5109 idle freeze should exempt work indicators while a turn is running.
