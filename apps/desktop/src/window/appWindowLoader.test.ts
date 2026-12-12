import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { hostEndpointOf, NO_HOST_ENDPOINT, type HostEndpoint } from "../app/hostEndpoint.ts";
import { createAppWindowLoader } from "./appWindowLoader.ts";

class FakeWindow {
  destroyed = false;
  trusted = true;
  readonly loads: string[] = [];
  readonly sent: HostEndpoint[] = [];
  reloads = 0;
  isDestroyed() {
    return this.destroyed;
  }
  loadURL(url: string) {
    this.loads.push(url);
    return Promise.resolve();
  }
  // A real BrowserWindow can reload; the loader must never ask it to.
  reload() {
    this.reloads += 1;
  }
}

function setup() {
  const windows: FakeWindow[] = [];
  const lines: string[] = [];
  const loader = createAppWindowLoader<FakeWindow>({
    windows: () => windows,
    applicationUrl: "goat2-dev://app/",
    isTrusted: (win) => win.trusted,
    sendEndpoint: (win, endpoint) => win.sent.push(endpoint),
    log: (line) => lines.push(line),
  });
  return { windows, loader, lines };
}

const announce = { wsUrl: "ws://127.0.0.1:47321/ws" };

describe("app window loader", () => {
  it("loads a thread popout's own page, keeps the waiting app link for the main window and pushes it the endpoint", () => {
    const { windows, loader } = setup();
    loader.setPendingUrl("goat2-dev://app/settings");
    const popout = new FakeWindow();
    windows.push(popout);
    loader.load(popout, "goat2-dev://app/popout/thread/t-1");
    assert.deepEqual(popout.loads, ["goat2-dev://app/popout/thread/t-1"]);
    const main = new FakeWindow();
    windows.push(main);
    loader.load(main);
    assert.deepEqual(main.loads, ["goat2-dev://app/settings"], "the app link still opens in the next main window");
    loader.publish(hostEndpointOf({ phase: "ready", announce, token: "t1" }));
    assert.deepEqual(popout.sent, [{ wsUrl: announce.wsUrl, token: "t1", status: "ready" }]);
    assert.equal(popout.reloads, 0);
  });

  it("loads a window the moment it is created, while the host is still starting", () => {
    const { windows, loader } = setup();
    const win = new FakeWindow();
    windows.push(win);
    loader.load(win);
    assert.deepEqual(win.loads, ["goat2-dev://app/"]);
    assert.equal(loader.endpoint, NO_HOST_ENDPOINT);
    loader.load(win);
    loader.loadAll();
    assert.equal(win.loads.length, 1, "each window loads once");
  });

  it("pushes the endpoint when the host becomes ready and never reloads", () => {
    const { windows, loader, lines } = setup();
    const win = new FakeWindow();
    windows.push(win);
    loader.load(win);
    loader.publish(hostEndpointOf({ phase: "starting", announce: null, token: null }));
    loader.publish(hostEndpointOf({ phase: "ready", announce, token: "t1" }));
    // A new server start (new token) and the host going away reach the page in place too.
    loader.publish(hostEndpointOf({ phase: "restarting", announce: null, token: null }));
    loader.publish(hostEndpointOf({ phase: "ready", announce, token: "t2" }));
    loader.publish(hostEndpointOf({ phase: "ready", announce, token: "t2" }));
    loader.publish(hostEndpointOf({ phase: "crash-loop", announce: null, token: null }));
    assert.deepEqual(win.sent, [
      { wsUrl: announce.wsUrl, token: "t1", status: "ready" },
      NO_HOST_ENDPOINT,
      { wsUrl: announce.wsUrl, token: "t2", status: "ready" },
      { wsUrl: null, token: null, status: "down" },
    ]);
    assert.equal(win.reloads, 0);
    assert.deepEqual(win.loads, ["goat2-dev://app/"]);
    assert.ok(lines.every((line) => !line.includes("t1") && !line.includes("t2")), "the token is never logged");
  });

  it("sends nothing to an untrusted page, a window not yet loaded or a destroyed one", () => {
    const { windows, loader } = setup();
    const untrusted = new FakeWindow();
    untrusted.trusted = false;
    const unloaded = new FakeWindow();
    const destroyed = new FakeWindow();
    windows.push(untrusted, unloaded, destroyed);
    loader.load(untrusted);
    loader.load(destroyed);
    destroyed.destroyed = true;
    loader.publish({ wsUrl: announce.wsUrl, token: "t1", status: "ready" });
    assert.deepEqual(untrusted.sent, []);
    assert.deepEqual(unloaded.sent, []);
    assert.deepEqual(destroyed.sent, []);
  });

  it("opens a waiting app link in place of the application URL, once", () => {
    const { windows, loader } = setup();
    loader.setPendingUrl("goat2-dev://app/auth/callback?x=1");
    const first = new FakeWindow();
    const second = new FakeWindow();
    windows.push(first, second);
    loader.loadAll();
    assert.deepEqual(first.loads, ["goat2-dev://app/auth/callback?x=1"]);
    assert.deepEqual(second.loads, ["goat2-dev://app/"]);
    assert.ok(loader.isLoaded(first) && loader.isLoaded(second));
  });
});
