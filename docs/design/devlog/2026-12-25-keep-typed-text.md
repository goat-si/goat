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

## After the independent review of `e326db2f6b6`

- A place the text goes to is kept itself, never as its position in a list, and never replaced by the first entry. A
  missing repository, bot or app connection is named and blocks saving until the person chooses or it is back. The New
  issue rule is the one of #7401.
- The end of a save clears only what was sent (`unlessChanged`, `KeptForm.sent`). What was written since then stays.
- A late answer about one memory file is not shown on another one.
- A changed script that was deleted meanwhile says so and can be saved as a new one.
- An edit typed back to its start still asks when somebody saved another text.
- `readKept` reads a place once without a subscription, so that typing does not draw the whole page again.

## Follow-up after the second review of `9bb7f00c8fa`

- What went wrong with the save of a memory file is kept with its edit (`settings/memory/useMemoryFileEdit.ts`). The page
  names every file that was not saved while the person was elsewhere, and the reason stands in the editor of that file.
- When a sent text held all of the earlier text it was joined to, nothing stays (`leftOfKept`). An earlier text for another
  repository stays, because it was not sent there.
- Two kept issues are for the same repository when folder, host and name agree (`issueRepositoryKey`). The letters of host
  and name and the title of the project do not count.

After the review of that follow-up:

- Two texts count as one only when they are equal or the longer one begins with the shorter one. This holds for the join and
  for what stays after sending.
- A memory edit goes on from its own save. An open page closes its editor when all of its text was saved by a save that began
  before the page was opened.
- The lists of files that were not saved are united over a restart. In a narrow window the notice of the open file stands in
  the file list, and Open file shows the file.

After the review of `581f193618d`, which found that a save sent again after a conflict could replace another device's text:

- No save is sent again by itself (`settings/memory/memorySaves.ts`). One save of a file runs at a time for one owner and
  machine, also when the page was left and opened again. Done meanwhile notes the text. It goes out once after a success, on
  the revision of that answer. After a failure, a timeout or a conflict nothing goes out and the person sees why.
- Cancel, Load theirs and another edit drop the noted text. Every edit has an id, and an answer changes only its own edit.
- Another edit that waited behind the save goes out on that save's revision only when both began from the same version. Else
  it goes out on its own, and the host compares.
- A text whose save got no answer is remembered with its edit. A conflict with exactly that text is the person's own save.
  The edit goes on from it, and because one Done sends once, the editor says that Done has to be chosen again.
- A line taken back while its save runs, or after its save got no answer, stays an edit.
- Keep mine on a file that was deleted elsewhere sends the empty revision. The host then only creates the file
  (`crates/goat2-memory/src/store_files.rs`). When it was written again, the person sees the usual conflict.
- A save that starts clears what was wrong before, so nobody chooses about a conflict that is being answered. The save
  carries that conflict, and when it fails or asks a question the conflict is back. The edit stays on its own version until
  a save succeeded, so only a Keep mine that succeeded can replace the text of another device.
- When nothing is left to save, the message and the notice about unsaved text go too.
- The question before a save that removes most of a page closed itself as soon as the save ended, because the editor reported
  a change nobody had typed. It stays now. While it is open the conflict behind it is not shown.
- Limit: a cancelled edit whose save got no answer but arrived shows as another device in the next edit. Its words cannot be
  told from the same words of another device, so the person is asked.
- Limit: a host that changes a text while saving it (line ends, the name of a project page) holds other words than were
  sent. After a lost answer such a file still asks as if another device had changed it. Nothing is replaced.

## Proof

- Each new regression test failed on the base code and passes on the branch.
- Unit and browser tests of the touched folders: 8,089 passed, 9 failed in the full run. Two came from this change and are
  fixed in the test's fake answer. Six passed when run alone. `MediaStudioSilhouette.browser.test.tsx` also fails on the base.

## Open

- Two edits of the same long text that both changed it come back one after the other in the field. Nothing is saved
  until the person saves.
- The files that stay with a deleted thread still count as unsent for the update restart until the app is reloaded.
- NOT RUN: a real host restart, a second real device, the packaged desktop app.
