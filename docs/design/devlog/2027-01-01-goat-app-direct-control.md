# Agents work in the page of a GOAT App directly

## Scope

Base `bccea66027f`, with goat2 merged at `75ecd7e9753`, branch `feat/perm-4b2-app-pages`. When the tools of an app fail, hang or do not exist, the agent of a thread can look at
the app's open page and use the mouse and the keyboard in it. It is the page the person sees in that thread. Off unless
`GOAT2_APP_PAGE_VIEWS=1` is set for the desktop, which passes it to its host. Windows keeps its iframes also with it.

## Decisions

- In the desktop app the page is a `WebContentsView` (`apps/desktop/src/appPages/AppPageViews.ts`). An agent's click in an iframe or a
  `<webview>` takes the keyboard from the person. Measured in the prototype, 312 of 312 characters of the person arrived with the
  view in each of five runs, against 306 before.
- The view covers what the window draws. It shows only while GOAT's window keeps saying that its place is free, and hides after a
  second without that. The window asks Chromium (`IntersectionObserver` with `trackVisibility`), so a new overlay counts without being listed.
- Steps go through the browser tab automation with a manager of its own. `appPageRelay.ts` and `app_pages.rs` hold the same list of
  allowed operations. Navigation, reload, closing and running code are refused.
- `app_page_control.rs` asks before every step whether the run may still use the app, by the rules of the app's tools. An app with a
  bound secret stays under the stricter rule.
- Apps with the network permission or a sidebar of their own stay in iframes. So do the web and phones, without direct control.
- Tab enters and leaves the app at two elements that GOAT puts beside its frame. Main moves the focus only when the page has the
  real one, which an agent's emulated focus is not. The place of the app in the order of Tab is the one it has as an iframe.
- A tool that fails names `screen.openTab({ app })`, and so does `goat_apps.discover` for an app without tools. Both only when direct
  control is on and open to the caller.

## Findings

- Electron shows `before-input-event` some CDP keys of a page that is no `<webview>`: raw key presses, which Ctrl+A and Ctrl+Z are, and every
  release. The keyboard shield took them for keys of the person and dropped them. Electron calls the listener before `sendCommand`
  returns (100 of 100), so `cdpInput.ts` marks exactly that call. Popups of the browser use the same code.
- Under Playwright `document.hasFocus()` is always true. Focus was measured with `webContents.isFocused()`.

## Verification

In the real GOAT window (Electron on Linux, Xvfb) with a real host and goat-canvas. The person's keys were X11 events from xdotool.

- The person typed 359 characters in the message box while one agent made 4 edits in the visible app beside it and another made 4 in
  its own page of the same document. All 359 arrived, no key of the person reached an app, and all three pages ended with both texts.
- An agent's Tab went to the edge of the app while the person typed. GOAT's window had the focus in all 111 samples, and 269 of 269
  characters arrived.
- The person's click into the app ended the agent's batch with `user_in_control`. The app's switch for agents ended a running batch.
- Tab and Shift+Tab went in, through and out. Ctrl+B worked from inside the app. Two attempts at a download left no file.

`apps/web/e2e/goat-apps-view.real.spec.ts` repeats this, except Shift+Tab and Ctrl+B from inside the app, and an agent's Tab while the
person types. `goat-apps-threads.real.spec.ts` runs its nine cases with the views as well (`GOAT2_E2E_VIEWS=1`). The cases about the
keyboard use real keys and presses there. The results on the last head are in the PR.

Not run up to here: macOS (see "The checks on macOS" below), Windows, composition with a Korean or Japanese input method, a screen reader, zoom, full screen,
two displays, sleep.

Two agents never work on one page. A worker has a thread of its own, and so a page of its own. One thread runs one batch at a time, so
two batches that an agent sends at once go one after the other.

## Independent review

The first round at `119815d7c1a` found no P0 and one P1. All eleven findings are fixed.

- P1. A person whose keyboard was already in the app when an agent took hold lost their keys, and the agent went on. The shield of
  browser tabs expects its window to move the focus away, which nothing did here. Main now reports each key and press of the person
  before the shared code sees it. This also covers a press between the clicks of an agent, which was ignored.
- Electron takes the focus from a view that it hides, and gives it to nobody. Main gives it back to the hidden page, and to GOAT
  once something there waits for the keyboard.
- Pages now end when GOAT's window loads again, crashes or closes. Apps with the network permission stay in iframes, as intended.
- An agent's Tab counted as the person's when the person had the focus in the app. Main asks for the person's own Tab.

