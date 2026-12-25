# Android Beta .33, slice L4: pairing data loss and Google Play blockers

Branch `goat2_android_b33_l4_p0_pairing_and_play_blockers`, based on `goat2` at 039284051d. No pull request: the Beta .33 integration takes the branch.

## Goal
A saved computer is never removed by accident, the app no longer contains what Google Play refuses, and no secret goes through a notification.
The items come from the briefs AUDIT-PreLaunch-2 and AUDIT-PreLaunch-4. Their files were not on this machine.

## Baseline & Audit Evidence
- Pairing without an intent became "Change machine" as soon as a computer was saved. It then removed the first saved computer, and asked only when
  another computer depended on it.
- `LiveVoiceForegroundService` had no production caller, and the manifest declared it with the microphone type.
- `needs_you` alerts offered Reply, Approve and Deny for every request. The `phone_alert` frame of the host has no request kind
  (`crates/goat2-contracts/src/subscribe/host_frame_cards_threads.rs`).
- Observed on 2026-12-25 from the build machine: `goat.si` resolves to 0.0.0.0, `app.goat.si` and `app.trygoat.ai` do not resolve, and
  `trygoat.ai` answers. `https://trygoat.ai/.well-known/assetlinks.json` answers 404.
- No host method, relay path or website takes a report about an AI answer.

## Decisions
- **Pairing adds.** Only the explicit intent `change-hub` replaces a computer. Its target is the computer the page was opened for, else the one in use, and it is
  fixed when the page opens, because the new computer is in use after pairing. With several computers and none known to be in use, nothing is removed.
- **The page always asks** before it removes a computer, and says that drafts, unsent messages and tasks go with it. Closing the question keeps the computer.
- **Notification buttons need a known request.** The inbox of the phone decides: Approve and Deny for an approval, Reply for one question that takes free
  text. Without a listed request only a bot attention event that says "approval" counts. Its "question" also covers decisions and newer kinds.
  Everything else opens the app. The receiver checks again, so a notification from an older version cannot send its text.
- **Reports of AI answers** are written in the app: reason, optional text, consent, then a finished report to copy. The sheet says that nothing was sent, because
  nothing is. It never opens a browser or a mail app. The address is the one on the legal page of the website.
- **Backups** leave out new task drafts, unsent uploads, pull request review drafts and the push token, in both rule files.
- **Connection help** is written in English in `LivePairingHost` and translated when it is shown. "Copy diagnostics" stays in English for support.
- New texts are in `strings_beta33_l4.xml` in nine languages. The two plan notes about buying and the two texts of the old report dialog are deleted.

## Verification Proofs
PENDING

## Remaining Risks & Next Steps
- **Open, owner and server: an endpoint for reports of AI answers.** Google Play asks for a report that reaches the developer from inside the app. This sheet
  still ends with an email that the person sends, so Google Play can refuse it. With an endpoint, "Create report" sends the report.
- **Open, web: `assetlinks.json` on trygoat.ai.** Without it Android 12 and later open the links in the browser.
- An alert can arrive before the inbox lists its request, or while the app is closed. It then has no buttons and a tap opens the thread. A request kind in the
  `phone_alert` frame and in pushes would bring them back.
- `NewTaskProjectScreen.kt` still labels its button "Change hub", and it now adds a computer. The file belongs to another slice.
- The contact address is a personal mailbox, as on the website.
