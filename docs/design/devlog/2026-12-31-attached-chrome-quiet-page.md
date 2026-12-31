# Attached Chrome: what a page can tell about GOAT

## Goal
A page should not find GOAT by a fixed name, should not see errors GOAT caused only to learn something, and should not be able
to use GOAT's names against it. Builds on [noticing a takeover](./2026-12-31-attached-chrome-takeover.md).

## Decisions
- The control bar carries no id and no attribute except its inline style. GOAT remembers the element in its own isolated
  world. Before Chrome 148 a new debugger session gets a new world, so a bar left by an earlier session is known by having
  exactly the same style, and is only ever removed.
- A page element with the id of one of GOAT's variables answers to that name in every world. GOAT takes the bar only when the
  name is its own property. Before, a password field in a frame of another site could be named like the bar, and the check
  for secret fields under a click skipped it.
- A hit test needs the bar out of the way. The extension moves it aside in its own world, runs the host's script unchanged and
  puts it back. Before, a style for the bar's id did that, and a page could give the id to an element that covers a button.
- After a failed `evaluate` in GOAT's own browser, the host has to know whether errors on the page show stack frames. It used to throw an error of
  its own to find out, which runs a page's `Error.prepareStackTrace`. Now it only reads the two settings, and Chrome stops
  the script if it would change anything.
- `analyze` says `consoleUnavailable` for an attached tab, as `logs` does. Its count of console errors was always 0 there.

## Verification
In Chrome for Testing 159 the page's `prepareStackTrace` ran twice for one failed expression before, and once after. The
click under the bar is part of suite 8.
- NOT RUN: Windows, Linux, and a real Chrome older than 148. That a new session gets a new world there comes from reading
  Chromium's source, and removing the bar of an earlier session is tested with a fake page only.

## Open gaps
- A page can still make a failed expression look as if it never ran: by replacing `Error` or
  `Object.getOwnPropertyDescriptor`, by hiding the frames only while the expression runs, or by throwing a SyntaxError whose
  `stack` it changed. A page could mislead the old check as well.
- Before Chrome 148, a bar left by an earlier session stays if the person takes the tab before the new bar is up.
- Before Chrome 148, the mark that a person used a released tab is lost, because the new session cannot read it.
- The page can still find an element it did not make beside its body, and the expression's own error still reaches it.
- While a hit test runs, for a few milliseconds, a person's click on the bar goes to the page. It counts as a takeover.
