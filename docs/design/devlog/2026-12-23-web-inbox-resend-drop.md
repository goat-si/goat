# Web Inbox: Resend / Drop for a failed engine start

## Goal
A request that needs a fixed answer (resend, sign-in, secret, handoff) never shows the Inbox's free-text question. A
resend shows Resend and Drop and sends `resend` or `dropped`, for a thread on this machine and on another one.

## Baseline & Audit Evidence
Baseline: `origin/goat2` at `0d6a765007c` (2026-12-22).

- Reported (owner, screenshot): "The engine could not start. Retry or drop?" opened as "Type your answer..." with
  Dismiss and Submit answer.
- Observed: `hostItemToPendingRequest` (`apps/web/src/inbox/feed.ts:298`) builds the card. It gave resend and sign-in the
  right question id but no options and no `allowCustomAnswer: false`. `projectHostDecisionItem` feeds the list and the
  counts. Nothing in Web reads the `pending.questions` it carries.
- Observed: the submit path sent `resend` for any answer other than the exact word `Drop`, typed words included.
- Observed: the host lists another machine's ask as a summary without a request id
  (`crates/goat2-host-ws/src/ws/feeds_inbox.rs:279,306`). The Inbox never matched it to the live request of its thread,
  and `InboxBridge` refused any other id, so it could not be answered even once the thread was loaded.
- Observed: the host accepts only `resend` and `dropped` for a resend
  (`crates/goat2-host-core/src/core/actor/resolve.rs`), so Dismiss could only fail.

## Decisions
- (lane) The dock and the Inbox build the resend and sign-in questions with the same functions
  (`resendUserInput`, `signinUserInput` in `apps/web/src/dock/requests.ts`).
- (lane) A summary without a request id shows its choices disabled, with the existing "not loaded yet" text, until its
  thread names the request. Then the card stays on that request while it is open, also when the thread asks another
  one, and a choice never carries over to the next one.
- (lane) A question whose questions are missing, or a kind this client does not know, can only be dismissed, as in the dock.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/web-inbox-resend-drop-parity` | Web Inbox lane | Fix and tests | see the PR (2026-12-23) |

## Verification Proofs
- Nine new tests failed on the baseline source and pass with the fix (`apps/web/src/inbox`).
- `vitest --project unit --project unit-compiled src/inbox src/bot-home/BotChatTabs.test.tsx`: passed.
- `vitest --project browser src/inbox/InboxScreen.browser.test.tsx`: passed.
- Independent review of the first commit: no P0 or P1. Its P2 (a newer ask replaced the one being answered) is fixed with
  a test that failed before the fix.
- Web typecheck, `check:ratchets`, `check:i18n` (9 languages), `check:frontend` and oxlint on the changed folders: passed.
- NOT RUN: a packaged desktop app against two live machines, the full web suite locally.

## Open Gaps
- Another machine's plain approvals and decisions are still answered in their thread: only question-type asks are bound
  here. The relaxed guard does let "Not now" on another machine's Codex hooks notice through, which already named the live
  request.
