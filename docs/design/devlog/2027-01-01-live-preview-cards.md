# Live preview cards: one card per tab, in view, above the composer

## Goal

A card of "Agents on screen" stays with its tab, keeps its picture while any part of it is in view, never covers the
composer, and can be told apart from another tab of the same site. A tab driven through the browser extension has a card too.

## Baseline & Audit Evidence

`aee688e6c9e`. Observed in Chromium with the real thread view: a pinned and expanded card turned into a "Stopped" twin that covered
the model picker and Send.

## Decisions

- **A tab card has one id, whoever reports the tab.** A screen call and the live session each made their own id, and the call's id
  also held the run, so a pin made on one was orphaned by the other. Closing a card therefore also holds for later runs on that tab,
  until "Agents on screen" is pressed.
- **A card whose tab becomes known later hands on its pin and its size.** It remembers the id it replaced.
- **A partly visible webview is cut off at the edge of the stack.** It is a fixed layer outside the cards, so it used to be hidden as
  soon as 1% was out of view. Observed in Electron 45.7.0: `clip-path` on the layer around a `<webview>` cuts off its pixels and its clicks.
- **The composer limits the stack only where a card is over it.** Small cards beside the composer keep the full height.
- **The page's path is shown without its query,** because a query can hold a token.
- **The cursor makes the card of an extension tab.** Nothing else names the tab during a call. Calls of Aside carry a name that GOAT
  does not read as its own on purpose, and the recorded targets of a live test had no tab id. The cursor rests after every call, so it
  is kept until the run is over, also while a reconnect sends the cursors again.
- **A finished call that names no tab belongs to the extension tab only if the run knew no other by then.** "By then" is the place in
  the transcript, so the clocks of two machines do not matter. A second tab counts as opened now only if this window got its first
  cursor (sequence 1). Otherwise it may be older than the calls, and both cards say "Browser" instead of a wrong site. Extension tabs report the engine "chrome", Aside's too; "aside" is
  Aside's own CLI, so a call with that engine or "builtin" is not given to the tab (one on the
  same site still joins its card, as unnamed calls always did).
- **No "Take over" on an extension tab.** It opened an empty tab of GOAT's own browser.

## Open

- Stop on the card of an extension tab does not reach the extension (inferred from `surfaceStopControls.ts` and the preview manager of
  the desktop app, not tried live).
- The cursor names no site, so the card says "Browser" until the run's first call is over.
- After a full reload the window no longer knows which extension tabs of the run were closed, so a call that named no tab can give the
  site of a closed tab to the open one until the next call is over, or for the rest of the run if another tab opens first.
- Once a run had two extension tabs, a call that names no tab no longer updates the site on either card.
- The live picture of an extension tab needs the host to find these tabs.
- The pinned card of a desktop app still becomes a second card in the next run.
- Stage Mode still names two tabs of a site alike.

NOT RUN: the packaged desktop app, and a live Aside or Chrome extension session.
