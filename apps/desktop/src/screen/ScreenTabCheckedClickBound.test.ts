import assert from "node:assert/strict";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { createTabStore } from "../preview/TabLife.ts";
import { newAutomationEpoch, type AgentTabRef } from "../preview/automation/AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { makeTestPort } from "../test-fixtures/previewTestkit.ts";
import { CHECKED_CLICK_VERIFY_MS } from "./ScreenTabCheckedClick.ts";
import { serveExtendedTabOp } from "./ScreenTabOps.ts";

const EPOCH = newAutomationEpoch();
const THREAD = "env-1:thread-checked-bound";
const reqId = (n: number) => `${EPOCH}.checked:${n}`;
const never = <T>() => new Promise<T>(() => undefined);

// A checkbox whose page cancels the toggle (preventDefault on click) unless `toggles` is set. Stalls model a desktop
// read or lease that does not answer after the first click.
function checkboxTab() {
  const store = createTabStore(makeTestPort("darwin").port);
  const fake = { checked: false, toggles: false, clicks: 0, released: 0, mouseEvents: 0, cdpCalls: 0, stallSecondLease: false, stallProbeAfterClick: false, stallRetryInput: false };
  let releaseInput: () => void = () => undefined;
  const inputGate = new Promise<void>((resolve) => (releaseInput = resolve));
  const sources = () => ({
    title: "Terms",
    snapshot: {
      strings: ["", "INPUT", "type", "checkbox", "aria-label", "Accept terms"],
      documents: [
        {
          frameId: 0,
          documentURL: 0,
          nodes: { parentIndex: [-1], nodeType: [1], nodeName: [1], backendNodeId: [44], attributes: [[2, 3, 4, 5]], inputChecked: fake.checked ? { index: [0] } : { index: [] } },
          layout: { nodeIndex: [0], bounds: [[10, 10, 20, 20]], styles: [[]], text: [0] },
        },
      ],
    },
    ax: [{ nodeId: "1", backendDOMNodeId: 44, role: { value: "checkbox" }, name: { value: "Accept terms" }, properties: [{ name: "checked", value: { value: fake.checked } }] }],
    frameTree: { frame: { id: "root", url: "https://example.com/" } },
    cookies: [],
  });
  const session = {
    devtoolsOpen: () => false,
    onEvent: () => () => undefined,
    onDetach: () => () => undefined,
    send: async (method: string, params: Record<string, unknown>) => {
      if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
      if (method === "Page.getLayoutMetrics") return { cssLayoutViewport: { pageX: 0, pageY: 0, clientWidth: 1000, clientHeight: 800 } };
      if (method === "DOM.getContentQuads") return { quads: [[10, 10, 30, 10, 30, 30, 10, 30]] };
      if (method === "Input.dispatchMouseEvent") fake.mouseEvents += 1;
      if (method === "Input.dispatchMouseEvent" && params["type"] === "mouseReleased") fake.released += 1;
      if (method === "Input.dispatchMouseEvent" && params["type"] === "mousePressed") {
        fake.clicks += 1;
        if (fake.toggles) fake.checked = !fake.checked;
      }
      return {};
    },
  };
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "t-checked",
    renderer: {
      open({ threadKey, tabId, url }) {
        const id = runtimeTabIdFor(threadKey, tabId) ?? "";
        const initial: DesktopPreviewTabState = {
          tabId: id, webContentsId: 701, navStatus: { kind: "Success", url, title: "Terms" }, canGoBack: false, canGoForward: false,
          zoomFactor: 1, pictureInPicture: false, colorScheme: "system", audioMuted: false, audible: false, controller: "none",
          capturing: false, updatedAt: "2026-12-11T00:00:00.000Z",
        };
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
      observeSources: async () => sources(),
      // The input wake before each agent input; the retry's waits until the test lets it go (after the answer).
      withAgentInputInjection: async (_id, run) => {
        if (fake.stallRetryInput && fake.released > 0) await inputGate;
        return run();
      },
      probeElementState: async () =>
        fake.stallProbeAfterClick && fake.clicks > 0 ? never() : { exists: true, checked: fake.checked, states: fake.checked ? ["checked"] : [] },
      cdp: async () => {
        fake.cdpCalls += 1;
        // Lease 1 is the open's readiness check, lease 2 the first click; a stalled lease 3 is the retry's.
        if (fake.stallSecondLease && fake.clicks > 0) return never();
        return session;
      },
    },
  });
  return { fake, ports, releaseInput };
}

