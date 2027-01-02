# Command keys with an open Korean syllable, and from a website

## Goal

A person who writes Korean presses a Command key once, and it does its work: in the message box, in an app and on a website. The syllable that was still open is finished and stays. Quit, Hide and Minimize work wherever the keyboard is.

## Baseline & Audit Evidence

The code was read at goat2 `3e96da215974`. The presses were observed on 2027-01-02 on macOS 27.0, with real key events of the system and its 2-Set Korean input method, in a development run of the desktop app. That app was built from the branch of #8313 at `518d34e54779` (on goat2 `926123a41db`), because only that one can show an app in a view of its own. For all other rows its app views were switched off.

With an open syllable, the first press of each key did this:

| Where | Did its work | Did not |
|---|---|---|
| Message box | Command-K, Return and S. Return and S left a copy of the last syllable in the box | A, C, X, V, Z, Shift-Z, R, =, Q, H, M |
| App in an iframe | none | A, C, X, V, Z, Shift-Z, K, R, =, Q, H, M |
| App in a view of its own | none | the same twelve |
| Website in the built-in browser | none | the same twelve |

A text view of macOS did its work at the first press of all ten keys that were tried there (without R and =), and the syllable was kept.

Cause, from reading Chromium's `render_widget_host_view_cocoa.mm` (`keyEvent:wasKeyEquivalent:`): while text is open in the input method, the key that goes to the page is a placeholder (key code 229) marked `skip_if_unhandled`. The browser neither gives it to `before-input-event` nor hands it back to the menu of the app.

From a website, Quit, Hide and Minimize did nothing in any state. `Input.ts` switches the menu of the app off for websites, except for the editing keys.

## Decisions

1. **The desktop app finishes the syllable before Chromium sees the key.** A small Node-API add-on (`apps/desktop/native/open-syllable`) watches the key presses of the app's own windows. It finishes the open text with `unmarkText` and `discardMarkedText`, which has the same effect as Chromium's own `finishComposingText` for a press of the mouse. Nothing in the page or in Electron's events can do this, because the key is already lost there.
2. **Only for a Korean input source.** An open syllable holds no choice. In Japanese and Chinese the open text is a choice that the person has not made yet, and nobody has tested them.
3. **The add-on knows Chromium's page view by its name.** If that name changes, the app works as before and says so in its log.
4. **Quit, Hide, Hide Others and Minimize are taken before the website.** Opening the menu for them was tried first. It works, but a website that takes every Command key for itself still keeps them, because the menu comes after the page. They are sent as the same system actions that the menu uses.
5. **Not from an agent.** The keys of an agent in the built-in browser are no events of macOS, so the add-on never sees them. Computer use does send events of macOS, but never to GOAT. For the four keys above `Input.ts` has to ask whether an agent is sending input at that moment. Measured with Electron 45.7.0: in a tab the keys that come through the debugger do not reach the listener, in a popup they do.
6. **The app's action wins over most shortcuts of a person's own on a website.** GOAT forwards a fixed list of shortcuts from websites (sidebar, panels, jumps between threads and a few more), and one of these on the same key comes first. Claiming the key for every other shortcut was tried and taken back: GOAT's window does not run most of the others when they come from a website, so the key would have done nothing. A popup cannot forward at all, so the app's action always wins there.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `fix/command-keys-with-an-open-syllable` | the whole change, on goat2 `3e96da215974` | code `3e0ecd67d77`, and this entry on top of it |

## Verification Proofs

### By hand

Each row counts presses of real keys. For each press the run recorded the text before and after, the clipboard, what the page heard and what the app did, and a script compared them.

| Build | Where | Presses | Result |
|---|---|---|---|
| `518d34e54779` | The four places above, 12 keys each, with an open syllable | 48 | All 48 came to the page as the placeholder. Only Command-K in the message box did its work all the same |
| The same with the add-on | The same places with an open syllable, on the website without R | 47 | All 47 did exactly what the same key does after a finished syllable. Nothing happened twice, and the syllable stayed |
| The same, with and without the add-on | The same places after a finished syllable | 40 | No difference |
| `ac509619d0e` | Command-S and Command-Return in the message box, with an open syllable | 4 | Without the add-on both did their work and left a copy of the last syllable in the box. With it the box was empty, and the message was sent once |
| `6c912e6556f` | Website, 11 keys (without R), with an open syllable, after a finished one, and with Latin text | 33 | Quit, Hide and Minimize worked in all three states, and the other keys as before. Zoom did nothing in any state |
| `6c912e6556f` | A website that takes every Command key for itself, Command-K, Q, H and M, with an open syllable and with Latin text | 8 | All 8 worked |
| `3e0ecd67d77` | Website: Command-A, V, R, Q, H and M. Popup of a website: Command-A and V with an open syllable, and Q, H and M. An open syllable and Latin text | 26 | All 26 worked at the first press. Command-R loaded the website again once, and Command-M in the popup minimized the popup |

### Tests and builds

- Packaged Dev app at `6c912e6556f` (`scripts/build-dev-app.sh --no-install --ad-hoc`), started on a scratch data folder: the process had `goat2-open-syllable.node` loaded, and the log had no line about it. In its command palette "가나한" was typed with the last syllable open, then Command-A and Command-C once each. The clipboard had "가나한". (In two tries before that the first letters came before macOS had switched to the Korean input method.) The commits after that one do not touch the add-on, its loader or the build script.
- At `3e0ecd67d77` on macOS: typecheck of the desktop app, 673 tests of `src/preview` and `src/window` with `ScreenLiveControl.test.ts`, 6 of `bootBundle.test.ts`, `check-discipline.ts` and `check-ratchets.ts` passed.
- The whole desktop suite at `ac509619d0e` on the same Mac had 5 failures, the same 5 as goat2 `3e96da215974`.
- Nine conditions were taken out one at a time (an agent's keys, a page without the keyboard, a shortcut of the person, a popup, other systems, a held key, the website getting the key as well, Option-Command-H by its place, the word in the log). The tests failed each time.
- Independent review in three rounds, read by commit, without builds or tests by the reviewer. Round 1 (`6c912e6556f`): PASS with four P3. Round 2 (`bc325c4d59f`, since dropped): FAIL, with one P1 (the typecheck of the desktop app) and one P2 (a claimed shortcut did nothing on a website, see decision 6). Round 3 (`3e0ecd67d77`): PASS, both closed, with P3 remarks on the texts.

## Open Gaps

- The zoom keys do nothing while the keyboard is in a website.
- An app page that takes every Command key for itself keeps Quit, Hide and Minimize. Once app pages have views of their own, `preview/appShortcuts.ts` can serve them, too.
- While an agent is sending input to a page, a press of the four keys there goes where it went before this change, and is lost in a tab that the agent holds.
- Option-Command-H goes by the place of the key. On a layout that has another letter there, such as Dvorak, a website gets the real one, and the key in the place of H hides the other apps.
- A newer Electron will not solve this by itself: Chromium's main branch had the same code on 2027-01-02.
- NOT RUN with real keys: Option-Command-H. A unit test covers it.
- NOT RUN: Japanese and Chinese input methods, Korean input methods that are not Apple's, the Hanja list, and a build signed for release.
