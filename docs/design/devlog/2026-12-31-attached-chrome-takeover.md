# Attached Chrome: noticing a person who takes over

## Goal
A person who starts to use a tab GOAT drives gets it at once, wherever they act. Builds on
[the lifecycle repairs](./2026-12-31-attached-chrome-lifecycle.md). The code is in
`apps/chrome-extension/src/takeoverGuards.ts`.

## Decisions
- A frame has its own listener in GOAT's isolated world, also a frame of another site in its own process, an empty one and
  one whose document was written by a script. Before, a press or key inside a frame was never noticed. A page that writes
  itself anew gets its listener and control bar back, and what the agent just sent is still expected there.
- A frame does not know what the agent sent, so the extension tells the two apart: one press or key of the kind the agent
  sent counts as its own, for one second at most.
- After 30 idle seconds the debugger is let go, and the page's listeners stay behind. They leave a mark, and the next
  attachment reads it before any command runs. The mark counts only in the middle of a turn, which begins when the
  host asks for something in the page itself. It ends with the turn, when the host goes away and when the person hands the tab back.
- A page or frame has half a second to answer that question. One that stands still must not hold up the tab.
- In a popup window scrolling counts as well. Such a window shows one thing, often a consent or a payment, and reading it is
  part of deciding. In other windows scrolling still leaves the tab with the agent.
- The tabs a person has are also kept in `storage.local`, because an update empties `storage.session`. Tab ids last as
  long as the browser runs, so the kept ones are dropped when the browser starts. A tab that closed loses its pause too, or it would hold back updates.
- An attachment that took more than ten seconds of wall time is let go again: the computer slept meanwhile.
- No picture or PDF is taken or handed over once a person has the tab.

## Verification
Built on [#8085](https://github.com/goat-si/goat/pull/8085). Each of 32 parts was switched off
once, and a test failed each time. The limit of 64 frames has no test. In Chrome for Testing 159 through the real broker a
probe compared both versions. Before, a press and a key in a frame (same site and
another site), a press while the tab was released, and scrolling in a popup went unnoticed. After, each gave the tab to the
person, and the agent's own press and scrolling did not. The frame and popup cases, and a page that writes itself anew, are part of suite 7. The idle case waits
31 seconds and is covered with a fake clock instead.
- NOT RUN: a real update of the extension, a computer that sleeps during an attachment, Windows and Linux.

## Open gaps
1. Each press or key the agent sends excuses one of the same kind in a frame for one second, also when it went to the page
   itself. After ten keys of the agent, ten keys of a person in a frame can go unnoticed. The most is 32.
2. While the tab is released, the mark lives in the page. A person who types an address, or clicks a link that loads a new
   page, leaves none, and what they do on the new page goes unnoticed. The same goes for a page that writes itself anew
   then, and for a press while GOAT takes back a tab that Chrome let go.
3. After a release, a page or frame that needs more than half a second to answer counts as untouched. So does a frame that
   joins only after the question.
4. A worker that Chrome stops while a tab is released forgets that it was in the middle of a turn.
5. Frames of another site more than five levels deep, those GOAT refuses to attach to, and any beyond the 64th have no listener.
6. A page can hide a press: with a listener of its own that stops the event first, or by stretching GOAT's control bar over
   itself, because presses on the bar do not count. Chrome's banner and GOAT's panel still end the control.
7. Whether a tab is in a popup window is asked when it is attached. In a popup whose frame answers more than a second late,
   the agent's own scrolling can count as the person's.
8. An update still waits for as long as a person has a tab.
9. A page that empties itself and writes only later gets its listener back, but not the control bar. A page that writes
   itself anew during a screenshot or a press of the agent gets the bar back at once, so it can be in the picture or take
   the press.
10. The host's own commands to the page, such as the end of a network rule, count as the start of a turn.
