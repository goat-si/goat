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
