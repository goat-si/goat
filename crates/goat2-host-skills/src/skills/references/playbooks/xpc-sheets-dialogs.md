# Playbook: XPC Sheets, Open/Save Panels & Modal Dialogs

Use this playbook for native modal sheets, macOS XPC Open/Save panels (`NSOpenPanel`/`NSSavePanel`), Go to Folder sheets, and cross-platform Save/Confirm dialogs.

## 1. Detecting active sheets
- After triggering a dialog or close shortcut (`cmd+w` on macOS, `ctrl+w` on Windows/Linux), call `await app.observe()` and inspect `obs.scope` (for example `sheet N of window M`) and `obs.otherWindows`.
- Sheets mount asynchronously; if the sheet controls are not present yet, wait with `await app.waitFor({ name: "..." })` rather than guessing element numbers or sleeping.

## 2. Scratch cleanup vs guarded Save/Delete
- **Scratch documents you created** (for example a temporary TextEdit draft on macOS, which may auto-save to iCloud):
  1. Close with `await app.press("cmd+w")` (or `ctrl+w` on Windows/Linux).
  2. In the save sheet, observe and click the explicit discard button (`{ id: "DontSaveButton" }` in macOS AppKit sheets, or the observed "Don't Save" button).
  3. Verify the document window closed (`await app.waitFor({ window: "gone" })`) and verify no stray file remains.
- **Guarded Save / Overwrite / Delete dialogs (Tier 1 confirmation)**:
  - Never click Save/Overwrite/Replace/Delete on user files or destructive confirmation sheets unless the person explicitly asked for that exact file operation. Stop and confirm with the person first.

## 3. File-path & macOS Save/Open sheet recipe
- **Exact macOS Save/Open sheet recipe**:
  1. In a Save sheet, set the filename field first (`await app.setValue(filenameField, "report.txt")` or click + type) and verify via `app.observe()`.
  2. Open Go to Folder with `await app.press("cmd+shift+g")` and `await app.observe()` to confirm the path sheet mounted.
  3. Type the exact folder path without trailing `\n`, verify the field value via `await app.observe()`, then press `Return` (`await app.press("Return")`) to navigate the sheet to that folder. In a chat app this needs no `{ send: true }`, but only right after that `observe()`.
  4. Verify the sheet updated to the target folder, then press `Return` (or click Save/Open) to confirm. In a chat app Open hands the file to the conversation, so it needs `{ send: true }` and the person asking for it.
  5. An answer of `unverifiable` says nothing about the sheet: `observe()` and look whether it closed. Never press Return a second time without looking, because it can reach the panel behind.
- While a sheet or panel is open it holds the keyboard. `bringToFront()` cannot give it to the window behind (its warning names the window that has it) and `window_not_key` means the same: finish or cancel the sheet first.
- `panel_key_not_bound` means the driver did not send a raw key because it could not prove that the active sheet owned it. Observe again and use a control the sheet exposes by its observed element number or id. Never replay Return or Escape unchanged.
- A goat.7 click reply may carry `attached_sheet` and, for utility-panel clicks, `acts_on_window_id`. A `bringToFront()` reply may carry `active_sheet`. Treat these as evidence about the named window and sheet, not proof that a click or key changed state. A parent window with a different active sheet has no parent keyboard lease. Observe the sheet before continuing.
- `user_busy` is a retryable operational refusal. Yield briefly, observe again and retry once while preserving any changes the person made.
- For cross-platform file dialogs, observe the active sheet first, type the exact path without trailing `\n`, read the field value back via `app.observe()`, and confirm only after verifying the path matches verbatim.
- Verify the resulting directory title or dialog dismissal with `app.observe()` or `app.waitFor(...)` before continuing.
- For browser file inputs (`<input type="file">`), never open a native picker — use `await tab.upload(target, ["/abs/path"])` instead.

## 4. What the Open/Save panel refuses (`save_panel_restricted`)
- Open/Save panels are usable: set the file name, navigate with Go to Folder, and click Save or Open when the person asked for that file operation. The driver refuses only some names, paths and steps, before anything is sent, with the Tier 2 refusal `save_panel_restricted` (`res.verdict === "refused"`, `nothingSent: true`; with `{ throwOnRefusal: true }` it throws with `e.code`, `e.rawCode` and `e.detail`).
- `res.detail` names the rule that fired when the driver reports it; without one, `detail` is absent and only `refusalCode` says `save_panel_restricted`:
  - `dotfile_or_traversal`: a name or path segment starts with a dot (a hidden file or folder such as `.env` or `~/.ssh`) or the path has a `..` segment. Use a visible name and a plain absolute folder path; ask the person before working with a hidden file or folder.
  - `unreadable_panel_folder`: the panel's current folder could not be read to check it. Try Go to Folder (`cmd+shift+g`) once and observe; some panels never show their folder, so if the same answer comes back, press Escape and ask the person.
  - `unreadable_panel_selection`: not every selected item could be read. Select fewer items or a single file.
  - `private_key_file`: the file holds a private key. Choose another file or ask the person.
  - `executable_extension`: the file name has an executable extension. Use a document extension, or ask the person to save or open that file themselves.
- Never resend the refused input unchanged and never work around the rule (another path spelling, a symlink, typing into a different field). If the task needs exactly what was refused, dismiss the panel with Escape and ask the person.
