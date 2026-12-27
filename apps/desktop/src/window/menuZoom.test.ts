// View > Zoom In, Zoom Out and Actual Size ask the front app window's page first (its right panel may hold the focus), and
// zoom the window when there is no page to ask. The page's answer comes back through panelZoomPreload.ts.
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import type * as Electron from "electron";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import { parseZoomDirection, requestAppZoom } from "./appWindowLifecycle.ts";
import { panelZoomBridge } from "./panelZoomPreload.ts";

function fakeWindow(options: { url?: string; crashed?: boolean; loading?: boolean } = {}) {
  const sent: Array<[string, unknown]> = [];
  const state = { level: 0, destroyed: false };
  const win = {
    isDestroyed: () => state.destroyed,
    webContents: {
      isDestroyed: () => state.destroyed,
      isCrashed: () => options.crashed === true,
      isLoadingMainFrame: () => options.loading === true,
      getURL: () => options.url ?? "goat2-dev://app/",
      getZoomLevel: () => state.level,
      setZoomLevel: (level: number) => { state.level = level; },
      send: (channel: string, payload: unknown) => { sent.push([channel, payload]); },
    },
  } as unknown as Electron.BrowserWindow;
  return { win, sent, state };
}
const isAppUrl = (url: string | undefined) => url?.startsWith("goat2-dev://app/") === true;

describe("View menu zoom", () => {
  it("asks the app page and leaves the window alone until the page answers", () => {
    const { win, sent, state } = fakeWindow();
    requestAppZoom("in", win, () => [win], "linux", isAppUrl);
    assert.deepEqual(sent, [[IPC_CHANNELS.ZOOM_REQUEST, "in"]]);
    assert.equal(state.level, 0);
  });

  it("zooms the window itself when no app page can answer", () => {
    for (const options of [{ url: "data:text/html,down" }, { crashed: true }, { loading: true }]) {
      const { win, sent, state } = fakeWindow(options);
      requestAppZoom("in", win, () => [win], "linux", isAppUrl);
      assert.deepEqual(sent, []);
      assert.equal(state.level, 0.5);
    }
    const closed = fakeWindow();
    closed.state.destroyed = true;
    requestAppZoom("in", closed.win, () => [], "linux", isAppUrl);
    requestAppZoom("in", undefined, () => [], "linux", isAppUrl);
    assert.deepEqual(closed.sent, []);
  });

  it("reads only the three directions from a page", () => {
    for (const direction of ["in", "out", "reset"]) assert.equal(parseZoomDirection(direction), direction);
    for (const junk of ["max", 1, null, undefined, { direction: "in" }]) assert.equal(parseZoomDirection(junk), null);
  });
});

describe("panel zoom bridge", () => {
  function bridge() {
    const listeners = new Map<string, (event: unknown, payload: unknown) => void>();
    const sent: Array<[string, unknown]> = [];
    const api = panelZoomBridge({
      on: (channel: string, listener: (event: unknown, payload: unknown) => void) => { listeners.set(channel, listener); },
      send: (channel: string, payload: unknown) => { sent.push([channel, payload]); },
    } as unknown as Parameters<typeof panelZoomBridge>[0]);
    return { api, sent, ask: (payload: unknown) => listeners.get(IPC_CHANNELS.ZOOM_REQUEST)?.({}, payload) };
  }

  it("zooms the window unless the page takes the request", () => {
    const { api, sent, ask } = bridge();
    ask("in");
    assert.deepEqual(sent, [[IPC_CHANNELS.ZOOM_WINDOW, "in"]], "no page listener yet: the window zooms as before");
    let takes = true;
    const seen: string[] = [];
    const off = api.onZoomRequest((direction) => { seen.push(direction); return takes; });
    ask("out");
    assert.deepEqual(seen, ["out"]);
    assert.equal(sent.length, 1, "the page zoomed its panel tab: the window stays");
    takes = false;
    ask("reset");
    assert.deepEqual(sent.at(-1), [IPC_CHANNELS.ZOOM_WINDOW, "reset"]);
    off();
    ask("in");
    assert.deepEqual(sent.at(-1), [IPC_CHANNELS.ZOOM_WINDOW, "in"]);
  });

  it("falls back to the window when the page's listener throws, and ignores junk", () => {
    const { api, sent, ask } = bridge();
    api.onZoomRequest(() => { throw new Error("page"); });
    ask("in");
    assert.deepEqual(sent, [[IPC_CHANNELS.ZOOM_WINDOW, "in"]]);
    ask("sideways");
    assert.equal(sent.length, 1);
  });

  it("keeps a newer listener when an older one is removed", () => {
    const { api, sent, ask } = bridge();
    const off = api.onZoomRequest(() => false);
    api.onZoomRequest(() => true);
    off();
    ask("in");
    assert.deepEqual(sent, []);
  });
});
