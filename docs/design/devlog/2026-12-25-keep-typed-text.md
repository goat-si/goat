# Typed text stays until it is sent or thrown away

Branch `fix/sweep-keep-typed-text`, base `696a6fb18ce`, code complete at `8a2e0e30e66`.

## Decision

One store, `apps/web/src/ui-state/keptText.ts`, extended from the pull request discussion store. Text is kept per place
and thing (`keptPlace`) for one owner (`keptOwner`), in memory only.

- With a confirmed owner (`presentOwner`), text goes on to that owner's next host client. A `?host=` page has no such
  owner and uses its verified UI scope. The hosted browser has neither, so its text ends with its client.
- Text typed before the owner was confirmed moves to the next client when `onSameOwner` says that it is the same person's.
  If the place already holds an earlier text, both stay, the earlier one first. `ui-state/joinKept.ts` names the written
  fields of every form. Times, choices and the version an edit began from are never joined. A form without a rule does
  not compile.
- Use without signing in is an owner too. Its text goes on through a host restart and ends when someone signs in.
- An option chosen in the Inbox is shown again, and Enter sends it only after it is chosen anew.
- The Git dialogs' text (`forge/gitDialogText.ts`) waits in the same store.
- Secret values never enter the store. The MCP server form can hold credentials, so it asks before it closes.
- An edit remembers the saved text it began from. When that changed, the form says so and the person chooses.
- An open thread that is gone asks the host where it is (`locate_thread`) before the app says that it was deleted.
- That page takes the focus the composer lost to its heading. Images and files stay with the old thread, and the page says
  how many before the person goes on.

## Proof

- Each new regression test failed on the base code and passes on the branch.
- Unit and browser tests of the touched folders: 8,089 passed, 9 failed in the full run. Two came from this change and are
  fixed in the test's fake answer. Six passed when run alone. `MediaStudioSilhouette.browser.test.tsx` also fails on the base.

## Open

- Two edits of the same long text that both changed it come back one after the other in the field. Nothing is saved
  until the person saves.
- The files that stay with a deleted thread still count as unsent for the update restart until the app is reloaded.
- NOT RUN: a real host restart, a second real device, the packaged desktop app.
