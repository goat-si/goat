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

## Parity pass 8 (branch `goat2_nt_ios_s2_pass8`)

Red first: `swift test --filter ParityPassEightTests` on the seam commit ran 10 tests with 30 failures; each fix
commit closes one row.

- P8A1-03: moved to its own pull request (see below); in this one an answered question frees its card when the
  send returns, as on the trunk.
- P8A1-04: options, the custom answer and Submit answers are off while paused, unoperable or sending
  (`InboxTabScreen.tsx:1161-1168,1185-1191,1510-1539`, `PendingUserInputBody.tsx:110-114`). RN also turns them off
  for a `not_resumable` request with its own notice; the native Inbox item has no such flag yet.
- P8A1-05: picking an @ suggestion dismisses the leftover trigger when it would still list rows
  (`GoatBotComposer.tsx:219-237`).
- P8A1-06: @ lists live threads with the machine named by id (`useGoatBotTriggerSources.ts:65-103`). Not ported:
  `$` skills and provider commands (no server-config call), `/model` (no bot model catalog or model settings route),
  `@bot` (the bot send call has no recipient). Recency order and deleted or subagent threads need values
  ThreadSummary does not carry yet (L8-06).
- P8A1-07: RN's headerless suggestion tray (`GoatBotSuggestTray.tsx:62-125`); `/` works before the workspace loads.
- P8A1-08: no header or composer until a bot is open (`GoatBotRouteScreen.tsx:266-286`).
- P8A2-04: the roster's machine is matched by id (`useMobileBotRoster.ts:534,555-577`).
- L8-10: `InboxDecisionItem` carries a required `machineID` and `createdAt`; `sourceLabel` and `ageLabel` are gone.
  Groups are named from the workspace by id (else the id), the thread label prefers the workspace thread, and the
  queue follows RN `orderDecisionQueue` (`decisionInbox.ts:416-438`).
- L8-12: `BotRosterItem` carries `machineID`, `ownedAskCount`, `workingStartedAt` and `latestAnswerExcerpt`; the row
  ports `botStatusLine`, `formatWorkingSubtitle` and `goatBotPlainLine`, ticking each minute while shown.

Live Inbox kinds (for the client bridge): RN's Inbox holds only durable decisions and each thread's pending
approvals, questions, secrets and handoffs (`decisionInbox.ts:856-960`). Host `DecisionItem` `source: decision` maps
to `.decision`; `pending_request` with kind `approval` (or a `pending.approval`) to `.approval`, `question` to
`.userInput`, `secret` to `.secret`, `handoff` to `.handoff`; `usage_limit` is dropped
(`decisionMethod.ts:135-136`). Run failures, running updates and completed results are not Inbox items in RN: they
are thread-list statuses (Failed, Working, unread).


Review (codex gpt-6.1-terra xhigh): round 1, round 2 and three bounded checks failed on P1s. Fixed in this pull
request: an Inbox request opens its thread on its own machine (the scoped ref goes straight to the navigator), and
every member tap names the bot's machine (the native GoatBot screen has no session lookup, unlike RN).

Taken out, by the coordinator's ruling after the last check failed: the Inbox hold that kept an accepted approval,
answer or decision busy until it left the queue, with reloads on a beat. Each round found another ordering where a
continuation of an earlier send (a timer, then a result, then a reload already in flight inside
`WorkspaceViewModel.refresh`) acted on a later send of the same request. Without a workspace event stream the hold
needs a reload whose result is tied to the send that started it, which belongs with P8A1-03 in its own pull request.
Here the card frees when the send returns, as on the trunk.

## Pass 8 walk findings and pass 10 Inbox rows (branch `goat2_nt_ios_s2_pass8b`)

