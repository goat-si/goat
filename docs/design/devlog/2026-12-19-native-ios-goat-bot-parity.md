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

## Inbox answers and parity pass 6 (branch `goat2_nt_ios_s2_inbox_answers`)

- Inbox question answers go to the host through `answerDecision(decisionID:answers:)` (lane S7, #6551), shaped like RN
  `buildPendingUserInputAnswers` (`packages/goat2-client/src/shared/userInputDraft.ts:79-207`): a typed answer wins,
  a multi-select sends its values in option order, a single choice sends `value ?? trimmed label`, and Submit
  answers stays off until every question has one. The preview's dec-ask-2 Inbox question now uses the thread card's
  question id, so a demo answer lands on the same request.
- P6G3-04: the GOAT Bot composer's / and @ menu on the shared trigger engine: `/clear` at the start of a message
  (and a typed `/clear` resets instead of sending), `@` machines and threads. Not ported for lack of a native
  source: `$` skills and provider commands, `/model` (no model menu), `@bot` (RN makes the picked bot the
  recipient; the bot send call has no recipient).
- P6G3-01 Decisions row above an empty split-view list; P6G3-02 paused line printed once on Decisions; P6G3-03 the
  roster retry and unavailable notices stand alone (no header that opened an empty Home, no composer); P6G3-05 a named
  bot never falls back to another; P6G3-06 the unattached GoatBot route keeps its "GOAT Bot" title.
- Missing client call still open: the run reply read (`channelEnvironment.getInput`, `MobileRoutineRunStrip.tsx:103-110`).

## Parity pass 7 (branch `goat2_nt_ios_s2_goat_bot_p7`)

- P7T1a-04: GOAT Bot artifact rows open the registered artifact viewer on the artifact's machine id, its own or the
  open chat's (RN `GoatBotNativeFeed.tsx:690-698` uses the chat's environmentId). A machine name is never identity:
  without an id, or when the id is not in the workspace, nothing opens.
- P7T1a-05: the Home sheet's Channels action shows only while `SettingsChannels` can open (RN `MobileBotWork.tsx:722`).
- P7T1a-08: Pair a machine in the decision history pushes Add Environment with `intent: hub` (RN
  `SettingsDecisionInboxRouteScreen.tsx:87`).
- P7T1a-13: a member with no session thread opens GoatBot with the roster's machine, and the screen opens the bot on
  that machine when two machines list the same id (RN `BotsTabScreen.tsx:500-510`).
