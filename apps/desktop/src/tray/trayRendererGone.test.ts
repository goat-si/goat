import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { it } from "node:test";
import { onTrayRendererGone } from "./trayRendererGone.ts";
import { createTrayPicks } from "./trayPicks.ts";

function window() {
  const contents = new EventEmitter();
  const received: string[] = [];
  const renderer = { isDestroyed: () => false, send: (_channel: string, action: string) => { received.push(action); } };
  let menuClears = 0;
  const picks = createTrayPicks<string, typeof renderer>("action", () => { menuClears += 1; });
  picks.listening(renderer);
  onTrayRendererGone(contents, () => picks.gone(renderer));
  return { contents, picks, renderer, received, clears: () => menuClears };
}

it("keeps the menu and its picks through a page change inside the app", () => {
  const { contents, picks, received, clears } = window();
  // What Electron emits for the router's pushState, in this order.
  contents.emit("did-start-loading");
  contents.emit("did-navigate-in-page");
  contents.emit("did-stop-loading");
  assert.equal(clears(), 0);
  picks.pick("new-thread");
  assert.deepEqual(received, ["new-thread"]);
});

it("drops the menu for a new document or a crashed page, and fills again from the page that follows", () => {
  for (const event of ["did-navigate", "render-process-gone"]) {
    const { contents, picks, renderer, received, clears } = window();
    contents.emit(event);
    assert.equal(clears(), 1, event);
    picks.pick("new-thread");
    assert.deepEqual(received, [], event);
    // The new page subscribes, then sends its first menu.
    picks.listening(renderer);
    assert.deepEqual(received, ["new-thread"], event);
    // The same contents can reload again.
    contents.emit(event);
    assert.equal(clears(), 2, event);
  }
});

it("drops the menu once when the window's contents are destroyed", () => {
  const { contents, clears } = window();
  contents.emit("destroyed");
  assert.equal(clears(), 1);
});
