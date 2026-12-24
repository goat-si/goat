# Desktop forms, uploads, credential fills and IME

- **Date:** 2026-12-23
- **Base:** `goat2` at `041eafec55` (contains #7050, `78084f57a0`)
- **Class:** C4 (credential fills, sensitive-field detection, uploads)
- **Status:** built, independent review closed with 0 P0 and 0 P1

## Goal

An agent can complete ordinary web forms in the Desktop browser when the form uses React, Shadow DOM, a rich editor or an iframe. Secrets stay out of value comparisons, and input meant for a page never lands in the GOAT window.

## Baseline and audit evidence

Observed on Electron 45.7.0 with an unfocused `<webview>` and a text field focused in the embedding window. Each case ran in a fresh process.

| Route | Guest focus in the main frame | Guest focus in a cross-origin iframe |
|---|---|---|
| Root CDP text, key or IME | Text and IME never reach the guest; text lands in the embedding window's field | Text, key and IME all land in the embedding window's field |
| `webContents.insertText` | Works | Crashes the guest renderer |
| `webContents.sendInputEvent` | Works | Goes to the guest's top document |
| The iframe's own CDP session | Not applicable | Text, key and IME all work |

Observed by reading source at the base commit:

- The host binds every fill to the tab's live top-level origin (`crates/goat2-host-screen/src/screen/tabs/secret_fill.rs`). A fill into a frame of another origin must stay refused.
- The in-page origin check in the fill scripts runs in the page's own JavaScript world, so a hostile frame could answer it falsely once frame routing exists.
- `backendNodeId` values are per process. Without a frame id, an iframe target resolved against the top document.
- The host's `tab.upload` stages regular files only (`crates/goat2-host-screen/src/screen/upload_guard.rs`).

## Plan

| Step | Files | Invariant | Failure mode and test |
|---|---|---|---|
| 1. Sensitive-field check | `packages/secret-redaction/src/pageFieldCheck.ts`, `sensitiveLabels.ts`; used by `AutomationDomHelpers.ts`, `dragProbe.ts`, `AutomationLeaseHelpers.ts` | The page check covers everything `isSensitiveField` covers and the credential words of the four old checks, except the excluded input types | Korean labels, CSS masking, checkbox and radio |
| 2. Keyed hashes | `AutomationDomHelpers.ts` | The key stays in the main process; equal values compare equal only inside one tab and app session | Same value in two sessions gives different hashes |
| 3. Value setter | `OwnerRealmValue.ts`; used by select, specialized inputs, the three fills and paste | Native setter of the element's own realm, React tracker reset, composed events | Controlled input, iframe-realm element, email field paste |
| 4. Credential fills | `AutomationCredentialFill.ts`, `AutomationSecretFence.ts`, `ScreenTabExtras.ts` | Every target, in the top document too, has its real origin proved in an isolated world before anything is typed | Spoofed origin, stale frame, nested shadow roots |
| 5. Click probe | `ClickTargetProbe.ts`, `AutomationDomHelpers.ts` | Every ancestor document is hit-tested before the frame itself; an unreadable ancestor keeps the earlier behaviour | Parent modal over an iframe, nested frames |
| 6. File chooser | `FileChooserAndInputs.ts` | Probe before arming; disarm both targets in `finally` | Occluded trigger, failed arm |
| 7. Directory upload | `UploadDirectoryGuard.ts`, `AutomationDomFormActions.ts` | No symlinks, no secret paths, bounded files, bytes, entries and depth | Each refusal, and a bounded success |
| 8. Unfocused guest input | `GuestDirectKeyInput.ts`, `Manager.ts`, `AutomationPorts.ts` | Agent input on an unfocused guest reaches the focused document or is refused; it never falls through to the embedding window | Shadow host around a cross-origin iframe, IME |

## Decisions

| Decision | Why |
|---|---|
| Input for a focused out-of-process iframe goes to that iframe's own CDP target | Letting it fall through to root CDP would type into the person's own window. The focused frame is found from the page, through open shadow roots and nested frames |
| An IME preview in the main frame of an unfocused guest is refused with nothing sent | No widget call can show a composition there. Committing it as text would insert it twice when the finished text follows. Clearing a composition succeeds, because none can have started |
| A key with no widget mapping is refused on an unfocused guest | The earlier path sent it to root CDP |
| The tab's live origin still has to match before a fill | The host binds a secret to it. Frame routing serves frames of that same origin and stops an iframe's node id from resolving in the top document |
| Every fill resolves its element first, proves that element's origin, then runs on the same object | A pending navigation can swap the page between the check and the fill. The object dies with its page, so the fill fails instead of reaching the next one |
| The proof reads `self.origin` | In a sandboxed frame `location.origin` still names the site |
| Once a fill script has started, any failure answers as an unknown effect | The value may already be in the field, for example in a code form that removes itself on the last digit. The fence is recorded and the receipt never says that nothing was sent |
| A file input drawn over an upload button takes the button's place in the hit test when both sit in one small wrapper with no other file input and no dialog between them | Styled upload buttons are often built that way. Any other input would take the file to another control |
| An unproved frame origin answers `origin_mismatch` | The host treats that code as "nothing was typed" and gives the one-use secret back |
| Page hashes are combined with a key in the main process | A keyed prefix on the page's own hash could be undone from one known value |
| Page is enabled on the iframe's session before its file chooser is armed | Observed on Chrome 157: without it the chooser event never arrives, and the upload ends as an unknown effect |
| A button's file chooser that opens a directory input needs a directory, and the reverse | Chromium ignores plain files on a directory input |
| The desktop passes the field check into the shared drag probe | `browser-core` may not import `secret-redaction` (frontend layer ratchet), and the check keeps one source |

The directory limits are 1,000 files, 4,000 entries, 16 levels and 100 MiB. The secret names are the ones the host's file guard uses.

## Verification proofs

All on Linux with Node 22.24.0, Electron 45.7.0 and Chrome 157, after the review fixes unless noted.

- `node --test 'src/**/*.test.ts'` in `apps/desktop`: 2174 tests, 2157 pass, 9 skipped, 4 failures and 4 cancellations that also occur on the base (on `92a8edd744`)
- The same 4 failures and 4 cancellations occur on the base commit in `BrowserSession`, `compileCache`, `stopComputerUse` and `updaterAsarFs`.
- New tests against the base commit's production files, before the review fixes: 26 of 35 fail.
- `packages/secret-redaction`: 598 of 598 pass.
- `pnpm -C apps/desktop typecheck`, and the typechecks of both packages: clean.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: `discipline: 0 finding(s)`.
- `pnpm check:regex-linear`: 0 open. `pnpm check:ratchets`: exit 0.
- The shipped `dispatchGuestDirectInput` in Electron with an unfocused guest: text and keys reach the shadow-root field or the cross-origin iframe, IME reaches the iframe, and the embedding window's field stays empty. This ran before the review; that code has not changed since.

NOT RUN: `pnpm -C apps/desktop exec vitest run ...`, because `apps/desktop` has no `vitest` and its tests use `node:test`. The same files ran under `node --test`.

NOT RUN: macOS and Windows, and a packaged app.

The disk preflight reported enough free space but exited 1, because this machine has no Rust compile cache. No Rust was built.

`pnpm check:parity` in `packages/browser-core` fails on the base commit too. It compares page scripts this change does not touch.

## Open gaps

1. The host's `tab.upload` accepts regular files only, so a directory cannot reach the desktop from an agent yet. Next step: stage a checked copy of the directory in `upload_guard.rs`.
2. Chromium enumerates the directory after the check, so a file added in between is not checked. A staged copy closes this too.
3. Text and keys from a person's remote control of a tab (`AutomationLiveControl.ts`) still use root CDP. On an unfocused guest they would land in the embedding window. Next step: route them through `dispatchDirectInput` and check the takeover echoes.
4. `pageWitness.ts` and `ScreenTabVerify.ts` keep their own field patterns and unkeyed hashes.
5. `pasteVirtualClipboard` with the id of an in-process frame sends its fallback text to root CDP. No production code calls it with one.
6. If focus moves into a cross-origin iframe between the focus probe and `webContents.insertText`, the guest can still crash. The two calls are adjacent; Electron offers no way to make them one.
7. The old page check also withheld the hash of names that merely contain "pass" or "ssn", such as `passenger` and `classname`. Those now get a keyed hash.
8. A plain overlay with no dialog role, close to an upload button and holding the only file input there, still counts as the button's own input.
9. An upload button and its covering input placed directly in a shadow root answer `occluded`. The agent can target the input itself.
10. A login fill with an unknown outcome also drops the authenticator setup that came with it, so the person is asked again. Next step: settle `unknown_outcome` as uncertain delivery in the host.

## Independent review

Round 1, by a separate Opus 5.6 task on `e93d24e9d9`, found four P1, each reproduced:

| Finding | Also on the base | Fix |
|---|---|---|
| A page that a pending navigation brought in could take a secret bound to the previous origin | Yes | Origin proof on the pinned object, for every fill |
| A sandboxed frame passed the origin proof | No | `self.origin` |
| A fill that threw after writing was reported as nothing typed | No | An unknown effect in the helper and in the receipt (completed in round 2) |
| Every upload through a button was refused by the relay, because a monotonic deadline was compared with the wall clock | Yes | `deadlineClock`, checked again right before the click |

Its P2 findings on frame ids, field words, the deadline recheck and covered upload buttons are fixed too. Each P1 has a test that fails without its fix.

Round 2, on `b75c05a328`, reran every reproduction. The three other P1 were closed. The third was still open one layer up, where the receipt said that nothing was sent. It is fixed for all three fills, with a test on the receipt. Its smaller findings are fixed too: which covering file input counts, a file input disabled by its fieldset, a clearer answer for a missing target, and number fields such as `businessnumber` that had become sensitive.

Round 3, on `92a8edd744`: 0 P0, 0 P1 and four P3. The covering-input check now also refuses when a page breaks its script, which was changed after that round and has its own test. The other three are open gaps 8 to 10.
