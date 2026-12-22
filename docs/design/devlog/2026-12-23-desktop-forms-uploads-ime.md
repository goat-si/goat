# Desktop forms, uploads, credential fills and IME

- **Date:** 2026-12-23
- **Base:** `goat2` at `041eafec55` (contains #7050, `78084f57a0`)
- **Class:** C4 (credential fills, sensitive-field detection, uploads)
- **Status:** plan audited, build in progress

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
| 1. Sensitive-field check | `packages/secret-redaction/src/pageFieldCheck.ts`, `sensitiveLabels.ts`; used by `AutomationDomHelpers.ts`, `dragProbe.ts`, `AutomationLeaseHelpers.ts` | The page check covers everything `isSensitiveField` covers and everything the four old checks covered, except the excluded input types | Korean labels, CSS masking, checkbox and radio |
| 2. Keyed hashes | `AutomationDomHelpers.ts` | The key stays in the main process; equal values compare equal only inside one tab and app session | Same value in two sessions gives different hashes |
| 3. Value setter | `OwnerRealmValue.ts`; used by select, specialized inputs, the three fills and paste | Native setter of the element's own realm, React tracker reset, composed events | Controlled input, iframe-realm element, email field paste |
| 4. Credential fills | `AutomationCredentialFill.ts`, `AutomationSecretFence.ts`, `ScreenTabExtras.ts` | A child-frame target needs its origin proved in an isolated world before anything is typed | Spoofed origin, stale frame, nested shadow roots |
| 5. Click probe | `ClickTargetProbe.ts`, `AutomationDomHelpers.ts` | Every ancestor document is hit-tested before the frame itself; an unreadable ancestor keeps the earlier behaviour | Parent modal over an iframe, nested frames |
| 6. File chooser | `FileChooserAndInputs.ts` | Probe before arming; disarm both targets in `finally` | Occluded trigger, failed arm |
| 7. Directory upload | `UploadDirectoryGuard.ts`, `AutomationDomFormActions.ts` | No symlinks, no secret paths, bounded files, bytes, entries and depth | Each refusal, and a bounded success |
| 8. Unfocused guest input | `GuestDirectKeyInput.ts`, `Manager.ts`, `AutomationPorts.ts` | Agent input on an unfocused guest reaches the focused document or is refused; it never falls through to the embedding window | Shadow host around a cross-origin iframe, IME |
