# Part 7-02: mobile offline outbox and first-reply-wins approvals (§3.2-3.3, H-36)

Lane: Part 7-02, `$cxc-loop` single cycle (P, dual A-gate, B, dual C-gate, D). Base: `origin/goat2` 441baf2c35.

## Audit (observed on the base)

- Thread chat outbox (`apps/mobile/src/state/thread-outbox-*.ts`) is already durable (one file per message under
  `Documents/thread-outbox`), with queued, sending and conflict states and Retry/Discard. No change needed there.
- GOAT Bot sends go through `createGoatBotSendQueue` (`packages/client-runtime/src/goatBot/sendQueue.ts`), used
  only by mobile (`useMobileGoatBotSession.ts`). It is memory only: an app kill drops every unsent bot message
  silently. A message written while the computer is offline (`canDispatch` false) or whose send fails with a
  transport error becomes `failed` ("Not Delivered", Retry, Discard) and stays there after reconnect until the
  person taps Retry.
- The host answers a second approval answer with `request_not_found` ("request is not open",
  `crates/goat2-host-core/src/core/actor/resolve.rs:93`), so the first reply wins on the host already. Mobile
  receives it as `OrchestrationV2DispatchCommandError{detail:"request_not_found", cause: Goat2CommandError}`
  (`packages/client-runtime/src/goat2/commandMethod.ts` mapDispatchError) and shows it as a raw error under
  the card (thread, child approvals, Decisions, Inbox). No client says the request was answered elsewhere.

## Plan

### U1 Bot outbox (client-runtime, pure)

- `sendQueue.ts`: an entry that could not be dispatched (`canDispatch` false) or whose send failed with a
  transport/connection error is `failed` with `waitingForConnection: true` (new optional field on
  `GoatBotPendingInput` and on the `failed` `GoatBotDelivery`). Rejections and other errors are unchanged.
- New `resume()`: re-queues every waiting entry (same key, same order) and pumps. Callers run it when sending
  becomes possible again. Retry/Discard keep working on waiting entries.
- New `persist` option: called after every change with the entries not yet accepted (key, text, attachments,
  createdAt, bot, taskId, questionId, rejectionReason). New `restore(records)`: adds stored entries back as
  waiting (rejected ones stay rejected), skipping keys already held or already acknowledged.
- `rows.ts` copies `waitingForConnection` into the failed delivery.

### U2 Bot outbox (mobile)

- New `features/goat-bot/goatBotOutboxStorage.ts`: one JSON file per computer at
  `Documents/goat-bot-outbox/<encoded environment id>.json`, written atomically (`writeFileAtomically`),
  writes serialized per computer (latest wins), decoded with an Effect schema (attachments with
  `DraftComposerAttachmentSchema`); unreadable files are reported and left in place, never silently dropped.
- `useMobileGoatBotSession.ts`: the session's queue persists through it; a new session restores from it
  (retaining restored attachment files like a fresh send); `resume()` runs when the session can send again;
  `disposeMobileGoatBotEnvironment` (environment removal / revocation) deletes the file.
- `GoatBotPersonCaption`: a waiting message reads "Waiting for connection" in muted text (sends by itself
  when the computer is back), keeps Discard, and shows Retry only while sending is possible.

### U3 First reply wins on every client surface

- New `packages/client-runtime/src/state/approvalResolution.ts`: `isApprovalAnsweredElsewhere(resultOrError)`
  for an atom command Failure, a dispatch error or a `Goat2CommandError` whose reason is `request_not_found`.
- `PendingApprovalCard`: when its `onRespond` result is answered elsewhere, the card switches to "Already
  answered", says another device or the agent answered first, and hides its buttons (idempotent: later taps
  do nothing; the card leaves when the projection drops the request).
- Callers return their result and drop the red error for this case: `use-selected-thread-requests`,
  `ChildThreadApprovals`, `useDecisionInbox` (Decisions screen and Inbox tab).
- All new user-facing strings go through `useSafeGT` with entries in all 9 mobile catalogs.

### Invariants

- `crates/goat2-host-core/src/`: no file touched.
- Web is unchanged: it does not use the bot send queue, and its approval UI is out of this slice.

## Verification plan

- client-runtime: `sendQueue.test.ts` (waiting, resume, persist/restore, transport failure) and
  `approvalResolution.test.ts`.
- mobile: storage round trip and unreadable file test, caption test, PendingApprovalCard answered-elsewhere test,
  i18n catalogs and React Compiler coverage, typecheck, oxlint, frontend layers, ratchets, discipline.

## A-gate (dual, Codex gpt-6.1-terra xhigh, 2026-12-13): CHANGES_REQUIRED, all P1s taken

- Durability before send: a new bot message is saved before its first attempt (`durable` gate in the queue);
  saves wait for the read-back, so an empty queue never overwrites kept messages; a failed save is reported and
  the message still sends (losing it then needs the save to fail and the app to die before the send).