From the keeper's walk of the Preview demo (trunk 4f0819c573 with #6664) and iOS parity pass 10:
- Demo members open in GOAT Bot: the Bots Preview roster and the GOAT Bot Preview service listed different bots, so a
  member tap (which names the member's machine) read "This bot isn't available." Over the Preview workspace client
  the GOAT Bot Preview service lists the demo main chat, then the roster's own members with their ids and machines.
  The demo roster gains rows in each status state (working with a start time, owned asks, a latest answer, waiting).
- @ lists threads newest first from `ThreadSummary.updatedAt` (RN `useGoatBotTriggerSources.ts:93-102`).
- The GOAT Bot composer and its / and @ menu stay above the keyboard. Measured: the screen could not be shorter than
  header 56 + chat tabs 44 + briefing 308 + composer 58 = 466 pt against about 440 pt left above an iPhone keyboard.
  `ThreadComposerColumn` did not fit this screen (its pending height is fixed from the last pass, so a composer that
  grows with the 220 pt @ menu cannot push it smaller); the screen uses its own stack where only the header, chat tabs
  and composer keep their height, the feed gives way first, then the briefing and the approvals share what is left.
  Deviation: RN keeps the header and chat tabs in the native navigation bar, so its briefing never has to give way.
  Verified on GOAT Dev iPhone by the gate relay at 64627fe2db (before the keyboard, keyboard open, /, @, Back with @
  open).
- P10O1-03: the Inbox machine pill names a selected machine that left the list (`MachinePillSelection.name`).
- P10CD-04: the Grouped / Focus toggle carries labels, the selected trait and identifiers; Phone Use cannot read
  traits, so this is not device-verified.
- Inbox tab bar accessibility: not reproduced on GOAT Dev iPhone in any expanded state; handed to the shell lane
  (sightings were on iPhone 17e).


## Pass 11 GOAT Bot rows (branch `goat2_nt_ios_s2_pass11`)

From iOS parity pass 11 on `goat2_nt_ios_s2_pass8b` at 64627fe2db:
- P11O-06: with the keyboard up, the @ menu with 5 or 6 matches overflowed when the composer was taller (several lines,
  a staged attachment, a banner) or the screen shorter (iPhone SE or mini leave about 350 pt above the keyboard,
  landscape less). The composer bar and the menu both fixed their own height. Now only the composer capsule keeps its
  height; the menu is as tall as its rows, at most 220 pt (RN `TRAY_MAX_HEIGHT`), takes what is left and scrolls, as
  RN caps it to the space left. `GoatBotKeyboardFitTests` measures a five-line composer with six @ matches at 350 and
  300 pt (red before the fix, 2 failures).
- P11O-07: the header button that opens GOAT Bot Home ends editing first, so the sheet never opens over the keyboard
  (RN `GoatBotScreen.tsx:344-351`).

Checks at the merged head (trunk 77003e5681 merged in): `swift build --build-tests -Xswiftc -warnings-as-errors` exit 0;
`swift test --skip-build -j 4` exit 0, 2024 XCTest, 48 skipped, 0 failures, 347 Swift Testing passed; generic iOS
Simulator `xcodebuild` with warnings as errors exit 0; `check-discipline` 0 findings.

NOT RUN: the fit test measures with NSHostingController on macOS; the small-iPhone device step with the keyboard up
goes to the gate relay.

## Pass 16 GOAT Bot routine create, edit and delete (branch `goat2_nt_ios_s2_routines`)

RN `e9e35007f2` (#6416, B-09) adds routine create, edit and delete to GOAT Bot Home. Rows R16-10, R16-11 and R16-15 of
iOS parity pass 16, ported on trunk `199585f931`:
- Routine access on the bot Home snapshot: the host's `mobileRoutineCrud`, settings:write, and the bot thread that keys
  the check-in. It is read-only by default, so a client without the calls keeps today's rows. The service gains
  `upsertCheckIn` and `deleteRoutine`. The shipping client forwards them to the bot calls and fails closed with
  `coreBindingNotAttached`. The Preview service reports a capable host and stores both changes.
- R16-10: "Check in on me" (RN `MobileBotCheckInForm.tsx:35-195`, `checkInPreset.ts:11-65`): shown on a capable host while
  the phone can write, until the bot has its check-in. Time wheel, Mon to Sun chips, 09:00 Mon-Fri by default, the last
  day stays, upsert keyed `goat-bot-check-in:{botThreadId}`, the save settles only if it is still the draft's own.
- R16-11: Edit and Delete chips, disabled without settings:write, "Delete routine?" with the title, "Couldn't delete
  this routine: {error}", and the permission, desktop and rotate-from-Edit copy (`MobileBotRoutines.tsx:60-101,269-295,357-399`).
- R16-15: Edit closes Home and, once the sheet has gone, pushes Settings > Scheduled tasks on the chat's stack so Back
  returns to the bot (`GoatBotScreen.tsx:705-720,1042-1049`). Gated on `navigator.canOpen(.settingsScheduledTasks)`. #6739
  registers that page on the trunk, so Edit shows in the app (`testTheAppRegistersScheduledTasksForEdit`). The rotate-from-Edit note follows Edit, so it never names a hidden
  control.
- Strings: `goat_bot_routine_delete_title`, `goat_bot_routine_delete_failed` and `goat_bot_routine_rotate_from_edit`
  with RN's values in 9 locales, in the iOS and Android catalogs.

Red: `GoatBotRoutineCrudTests` ran 12 tests with 32 assertion failures on the red commit, where the view model kept
today's read-only behavior behind the new names. Each fix commit lowered it (20, 4, 0).

Missing client calls (live-client lane, R16-09 and R16-16): `host_status.mobileRoutineCrud` per machine, the owner
settings:write grant, `scheduledTasks.upsert` (`create_scheduled_task` / `update_scheduled_task`) and
`scheduledTasks.delete` (`delete_scheduled_task`), through `GoatBotClientCalls.goatBotUpsertCheckIn` and
`goatBotDeleteRoutine`. RN call sites: `MobileBotCheckInForm.tsx:81-95`, `MobileBotRoutines.tsx:273-278`.

Not ported: RN shows the check-in form on older non-GOAT 2 hosts (`entry.checkInForm`). The native app only pairs GOAT 2
hosts, so that branch has no native case.

Review round 1 (codex gpt-6.1-terra xhigh) at 4f19d9d10f, FAIL:
- P1, the shipping client has no routine calls: rebutted. The coordinator ruled that a client without the calls shows today's read-only rows, and the live client reports no `mobileRoutineCrud`, so none of this UI shows on it.
- P1, Edit and the rotate-from-Edit note lead to Settings > Scheduled tasks, which is still read-only (#6739): raised with the coordinator. RN's page there has create, edit, delete and rotation (R16-12, R16-13, R16-14, Settings lane). Edit follows the coordinator's `canOpen` rule and shows only on a host that reports the flag, which today is the Preview demo.
- P2, a list read started before a delete brought the row back: fixed. The view model remembers routines deleted since the read started and leaves them out of its result (`testAReloadStartedBeforeADeleteDoesNotRestoreTheRow`, red before the fix).
- P2, the new form strings are English literals: the rest of the GOAT Bot screen is too. Only the three keys the coordinator named are in the catalogs.

## Pass 17 GOAT Bot rows (branch goat2_nt_ios_s2_pass17, after #6757)

- P17B-06: closing Delete routine by a tap outside or Escape (iPadOS) drops the pending delete. The dialog binds to deleteConfirmationPresented, and the Delete action carries the routine it confirms, so it still runs when the dialog closes first (RN MobileBotRoutines.tsx:287-294).
- P17B-07: a saved check-in reads the routines again in place. The list stays on screen while it reads and on a failed read, without the loading line (RN MobileBotCheckInForm.tsx:96-106).

Red: GoatBotRoutineCrudTests ran 17 tests with 3 failures, then 1 after P17B-06, then 0.
- Relay step 3 at 891f81316f: on iOS 27 a confirmation dialog in the Home sheet is drawn as an anchored popover with no Cancel. RN's Dialog.confirm is a system alert with Cancel first (apps/mobile/src/components/ui/Dialog.tsx:10-19). Delete routine and Run now are now system alerts built from GoatBotConfirmAlert, and each confirm action carries the routine it was shown for. Red: 20 tests, 2 failures (the source check), then 0.
