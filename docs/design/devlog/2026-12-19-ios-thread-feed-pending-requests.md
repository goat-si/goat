# iOS thread feed, pull request 2: pending requests, rich fences, artifact chips

Lane S7 (native iOS thread feed), branch `goat2_nt_ios_s7_thread_feed_rest`, base `goat2_native_ios_trunk`.
RN reference: `origin/goat2` `apps/mobile/src/**`. Pull request 1 (work-log folding) is #6534.

## Scope

- TICKET-10: "Pending approvals" and "Pending questions" above the composer (`ThreadPendingRequestsView`, mounted by
  `ThreadDetailView` directly above `ThreadComposerBarView`, agreed with the thread chrome lane).
- TICKET-11: `chart-json`, `live-html` and closed `mermaid` fences render their cards; `html`, `svg` and an open
  streamed `mermaid` fence stay code.
- TICKET-12 (chip part): one title-only chip per saved artifact under the turn's last reply.

## Approval decisions

RN sends the chosen `ProviderApprovalDecision` as is (`PendingApprovalCard.tsx:59-72`, `:263-272`;
`packages/contracts/src/providerPolicy.ts:50-56`). Native keeps all five apart through the client boundary:

| Provider decision | `InboxDecisionAction` | Biometric gate | Closed line |
|---|---|---|---|
| `accept` | `approve` | yes | Approved |
| `acceptForSession` | `approveForSession` | yes | Approved |
| `acceptAlways` | `approveAlways` | yes | Approved |
| `decline` | `deny` | no | Denied |
| `cancel` | `cancel` | no | Cancelled |

`InboxDecisionAction.providerDecision` is the mapping the FFI binding sends as `runtime-request.respond`
`{threadId, requestId, decision}` (RN `respondToThreadApproval`, `packages/client-runtime/src/operations/commands.ts:927-938`).
`approveForSession` also arrives with Inbox pull request #6544; the trunk merge keeps one declaration.

## Questions

RN shows every question of a request in one card (`PendingUserInputBody.tsx:100-215`): header, question, options with
label and description and a tick, "Or type a custom answer", then one "Submit answers" for all of them and, when
`dismissible`, "Dismiss without answering" (`PendingUserInputCard.tsx:198-235`). An option tap only changes the draft;
nothing submits until "Submit answers" (`use-selected-thread-requests.ts:300-314`). The draft rules are
`packages/goat2-client/src/shared/userInputDraft.ts:43-205`, ported to `ThreadUserInputDraft`:

- an option sends its `value`; one without a value sends its trimmed label; the card shows labels;
- multi-select toggles, a single choice selects again on a second tap; both clear typed text, and typed text clears
  the options;
- an answer is the typed text if any, else the selection (an array for multi-select, a string otherwise);
- the answer set is null while a required question has no answer; an optional one left blank gets no entry.

Wire shape (RN `respondToThreadUserInput`, `commands.ts:210-214`, `:941-954`; the Inbox sends the same,
`useDecisionInbox.ts:407-417`):

```
{ "type": "runtime-request.respond", "commandId", "threadId", "requestId",
  "answers": { "<questionId>": "<value or typed text>" | ["<value>", ...] } }
{ "type": "thread.user-input.dismiss", "commandId", "threadId", "requestId" }
```

Native: `GoatCoreClientProtocol.answerDecision(decisionID:answers: [String: ThreadUserInputAnswer])`, where
`.text(String)` is the string form and `.choices([String])` the array form, and `dismissDecisionQuestion(decisionID:)`.
A `[questionId: [String]]` map would lose the string/array difference the host reads, so the answer is an enum.
The protocol default forwards only one `.text` answer to `answerDecision(decisionID:answer:)` and throws
`coreBindingNotAttached` for every other shape. A failed submit raises "Could not send answer" and keeps the request open
(RN `Dialog.alert`, `use-selected-thread-requests.ts:476-483`). Screens on the same thread share the in-flight lock
(`ThreadDecisionInFlightBridge`).

Not carried yet: per-question attachments, `initialAnswer`, option `preview`, the side-chat `/side` answer.

## Artifact chips

RN derives them from completed tool items by run (`turnArtifactCards.logic.ts:34-69`): a `goat_artifact_create|update|promote`
call or a `goat_call` to `artifact.create|update|promote` under any argument spelling; the id comes from the result
(MCP text, `structuredContent` or `{status:"ok", value}`), else from an update's `artifactId`; the version from the result,
else `expectedVersion + 1`; the highest version wins and keeps the earlier title. Native ports this as
`ThreadTurnArtifactProjection`, applied to every succeeded tool card, so a real tool output produces the chip.
The `goat_call` path comparison skips RN's `resolveAgentSurfaceEntry` alias step (two spellings must match exactly).

## Reviews

- Round 1 (Terra xhigh, head `4be381c`): FAIL, one P0 (unregistered routes) and four P1. Fixed in `8bc707e` and `8ee5bf3`.
- Round 2 (same reviewer, head `8ee5bf3`): FAIL, three P1 (cancel collapsed into decline, no artifact producer,
  first version kept). Fixed in `b29d5d3`. The multi-question gap was ruled by the coordinator (option a) and built here.
- Fix confirmation (same reviewer, source only, head `0bbb168`): the three round-2 P1 closed at their sites; four new
  findings, dispositioned as follows.
  - Initial answers dropped (P1): fixed in `3212cc4`. `ThreadUserInputQuestion.initialAnswer`, seeded drafts, exact text kept,
    an emptied field sends "" (RN `userInputDraft.ts:78-127`, `:208-220`).
  - A lagging refresh reopened an answered request (P1): fixed in `3212cc4`. An answered or resolved decision stays
    locked on every screen of the thread until a load drops it (RN `use-selected-thread-requests.ts:465-468`).
  - Structured feeds bypass artifact projection: not a defect in this checkout. No structured feed producer exists yet
    (the default client throws `coreBindingNotAttached`); `ThreadTurnArtifactProjection.savedArtifact(toolName:input:output:sourceItemID:)`
    is the call the feed adapter makes to fill `ThreadFeedActivity.savedArtifact`. Listed as a hook.
  - Question attachments: not carried. No RN question requires one (`OrchestrationV2UserInputQuestion` has no such field),
    so text and option answers still complete every request. Listed as not carried yet.
- Found in the evidence renders and fixed in `3212cc4`: a `live-html` fence with attributes (`title="…"`) fell back to code. The
  route now reads the first word of the info string and passes `title=` to the card (RN `parseLiveVisualFenceMeta`,
  `packages/goat2-client/src/liveVisualFence.ts:15-30`).
- A tool output sent as JSON text with `isError: true` saved a pending chip; caught by its test on macbookpro2, fixed in `0bbb168`.

## Verification

- Head `fae6704` (pull request 1 at `791350e` merged in): `swift build --build-tests -Xswiftc -warnings-as-errors` exit 0;
  `swift test -j 4` exit 0, XCTest 682 tests, 13 skipped (opt-in snapshot writers and two simulator-only accessibility
  tests), 0 failures; Swift Testing 125 passed. The trunk merge after it changed nothing under `apps/mobile-ios`.
- `node scripts/check-discipline.ts origin/goat2_native_ios_trunk HEAD` on the final head.
- NOT RUN: simulator or device runs, live host transport (no native wire client exists), VoiceOver.

