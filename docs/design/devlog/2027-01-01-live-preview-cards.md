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
  is kept until the run is over. A finished call that names no tab gives its site to a tab only if the run knew no other then.
- **No "Take over" on an extension tab.** It opened an empty tab of GOAT's own browser.

## Open

- Stop on the card of an extension tab does not reach the extension (inferred from `surfaceStopControls.ts` and the preview manager of
  the desktop app, not tried live).
- The cursor names no site, so the card says "Browser" until the run's first call is over.
- The live picture of an extension tab needs the host to find these tabs.
- The pinned card of a desktop app still becomes a second card in the next run.
- Stage Mode still names two tabs of a site alike.

NOT RUN: the packaged desktop app, and a live Aside or Chrome extension session.
