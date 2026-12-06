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

## 3. File-path & Go to Folder sheets
- On macOS Go to Folder (`cmd+shift+g`) or cross-platform file dialogs, observe the active sheet first, type the exact path without trailing `\n`, read the field value back via `app.observe()`, and confirm only after verifying the path matches verbatim.
- Verify the resulting directory title or dialog dismissal with `app.observe()` or `app.waitFor(...)` before continuing.
- For browser file inputs (`<input type="file">`), never open a native picker — use `await tab.upload(target, ["/abs/path"])` instead.
