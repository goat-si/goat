// Back and forward wait for the navigation itself: its commit, or the page's refusal to leave.
import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { describe, it } from "node:test";
import { navigateHistoryAndWait } from "./loadUrlAllowingRedirects.ts";
import { flush } from "../test-fixtures/previewTestkit.ts";

const makeGuest = (go: (events: EventEmitter) => void) => {
  const events = new EventEmitter();
  const navigationHistory = { canGoBack: () => true, canGoForward: () => true, goBack: () => go(events), goForward: () => go(events) };
  return { events, wc: Object.assign(events, { navigationHistory }) as unknown as Electron.WebContents };
};
const listening = (events: EventEmitter) => events.eventNames().reduce((sum, name) => sum + events.listenerCount(name), 0);
/** Electron's event: preventDefault() leaves the page although its beforeunload asked to stay. */
const unloadEvent = () => {
  const event = { defaultPrevented: false, preventDefault: () => { event.defaultPrevented = true; } };
  return event;
};

describe("navigateHistoryAndWait", () => {
  it("does not miss a commit in the same turn as goBack()", async () => {
    for (const event of ["did-navigate", "did-navigate-in-page"]) {
      const { events, wc } = makeGuest((guest) => guest.emit(event, {}, "https://a.example/", true));
      await navigateHistoryAndWait(wc, "back");
      assert.equal(listening(events), 0);
    }
  });

  it("answers long before the deadline when the page keeps its document", async () => {
    const { events, wc } = makeGuest((guest) => guest.emit("will-prevent-unload", unloadEvent()));
    await assert.rejects(navigateHistoryAndWait(wc, "forward"), /history forward blocked: the page's beforeunload/);
    assert.equal(listening(events), 0);
  });

  it("keeps waiting when a listener leaves the page anyway, whichever listener runs first", async (t) => {
    t.mock.timers.enable({ apis: ["setTimeout"] });
    const leave = (event: { preventDefault: () => void }) => event.preventDefault();
    for (const leaveFirst of [true, false]) {
      const { events, wc } = makeGuest(() => undefined);
      if (leaveFirst) events.on("will-prevent-unload", leave);
      let settled = false;
      const waiting = navigateHistoryAndWait(wc, "back").finally(() => { settled = true; });
      if (!leaveFirst) events.on("will-prevent-unload", leave);
      events.emit("will-prevent-unload", unloadEvent());
      t.mock.timers.tick(1_000);
      await flush();
      assert.equal(settled, false);
      events.emit("did-navigate", {}, "https://a.example/");
      await waiting;
    }
  });
});