The last round, at `c4288d383d0`, found no P0 or P1, two P2 and nine P3. Fixed:

- P2. A batch had two turns in one page, by the short and by the long id of its tab. Both now give the same one.
- P2. Closing a window threw in the middle of ending its pages, because Electron does not even give the id of contents that are gone.
  The pages went on unseen.
- Each step is checked against the run that its batch belongs to, and an archived thread does nothing more in a page.
- A page that main does not open, or whose own document crashes, says so and offers to load the app again. It stayed blank.
- The cases check every answer of the agents, that one finishes while the other is still at work, and that the sandbox starts no download.

A second look at `66dad89949b` found four P3. A step without a run is refused now, and each session of a page has a name of its own, so
that a late event of the old one does not hit the new one. The crash of an app's own process is open, see below.

Before that, agents of two threads in the same app had waited for each other, because their pages have the same short id.

## After the draft

- **First letters after a shortcut.** The window looked only every 300 ms whether something of GOAT waits for the keyboard. After a shortcut
  from inside an app it now looks at every frame. Real keys, 60 ms per letter, 100 to 300 ms after the shortcut, 20 tries each: a jump to
  another thread sent 1 letter into the old app before and 0 now, the shortcuts help 9 before and 4 now, all four at 100 ms. What is left
  is the time GOAT needs to open something, 70 to 170 ms. Taking the keyboard out of the app at every shortcut would close that, but
  would send letters meant for the app to GOAT after a shortcut that opens nothing.
- **Shortcuts from every page.** The code for agents passed them on, so only from the page that it has. `passShortcut` in
  `preview/Input.ts` now serves the full tab of an app and a second window as well. As in a browser tab since Batch #26, the command
  palette, the file picker and the project search open from inside an app. GOAT Canvas does not hear its own Ctrl+K in a view.
  The keys of a browser tab's address bar and search stay with the app.
- **Zoom.** Electron on Linux does not show the menu a key that was pressed in a view of its own. Measured: from GOAT's window the key
  reached the menu, from the app only the page. Such a key now asks GOAT's window to zoom, as the menu does. What only the menu has, such
  as the reset of the appearance, does not work from inside an app on Linux.
- **A crash of the app's process.** Killed in the real window, Electron told main nothing and the page stayed blank. The port of the
  app's bridge closes at once, so the page now says that it stopped and offers to load again. All open pages of the app shared one process
  in that run and ended together. The iframe was not tried.

The review of these additions, at `eaa9122d148`, found no P0 or P1, four P2 and five P3. Fixed: a command that opens nothing took the
keyboard when GOAT had moved its own focus long before, Ctrl+L left the app and opened nothing, zoom did not work from the full tab, this
file was wrong about Ctrl+K, a shortcut could pass twice while an agent's code let go of a page, a window that was minimized could take
the keyboard long after a command, and the host counted a page that had stopped as open. Open are the two points about hosts and
processes below. 

The look at these fixes, at `ad6cbe7142b`, found no P0 or P1, two P2 and five P3. Both P2 came with the fixes. A command can move GOAT's
focus before the page hears of it, which left the keyboard in the app at a jump to a waiting question. The page now notes when GOAT
moved its focus last, and only a move of the last moment counts, in whatever order the two hear of it. And on macOS the menu could
still reload GOAT after Cmd+R in an app, by the source of Electron. The page no longer gets that key, also with a Korean keyboard.
Closing the session of a page that stopped is out again: it could come before the last write of the app. Until #8321 is in, an agent may
be refused for about ten seconds after a crash.

The look at that, at `82b78f8992d`, found no P0 or P1, one P2 and five P3. GOAT's window did not know that the person went into the page,
so a second jump to the same question moved nothing and left the keyboard in the app. An iframe takes the focus of the window's
document. So does the place of the page now, and the person goes back into the page when a dialog gives the focus back to that place.
Also fixed: a shortcut that the person set on the key of a reload, and a move of the focus while the window was hidden. Accepted: GOAT's
focus is looked at every 300 ms, so a move right before a shortcut counts as its work, and a dialog that opens while the person is in
another program can find the keyboard in the app when they come back.

