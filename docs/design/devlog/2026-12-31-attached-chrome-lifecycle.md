# Attached Chrome: lifecycle repairs

## Goal
GOAT acts on the page it looked at, reports nothing about pages a person visited, and leaves no tab, pause or update
behind when a connection or the debugger is lost. Builds on [the method
list](./2026-12-31-attached-chrome-allowlist.md).

## Decisions
- The broker stamps input and uploads with the loader id of the main document it saw last. The extension refuses what
  starts an input when its own id differs (`stale_generation`, nothing sent). A release, a key coming up and a cancelled
  drag are not compared, only looked at for secret fields like all input. The ids belong to one connection. An unknown id on either side, as before the first navigation
  after an attach, does not refuse by itself.
- What the check for secret fields has judged goes only to that page. Input and scripts that change a page are refused
  when the page or a frame in it navigated since, also where no id is known. Before, text could land in the secret field
  of a page that came up right after the check. When only a frame moved on, such as an ad, or the page
  changed its address without loading, the same command looks again, three times in all.
- A command that finds the debugger attached anew since it started is refused as well, whatever it is. That includes a
  read and the release of a key or a button, because the new attachment knows nothing of the press.
- A screenshot that a navigation overtook is refused, and does not end the wait for a new look.
- `Page.getNavigationHistory` answers ids and addresses, without titles and typed addresses.
- `Page.bringToFront` changes nothing. The tab a person looks at stays in front. The activation code is deleted.
- A command may say who acts. For the agent, the extension refuses copy, cut and paste keys and middle clicks. The host
  does not say so yet, so nothing changes until it does. Otherwise a person using live view would lose these keys. The
  key code decides, as it does in Chrome, so AltGr and other keyboard layouts keep typing.
- A host that goes away, also one that stops or restarts while the port stays open, closes the tab it was just opening.
  A tab the person went to stays.
- An update waits for running commands, attached tabs, tabs being taken back or opened, and tabs a person has. The wait
  survives a restart of the worker, and then also waits until the tabs left attached have been looked through.
- Every host process numbers its requests from one. The answers the extension remembers belong to one host, and an
  answer the old host asked for never reaches the new one.
- Grouping and closing a tab is tried once more after 300 ms while a person drags it.
- After two losses of the debugger within ten seconds a third one is not undone. The next command takes the tab back,
  also one that was waiting. The host is not told, because it would wait for a reattach that does not come. An attempt
  overtaken by a newer loss ends quietly. Before, it could record that the person had taken the tab.
- Taking a tab back and a command never attach side by side: both wait for the same attempt. DevTools, a PDF, a browser
  page or letting go of the tab ends the attempt. After a release the next command takes the tab itself, and input needs
  a new look first. A command waits ten seconds at most for an attempt under way.
- An update from before GOAT grouped a tab is not taken for a person dragging the tab out of its group.
- A blocked frame inside a page holds live frames back until the page itself is replaced or the tab is attached anew.

## Verification
Built on `296bced850`. Each repair was switched off once, and a test failed each time (20 of 20 at `e67fadddc7`, 15 of
15 at `37a671013e`, 12 of 12 at `b1189e872f`, 12 of 12 at `0b24f6ccc1`, 9 of 9 at `ae7d33813a`, and 5 of 5 for the repairs after its review). Chrome for Testing 159
through the real broker: 9 of 9 suites. Exact commands are in the pull request.
- NOT RUN: a tab dragged by hand, and an update delivered by the Chrome Web Store. Both are covered with a faked Chrome
  only.
- Suite 6 of the browser run failed once at `b1189e872f`, at the step that types into an API key field, and never again
  in 66 full runs, 3000 repeats of the step and 720 of the suite, half of the repeats on `goat2`. The message was not
  kept. Two likely causes are repaired: the test could type into the empty page a new tab shows first, and the gap after
  the check described above. Neither is proven to be the cause.
- NOT RUN: Windows and Linux, and a Chrome signed in to a person's profile.

## Open gaps
1. The host turns both refusals into "unknown" for input and "unavailable" for a screenshot. A mapping to a plain
   refusal and a retry follows in its own pull request.
2. The host does not name the actor yet, so the clipboard rule is off.
3. A tab left paused holds an update back for as long as it stays paused.
4. Chrome may show a prerendered page without a navigation event. Its document is then not noticed.
5. A tab attached anew forgets that a frame inside its page was blocked. Before anything starts a screencast, the
   addresses of the page's frames have to be checked again.
6. Chrome may have put a page up before its navigation event reaches the extension, and a script of the page may move
   the focus. Input sent in that moment still lands there. The extension cannot see either in time.
7. A command that attaches the tab itself waits without a limit when the page never answers, and letting go of the tab
   waits behind it.
8. Text meant for a frame of another site can land in the next document of that frame, after that one was checked for
   secret fields too.
9. An attempt still busy with another extension's frames after a third loss can end an attachment that a command is just
   making. The next command attaches again.
