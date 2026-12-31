# Attached Chrome: method list and page script catalog

## Goal
A person's attached Chrome tab takes only the browser commands GOAT needs, and GOAT stops sending the same page scripts
as text with every look at the page.

## Decisions
- One list, `packages/browser-core/src/shared/attachedCdpMethods.json`, read by the extension (`cdpAllowlist.ts`) and the
  broker (`broker_allowlist.rs`). It replaces a list of refused names, which let through anything Chrome adds later. The
  broker checks names. Parameter rules (isolated world access, dragged files, durable messages) stay in the extension.
- `Page.startScreencast`, `stopScreencast`, `screencastFrameAck`, `Log.enable` and `Network.setBypassServiceWorker` are
  listed before anything sends them, so a later host works with extensions already installed. Until then no log entry
  leaves the extension. A live frame leaves only from an attached tab nobody has taken over and whose address is no
  payment or authorization page. A screencast does not start on a page with secret fields. The broker takes a tab's new
  origin from the navigation itself and drops the frames of an origin that is not granted.
- The host names a page script by id and SHA-256 when the extension advertised `script_catalog`. The extension answers
  `NO_SCRIPT` for a copy it does not have, and the host then sends the text, so mixed versions keep working.
- Scripts written inline in Rust are not in the catalog and still go as text.
- `upload_parts` is checked and answered with `unsupported_op`. No handler puts the parts together yet.

## Verification
Chrome for Testing 159 through the real broker (`apps/chrome-extension/e2e/run-e2e.ts`): 9 of 9 suites. Counted once with a
temporary probe: 59 calls of seven scripts went by name and none fell back to text. Exact commands are in the pull request.

## Open gaps
1. Live frames are not masked, and a page known as sensitive only by its fields or headings does not stop a screencast that
   already runs. Whoever starts one must send the frames only to the owner's live view or mask them first.
2. The host's unit tests use transports that skip the broker, so a new method missing from the list fails only in a real
   Chrome.
3. A host and an extension of different versions pay one extra round trip for each script that differs.
4. No test compares the assembled observe script of the extension with the host's. A difference falls back to text, so the
   page still works and only the saving is lost.
5. `Accessibility.getFullAXTree` is listed for the browser suite and `sensitive_tracker` is catalogued for completeness. The
   host uses neither in an attached tab.
6. `scripts/lane-merge.sh` selects the host crate for page scripts only, not for the method list.
