# 2026-12-19 · Native iOS GOAT Bot follow-up, pass 5 rows and the Decisions route

Lane S2 (branch `goat2_nt_ios_s2_goat_bot`, base `goat2_native_ios_trunk`), after lane 12A finished. It carries the
delivered heads of #6543 (Bots) and #6544 (Inbox). RN truth: `apps/mobile/src/features/goat-bot/**`,
`features/decisions/**` on `origin/goat2`.

## What changed

- First load: a failed first bot list left the chat on a spinner because Retry only reloaded a chat. Retry now lists the
  bots again (RN Try again, `GoatBotRouteScreen.tsx:266-283`, `GoatBotScreen.tsx:1113`).
- Bubbles: the long-press menu is Copy, Select text, Share; Select text opens the whole message in RN's sheet
  (`GoatBotMessageActions.tsx:77-81,150-200`).
- Run panel: RN's header line ("{Word} · {time}, finished … · {origin}"), run times with the locale's hour cycle, the
  reply clamped to six lines with Show more / Show less, "Couldn't read runs", and the dispatch error only for the
  routine's last run (`MobileRoutineRunStrip.tsx:42-195`, `routineRuns.ts:142-195`).
- P5A2-03: the Bots plus is hidden while its only destination, Add Environment, is unregistered.
- P5A2-01/02: on a client without the screen's calls GoatBot and the Decision inbox show a not-attached notice with no
  Retry, never the raw bridge error.
- Decisions route (RN `Stack.tsx:708-712`, `DecisionsRouteScreen.tsx`): the one-at-a-time queue built from the Inbox
  port, registered, and its waiting row (`DecisionInboxRow.tsx`) at the top of the split-view thread list. Omitted for
  missing data: targeted handoff and origin task (`:75-86,116-130`), overflow and remote_outdated rows (`:165-170`),
  per-thread errors with Retry (`:172-189`), unlisted approvals (`:190-194`).

## Decisions

- Not ported, hidden as in RN when unavailable: composer model pill, dictation, Stop and send and live voice (no
  transcriber or model catalog in the app), the proactive Draft reply (needs the host's signed draft challenge). The
  check-in form needs no change: RN never shows it on a GOAT 2 paired phone (`mobileBotRoutineEntry.ts:24-43`).
- `CutoverGatedGoatCoreClient` wraps the real client, so the not-attached checks see the wrapper. That is correct for
  the app today; when the live client lands the wrapper must forward the bot and decision calls through its gate.

## Missing client calls (for the FFI owners)

GOAT Bot: list bots, chat snapshot and events, send, stop, reset session and memory, approvals, chat tabs, briefings,
home, routines (`GoatBotClientCalls`); createBot. Decisions history: `decisionItems`. Inbox: answerSecretRequest,
respondHandoff; per-thread read errors and unlisted approvals.

NOT RUN: interactive simulator capture (evidence is headless renders from the iOS Simulator test runner).
