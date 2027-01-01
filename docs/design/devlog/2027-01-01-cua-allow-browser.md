# screen.app() operates browser windows and installed web apps

## Goal

Agents can use the person's own browser through `screen.app()` on macOS, Windows and Linux with no browser extension.
The owner approved this on 2027-01-01. Done when page, address bar and web app input reaches the driver, no dead refusal
code is left, and the other safety boundaries are unchanged.

## Baseline

Baseline `aee688e6c9e`. `cargo test -p goat2-host-cua --lib`: 841 passed, 8 ignored.

- `desktop/browser_surface.rs` refused input in browser pages, address bars and unproven elements with
  `browser_surface_required`. `desktop/webapp_shim.rs` refused installed web apps with `webapp_shim_unsupported`, and
  `manifest.rs` listed them as excluded apps.
- GOAT 1 `905c3e48af9` has the same browser refusal (`apps/server/src/screenCode/BrowserAppSurfaceGuard.ts`). This is an
  intended difference.

## Decisions

1. The guard, its stored reads, the group refusals and the web app refusal are deleted. `manifest.rs` loses only its web app
   check. The origin thread approved that edit because another lane owns the file.
2. Saved secrets still never reach a browser window. A desktop window has no verified site, so a fill there could hand a
   password to any page. The refusal now covers the whole window, a browser's own dialogs included, which the guard allowed.
   It also covers windows known only by a name or a pid. It runs before the vault is read.
3. `desktop/browser_identity.rs` names the browsers, by bundle, program path, app id or name. Its bundles are Apple's
   published browser list plus Aside. A browser missing from its lists is treated as an ordinary app, secrets included.
4. Browser windows are still read whole, because a quiet answer has no fresh title for the private window check. Their
   batches still go one step at a time, because focus can move into a password field between keys.
5. Guidance prefers `screen.tab()` for web pages. The Browser chip still asks for GOAT's built-in browser only.

6. The retired code is also gone from `packages/contracts/src/screenCode.ts`, a schema only its own test decodes. Rust
   keeps unknown codes as text, so stored results and answers from older machines still read.

7. Found in review: the old guard was also what kept keys without a target out of a private window. While private mode
   protection is on, a browser window now takes input and menu commands only after a read that showed an ordinary window.
   The driver client keeps that verdict by process and window (`driver/window_privacy.rs`), because every window read
   and list passes it. Cached pages, other handles and older lists cannot vouch for a window. A failed or incomplete
   read, a list that proves the window gone and a new driver end the verdict. A private title or refusal stays until a read
   shows an ordinary title, and it also keeps the window's pictures, trees and pixel text back. The verdict is checked
   again right before sending. A browser without a window can still open its first one from the menu, after a fresh
   list showed none, off-screen ones included.

## Known limits

- The person's blocked sites apply to tabs. The host does not know the address in a desktop browser window, so only the
  guidance tells agents to stay away from them there.
- Private windows stay refused. So does a minimized or off-screen browser window while private mode protection is on,
  because its title cannot be checked.
- Background input can drop Korean composition and the Return that loads an address. The guidance asks for a read-back.

## Verification

- Red first: 7 of the changed tests failed on the baseline code.
- Linux: `cargo test -p goat2-host-cua` passes, 8 ignored. The skills, contracts, client-core, MCP catalog and
  engine-sdk suites, clippy, fmt, discipline, ratchets, client parity and the web composer tests pass.
- NOT RUN: Chrome, Edge or Safari on a real macOS or Windows desktop.