- No automatic resend of an unknown outcome: the host's dedupe cache is bounded (`dedupe.rs`), so only
  messages never attempted or retried by the person (`waiting`) send by themselves; a send in flight when the
  app stops is restored as `failed` (Retry).
- Order: restore skips keys already held, accepted in this session (bounded set) or shown by the server; removing
  a computer deletes its file with or without a session, and a save pending from before is dropped.
- Wording: `request_not_found` only proves the request is closed, so the card says "This request is no longer
  open" and that another device may have answered it or the agent closed it.
- Watch: a reply that lost is a final `closed` outcome, acknowledged as accepted, a redelivery is a duplicate.
- Web parity (P2, follow-up): web's Inbox (`apps/web/src/inbox/InboxDecisionDetail.tsx`) still shows the host's
  error on a second answer; it uses its own host client and is out of this mobile slice.

## Build notes

- `client-runtime-nonshim-prod-files` is at its ceiling (353/353), so the classifier lives in
  `packages/client-runtime/src/state/threadRequests.ts` (`isApprovalRequestNoLongerOpen`), not a new file.
  `declinePendingApprovals` no longer blocks a redirect on a request that is already closed.
- The base was red on the two mandatory mobile gates (`origin/goat2` 084ca60dfa still is): #5836 left 12
  untranslated strings and two React Compiler bailouts (`try/finally`) in
  `apps/mobile/src/features/home/MobileThreadGroupsSection.tsx` and
  `apps/mobile/src/features/settings/MobileProjectTaskFolderSecretsCard.tsx`. Fixed here: catalog entries in
  all 9 locales, `try/finally` rewritten as promise chains with the same behaviour.

## Verification (fresh, on 2d90c5af36)

- `pnpm --filter @goat/mobile exec vp test run --project unit src/reactCompilerCoverage.test.ts src/i18n/catalogs.test.ts`:
  1980 passed, 0 failed (3 failed on the base before the fixes above).
- `pnpm --filter @goat/mobile typecheck` and `packages/client-runtime` typecheck: exit 0.
- Mobile targeted (`goat-bot`, `decisions`, `watch`, `threads`, `agent-awareness`, `workspace`, `home`,
  `settings`, `state`): 588 files, 4249 tests passed. client-runtime `src/goatBot` + `src/state`: 179 files,
  2190 passed.
- Red-first, observed: `useMobileGoatBotSession.outbox.test.tsx` fails 2/2 on the old session file and passes
  with the change.
- oxlint on every changed file with `--deny-warnings`: exit 0. `check-frontend-layers --changed origin/goat2`: ok.
  `pnpm run check:ratchets`: exit 0. `check-discipline origin/goat2 HEAD`: 0 findings.
- `crates/goat2-host-core/src/`: no file touched.

## C-gate (dual, Codex gpt-6.1-terra xhigh) on 2d90c5af36

- Reviewer 1: CHANGES_REQUIRED, four P1s, all fixed with red-first tests where a test could show it:
  1. An attempt could start before its `failed` (attempted) state was saved, so a kill right after the server
     took it left `waiting` on disk. Fix: with a store, the attempt starts after the save that records it.
  2. A list taken before the read-back could overwrite kept messages. Fix: saves write the newest list once the
     read-back is done (`newestRecords`); red-first observed (fails on the old line, passes now).
  3. A save waiting on the read-back could recreate a removed computer's file. Fix: a disposed session saves nothing.
  4. A read failure read as empty and later saves overwrote the file. Fix: `load` rejects on a read or set-aside
     failure and that session saves nothing (messages still send).
- Reviewer 2: PASS. P2 follow-up: Inbox tab staged inline approvals (`InboxTabScreen.tsx` flush of staged
  approvals) drop the closed result, so their row shows no closed notice; the hook releases the lock without an error.

## C-gate round 2 (reviewer 1, continued) on 2f3864bb7b: CHANGES_REQUIRED, two P1s, fixed

- The four round-1 P1s were confirmed closed except as below.
- A failed save of the attempted state still let the attempt go while the disk said `waiting`. Fix: each entry
  remembers what the last successful save holds (`stored`); an attempt is refused while that is `waiting` and
  the message fails with Retry. With nothing on disk (store unusable) it still sends: no restart can send it twice.
- One failed read blocked saving for the whole session. Fix: a save after a failed read reads again first, and the
  queue saves again with backoff (1 s doubling to 30 s) after a failed save, so a message kept while storage
  failed is saved once storage works. Tests: `sendQueue.test.ts` (refused attempt, backoff save) and
  `useMobileGoatBotSession.outbox.test.tsx` (read that fails once).
- Review rounds are now used up (two, AGENTS.md review rules).

## Merge of origin/goat2 82fa011ed0

- #5894 landed the same base fix (missing i18n keys and React Compiler bailouts from #5836) while this PR was open;
  the merge takes goat2's versions of the two files and catalogs, and this PR now adds only its own three strings.
