# Android Inbox actions

RN reference: `apps/mobile/src/features/workspace/InboxTabScreen.tsx` at
`c878475c3d7587d35a033c62ebfa98f6c6bcc6d3`.
The existing queue model supplied no default approval choices. RN lines 95–110
use `accept`, `acceptForSession`, and `decline`, with the labels Allow once,
Allow session, and Decline. The preview used a different session decision.

The `InboxQueueRulesTest.approvalDefaultsMatchProviderDecisions` assertion failed
before the change and passed afterwards with `:app:testPreviewDebugUnitTest`.
The action cards, undo, question drafts, Focus, full flavor gate and screenshots
remain in progress.

Plan: extend the optional queue seam with explicit capability and response data;
keep timed staging and drafts in testable state; render those actions in grouped
and Focus views; route thread links through the registered navigator. The
preview client is the only implementation; unbound remains without a queue seam.
RN uses a 3,500 ms grouped undo window and flushes pending choices on unmount
(lines 475–575). Focus answers immediately (lines 1138–1146).

Audit: approval operations must recheck availability and the selected option
when committed, and a failed response must remain visible. Question options
only modify drafts; all required drafts are sent on explicit submission. A tab
exit must commit, rather than discard, staged approvals.

`useDecisionInbox.ts:139-154,475-480` moves a skipped item to the end of the
ordered queue before selecting the next. `decisionInbox.ts:416-437` defines
that order, so Next can still show `1 of 5` for the newly selected first item.
The Focus approval card treats an empty options list as a request for its
kind-specific fallback and requires a live response capability
(`PendingApprovalCard.tsx:150-159`); grouped rows preserve an explicit empty
list and also allow staging when capability is unspecified
(`InboxTabScreen.tsx:1299-1305`). The response handler requires a live
capability at dispatch (`useDecisionInbox.ts:262-278`); a regression for that
distinction failed before the fix.

The new copy uses the RN translation catalogs for all eight Android locales.
An XML/key/format-argument check covers the matching keys in each catalog.

The standalone Robolectric run of the pre-change screen failed on the missing
Focus position, absent question options, and absent approval button. The
preview's blank-answer check and a changed-options-at-commit regression also
failed before their fixes; the standalone Kotlin/JUnit follow-up passed 31
queue, action, preview and localization tests. The standalone Kotlin UI compilation uses a generated
resource-symbol stub and does not replace Android resource compilation.

