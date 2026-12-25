# Drafts and waiting messages through a host restart

## Goal
A signed-in desktop user keeps what they typed or sent when the local host restarts: drafts with their files, chips,
pastes and half-written answers also over an app quit or update, waiting messages while the app stays open. None of it
ever crosses to another account, a signed-out host, a refused device or another host.

## Baseline & Audit Evidence
Baseline `origin/goat2` 8d09bebbef (2026-12-25).

- Reported by the owner's lane in the real desktop window: a message sent while the host was down vanished when it came
  back, and the composer was empty after a host restart and after an app quit.
- Inferred from code: drafts (`apps/web/src/composer/composerDraftStore.ts`), their files
  (`apps/web/src/composerDraftIdb.ts`) and the send queue hung on `hostStorageScope`, which hashes the host's credential,
  new at every host start. The queue is also sealed with it, and `replace()` in `apps/web/src/host/HostProvider.tsx`
  handed nothing to the next client.
- Observed in tests on the baseline: while `/api/account/status` answers 503 the boot screen stays about 28 s, then an
  empty editor opens under an unverified client. What was typed there was lost at the next switch.
- While a question is open the composer's draft is its answer and the person's message waits in
  `apps/web/src/dock/keptDocks.ts`, in memory. Keeping only the draft would have brought the answer back as a message.

## Decisions
- Desktop drafts, files and kept answers use the owner scope of #6223 (`hostUiScope`: account, sign-out generation,
  host fence; no credential, no port). Cards, the sealed queue and the prompt history keep the credential's scope. A
  `?host=` page, the hosted browser and a signed-out window keep their present rules.
- Queue (`apps/web/src/host/ownerHandover.ts`): kept in the window's memory from the restart until an answer about the
  account, for as long as the window lives. A 503, a timeout, a network error or the next restart ends nothing. Another
  account, a sign-out, a 401/403 or a moved generation or fence ends it. Nothing new is written to disk.
- An entry already written to the old host becomes "not confirmed" and is never sent again by itself (the outbox rule).
  Resend keeps its request id, and the host's check reads its thread log (`accept.rs` `prior_input`).
- Coordinator decision (2026-12-25): the window is not blocked while Pen does not answer. After the boot screen's present
  time the app opens under the unverified client, a quiet line says so, and new messages go to the local host as before.
  What is typed then goes to the account this window had before, or on a cold start to the first confirmed answer unless
  a sign-in or a signed-out answer came first. Otherwise it is dropped, as before.
- An earlier draft and newly typed text for one thread are joined, the earlier one first, with the pastes, chips and
  files of both. The recipient is the newer draft's.
- A desktop 401/403 counts only when it answers the token the preload gives now and no new one comes for 20 seconds
  (`apps/web/src/host/hostRefusal.ts`, account read and socket). A host service restarts on its own port and refuses the
  old token first. The app notices after two health checks 5 seconds apart. Meanwhile the window is "not confirmed".
  A `?host=` page has no preload and takes a refusal at once, as before.
- A draft or a kept question over 16 KiB loads from IndexedDB. Until it is there the question dock takes, gives back and
  writes nothing, and typed text waits to be joined to it. Files whose write the disk refused stay the draft in memory.
- The app quit while a question held the composer: a late confirmation keeps the message set aside, joins the message
  typed meanwhile to it, and never puts either into the answer.
- Someone who chose local use has given no answer about the account, so the cold start rule covers them.
- `presentOwner` and `onSameOwner` in `apps/web/src/host/ownerHandover.ts` tell stores that keep text per client when
  the same owner's next client is there. The commit dialog and the other forms are to use them in their own lanes.
- Drafts under credential scopes name no provable owner: they are not adopted and nothing is deleted. Text ages out of
  the store's bounds (50 drafts, 1.5 M characters). Old file records stay in IndexedDB, desktop adds none per restart.
- The queue over an app quit is a separate decision. No text may claim it: the
  disconnect banner now says messages wait while the window is open, the update question that conversations are kept.

## Use without signing in (owner decision 2026-12-25)
- Someone who chose "continue locally" in the desktop app is an owner of their own (apps/web/src/host/hostIdentity.ts,
  localUseScope): drafts, files, answers and the place in the app stay through closing, a reload, a quit, an update and a
  host restart. The queue follows the rule above.
- It opens only on the running host process's own answer that nobody is signed in, together with the choice. A 503, a
  timeout, a network error or a refusal opens nothing.
