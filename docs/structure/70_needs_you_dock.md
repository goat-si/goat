# 70 Needs-you dock (asks at the composer)

Owner rule 2026-11-29: everything that needs the person is answered **at the bottom, in the composer**, never as a
card inside the transcript. Lift GOAT v1 as-is (`~/Developer/goat` `origin/dev` `916b5ccc`); this page fixes the
behaviour every lane builds against. Paper: the dock board `2TLS-3` and the bot home family, both on page p-1-0
(`design/paper/part1/`).

## What docks

| Kind | Source (engine / host) | v1 component | Tone (v1) |
|---|---|---|---|
| Approval: command, file read, file change, app access, permission | `request.opened` kind approval | `ComposerPendingApprovalPanel.tsx` + `ComposerPendingApprovalActions.tsx` | `warning`, spacious |
| Question: one or more questions with options | `request.opened` kind user_input (also agent `goat_ask`, bot decisions) | `ComposerPendingUserInputPanel.tsx` (+ `pendingUserInput.ts`, `composerPlaceholder.ts`) | `info` |
| Secure input: login, one-time code, secret, payment card (browser / computer use included) | `AuthRequired`, secret request, browser-use secure input (PRD `/secrets`) | `SecretRequestCard.tsx` | `info` |
| Child thread approvals | child's open request surfaced in the parent | `ChildThreadApprovals.tsx`, `ApprovalDockBanners.tsx` | `warning` |
| Proposed plan | plan item awaiting "implement" | composer plan follow-up (`composerPlaceholder.ts`) | `info` |

Bot decisions (P2-E decision MCP) are **questions**: the choices are options, the recommended one is marked in its
description. No separate decision card.

The secure-input card shows which site and which bot asks; the value never reaches the model, the log or a
screenshot (PRD `/secrets`).

## Layout

- The dock is the composer's **top drawer** (v1 `showComposerTopDrawer`): same width as the composer, directly above
  the input, inside the composer frame. The input stays; it becomes the answer / feedback field.
- **One request at a time**: the oldest pending request is shown (v1 `pendingUserInputs[0]`, approvals before
  questions: v1 shows `activePendingApproval` first). The rest are counted: approval header shows "n more"
  (`pendingCount`), the inbox and rail counts list all of them.
- Header row: header text (muted) · collapse toggle · `n/N` count (only when N > 1) · dismiss × (only if the request
  is dismissible). Collapsed: header · question text on one truncated line.
- Body: question as markdown, then option rows: radio (single) or checkbox (multi, with "Select one or more
  options."), label (14px medium) + optional description (2xs secondary) + optional preview below the row, and a
  `1`–`9` key hint on the right of the first nine rows.
- The transcript keeps a **quiet one-line record** of the ask and later of the answer (e.g. "Asked: Merge PR #7712?
  · waiting", then "Answered: Merge"). It is never the place to answer.

## Paging questions (1 / 2 / 3)

- Only the active question is shown; the header shows `index+1/N`.
- **Single-select**: choosing an option auto-advances after 200 ms (v1 `autoAdvanceTimerRef`). **Multi-select**:
  no auto-advance; the person presses Next.
- The composer's primary button replaces Send while a question is open (v1 `ComposerPrimaryActions.tsx`):
  `Next question` (compact `Next`) until the last question, then `Submit answer` (one question) / `Submit answers`
  (several); `Submitting...` while it is sent. Disabled until the current question can advance / all are complete.
- `Previous` (compact: chevron-left, "Previous question") appears from question 2 on. Going back keeps every answer.
- Keys: digits `1`–`9` pick an option when focus is not in an editable field or a menu/dialog; `Enter` submits the
  composer as usual (Next / Submit).
- Free text: the input is the custom answer. Placeholders (v1 `composerPlaceholder.ts`): "Type your own answer, or
  leave this blank to use the selected option"; choice-only questions ("allowCustomAnswer: false") disable the input
  with "Choose an option above"; text-only questions "Type your answer".
- A typed custom answer overrides the selected option for that question.

## Approvals

- Actions (v1 `ComposerPendingApprovalActions.tsx`): primary `Approve`; `Always allow this session`; `Decline`;
  `Cancel` in the "More approval options" menu. The options the engine offers decide which appear.
- Typing in the composer while an approval is open declines it and redirects the agent: placeholder "Send a message
  to decline and redirect the agent" (or "Send feedback to decline this request").
- A request whose session can no longer answer (`responseCapability` not live / `not_resumable`) shows disabled
  actions with the reason; it can still be dismissed.

## Persistence and other surfaces

- Asks opened by the agent outside a run (runless, `run_id: null`) survive restart and stay answerable (lane C 3c,
  E-CONT); engine-native asks close at restart (v1 `pendingRequestsSurviveRestart=false`).
- `card.openAsks` counts them; the inbox (I1-I4) and the rail number show them; opening one from the inbox lands on
  the thread with the dock open. Mobile: the same dock above the mobile composer.
- Colour: v1's warning / info tones inside the dock; the amber `--signal-needs` dot is the only "needs you" marker in
  lists, rail and inbox.

## Data the UI needs

`request.opened` carries the waiting item (`RequestOpened.item`): kind, header, question(s) with `id`, `header`,
`question`, `options[label, description?, preview?, value?]`, `multiSelect`, `allowCustomAnswer`, `dismissible`,
approval `options` (decisions offered) and `responseCapability`. Answers go back with `resolve_request` (one answer
at a time, guarded against double submit).
