// Scroll op: an animated or inner-container wheel scroll settles before the scrollBy fallback is considered.
import assert from "node:assert/strict";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { createTabStore } from "../preview/TabLife.ts";
import { newAutomationEpoch, type AgentTabRef } from "../preview/automation/AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { makeTestPort } from "../test-fixtures/previewTestkit.ts";
import { serveExtendedTabOp } from "./ScreenTabOps.ts";

const EPOCH = newAutomationEpoch();
const THREAD = "env-1:thread-scroll";
const reqId = (n: number) => `${EPOCH}.s:${n}`;

function makeBaseState(tabId: string, webContentsId: number, url: string): DesktopPreviewTabState {
  return {
    tabId,
    webContentsId,
    navStatus: { kind: "Success", url, title: "Test Page" },
    canGoBack: false,
    canGoForward: false,
    zoomFactor: 1,
    pictureInPicture: false,
    colorScheme: "system",
    audioMuted: false,
    audible: false,
    controller: "none",
    capturing: false,
    updatedAt: "2026-12-06T00:00:00.000Z",
  };
}

test("scroll waits for an animated wheel to finish and never stacks the scrollBy fallback on top of it", async () => {
  const store = createTabStore(makeTestPort("darwin").port);
  const fallbackScrolls: Array<{ x: number; y: number; deltaX: number; deltaY: number }> = [];
  // Smooth wheel: the page starts moving ~60ms after the ack and lands on the exact delta after ~300ms.
  let wheelAt: number | null = null;
  let wheelDelta = 0;
  let wheelMovesContainer = false;
  let fallbackY = 0;
  const animated = () => {
    if (wheelAt === null) return 0;
    const elapsed = Date.now() - wheelAt;
    if (elapsed < 60) return 0;
    return Math.round(wheelDelta * Math.min(1, (elapsed - 60) / 240));
  };
  const windowY = () => (wheelMovesContainer ? 0 : animated()) + fallbackY;
  const containerTop = () => (wheelMovesContainer ? animated() : 0);
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "t-scroll",
    renderer: {
      open({ threadKey, tabId, url }) {
        const id = runtimeTabIdFor(threadKey, tabId) ?? "";
        const initial = makeBaseState(id, 702, url);
        store.set(id, initial);
        store.emitIfCurrent(id, initial);
        return true;
      },
      close: () => true,
    },
    tabs: {
      state: (id) => store.get().get(id) ?? null,
      subscribe: (listener) => store.subscribe(listener),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      observeSources: async () => "unavailable",
      scrollByAt: async (_id, input) => {
        fallbackScrolls.push(input);
        fallbackY += input.deltaY;
        return "ok";
      },
      scrollOffsetsAt: async () => ({ left: 0, top: containerTop() }),
      cdp: async () => ({
        devtoolsOpen: () => false,
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        send: async (method, params) => {
          if (method === "Page.getLayoutMetrics") {
            return { cssLayoutViewport: { pageX: 0, pageY: windowY(), clientWidth: 1000, clientHeight: 800 } };
          }
          if (method === "Input.dispatchMouseEvent" && params["type"] === "mouseWheel") {
            wheelAt = Date.now();
            wheelDelta = Number(params["deltaY"]);
          }
          return {};
        },
      }),
    },
  });
  const port = ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: reqId(60), url: "https://example.com/" })) as AgentTabRef;
  const scroll = (n: number) =>
    serveExtendedTabOp({
      port,
      op: "scroll",
      id: reqId(n),
      tabRef: ref,
      request: { op: "scroll", tabRef: ref, deltaY: 1200 },
      deadline: 60_000,
      now: () => 0,
      maxReplyBytes: 65_536,
    });

  // Window scroll: lands on exactly 1200, the fallback never runs.
  const windowScroll = await scroll(61);
  assert.equal(windowScroll.kind, "ok");
  assert.deepEqual(fallbackScrolls, [], "an animated wheel must not get a second scroll on top");
  assert.equal(windowY(), 1200);

  // Inner container (the window never moves): the container's own movement counts, no fallback.
  wheelAt = null;
  wheelMovesContainer = true;
  const containerScroll = await scroll(62);
  assert.equal(containerScroll.kind, "ok");
  assert.deepEqual(fallbackScrolls, [], "a wheel that scrolled an inner container must not also scroll by fallback");
  assert.equal(containerTop(), 1200);
  assert.equal(windowY(), 0);

  ports.destroy();
});
