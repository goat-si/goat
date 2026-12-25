# Texts in nine languages: wrong, missing and cut (lane WORDS)

Branch `fix/sweep-words`, base `goat2` at `674f29c5c51`. Checked code head `e524f73268f`.

## Decisions

- One name per thing in each language, the one most texts used already. Settings search still finds pages by the former words.
- German says du (about 730 texts did, about 370 said Sie).
- `check:i18n` reads every web file and fails on a text without an entry in the lifted catalogs. It had skipped files outside the lifted folders, which hid 16 texts.
- React Compiler keeps the result of a call whose arguments did not change. A helper that reads the language by itself therefore shows the old language on an open screen. Such helpers take the locale as an argument. `apps/web/src/i18n/openScreenLanguage.test.tsx` runs in the `unit-compiled` project, where the fault shows.
- Electron names menu roles in English in every language, so each role entry of the application menu has a label (`role.<name>` in `desktopText.ts`). The desktop boot chunk is at 199,905 of 200,000 bytes.

## Proof

- Pass: check:i18n, check:ratchets, check:parity, check:frontend, check:regex-linear, check-discipline, check-web-flat, oxlint, typecheck of web and desktop, web build, check:entry-bundle.
- Web unit: 12,383 pass, 11 fail in `AccountMeshJoinPanel.recovery.test.tsx` (known on `goat2`).
- Web browser tests of the touched folders: 667 pass, 1 fails (`MediaStudioSilhouette.browser.test.tsx`, also on the base).
- Desktop: 2,713 pass, 4 fail (cliShim, hostSupervisor, updaterSecurity, ScreenTabChromium, all also on the base).

## Open

- English for screen readers: states of a bot face, names of bot shapes and colours.
- Narrow places: new chat strip at 1024, Inbox filters, search hint, "Not on this host".
- The right-click menu (`apps/desktop/src/window/guestContextMenu.ts`) has role entries without a label.
- "Never" for daily notes on Android (English) and iOS (nine languages).
- NOT RUN: a review by native speakers, a packaged desktop app, width 768, Linux and Windows.
