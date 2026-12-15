# Board wake in the composer Queued banner

## Goal
A board wake the host queued while a turn runs shows in the composer Queued banner as a calm, localized
"Board update" notice: no raw `[board wake] ... Read it with board.read.` prompt, no board or thread ids,
no Edit and no Steer. Remove, and Send now at the head of a stopped queue, keep working.

## Baseline & Audit Evidence
- Baseline `goat2` at `7127eab00a` (2026-12-16).
- Reported (live dogfooding of build 20261215.2): a queued board wake showed the raw machine prompt above
  the composer with a Steer button.
- Inferred from code at `7127eab00a`: the host writes the text with the prefix `BOARD_WAKE_TEXT_PREFIX`
  (`crates/goat2-board/src/wake.rs:16`, texts at lines 176 and 193) and recognizes the queued entry in
  `is_board_wake` (`crates/goat2-host-ports/src/thread_rules.rs:366`). In the web banner,
  `isSystemNotice` (`apps/web/src/composer/ComposerQueuedMessages.tsx:57`) already shows host wakes as a
  compact notice without Edit or reorder, but rendered `q.text` verbatim and offered Steer while a
  steerable turn runs.
- Observed: the new test in `apps/web/src/threads/QueuedMessages.test.tsx` failed on the baseline with the
  raw prompt plus "Steer" in the notice row.

## Decisions
- The web recognizes a board wake as a system notice (source `system`, no author, no sender) whose text
  starts with `"[board wake] "`; it does not require `creationSource`, which older checkpoints lack.
- Label: new core key `composer.queued.boardWake` in all 9 locales, worded with each locale's existing
  board term from `board.json`. The `board.*` keys are a lazy catalog group the entry cannot name.
- No Steer on a board wake: its text is an instruction for the model, and an urgent board event already
  takes the emergency fast path (`crates/goat2-board/src/wake.rs` `fast_path`). Other host wakes keep Steer.
- The tooltip shows the same label, so hovering never reveals the raw prompt.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_board_hotfix_queued_ui` | board hotfix lane | web Queued banner board wake notice | see PR (2026-12-16) |

## Verification Proofs
- `node apps/web/scripts/check-entry-bundle.mjs`, baseline `7127eab00a` -> change: entry 1,422,457 ->
  1,422,461 B gzip (+4; +43 B raw, the English catalog entry); first frame "threads with a terminal drawer"
  2,956,672 -> 2,956,752 B gzip of 2,960,000 (3,248 B headroom); check passed.
- `vitest run src/threads/QueuedMessages.test.tsx src/composer/ComposerQueuedMessages src/i18n` -> 122 passed.
- `pnpm check:i18n` -> 9 languages, 0 missing keys, 0 problems. `pnpm check:ratchets`, `pnpm lint:oxlint`,
  `node --test apps/web/scripts/check-entry-bundle.test.mjs` (15/15) -> pass.
- `pnpm -r typecheck` -> exit 0. `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- `vitest run --project browser src/composer/ComposerQueuedMessages.browser.test.tsx` -> 2 passed; its light and
  dark screenshots show the board wake as "Board update" with Remove only, beside a pull request wake with Steer.
- Review: Codex `gpt-6.1-terra` high, round 1 on `184db94392` -> VERDICT: PASS, no P0/P1. Its P3 (an agent's
  system send with the same prefix keeps its row) is covered by a test added after it.
- NOT RUN: Playwright e2e, `ci:web` jobs (run on the PR), a second review round (none needed).

## Open Gaps
- None in scope. The transcript row of a delivered board wake is a separate surface and was not changed.

