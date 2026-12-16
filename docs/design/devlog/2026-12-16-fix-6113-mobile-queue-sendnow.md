# Mobile Send now, delivery explanations and Bots recovery

## Goal

On a phone, start a parked input from a regular thread or Bot Home. Explain a failed
Bot send without exposing diagnostics. Keep known bots on screen while the Hub verifies
membership. Refs #6113 (4) and #6135 (3).

## Baseline and audit

At `6dd28c9977` on 2026-12-16 the issue reporters described queued Bot threads with no
active run and Pool lease failures. The owner also reported a blank Bots tab followed by
a channel-delivery error. These are reports, not local simulator observations.

Code inspection at that baseline found the following.

- `apps/web/src/composer/ComposerQueuedMessages.tsx:374-383` resumes the queue from the
  first message. `apps/mobile/src/features/threads/ThreadQueueControl.tsx:241` already
  starts a selected run but its action is English only. Bot Home lacks a queue control.
- `packages/client-runtime/src/goat2/botChannelMethods.ts:425` maps a host error before
  `packages/client-runtime/src/goatBot/sendQueue.ts:316-329` handles it. The latter kept
  only terminal rejection information. A renderer alone cannot recover the cause.
- `apps/mobile/src/features/goat-bot/useMobileBotRoster.ts:103-110` excludes Pool reads
  from the per-computer cache. Reusing that cache could reveal another owner's rows.
  `packages/client-runtime/src/goat2/botMethods.ts:233-258,698-704,790-918` waited for
  exact counts, lacked a remote read deadline and reused channel delivery errors.
- GOAT 1 at `bd37d35b33` selects the queued run at
  `apps/mobile/src/features/threads/ThreadQueueControl.tsx:241` and keeps per-computer
  rows at `apps/mobile/src/features/goat-bot/useMobileBotRoster.ts:98`. Pool owner
  validation and a Bot Home queue control are new here. No new v1 source was copied.

## Decisions and implementation

Branch `goat2_fix_6113_mobile_queue_sendnow`, integrated code at `eb0143e64d`.

1. Keep the thread sheet's selected-run command. In Bot Home, show Send now after
   1.5 seconds continuously queued without an active run. The route dispatches
   `resumeThreadQueue` without a run ID. Suppress duplicates and reset on target change.
   Initial implementation `d5103cb7aa`, compiler fix `046ad080be`, route tests `53339baf90`.
2. A pattern-based sanitizer in `98c3c24569` could miss credentials. Replace it with
   five local categories before the error loses its meaning in `mapBotError`
   (`0eb997e76e`, `eb0143e64d`). Retryable failures use one muted, tail-ellipsized line.
   No category means no additional line. Retry clears the category. Only fixed catalog
   text reaches this line, and the category is never saved in the outbox. A disconnect
   before sending differs from a lost acknowledgement. All nine catalogs updated
   in `d5103cb7aa` and `b14fb404b1` without new plural rules.
3. Match every required Hub ID, tolerate unrelated frames, and bound remote reads
   to the same three-second budget as direct reads (`f80e081025`, `46d9d4dbda`).
   Retain verified rows in memory through remount, partial reads and failures
   (`5afac67a73`). Check the owner, mapping, session, account, pairings, read epochs,
   refusal and expiry. A cold direct Hub can display owner-mapped profiles from the
   current applied cards stream while the complete list is pending (`eb0143e64d`).
   Display rows cannot change membership or authorize chat. A compact notice offers
   retry when available. Unresolved owner discovery leaves the skeleton after three
   seconds. No changes to Rust, host scheduling, shared contracts or ratchet limits.

## Verification

- Reported by the build tasks on 2026-12-16, red before the fixes were missing queue
  and reason UI, untranslated actions, lost brain-fence reason, no remount rows, an
  indefinitely pending empty screen and starvation behind an unrelated card.
- Observed while integrating `46d9d4dbda`: a silent remote request still pending at
  three seconds before the change, then 89 focused runtime tests passed including
  cancellation and an old reply arriving after a new request.
- Observed while integrating `eb0143e64d`: the cold preview returned no rows before
  wiring. A remote disconnect during lookup incorrectly reported unknown delivery.
  Both new tests passed after fixes. Focused runs with `pnpm --filter @goat/mobile test`
  on 10 affected files passed 156 tests. `pnpm --filter @goat2/client-runtime test` on
  the six bot methods, channel, queue, category and row files passed 176 tests.
- Initial combined runs caught a React Compiler bailout, missing translations and a
  production file over budget. The fixes kept the logic in existing modules.
  Observed `pnpm check:ratchets` pass at 353 of 353 runtime production files and
  `node scripts/check-discipline.ts origin/goat2 HEAD` report zero findings.
- Local Terra high review reported two P1 defects on `046ad080be` (arbitrary error
  text and a silent remote read). The same reviewer passed `eb0143e64d` with no
  outstanding findings. Final head gate results belong in the draft PR.

## Handoff

NOT RUN: Release Hermes iOS Simulator proof. The build host lacks Xcode. The coordinator
will use the paired simulator procedure in `.agents/skills/test-goat-mobile/SKILL.md`
on the pushed draft head. Capture both queue actions, the failed caption and the populated
Bots tab, then upload the screenshots to the draft. The replay seed does not itself
induce a Pool lease failure. Cold display requires an identified owner and applied
profiles. A secondary-only connection must obtain the remote Hub's answer first.

## Integration check

On `cef8005429`, observed 5,028 runtime and 11,373 mobile tests pass with the optional
fleet measurement skipped. Recursive types, lint, i18n, surface parity and discipline passed.
The final ratchet caught `goatBotScreenTestHarness.tsx` at 1,005 lines after adding
line-limit and ellipsis assertions. Reusing React Native's TextProps keeps the assertions
and reduces the file to 997 lines. The draft records the repeat gates on the corrected head.

## Simulator finding: thread Send now on GOAT 2

The Release Hermes simulator run on merged head `7bb67d92c2` (GOAT Dev iPhone, isolated
scratch host from `scripts/mobile-paired-e2e.ts`) stopped a turn with one follow-up
queued, opened the thread queue sheet and tapped Send now. The sheet showed "Could not
send the queued message" and the host received no command.

Cause: with a paused queue the sheet called `resumeThreadQueue` with the row's `runId`.
`packages/client-runtime/src/operations/commands.ts` turns that into `queued-run.start`,
which `packages/client-runtime/src/goat2/commandMethod.ts` does not map, so it fails as
unsupported before sending. The GOAT 2 host's `resume_queue` frame takes only a thread ID.
The sheet test mocked the command and asserted the `runId` call, so it passed.

Fix in `apps/mobile/src/features/threads/ThreadQueueControl.tsx`: Send now resumes the
queue without a run ID, as web does. A later row first moves to the head with
`queued-run.reorder` so the chosen message runs first. The sheet test now expects no
`runId` (red on the old code with `runId: "in-held-1"`) and covers the second row.

Observed: `pnpm test src/features/threads/` 204 files and 1,185 tests passed, mobile
`tsc --noEmit`, oxlint on both files and `pnpm check:ratchets` passed. The Release
simulator proof for the head carrying this fix is in the PR description.
