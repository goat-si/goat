import assert from "node:assert/strict";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { createTabStore } from "../preview/TabLife.ts";
import { newAutomationEpoch, type AgentTabRef } from "../preview/automation/AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { makeTestPort } from "../test-fixtures/previewTestkit.ts";
import { serveExtendedTabOp } from "./ScreenTabOps.ts";

const EPOCH = newAutomationEpoch();
const THREAD = "env-1:thread-b097";
const reqId = (n: number) => `${EPOCH}.b097:${n}`;

function makeBaseState(tabId: string, webContentsId: number, url: string): DesktopPreviewTabState {
  return {
    tabId,
    webContentsId,
    navStatus: { kind: "Success", url, title: "B097 Page" },
    canGoBack: false,
    canGoForward: false,
    zoomFactor: 1,
    pictureInPicture: false,
    colorScheme: "system",
    audioMuted: false,
    audible: false,
    controller: "none",
    capturing: false,
    updatedAt: "2026-12-10T00:00:00.000Z",
  };
}

test("B097: checkbox_click_settles_and_verifies_checked_state_on_first_attempt and retries once only when unchanged surfaceGeneration and non-human", async () => {
  const store = createTabStore(makeTestPort("darwin").port);
  let checkedState = false;
  let clicks = 0;
  let scrollMoved = true;
  let scrollY = 0;
  let settleCalls = 0;
  let flipOnClick = 2;
  let humanTakesControlAfterFirst = false;
  let navigateAfterFirst = false;
  let runtimeTabId = "";

  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "t-b097",
    renderer: {
      open({ threadKey, tabId, url }) {
        runtimeTabId = runtimeTabIdFor(threadKey, tabId) ?? "";
        const initial = makeBaseState(runtimeTabId, 601, url);
        store.set(runtimeTabId, initial);
        store.emitIfCurrent(runtimeTabId, initial);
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
      settleAfterScroll: async () => {
        settleCalls += 1;
      },
      observeSources: async () => ({
        title: "B097",
        snapshot: {
          strings: ["", "INPUT", "type", "checkbox", "aria-label", "Accept terms"],
          documents: [
            {
              frameId: 0,
              documentURL: 0,
              nodes: {
                parentIndex: [-1],
                nodeType: [1],
                nodeName: [1],
                backendNodeId: [44],
                attributes: [[2, 3, 4, 5]],
                inputChecked: checkedState ? { index: [0] } : { index: [] },
              },
              layout: { nodeIndex: [0], bounds: [[10, 10, 20, 20]], styles: [[]], text: [0] },
            },
          ],
        },
        ax: [{ nodeId: "1", backendDOMNodeId: 44, role: { value: "checkbox" }, name: { value: "Accept terms" }, properties: [{ name: "checked", value: { value: checkedState } }] }],
        frameTree: { frame: { id: "root", url: "https://example.com/" } },
        cookies: [],
      }),
      probeElementState: async () => ({ exists: true, checked: checkedState, states: checkedState ? ["checked"] : [] }),
      cdp: async () => ({
        devtoolsOpen: () => false,
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        send: async (method, params) => {
          if (method === "Page.getLayoutMetrics") {
            return { cssLayoutViewport: { pageX: 0, pageY: scrollY, clientWidth: 1000, clientHeight: 800 } };
          }
          if (method === "DOM.scrollIntoViewIfNeeded" && scrollMoved) {
            scrollY += 200;
            scrollMoved = false;
          }
          if (method === "DOM.getContentQuads") {
            return { quads: [[10, 10, 30, 10, 30, 30, 10, 30]] };
          }
          if (method === "Input.dispatchMouseEvent" && params["type"] === "mousePressed") {
            clicks += 1;
            if (clicks >= flipOnClick) checkedState = true;
          }
          if (method === "Input.dispatchMouseEvent" && params["type"] === "mouseReleased") {
            if (humanTakesControlAfterFirst && clicks === 1) {
              const cur = store.get().get(runtimeTabId)!;
              const next = { ...cur, controller: "human" as const };
              store.set(runtimeTabId, next);
              store.emitIfCurrent(runtimeTabId, next);
            }
            if (navigateAfterFirst && clicks === 1) {
              const cur = store.get().get(runtimeTabId)!;
              const next = { ...cur, navStatus: { kind: "Loading" as const, url: "https://example.com/other", title: "" } };
              store.set(runtimeTabId, next);
              store.emitIfCurrent(runtimeTabId, next);
            }
          }
          return {};
        },
      }),
    },
  });

  const port = ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: reqId(400), url: "https://example.com/" })) as AgentTabRef;

  // 1. Scroll moved on first resolve -> settles one rAF/MessageChannel turn; first click misses -> retries clickAt once -> confirms checked=true!
  const retried = await serveExtendedTabOp({
    port,
    op: "click",
    id: reqId(401),
    tabRef: ref,
    request: { op: "click", tabRef: ref, target: { kind: "ref", elementRef: { backendNodeId: 44 } }, checked: true },
    deadline: Date.now() + 60_000,
    now: () => Date.now(),
    maxReplyBytes: 65_536,
  });
  assert.equal(retried.kind, "ok");
  assert.equal(settleCalls, 1, "must settle exactly once when DOM.scrollIntoViewIfNeeded moved scroll position");
  assert.equal(clicks, 2, "must retry clickAt once when checked state did not match after first click");
  assert.deepEqual((retried.value as { _verification?: unknown })?._verification, {
    verdict: "confirmed",
    evidence: ["observed:state_changed"],
  });

  // 2. If surfaceGeneration changed after first click, must NOT retry!
  checkedState = false;
  clicks = 0;
  flipOnClick = 99;
  navigateAfterFirst = true;
  const noRetryNav = await serveExtendedTabOp({
    port,
    op: "click",
    id: reqId(402),
    tabRef: ref,
    request: { op: "click", tabRef: ref, target: { kind: "ref", elementRef: { backendNodeId: 44 } }, checked: true },
    deadline: Date.now() + 60_000,
    now: () => Date.now(),
    maxReplyBytes: 65_536,
  });
  assert.equal(noRetryNav.kind, "ok");
  assert.equal(clicks, 1, "must NOT retry clickAt when surfaceGeneration changed");

  // 3. If human took control after first click, must NOT retry!
  navigateAfterFirst = false;
  humanTakesControlAfterFirst = true;
  clicks = 0;
  const noRetryHuman = await serveExtendedTabOp({
    port,
    op: "click",
    id: reqId(403),
    tabRef: ref,
    request: { op: "click", tabRef: ref, target: { kind: "ref", elementRef: { backendNodeId: 44 } }, checked: true },
    deadline: Date.now() + 60_000,
    now: () => Date.now(),
    maxReplyBytes: 65_536,
  });
  assert.equal(noRetryHuman.kind, "ok");
  assert.equal(clicks, 1, "must NOT retry clickAt when human took control");

  ports.destroy();
});
