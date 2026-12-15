# Keep the model list and attachment menu out of typing

The compiled React test at `4e676e523da` rendered the plus menu and rebuilt the provider model
list four times for four keystrokes. GOAT 1 `bd37d35b333` also bound the new routine action inline
in `apps/mobile/src/features/goat-bot/GoatBotScreen.tsx:929`. Its bot composer had no model sheet.

In `fb791e37cc8` and `8548118e787`, the new routine action reads the current draft when invoked.
Attachment selection follows the file list and upload limit. Paste still gets the current target.
The sheet builds the model list only when opened. Edits while open receive the latest prompt,
config and model. A closed or read-only sheet does no speculative list work. The first open pays
for one pass over the models. The test counts zero menu renders and zero model builds while typing
the four Korean changes. A server config change rebuilds the options once.

A held action from an unmounted draft could still present the old prompt after the second chat
opened. The new test reproduced one stale presentation. `02d8d0d7c9f` detaches the action and
drops the option cache when the keyed draft leaves. The integration run covered the old callback,
the new prompt, permissions, settings edits and attachments in 45 passing tests. Native IME,
focus, draft recovery, send authorization and file limits are unchanged.

NOT RUN: hardware keyboard, physical IME composition or device power measurements.
