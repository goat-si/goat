# iOS Build 25: thread menu, model picker and approvals

## Goal

Lane I4 of the Build 25 audit (BT-01, BT-06, BT-09, BT-10, TD-01, TD-04, ST-05, FR-13, GP-11, NQ-06). Base: 03779827608,
the slow connection lane.

## Decisions

- **Scripts and terminals (BT-01).** The header snapshot reads both from what the host already sent. `terminal_list` is asked
  once per header load. Later changes are read from memory only, off the main actor, on the workspace and terminal notices.
- **Board (BT-06).** The lookup uses the thread's route and sends `machine` for a thread behind a hub. A client that cannot
  reach the other computer still asks no board service, because it would answer for the wrong computer.
- **Emergency stop (BT-09).** A strip above the composer shows while a computer use call runs and the host lists
  `computer_use_stop`. It stops all computer use on the thread's computer, as React Native does. It is part of
  `ThreadRunStopBannerView`, so `ThreadDetailView` did not change for it.
- **History (BT-10).** Read from the thread's log pages, newest first. A log line is never split between two pages. The web
  client cuts at its limit and can drop calls of the last line. The host already removes typed text.
- **Parent (TD-04).** "Open parent thread" in the thread menu, for forks, child threads and launched threads. Only a launch can
  name another computer. A side chat keeps "Back to main thread".
- **Stars (ST-05).** The picker loads the computer's stars when it opens and saves each change there. Stars belong to a provider
  and a model, so two accounts with the same model have separate stars. Stars that only the phone had are saved to the computer
  once. One that cannot be saved stays on the phone. For a thread behind a hub they are the hub's, as in React Native.
- **Providers (FR-13).** Models of a missing or signed-out provider stay in the list, marked, with the reason in the row. They
  sort last and are never the default. React Native leaves them out.
- **App grant (GP-11).** The projected card does not keep `computerUseApp`. The host writes "Always allow this session" only for
  that request, so the card reads its text. A code cell's request stays a single call.
- **Typed answers (NQ-06).** Same words and binding as Web and the bot chats, sent with `send_chat_approval`. One difference from
  Web: when "yes" cannot answer the card (computer use, several requests, a thread behind a hub, a phone without owner trust),
  Web declines the request and sends the word. iOS keeps the text and asks for a tap. "No" still declines there.
- **`/status` (TD-01).** One Context row. The composer stays without a usage row, as decided on 2026-12-22.

## Not in this lane

- RP-01. The first page and the subscription moved to `LiveGoatCoreClient+ThreadOpen.swift` and `ensureThreadSubscribed`.
  `buildReadPageParamsJSON` already takes `includeInherited`.
- New Task and bot model pickers keep stars on the phone until their owners pass `favorites:` to `ComposerModelPickerSheet`.
- Bot chat approval cards have their own copy of the GP-11 fallback in `GoatBotApprovalModels.swift`.
- A star set on another device while the picker is open shows the next time it opens.
- Script rows show the script's name. The runtime store does not keep its icon or its setup, settle and check roles.

## Verification

- Red on the base: 8 of the 9 cases in `Build25MenuComposerApprovalsTests` failed there. The ninth guards that longer text still
  declines with feedback. The stop strip, star sync, history reader and context row had no API on the base to fail against.
- `swift build --build-tests`: 0 warnings.