The grouped row now selects the request for Focus, stages approval choices and
reopens on Undo. Focus presents the selected request and can show an unresolved
selection as `Checking…`; action cards use shared Inbox controls. The headless
capture walk covers expanded approval, staged approval, question draft, Focus,
and handoff in both themes. The capture walk is not yet verified.
The `Answer to continue` heading appears in Focus only, matching
`InboxTabScreen.tsx:1150-1154,1480-1544`.
Custom answers are multiline only for a question with an initial answer, as at
`InboxTabScreen.tsx:1161-1168,1503-1510`.
The paused decision notice is above the list or Focus card, including when a
checking request has no expanded row (`InboxTabScreen.tsx:983-987`).
Focus fallback labels can include a decision absent from the provider request;
`useDecisionInbox.ts:340-345` rejects that decision before dispatch. A
regression first failed on sending such a choice and now passes; an explicitly
offered choice still sends.
An approval moved to another machine during the undo window also reproduced a
send before the fix. Commit-time validation now checks the machine, thread,
request and offered choice; an incomplete thread reference cannot be answered.
`InboxQueueViewModel` owns the injectable undo clock and Inbox-session drafts;
its scope flushes pending responses as the tab leaves composition or the app
stops. The app-stop interaction test is written but has not yet run.
It also flushes when the navigation stack covers Home, because Android keeps
Home composed underneath while RN unmounts its unfocused Inbox child
(`InboxTabScreen.tsx:344-345,397-405,507-524`).
A headless navigation-blur regression is written but has not yet run.
The Focus mode control now exposes a tab role (`InboxTabScreen.tsx:850-859`);
the headless role assertion failed against the prior screen with Button instead
of Tab. The post-change Android UI run remains pending.
The queue session is held by the shell's Inbox view model so question drafts,
selected request, view mode and kind filter survive tab switches, as in
`InboxTabScreen.tsx:329-342,399-405`. The shell-session unit test passes; the
tab-switch UI tests are written and not yet run.
Machine filter identity and request environment identity stay separate:
`threadMachineKey` drives grouping, while `item.ref` drives the Thread route and
response (`InboxTabScreen.tsx:640-670,1217-1222`;
`useDecisionInbox.ts:340-351`). The scoped reference is revalidated by the
preview client. A headless remote-route regression is written and pending.
Failed staged responses remain visible beneath collapsed rows, as at
`InboxTabScreen.tsx:1352-1360`; a headless regression is written and pending.
Resolved requests no longer retain stale errors; that regression failed before
the change and passed in the standalone run.
Approval options wrap as in `InboxTabScreen.tsx:1395-1447`, so long provider
labels remain visible without a separate horizontal scroll.
Focused option checks also cover permission, computer-use, sign-in and custom
provider labels; non-approval kinds have no default approval choices.
Focus titles for command, file, elicitation and permission approvals follow
`PendingApprovalCard.tsx:78-85`; their title regression failed before the fix.
The Focus approval card also retains provider warnings, the full-access
explanation and unavailable/responding notices (`PendingApprovalCard.tsx:220-286`).
The corresponding headless interaction tests are written and still pending.
Selected question options use the checked treatment from
`PendingUserInputBody.tsx:145-181`; headless visual proof is still pending.
The expanded-row surface is a shared Inbox component so the native design
system can restyle it without editing the feature screen.
The Focus thread and machine label truncates on one line, as at
`InboxTabScreen.tsx:1079-1085`.
Focus uses the shared goat glyph and attention dot (`InboxTabScreen.tsx:1075-1078`);
the current queue seam does not carry a bot profile for the alternate avatar.
Each interaction test destroys its own activity so retained windows cannot
mask a later screen assertion.
Undo tests use the same accessible `Undo {title}` label as RN
(`InboxTabScreen.tsx:1276-1281`).
Focus can respond immediately while a grouped response is staged, as the RN
Focus `onRespond` path does (`InboxTabScreen.tsx:1138-1145`). This case failed
before the view-model change and passed in the standalone test run.
Question drafts are keyed by machine, thread, request and item, pruned when the
queue drops them, and cleared only after an accepted answer. Regressions for
replacement requests inheriting answers and accepted drafts remaining in memory
failed before the fix; a rejected answer retains its draft and error.
The same machine/thread/request and capability checks run again at question
dispatch; a regression that moved a question to another machine failed before
that check and passed afterwards.
Approval and question dispatch also rechecks the request kind. Two regressions
for a request changing kind failed before that check; kind changes now prune
the former question's drafts as well.

NOT RUN at that point: the repaired head's full three-flavor gate,
contact-sheet gate, preview assemble and final changed-files discipline check.

At `a449a772abf614d9c294cfb8cb7c7a2c0118e8b0`, the requested full Gradle
command exited 1 in `contactSheetPreviewDebug`: 47 tests ran, 20 failed. One
demo walk asserted the fabricated old Inbox label. Nineteen interactions ran
after a separate test in the same JVM and lost Compose's first Choreographer;
the first interaction passed, while later failures showed the unchanged Threads
screen. Preview Debug completed 729 tests, 0 failures/errors and one existing
opt-in `Wave12GHeadlessRenderTest` skip. Dev, Production and assemble did not
complete in that run.

The demo walk now asserts the actual preview queue title. The 20 interaction
cases keep all assertions but run within one JUnit method and tear down each
activity, following the repository's single-Choreographer test harness. With
current compiled app resources, direct Robolectric reruns passed the 20-case
Inbox walk and the demo walk, one JUnit test each. The Inbox contact-sheet walk
from the failed gate produced 18 in-shell PNGs; all nine states in Light and
Dark were inspected. Approval, staged Undo, selected question, Focus and
handoff were populated and readable. A full wrapper-driven rerun on the
repaired head is still required.
The question capture originally clipped the submit control behind the dock;
the walk now selects both drafts and scrolls it into view. A direct headless
rerun passed, and the updated question and handoff images were inspected in
both themes. Final-head capture inspection remains pending after the full gate.

## Verified result

