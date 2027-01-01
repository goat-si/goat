# Installing the browser extension without knowing an ID

## Goal
A person who does not develop software connects their browser from Settings > Browser. They get the
extension from the Chrome Web Store, or from a folder with a guide, and every release carries it.

## Baseline & Audit Evidence
Baseline `51cca23a120` (2027-01-01).

- "Install bridge" answered `extension_id_required` on a new machine and then showed an empty field for
  32 letters. Nothing in the app said where the extension comes from.
- No release carried the extension (`.github/workflows/goat2-release.yml`).

## Decisions
- The store's ID is one constant, `PUBLISHED_EXTENSION_ID` in
  `crates/goat2-host-screen/src/chrome_bridge/installer.rs`. Every install allows it, next to IDs that
  are already allowed. This replaces the decision in
  [2026-12-31](./2026-12-31-aside-extension-bridge.md) to build in no ID, made before the store had
  given one. `GOAT2_CHROME_EXTENSION_ID` still replaces it, and then the store link is hidden.
- The host binary does not embed the package. It reads the ZIP from the app's resources, then from this
  checkout's `dist-cws`, and at last downloads the asset of its own release with the keys and the policy
  of an update. A local build has no release to ask.
- Callers name no path. The host writes only to `Downloads/goat-browser-bridge-extension` in the home
  folder, refuses a link or another extension there, replaces files in place because the browser keeps
  loading from that folder, and deletes nothing.
- "Open folder" uses the desktop's existing `revealInFinder`. There is no new IPC.
- A window on the same computer gets the folder. Another machine chosen in Settings gets it in its own
  Downloads over Pen 2, with a ZIP for this browser beside it. Every other window gets the ZIP.

## Open Gaps
- The ID of an unpacked extension depends on its folder, so the guide still asks the person to paste it.