The look at that, at `9dc93824521`, found no P0 or P1, one P2 and five P3. The palette gives the focus back to the page after its command
ran, so the words for "Find in thread" went into the app. The person now goes back into the page at once only after Escape or a press
beside what was open. After a command it takes a second, and not at all when the command moved the focus. What is typed until then
goes nowhere. Measured with real keys: before, 3 letters of the search reached the app, now none. Also fixed: after a jump to another
thread the next words go to the message there, a late word of main does not take the focus from the message, and the page of the same
app in another thread does not get the focus that GOAT lost. While that was tested, a dialog that was closed 100 to 160 ms after its
shortcut kept the keyboard in GOAT. A timer had waited for a busy window. In 30 tries from 90 to 300 ms the keyboard was back in the app
each time the dialog was closed.

The look at that, at `9490bd5fbfd`, found no P0, P1 or P2 and eight P3. Fixed, and not reviewed again: an old wish to go back did not
end when something else got the focus, a press beside the palette did not count as closing it, a page that an agent opened out of sight
could move GOAT's focus, a press on the picture of a covered page led nowhere, a late word of main could take the focus from something
newer, and closing the panel left the person without a place to type. The question before a change of an app's rights, which warns that
unsaved work is lost, did not find a page in a view, and does now. To be tried by hand: a screen reader that goes straight from the
message into the app may be sent back.

**A page that ends stores its last change first.** #8321 gave that to iframes, and the views have it with the merge of Batch #29, since both
share the bridge and the life of a page. A page that only finishes is out of sight, has no keyboard and is given no step of an agent
(`app_page_closing`). Who opens the app again in that time gets the same page. The cases of #8321 passed 11 of 11 with views, and two
wait for a newer GOAT Canvas.

The review of that, at `6297ba98c76`, found no P0 or P1, three P2 and two P3. It had no finding about going back into an app. The P2 are
fixed. A step that sets a slider or chooses from a list by script told the page nothing, so its change could be lost when the app was
closed right after it. What an agent typed counted as words of the person, and its own close was refused. And with two windows on one
thread the agent could go on in the page that finished. Main now tells GOAT's window when such a step starts and ends, and the step counts
like a call of a tool. GOAT's window tells main which page finishes, and the agent gets the other one. Without these words of main, the
new case for it fails: the agent's close is refused. The loss itself and the two windows were not tried in a real window.

The look at these fixes, at `83967aea02`, found no P0 or P1, one P2 and three P3. The P2 came with the fix: words that the person typed
soon after an agent's step stayed marked as not stored. That is fixed, and so are a page that waited for the agent's tab of another one,
and a step without an end in an app that hangs. The third P3 is open below. One P3 of the look before is in goat2 itself: when the word
that a page goes on after all does not reach the host, the host goes on refusing calls to it.

The look at that, at `2d41fd1887`, found no P0, P1 or P2 and two P3. A step was cut off after 16 seconds, and a click can wait 20 for its
target. It is a minute now. The other one is open below.

**The checks on macOS.** The Core lane ran all cases and the list for trying by hand at `518d34e5477`. Two views beside each other, hundreds
of letters beside an agent, dialogs, shortcuts and both windows passed. Four faults came out. Core fixed them on a trial
branch up to `40347042e49`, which is merged here with its commits. The changes that the review asked for came after it.

- An agent went on while the person typed Korean in the app. macOS shows a key that an input method takes only when it goes up. Such a key
  counts now. The person also keeps the page while their cursor stands in a text, however long they think, because an agent's press would
  take it away. That ends after five minutes without a key, a press or a return to the page, so that a forgotten cursor does not keep agents out for a night.
  Only the direct way into the page waits for it. The app's tools and other threads do not.
- After a look at another program the next words were lost, because Electron gives the focus to GOAT's own document. The page that had it
  last gets it back now, unless the person comes back with a press into GOAT or something of GOAT wants the keyboard.
- At a zoom other than 100 % the app was mostly not drawn, and a thread's app got 125 % for 120 %. Chromium looks 2 px further inside the
  place of the page now. Something of GOAT that reaches no further than that over the edge would be covered.
- An app was light in a dark GOAT on a light system. The document around the app now has the color scheme of GOAT, as an iframe has it, from
  its first moment and after every change.

The review of that found no P0 or P1, and five P2, all fixed: a page out of sight could undo the way back to another app. Pages of apps share one zoom, so a second page changed the
one on screen. The look at the cursor ended too early after a double-click. Steps that were refused counted as an agent's work. And a slow
page could keep agents out for minutes after a press on a button. The code for agents knows who has the page, and is asked now.