At `7d14d4af922a2ff0caa1f5226941a04ac7a7fbde`, the locked command
`:app:testDevDebugUnitTest :app:testPreviewDebugUnitTest :app:testProductionDebugUnitTest :app:contactSheetPreviewDebug :app:assemblePreviewDebug`
exited 0. Each flavor ran 729 tests with 0 failures/errors and one existing
opt-in `Wave12GHeadlessRenderTest` skip. The contact-sheet task ran 28 tests,
0 failures/errors/skips; the Inbox interaction test executes 20 named cases in
one JUnit method. Preview Debug assembly succeeded.

`node scripts/check-discipline.ts origin/goat2_native_android_trunk HEAD`
exited 0 with 0 findings on that head. All changed Kotlin files are under 600
lines. The refreshed `apps/mobile-android/app/build/outputs/a2-inbox/` renders
were each inspected: `grouped-expanded`, `staged-approved`, `question-draft`,
`focus`, `handoff`, `kind-filter`, `filtered-empty`, `empty` and `loading`, each
in `-light.png` and `-dark.png`. The question capture shows both selected drafts
and an unobscured Submit button. No PNG is tracked.

The preview client owns the queue feed, approval and question actions; the
unbound client does not implement that seam. Live binding is still missing for
the feed and responses (`features/decisions/useDecisionInbox.ts:139-154,212-219,325-351,403-420`),
durable decisions (`useDecisionInbox.ts:426-438`), handoffs
(`features/threads/HumanHandoffCard.tsx:154-163`) and secret answers
(`features/threads/SecretRequestCard.tsx:89-106`). These cards offer a registered
Thread route where their action is unavailable. Focus falls back to the shared
goat glyph because the queue seam does not carry the alternate bot profile.
The Decisions route and entry belong to lane 12G's integration; the Inbox clock
entry is gated on its registered Settings route.

NOT RUN: live-host integration, device/emulator and Korean IME verification
(the worker brief forbids an emulator on this machine), independent review
(owned by the lead), CI/PR evidence upload (this worker does not push or open a
PR), and the existing opt-in Wave 12G render noted above.

## Part 3 integration

Merged Android trunk `3c84d376a0` and the Bots branch. The workspace shell keeps
the Bots and Inbox hooks alongside the trunk artifact notice; the preview client
keeps both its Inbox fixture and the trunk service delegates. The preview Inbox
actions moved to `core/PreviewInboxQueue.kt` to keep the merged client under 600
lines. Shared fleet files match the Bots branch.

RN `features/decisions/DecisionsRouteScreen.tsx:44-302` defines the separate
focused Decisions route. `features/home/HomeScreen.tsx:885,942,1010` and
`features/threads/ThreadNavigationSidebar.tsx:775,840,854` mount its row; the
latter belongs to the Threads slice. PR #6674 supplies a native entry and route,
but has not landed on the fetched trunk. The Inbox history clock remains gated
on the Settings and SettingsDecisionInbox registrations.

Plan: prove route registration and navigation with a red-first regression,
port the route and its supported queue actions, then run the three-flavor gate,
contact sheets and assembly through the lane wrapper. Verify the clock in both
registration states and inspect the Light/Dark renders.
NOT RUN: part 3 regression red/green, final flavor gate, assembly, final-head
screenshots and visual inspection.

The initial three-flavor Gradle invocation failed during Kotlin compilation:
all three flavor compilers reported `OutOfMemoryError` / insufficient compiler
memory before tests ran. The project config gives the Kotlin daemon 4 GiB and
Gradle launched three flavor compiles concurrently. A focused retry was rejected
before execution because the wrapper already supplies `--max-workers`. A
single-flavor run with parallel execution disabled and a 6 GiB Kotlin daemon
is queued to obtain the red-first result. This is not evidence that the route
or the final gate passed.
The history-header regression first failed to compile on the missing component;
the component is now wired, but the interaction test has not run. A Decisions
contact-sheet test is written for both themes and has not run.

