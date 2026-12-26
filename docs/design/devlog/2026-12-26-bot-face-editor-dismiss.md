# The bot inspector's face editor closed only from its own button

## Goal
A press anywhere outside the face editor closes it and still does what it was aimed at. Escape closes it too. Closing
never costs the person work.

## Cause
Baseline `9c4a181538e`. `apps/web/src/slot-features/bot-inspector/BotInspector.tsx:368-381` drew the editor as an inline
`role="dialog"` block in the panel's flow. Nothing listened for a press outside it, so only the face button
(`:355-358`) closed it. Escape was heard only while focus was inside the block. Focus is on the button right after
opening, and it can fall to the body when a pressed shape is disabled while the face saves.

## Decisions
1. The editor closes on the click that ends an outside press. It pushes the tabs below it down, so closing on
   `pointerdown` would move the pressed control away before its click.
2. Closing hides the editor instead of unmounting it. Unmounting aborted a running generation or upload and dropped the
   typed prompt and an unapplied picture, which a stray click must not do. The face button now keeps them too.
3. While the editor stays mounted, the Generate tab asks for image models again whenever it is shown without a usable
   one. Before, reopening did that by remounting.
4. A press inside a frame in the chat reaches the page only as the frame taking focus, so that closes it as well.
5. `BotFacePicker` in Settings > Bots and in the New bot dialog is part of the form there and stays open on purpose.

Switching to another bot still unmounts the editor and ends its running requests, as before.

## Verification
- `BotInspectorFaceEditor.test.tsx`: the outside press cases fail on the baseline and pass with the change.
- `e2e/bot-face-editor-dismiss.spec.ts`: real presses at 1440 px and in the 768 px sheet.
- NOT RUN: the packaged desktop app.
