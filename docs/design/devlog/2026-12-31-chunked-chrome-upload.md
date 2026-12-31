# Uploads to Chrome without file access, and drops on Desktop drop zones

## Goal
An agent can upload files in a person's Chrome while "Allow access to file URLs" is off for the extension. On Desktop, an
upload to a drop zone that opens no file chooser reaches the page as a drop. The unused `ax_format.rs` is gone.

## Baseline & Audit Evidence
Base `c848569e7cc9d16137daf725c993d64546892985`, read on 2026-12-31.

- `crates/goat2-host-screen/src/direct_cdp/ops_upload.rs:448` ends every upload Chrome refuses with
  `file_access_not_enabled`. The refusal is `DOM.setFileInputFiles` answering -32000 "Not allowed".
- `crates/goat2-host-screen/src/direct_cdp/ax_format.rs` has no caller outside its tests and the re-export in `mod.rs`.
- `apps/desktop/src/preview/automation/FileChooserAndInputs.ts:248` answers `unknown_after_effect` when a click opens no
  chooser, which is what every plain drop zone does.

An independent audit failed the first plan. Its findings about takeover between parts, inputs that changed or left the page,
pages with a password field, the match on Chrome's refusal, and drops into another document or onto a page that only
blocks drops are all taken below.

## Decisions
- `DOM.setFileInputFiles` stays first. Only Chrome's file access refusal, which attached nothing, starts the parts.
- A staged copy is opened when it is staged and read through that handle, with its size and time compared after the read.
- The host sends 255 KiB of file bytes per call. That is 348,160 base64 characters, below the 768 KiB at which the bridge
  splits a message. One upload holds at most 32 MiB.
- `upload_parts.js` runs in the isolated world with the input as `this` and takes
  `{ uploadId, seq, total, chunkBase64, fileName?, mimeType? }`. A part with a `fileName` begins a file. Every part checks the
  input again. The last one puts all files on it at once and sends `input` and `change`, so the page never sees half an upload.
- A part goes out only while the agent drives the tab and no dialog is open, checked under the lock a takeover needs. A
  dialog or a takeover also ends the wait for a part, except for the last one, whose answer says whether the files are on.
- An upload that ends before its last part is refused, because nothing was attached. After a click on a button, or once the
  last part went out, it is `lost_channel`. `file_access_not_enabled` stays a refusal after a click, as before.
- The extension lets no script act on a page with a password field. Such an upload keeps `file_access_not_enabled`, since
  turning file access on does get it through. A page that turns into a payment page between
  the paths and the parts is `unavailable`.
- Folders and uploads over 32 MiB keep it too: a page script cannot set `webkitRelativePath`.
- Parts nobody finishes are dropped by a timer in the page, because the host cannot send to a tab a person took over.
- Desktop still clicks first and waits 3 s for a chooser. Only then does it drop, on the element that was named in an isolated
  world before the click. A document or an element the click brought in never gets the files.
- The drop is a script's `DragEvent`. Chromium opens a real file drop that nothing takes in the tab. The files come from a
  detached input that Chromium filled from the staged paths, so their bytes never pass through the host's messages.
- Until the page takes `dragover` it gets nameless empty files that carry only the types. `dragover` and `drop` count as taken only when
  the element, or one around it below the body, cancels them. Many pages cancel every drop on the body, the document or the
  window only to keep the browser from opening the file. Such a page gets no file, and a page that handles drops there stays
  `unknown_after_effect`. A review found that the first version missed blockers on the body and capturing ones.

## Verification Proofs
The pull requests list the commands and results for their final heads.

- NOT RUN: an upload through the real extension in a person's Chrome. The script ran in real Chrome over the DevTools
  socket, and the refusals and interruptions ran against a scripted browser.

## Open Gaps
- The `input` and `change` events of an upload in parts are not trusted, unlike Chrome's own. A page that ignores such events
  does not process the files, and the agent still hears that they were attached.
- The extension's catalog holds `upload_parts.js`, but the host does not name it yet (`broker_allowlist.rs`). It sends the text
  with every part.
- On a page that already is a payment page the extension refuses the paths before Chrome sees them, and the agent still hears
  `lost_channel` although nothing was sent.
- A script's drop carries no `webkitGetAsEntry()`. Pages fall back to `getAsFile()` or `files` for a plain file. A folder is
  never dropped.
- An app that cancels every drop on its own root element below the body looks like a drop zone. It gets the files, and the
  agent hears `ok`.
- An `alert()` in a drop handler holds the answer until something closes it, because turning the chooser interception off
  waits for the page.
- The zone is not tested for being covered or hidden again after the click.
- A zone that refuses with `dropEffect = "none"` still gets the drop, because Chromium keeps that value from scripts.
- The direct engine still answers `lost_channel` for a drop zone that opens no chooser.