The focused Preview Debug registry run then compiled production and tests and
ran three tests; `decisionsRouteIsReachableFromHomeEntry` failed at its
registration assertion before implementation. The route is now registered via
`registerInboxDestinations`, and the uniqueness test includes that lane in both
lists. Its focused screen reuses the existing queue request body, keeps drafts
and skip state in a route-scoped ViewModel, and gates history and thread actions.
The queue seam lacks targeted handoff and origin-task data, per-thread error
references, overflow and unlisted-approval counts, and durable-decision,
handoff and secret response calls (RN `DecisionsRouteScreen.tsx:75-86,116-130,
165-194,254-280` and `useDecisionInbox.ts:426-435`). Those remain integration
gaps; no preview response is presented as a live implementation. Route copy is
drawn from the RN catalogs for all nine Android locales. NOT RUN: post-route
registry test, history interaction, contact sheet, flavor gate and assembly.

The first post-route Preview compile failed because the back-header button's
callback is not its final argument; the call has been corrected to use a named
argument. The full three-flavor gate is queued with parallel execution disabled
and a 6 GiB Kotlin daemon. The error did not reach the tests.

That combined gate exited 0: each of Dev, Preview and Production reported
1,538 tests, 0 failures/errors and 6 existing opt-in headless skips. The separate
contact-sheet task reported 47 tests, 0 failures/errors/skips, including the
Decisions capture and Inbox interactions. Preview Debug assembly completed.
The nine Inbox states and Decisions were inspected in both themes. Because a
question-heading edit overlapped the start of the command and inspection found
that the Decisions header needed system insets, these are diagnostic results,
not final-head proof. The heading now follows `DecisionsRouteScreen.tsx:352-355`
and the header/body apply system insets. NOT RUN: the stable-head gate and
reinspection after those changes.

The shared Android trunk reference advanced; merged `18763bf0ab` cleanly as
`94a81b28da`. The preview client was kept under 600 lines in `592156b9a2`.
RN `useDecisionInbox.ts:221-227,475-480` retains the selected request when
the queue changes and explicitly selects the next request on Skip. A headless
regression now reorders the queue and expects the displayed approval to remain;
the post-merge contact-sheet run failed at the assertion after reordering
(`DecisionsContactSheetTest.kt:64`). The screen now retains the selected ID
while the request exists and selects the next item on Skip. NOT RUN: that
regression's green result, final-head gate, and final-head image inspection.
RN `useDecisionInbox.ts:155-167` holds the first selection until initial
loading settles. The contact-sheet regression now also opens with a loading
snapshot and expects `Loading decisions…`; it failed there before the fix
(`DecisionsContactSheetTest.kt:48`). The route now defers its first selection
while loading. NOT RUN: the green run of both loading and focus cases.
The Decisions loading skeleton also needs its RN accessibility label rather
than Inbox's `Loading requests…`; the focused Preview test compiled and failed
at the semantics assertion (`DecisionsContactSheetTest.kt:66`) before the
shared skeleton gained a label parameter. NOT RUN: its green verification.

Android trunk subsequently merged M3-INT live client `5ea9daa551`; merged it
cleanly. `LiveGoatCoreClient` and `CutoverGatedGoatCoreClient` do not implement
`InboxQueueClient`, so the lane's preview-only queue does not expose live pending
requests even when the live workspace has them. The older `InboxItem` projection
does not retain the full scoped request and question/approval data needed by the
new seam (`core/GoatModels.kt:129-145`); fabricating it would risk sending to the
wrong request. Live queue projection and response wiring remain a release blocker,
not a claim of completed live integration.

After merging newer trunk `52f957cf26` and M3-INT `5ea9daa551`, the first
three-flavor compile failed because M3's live and cutover clients still override
the trunk `launchBotQuickPrompt` interface method that the Bots branch removed.
Restored the trunk interface and its Preview/Unbound implementations without
restoring the removed tab UI; extracted the Preview method to keep the client
under 600 lines. NOT RUN: post-repair compile and gates.

Trunk advanced through `52f957cf26` (pull requests), `5ea9daa551` (M3-INT),
and `e04c94bd3f` (voice). The first merge retained both the Inbox/Bots preview
seams and host-aware pull-request fixture, plus the adaptive shell's Inbox and
pull-request hooks; the M3 merge was clean; the voice merge kept the global
voice wrapper around the existing artifact overlay and tab hooks. Shared fleet
files still match the Bots branch. The focused post-repair Preview test is
queued. NOT RUN: compilation on this merge, skeleton-label red/green, final
three-flavor gate, and final-head captures.