With every core of the machine busy, a page told what an agent had typed more than 250 ms after the step was over. It then counted as words
of the person, and the agent could not close its own app, 4 times of 4. Now it counts as the agent's until main says that the person
acted there, without any time.

In the real window on Linux: an agent is refused five seconds after the person's last letter while the cursor stands in the text, the
person types on after another window was in front, a press into GOAT stays in GOAT, the app is drawn at 83, 91, 110, 120 and 131 %, and it
follows GOAT from light to dark and back. Korean through an input method is only checked by a unit test here.

Core ran the whole matrix again on a Mac mini at `b2272e8f5ab` and found no fault in the app: 363 letters beside 92 edits of agents, the
cursor in a text through pauses of 7 seconds and looks at Finder, the five minutes (an agent was refused 73 times and let in after 304
seconds), 72 of 72 drawn at every zoom and height tried, two windows, and a real question and a real approval that never lay under an app.
Two steps of the full tab case were wrong on a Mac, and are changed: a key that Playwright sends, and the first press on a window behind
another one, which only brings it to the front there.

**Hearing that nobody sees the page.** Batch #30 tells an app that its page is about to end, by `goat.page.visibility` on the port of the bridge,
so that it stores an open text field. A view has the same port and the same script ahead of the app. It says "visible" while it is covered
or out of sight, hears "hidden" once its page is closed and "visible" if it goes on after all. In the real window on Linux the cases of
#8321 and Batch #30 passed 19 of 19 with views and GOAT Canvas `600b48e345d`, which is not pinned yet. Three of them are words in an open
field of Canvas, in a view, when GOAT quits. GOAT Novel stays in an iframe there.

**An app answers while GOAT's window is hidden.** The code that the views share with browser tabs freezes the page of a tab once the window
is hidden or minimized. A review of the merge asked whether that hits apps. On Linux it did, hidden: an agent's next call to the app ended
after 15 seconds with `app_tool_timeout`, where an iframe answered in 98 ms. Pages of apps are no longer frozen or slowed down (`staysAwake`
in `apps/desktop/src/preview/Manager.ts`). Now the answer takes 81 ms with the window hidden and 98 ms with it minimized. A quit hides the
window as well, but lost no edit: 4 of 4 were stored before the change and 3 of 3 after it. On a Mac mini Core could not reproduce the fault
at `b2272e8f5ab`, before the change: 20 of 20 calls were answered in 0.2 to 0.8 s, hidden or minimized, for 1 s and for 100 s. Why it
differs was not looked into. The price is that an app in a view goes on at full speed while nobody sees GOAT's window. By Electron's
description one such page also keeps the rest of its window drawing. What that costs in power was not measured.

