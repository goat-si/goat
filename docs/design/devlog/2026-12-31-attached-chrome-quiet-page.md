# What a page can tell about GOAT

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
- After a failed `evaluate` in GOAT's own browser, the host has to know whether errors on the page show stack frames. It
  used to throw an error of its own to find out, which runs a page's `Error.prepareStackTrace`. Now it only reads how the
  two settings are defined, and Chrome stops the script if it would change anything.
- `analyze` says `consoleUnavailable` for an attached tab, as `logs` does. Its count of console errors was always 0 there.
- An attached tab now shows what the browser itself says about the page (`Log.enable`): content policy, CORS and mixed
  content. A page cannot notice that. The page's own console stays closed, so `consoleUnavailable` stays, and `analyze`
  counts only the browser's errors.
- The extension tells these in its own words, from a directive's name and the hosts of the addresses. Cleaning the browser's
  text was tried and given up after a review: a message can hold a blocked cookie, a typed address, inline code or a nonce.
- The extension turns this on when it takes a tab, so the host has what was said also after an idle release.
- Chrome repeats old messages to every new session, and before a page comes back from its cache. Only what is newer than the
  last one, and than the moment the agent took the tab, is told, the same sentence at most once a second. A tab the agent
  opened tells everything when it is first taken, if nobody looked at it before (`tab.lastAccessed`). Nothing of a payment or consent page leaves the browser, and a tab taken
  while it already shows such a page is recognised now, also for live frames.
- A message does not name its frame. Of one from another origin the host only learns that there was one, and counts it as
  dropped. The extension compares, because the host may still have the address from before the page loaded.
- `logs` and `analyze` turn on the page's console in GOAT's own browser and on Desktop, and a page can notice that. It used
  to stay on for every site the tab showed later. Now it goes off when the tab shows another origin, and on again when someone
  reads there. Chrome keeps the messages of the current page, so that read still holds what the page logged before.
- "Off" always comes after every "on" that somebody already decided to send, and "on" after "off" was answered. Otherwise
  the page of another site kept a console nobody knew of, and the next read there missed what the page had logged. On
  Desktop a reader who gave up after two seconds no longer turns it on for the page the tab shows by then.
- A frame of the page before may never answer, so nobody waits for one: only the tab's own console has to be off first.
- On Desktop the console also goes off when a person's tab is given back. It used to stay on for every site they visited.
- While the console is off, GOAT does not hear which frame a script belongs to. What it knew is forgotten, and script events
  that still arrive are ignored. Otherwise a request of a sign-in frame could be shown as the page's own.

## Verification
In Chrome for Testing 159 the page's `prepareStackTrace` ran twice for one failed expression before, and once after. The
click under the bar is part of suite 8.
- NOT RUN: Windows, Linux, and a real Chrome older than 148. That a new session gets a new world there comes from reading
  Chromium's source, and removing the bar of an earlier session is tested with a fake page only.

## Open gaps
- The console goes off once the new page has begun, so a script that runs first thing there can still notice it.
- After the tab went to another site, what a page logs is lost if the tab leaves that page before anyone reads. Before, a tab
  whose logs had been read once kept such lines.
- On Desktop a screen recording hears of a new shadow root at once while the console is on. After it went off, the regular
  scan finds the shadow root, as on a tab whose console nobody ever read, also when the console comes back during the same
  recording. Its fields are covered either way.
- A page that is too busy to turn its console off within two seconds gives a reader an answer without its lines. The next
  read has them.
- A page can still make a failed expression look as if it never ran: by replacing `Error` or the functions of `Object` GOAT
  asks with, by a proxy in the prototypes of `Error`, by hiding the frames only while the expression runs, or by throwing a
  SyntaxError whose `stack` it changed. A page could mislead the old check as well.
- Before Chrome 148, a bar left by an earlier session stays if the person takes the tab before the new bar is up.
- Before Chrome 148, the mark that a person used a released tab is lost, because the new session cannot read it.
- The page can still find an element it did not make beside its body, and the expression's own error still reaches it.
- While a hit test runs, for a few milliseconds, a person's click on the bar goes to the page. It counts as a takeover.
