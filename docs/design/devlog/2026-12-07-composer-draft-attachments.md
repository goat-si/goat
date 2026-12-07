# Composer draft attachments survive navigation (goat-si/goat#4259)

## Goal
A person types text and pastes an image into a chat composer, opens another screen (Settings), and comes back: the
draft still holds both the text and the image chip, with its upload state, and the message sends with the image.

## Baseline & Audit Evidence
- Baseline: origin/goat2 `6a58c05b5a` (2026-12-07). No open or closed PR and no commit names #4259 (`gh pr list --search 4259`,
  `git log --grep`); the hook and upload queue were unchanged on the tip.
- Observed (red-first, `apps/web/e2e/composer-draft-attachments.spec.ts` on the baseline): after Settings and Go back, the text
  "Look at this" is restored and the image chip count is 0, in the thread composer and in the bot chat composer.
- Inferred from code at `6a58c05b5a`: `apps/web/src/v1/seam/goat2/useComposerAttachmentUploads.ts` kept entries in `useState`, and
  its unmount cleanup called `releaseAttachmentUpload` and `URL.revokeObjectURL` for every entry; a thread switch reset them.
  Text lives in the localStorage draft store (`apps/web/src/v1/seam/goat2/composer/composerDraftStore.ts`), so it survived.
- GOAT 1 (`apps/web/src/composerDraftStore.ts:331-349` @ `916b5ccc1b2`) kept draft images in its module-level draft store per
  thread and also persisted image data URLs to localStorage (`:2095-2125`).
- Phone: `apps/mobile/src/state/use-composer-drafts.ts` already keeps `attachments` in `ComposerDraftSchema` (module store,
  written to the drafts file), so the phone draft path has no such gap. No mobile change.

## Decisions
- Staged entries move to a module store (`apps/web/src/v1/seam/goat2/composerAttachmentDrafts.ts`) keyed by host client and
  `[composer draft key, thread id]`; unmounting the composer no longer releases uploads or revokes previews; only remove and
  send do. The bot composer passes its `bot:<id>` draft key so it never shares the new-thread draft.
- Switching threads now keeps each thread's staged files for its return (as its text is kept).
- The app makes one host client per window (a host change reloads it), so there is no release on client change; browser
  tests release staged drafts in `afterEach` (`__releaseComposerAttachmentDraftsForTests`) so one test's uploads never reach
  the next test's fake host.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix_4259_draft_images` | fix lane #4259 | web composer attachments | see PR (2026-12-07) |

## Verification Proofs
- `playwright test e2e/composer-draft-attachments.spec.ts`: 2 failed on the baseline (chip count 0 after Go back), 2 passed with the fix.
- `vitest --project browser composerUploads.browser.test.tsx`: the thread-switch-and-return test failed on the baseline, 14/14 passed
  with the fix (3 consecutive runs); `src/v1/seam/goat2/composer`, `composerUploads`, `src/bot-home` browser tests 47/47.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`, `python3 scripts/v1-lift.py --check`: pass.
- `e2e/composer-enter.spec.ts:59` and `e2e/composer-folder-drop.spec.ts:60,102` fail on the baseline and with the fix alike
  (unrelated, pre-existing).
- NOT RUN: full browser and e2e suites; macOS desktop app build (TS-only web change).

## Open Gaps
- P2: a reload (or app restart) still drops staged images while the text stays; GOAT 1 persisted image data URLs. Next step:
  persist ready uploads' ids or bytes with the draft (IndexedDB) and re-stage them on load.