The same review led to three smaller changes. While an update holds GOAT, the views are hidden and give the keyboard away, because what is
typed then would be lost. On a Mac, Cmd+Q, H and M work in every page of an app before the app hears them, also in the full tab and while an
agent is at work there (Batch #33 gave this to browser tabs). And a page that finishes already when its view is made says so to main.

Playwright makes every page say that it has the focus and that it is seen, and a second session cannot turn the latter off. So its cases
passed with the fault. What hiding does was measured in the real window on Linux with only the debugger of the main process attached. The
case in `goat-apps-stored.real.spec.ts` looks at the setting for slowing down, which main changes together with the freeze.
The cases about the keyboard turn the pretended focus off.

Core ran `29a18182c32` on a Mac mini: runs A to D, a quit, an agent at work with GOAT hidden and minimized, and Cmd+Q, H, M and Option+Cmd+H in
a website, a popup and an app all passed. One fault was left.

**Keys for the Mac stop no agent.** With the keyboard in an app, Command alone counted as an act of the person in the page. So Cmd+Tab, H
and M stopped an agent there, for as long as five minutes when it was writing a text. Core fixed it in `776c3484ed1`. A modifier alone no
longer counts, by the list of Batch #34, and neither do the keys that quit, hide or minimize GOAT, whichever of them goes up first. A key
without a name still counts, because it can be any.

**Batches #34 and #35.** An agent now waits longer after the person, as in a browser tab: 10 seconds after a press and 20 after typing, where it
was 0.75 and 3. The rule about a cursor in a text stays on top of that. While an app is updated, its page is inert and a notice lies over it. The view
gives way at once and shows its still picture. Batch #36 lets no call of a run that was stopped reach an app. The steps of an agent in the page were
refused then already.

## For people who write apps

On a desktop that gives apps views of their own, GOAT's shortcuts work in an app, and the app does not hear their keys. With the
default shortcuts these are among others Ctrl/Cmd+K for the command palette, Ctrl/Cmd+P for the file picker, Ctrl/Cmd+Shift+F for the
search in the project and Ctrl/Cmd+B for the sidebar. In an iframe the same app hears them. The keys of the zoom and of a reload never
reach an app in a view either. So an app needs another way to whatever it has on such a key, a button for example. Ctrl/Cmd+F and
Ctrl/Cmd+L belong to the app.

## Open before the switch is turned on

- A desktop that joins a host which runs already can disagree with it about the switch. Agents are then refused, or hear of a way into
  the page that does not work.
- Whether pages of different apps share a process, so that the crash of one ends the other. Two apps with views were not open at once.
- In a browser tab a message in the chat gives the agent the tab back at once (`human_release_control`, while the host shows the tab live). The
  page of an app does not take that operation, so there the agent waits for the 10 or 20 seconds. `yieldThread` of Batch #34 has no caller yet
  and would have to reach the manager of app pages as well.
- After an update that was cancelled, a person who was in an app has to press into it again before they can type there.
- Touch and pen are untested. Main looks for the mouse and the keys of the person only.
- With a web server for development (`GOAT2_WEB_URL`) the views do not load.
- Whether a select box or a file field that an agent presses opens a menu of the system, which could take the keyboard.
- Right after a page opened, the keys of an agent reach the app only once it clicked there or chose a field.
- What the person gives an app without a key or a press in the page, such as dictation, Edit > Paste or a file that they drop there, counts
  as the agent's when an agent was the last to act there. So does typing that a very busy page tells only after an agent is back. An app
  that never stores it can then end without a question.
- A write counts for everything done before it. When an app stores what an agent changed right after the person typed something that the
  app does not store, those words no longer count as unsaved. The same happens with two changes of the person.

Measured from the answer until the store has the edit, with GOAT Canvas on Linux: 0.9 s in an iframe on screen, 1.8 to 1.9 s in an iframe
out of sight, and 0.89 to 1.02 s in a view out of sight.

## Checks on macOS, for whoever runs them

Done at `518d34e5477`, `40347042e49`, `b2272e8f5ab` and `29a18182c32`. NOT RUN after the merge of Batches #34 to #36.

Use a Mac that nobody works on, never the owner's. The screen has to be unlocked, and nobody may touch the keyboard or the mouse
meanwhile, because the tests send real keys to the window in front. The program that starts them (the terminal, or GOAT) needs the
Accessibility permission, which a person gives in System Settings. Without it the tests stop and say so. Choose an English keyboard
layout for the automatic cases.

### Build

From the root of a checkout of `feat/perm-4b2-app-pages`:

```sh
scripts/disk-preflight.sh && pnpm install --frozen-lockfile
cargo build --locked -p goat2-host -p goat2-acp-mcp-bridge -p goat2-pen-cli -p goat2-screen-cell
(cd apps/web && pnpm build) && (cd apps/desktop && pnpm build)
```

### Automatic cases

In `apps/web`. Each case starts a desktop app and a host of its own in `~/.cache/goat2/scratch/goat-apps-e2e`.

```sh
# A. Agents and a person in one window
GOAT2_E2E_DESKTOP=1 pnpm exec playwright test -c playwright.goat-apps-real.config.ts goat-apps-view --repeat-each 3
# B. Two threads, with the views
GOAT2_E2E_WINDOW=electron GOAT2_E2E_VIEWS=1 pnpm exec playwright test -c playwright.goat-apps-real.config.ts goat-apps-threads
# C. The same with iframes, to compare
GOAT2_E2E_WINDOW=electron pnpm exec playwright test -c playwright.goat-apps-real.config.ts goat-apps-threads
# D. What an app stores before its page ends, with the views
GOAT2_E2E_WINDOW=electron GOAT2_E2E_VIEWS=1 pnpm exec playwright test -c playwright.goat-apps-real.config.ts goat-apps-stored
```

| Run | It proves |
|---|---|
| A | A person types in the message box while two agents edit one design, each in the page of its own thread. No key is lost, the keyboard stays with the message box, and neither agent waits for the other. |
| A | A press or a key of the person in the app ends the agent's work there. So does the app's switch for agents. |
| A | Whatever GOAT draws over the app hides it. The person's typing goes on behind a notice, and a dialog gets the keyboard. |
| A | Two batches that one agent sends at once do not mix. A download leaves no file, neither from a press in the app nor past its sandbox. A session without the rules of app pages writes one. |
| A | A page that was closed refuses the next step of its agent, and is the same page when the agent opens it again. An agent that closes the app right after its own step is not refused, and its change is stored. |
| D | An edit that was answered with ok is kept when the agent or the person closes the app, the person leaves, or GOAT quits. |
| B | An app that grabs the focus all the time gets no key that was meant for GOAT. The keys go where the person pressed last, also with Tab. |
| B | A page keeps its unsaved text when the person goes elsewhere and when the window loses its connection twice. |
| B | Two threads and the person change one design at once, and all pages and the stored design have every change. |

B sends its syllables to the page as an input method would, but not through the system. Real composition has to be tried by hand.

### By hand

```sh
cd apps/desktop
S=~/.cache/goat2/scratch/perm4-hand; rm -rf "$S"; mkdir -p "$S/.goat2-dev"
env -i HOME="$HOME" USER="$USER" PATH="$PATH" TMPDIR="$TMPDIR" LANG="$LANG" GOAT2_DATA_DIR="$S/.goat2-dev" GOAT2_HOST_PORT=47391 \
  GOAT2_SHELL_PROBE=0 GOAT2_APP_PAGE_VIEWS=1 pnpm exec electron .
```

The port has to be free. Continue without signing in, install GOAT Canvas under Apps, open a thread and show Canvas in its right panel.
To be sure that the app has a view, open the command palette over it: the app turns into a still picture.

| Try | Expected |
|---|---|
| Korean (2-Set), then Japanese (Hiragana). Double-click a text in Canvas, type 한글 입력 and にほんご with conversion, press Enter. Then the same in the message box, and change between the two in the middle of a syllable. | Each syllable once and in the right place. The candidate window is beside the text. |
| Type Korean in the message box while an agent works in the app. | Nothing is lost, and no syllable is cut in two. |
| Cmd+Q, Cmd+H and Cmd+M with the focus in the app: beside a thread, in the full tab, and while an agent works in it. Then with a Korean syllable that is not finished, which needs a packaged app: the part of Batch #33 that handles it is not in one started as above. | Each acts at the first press, once. |
| An agent works in the app and the keyboard is there: Command alone, Cmd+Tab and back, Cmd+H, Option+Cmd+H, Cmd+M, letting go of Command first and then last. First while the agent is in an ordinary field, then in Canvas. | The agent goes on. After Option+Cmd+H with H up first, type ㅗ, which is on the same key: the agent stops at that first letter as well. |
| With the focus in the app: Cmd+K, Cmd+B, Cmd+W, Cmd+Q, Cmd+plus, minus and zero, Cmd+C, V, X, A and Z. | GOAT's commands work as they do beside the app. Editing stays in the app. |
| Tab and Shift+Tab through the whole window. | In, through and out of the app, in both directions. |
| VoiceOver. Move into the app, read it, move out. Open the palette over it. | The app is reached by its name and read. The still picture is not. |
| Resize the panel and the window, zoom GOAT in and out, enter and leave full screen. | The app stays inside its panel, without an edge beside it, and at GOAT's zoom. |
| Two screens with different scale. Drag the window from one to the other, and leave it across both. | The app is sharp and in place. Presses land where they are made. |
| Type Korean in the app, think for ten seconds, look at another program, come back and type on, while an agent works there all the time. | The agent waits. Every syllable is in the person's text, in one piece. |
| Come back to GOAT with a press into the message box. | The next words are in the message box, after the second press on a Mac. The first one only brings the window to the front there, as with an iframe. |
| Light and dark, changed while the app is open, and GOAT set to the other one than the system. | GOAT and the app change, without a flash of the other one. |
| Minimize, hide with Cmd+H, and put the Mac to sleep for a minute, each with text in the app that is not saved. | The text is still there, and the app answers. |
| Minimize GOAT, and again with Cmd+H. Each time let the agent change the app and read it back before GOAT is shown again. Not with Playwright, which hides this fault. | Both calls answer at once. None ends with `app_tool_timeout`. |
| Menus, toasts, the find bar, a question and an approval card of GOAT over the app. | GOAT is always on top and can be pressed. |

Write down the Mac, the version of macOS, the head of the branch, and a screenshot of whatever is not as expected. Afterwards quit the
app and delete the scratch folder.

## Still to do

The checks on macOS for what came with the last merge (who waits for whom and how long, the keys for the Mac beside an agent, and the update of an app), those on Windows, and what is open above.
