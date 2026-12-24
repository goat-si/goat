# First screen, right panel title, breadcrumb and leftover English (lane B)

Part of [Desktop and web in the visual language of the native apps](2026-12-24-desktop-native-parity.md). Base: 58e4140395. Branch: feat/desktop-native-parity-first-screen.

## Goal

A new chat opens with the GOAT bot and one sentence. The breadcrumb is text. The thread view speaks the person's language.

## Decisions

- The face is `bot-home/Face.tsx` in the `header` place at 72px, for the main bot the rail shows (`NewThreadFace.tsx`). It has that bot's shape, colour or picture and shows its state. Its place stays empty until the bots are known, so GOAT never changes into the person's own face on screen.
- The sentence is one catalog string with `{project}`, so each language decides where the picker stands. When it does not fit on one line, the short question stands above the picker. A draft without a project uses the same short question.
- The sentence is a question in all nine languages, with and without a project. DESIGN.md §5.2 now shows the question mark that was missing there.
- The type size is in rem (22/30 at the default interface size), so it follows the person's text size.
- The project picker has no fill at rest (DESIGN.md §2.3, no new pills). Hover, open and focus states are unchanged.
- The start screen of the right panel has its own string. The tooltip of the `+` button keeps "Open a surface".
- The breadcrumb never drew a project favicon, only the folder, so nothing takes the folder's place.

## Why three words stayed English

- "Search" and "Open in editor" were literals in `SidebarThreadHeader.tsx`, `OpenInPicker.tsx` and `editorLabels.ts`. The scanner of hard-coded text skips files lifted from GOAT 1, so `check:i18n` never reported them.
- "Local" was translated. `BranchToolbar.logic.ts` read the language inside helpers, and React Compiler memoizes a helper's result on its arguments. The first result was made before the catalog had loaded and stayed. The helpers now take the caller's `useWebT()` translator. The branch and SSH labels had the same fault. `BranchToolbarLanguage.test.tsx` runs with the compiler on and fails on the base.

## Open

- Other lifted files still hold English literals, and other helpers that call `webT` during render can go stale in the same way.

## Proof (observed on 79209ce499, 2026-12-24)

- Web type check, `check:ratchets`, `check:i18n`, `check:parity`, `check:frontend` and `check-discipline` against the base pass.
- Unit suite of the web app, 1524 files and 11072 tests passed, 3 skipped.
- Browser tests of the touched areas, 51 files and 308 tests passed. The first run on a cold cache had two "Frame was detached" errors (`liftedToolbarKorean`, `remoteAddProject`) that did not come back. The cause was not looked for.
- `BranchToolbarLanguage.test.tsx` fails with the base versions of the four toolbar files and passes with the new ones.
- Playwright `boards-thread`, `composer-machine-picker` and `language-9`, 13 of 27 fail on the base and the same 13 fail here. Many wait for a button "New thread" that is called "New chat" now.
- Looked at in light and dark at 1440x900 and 1024x768, 2x, with a long project name, no project, a custom main bot, a working main bot, Reduce Motion and all nine languages.

NOT RUN: the packaged desktop app, Windows, the other Playwright specs, the performance suites, CI.