- Its scope holds no account generation and no fence, so a sign-in or sign-out neither moves nor empties it. An account's
  sign-in hides it and ends waiting messages, signing out and choosing local use again brings the text back.
- What was typed in this window while nobody was signed in goes there when the person chooses local use.
- A started sign-in takes the choice back, but what is open stays until the host names an account, also over a host
  restart. After a refused token the host has to say again that nobody is signed in.
- Accepted by the owner: everybody who opens the app signed out on the same computer account can read this text. It is
  plain text in the app's browser storage, as drafts always were.
- "The same host" is the app's own host, named by the app's origin as for a signed-in owner. The page has no host id
  before it connects, so a data folder replaced under the same app is not noticed.

## With fix/sweep-urgent-web (e61914d2f3, on goat2 as d4954f11ca)
- Retry on a boot screen is one more question beside the first read's schedule. It uses no attempt and moves no end, on the
  first start and after a host restart alike. An answer it gets ends the wait at once, one that never comes stops nothing.
- Someone who chose local use and is in stays in when they start a sign-in while the first read is open. Nobody else gets in.
- A Git action forgets only the kept text it really sent (forgetSentGitDialogText).

## Seen in the pictures of #7380
- The boot screen counts from the start of this wait (BootScreen.tsx). Boot screens within a second of each other are one
  wait. The first start keeps the page's clock, so it still takes over from index.html without a jump.
- The quiet account line moves the window as the top bar does, in the main window and the popout, and keeps clear of the
  traffic lights at every zoom and of the captions of Windows and Linux.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/keep-text-over-host-restart` | drafts and queue over a host restart | apps/web | see the lane report (2026-12-25) |
| fix/keep-text-signed-out | use without signing in, on top of it | apps/web | see the lane report (2026-12-25) |

## Verification Proofs
- `vitest run --project unit src/host/hostRestart.test.tsx`: 57 pass. Of the first 39, 21 failed with the baseline's
  sources. The later ones failed before their fix or with their rule removed.
  The isolation tests also pass on the baseline. Each was shown to fail with its rule removed (owner comparison, the
  authoritative answer, the sign-in in between, the `?host=` limit).
- `vitest run --project browser src/host/hostRestart.browser.test.tsx`: the real thread, remote thread and bot chat, and
  files through IndexedDB failed with the baseline's sources and pass after. So do four for the review's findings.
- Independent review of 1cf77f8dad (Codex): one P1 and three P2, each reproduced by a failing test, then fixed.
- Second and last round, on 7348e3ca47: two P1 (Send worked while the kept question record loaded, a record the disk did
  not give back was written over), each reproduced and fixed. One P2 stays open, see below.
- Review by a new reviewer on 8f52cc5d69 (those fixes and the refused old token): two P1 (a message for another bot and a
  typed command skipped the loading guard, a refused token could be waited for again after each short endpoint loss), each
  reproduced and fixed. One P2 stays open, see below.
- vitest run --project unit src/host/signedOutUse.test.tsx: every line of the decision, the wanted behaviour failed on the
  first branch. The isolation cases fail with their rule removed.
- Review of 64e2b2db1b (use without signing in): two findings reproduced and fixed (the choice alone opened local use again
  after a refused token, a host restart during a started sign-in dropped it). A third is older than this work, see below.
- Second and last round, on f1c3087245: a hung question of a click could stop the schedule (P1), choosing local use spent the
  signed-out fence too early (P2), kept Git text was compared without its outer spaces (P2). Each reproduced and fixed.
- No test of #6023 or #6223 was changed.
- NOT RUN: the packaged desktop app with a real host and Pen.

## Open Gaps
- A window writes the signed-out fence once. If another window signs an account in and closes, and the host is then signed
  out where no window hears it, that same account finds its earlier state again after its next sign-in. Measured the same
  on 8d09bebbef. Only the account's own state is concerned, so the rules of #6023 were left as they are.
- Queue over an app quit: ask before quitting while messages wait, then a sealed queue with Electron `safeStorage`.
- An earlier draft over 16 KiB is replaced by newer typing when a key is pressed during the few milliseconds of its read
  back, or when the disk does not give it back. That is the present rule of the draft store (its spill browser test).
- A question record the disk did not give back is left alone for that page's life, also if storage recovers meanwhile. What
  that page sets aside for that thread then stays in memory only.
- An image still being compressed at the moment of the switch is not carried over.