async function clickChecked(port: ReturnType<ReturnType<typeof createAutomationPorts>["portFor"]>, ref: AgentTabRef, n: number) {
  const started = Date.now();
  const pending = serveExtendedTabOp({
    port,
    op: "click",
    id: reqId(n),
    tabRef: ref,
    request: { op: "click", tabRef: ref, target: { kind: "ref", elementRef: { backendNodeId: 44 } }, checked: true },
    deadline: Date.now() + 30_000,
    now: () => Date.now(),
    maxReplyBytes: 65_536,
  });
  // Far below the 30 s cell deadline: a checked click must answer within its own verify budget.
  const limit = CHECKED_CLICK_VERIFY_MS + 2_000;
  // discipline-allow: test-fixed-sleep a watchdog that bounds the hang under test, never a wait for a child to start
  const answer = await Promise.race([pending, new Promise<"hung">((resolve) => setTimeout(() => resolve("hung"), limit).unref())]);
  assert.notEqual(answer, "hung", `checked click still pending after ${limit} ms`);
  return { outcome: answer as Exclude<typeof answer, "hung">, elapsedMs: Date.now() - started };
}

test("checked click on a control that cancels its toggle answers suspected_noop with the state read back", async () => {
  const { fake, ports } = checkboxTab();
  const port = ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: reqId(1), url: "https://example.com/" })) as AgentTabRef;
  const { outcome } = await clickChecked(port, ref, 2);
  assert.equal(outcome.kind, "ok");
  assert.equal(fake.clicks, 2, "one retry, no more");
  const value = (outcome as { value?: Record<string, unknown> }).value ?? {};
  assert.deepEqual(value["_verification"], { verdict: "suspected_noop", evidence: ["observed:checked_unchanged"] });
  assert.equal(value["checked"], false);
  assert.equal(value["pressed"], true);
  ports.destroy();
});

test("checked click that toggles still confirms with the state read back", async () => {
  const { fake, ports } = checkboxTab();
  fake.toggles = true;
  const port = ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: reqId(11), url: "https://example.com/" })) as AgentTabRef;
  const { outcome } = await clickChecked(port, ref, 12);
  assert.equal(outcome.kind, "ok");
  assert.equal(fake.clicks, 1);
  const value = (outcome as { value?: Record<string, unknown> }).value ?? {};
  assert.equal((value["_verification"] as { verdict?: string } | undefined)?.verdict, "confirmed");
  assert.equal(value["checked"], true);
  ports.destroy();
});

test("checked click whose retry cannot get the page in time answers suspected_noop and never clicks late", async () => {
  const { fake, ports } = checkboxTab();
  fake.stallSecondLease = true;
  const port = ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: reqId(21), url: "https://example.com/" })) as AgentTabRef;
  const { outcome } = await clickChecked(port, ref, 22);
  assert.equal(outcome.kind, "ok");
  assert.deepEqual((outcome as { value?: Record<string, unknown> }).value?.["_verification"], { verdict: "suspected_noop", evidence: ["observed:checked_unchanged"] });
  assert.equal(fake.clicks, 1, "the retry sent nothing");
  ports.destroy();
});

test("checked click whose state read does not come back answers within the budget, unverified", async () => {
  const { fake, ports } = checkboxTab();
  fake.stallProbeAfterClick = true;
  const port = ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: reqId(31), url: "https://example.com/" })) as AgentTabRef;
  const { outcome } = await clickChecked(port, ref, 32);
  assert.equal(outcome.kind, "ok");
  assert.equal(fake.clicks, 1);
  assert.equal((outcome as { value?: Record<string, unknown> }).value?.["_verification"], undefined, "no confirmation without a read");
  ports.destroy();
});

test("checked click whose retry input waits past the budget answers without it, and the input never goes out later", async () => {
  const { fake, ports, releaseInput } = checkboxTab();
  fake.stallRetryInput = true;
  const port = ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: reqId(41), url: "https://example.com/" })) as AgentTabRef;
  const { outcome } = await clickChecked(port, ref, 42);
  const mouseAtAnswer = fake.mouseEvents;
  // The retry's scroll step went out before its pointer input waited, so the answer cannot rule the retry out.
  assert.deepEqual(outcome, { kind: "unknown", reason: "lost_channel" });
  releaseInput();
  for (let turn = 0; turn < 20; turn += 1) await Promise.resolve();
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(fake.mouseEvents, mouseAtAnswer, "no retry input reached the page after the answer");
  assert.equal(fake.clicks, 1);
  ports.destroy();
});
