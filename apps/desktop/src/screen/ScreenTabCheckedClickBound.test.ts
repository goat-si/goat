import assert from "node:assert/strict";
import { test, type TestContext } from "node:test";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { createTabStore } from "../preview/TabLife.ts";
import { newAutomationEpoch, type AgentTabRef } from "../preview/automation/AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { makeTestPort } from "../test-fixtures/previewTestkit.ts";
import { CHECKED_CLICK_VERIFY_MS } from "./ScreenTabCheckedClick.ts";
import { serveExtendedTabOp } from "./ScreenTabOps.ts";

const EPOCH = newAutomationEpoch();
const reqId = (n: number) => `${EPOCH}.checked:${n}`;
const never = () => new Promise<never>(() => undefined);
const checkbox = { kind: "ref", elementRef: { backendNodeId: 44 } };
const unchanged = { verdict: "suspected_noop", evidence: ["observed:checked_unchanged"] };

type Behavior = "cancel" | "toggle" | "retry" | "navigate" | "human" | "unavailable" | "unobservable"
  | "stallLease" | "stallProbe" | "stallInput";

async function checkboxTab(t: TestContext, id: number, scroll: "root" | "inner" | "none" = "none") {
  const store = createTabStore(makeTestPort("darwin").port);
  const fake = { checked: false, clicks: 0, released: 0, mouseEvents: 0, settles: 0 };
  let behavior: Behavior = "cancel";
  let pageY = 0;
  let top = scroll === "inner" ? 600 : scroll === "root" ? 210 : 10;
  let runtimeId = "";
  const update = (state: DesktopPreviewTabState) => {
    store.set(runtimeId, state);
    store.emitIfCurrent(runtimeId, state);
  };
  const unavailable = () => behavior === "unavailable" && fake.clicks > 0;
  const { promise: inputGate, resolve: releaseInput } = Promise.withResolvers<void>();
  const sources = () => ({
    title: "Terms",
    snapshot: {
      strings: ["", "INPUT", "type", "checkbox", "aria-label", "Accept terms"],
      documents: [{
        frameId: 0, documentURL: 0,
        nodes: {
          parentIndex: [-1], nodeType: [1], nodeName: [1], backendNodeId: [44], attributes: [[2, 3, 4, 5]],
          inputChecked: { index: fake.checked ? [0] : [] },
        },
        layout: { nodeIndex: [0], bounds: [[10, 10, 20, 20]], styles: [[]], text: [0] },
      }],
    },
    ax: [{ nodeId: "1", backendDOMNodeId: 44, role: { value: "checkbox" }, name: { value: "Accept terms" }, properties: [{ name: "checked", value: { value: fake.checked } }] }],
    frameTree: { frame: { id: "root", url: "https://example.com/" } },
    cookies: [],
  });
  function mouse(type: unknown) {
    fake.mouseEvents++;
    if (type === "mousePressed") {
      fake.clicks++;
      if (behavior === "toggle") fake.checked = !fake.checked;
      if (behavior === "retry" && fake.clicks >= 2) fake.checked = true;
    }
    if (type !== "mouseReleased") return;
    fake.released++;
    if (fake.clicks !== 1) return;
    const current = store.get().get(runtimeId)!;
    if (behavior === "human") update({ ...current, controller: "human" });
    if (behavior === "navigate") update({ ...current, navStatus: { kind: "Loading", url: "https://example.com/other", title: "" } });
  }

  const session = {
    devtoolsOpen: () => false,
    onEvent: () => () => undefined,
    onDetach: () => () => undefined,
    send: async (method: string, params: Record<string, unknown>) => {
      if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
      if (method === "Page.getLayoutMetrics") return { cssLayoutViewport: { pageX: 0, pageY, clientWidth: 1000, clientHeight: 800 } };
      if (method === "DOM.scrollIntoViewIfNeeded") {
        if (scroll === "root") pageY = 200;
        top = scroll === "inner" ? 200 : 10;
      }
      if (method === "DOM.getContentQuads") return { quads: [[10, top, 30, top, 30, top + 20, 10, top + 20]] };
      if (method === "Input.dispatchMouseEvent") mouse(params["type"]);
      return {};
    },
  };
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "t-checked",
    renderer: {
      open({ threadKey, tabId, url }) {
        runtimeId = runtimeTabIdFor(threadKey, tabId)!;
        update({
          tabId: runtimeId, webContentsId: 701, navStatus: { kind: "Success", url, title: "Terms" },
          canGoBack: false, canGoForward: false, zoomFactor: 1, pictureInPicture: false, colorScheme: "system",
          audioMuted: false, audible: false, controller: "none", capturing: false, updatedAt: "2026-12-11T00:00:00.000Z",
        });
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
      settleAfterScroll: async () => { fake.settles++; },
      observeSources: async () => unavailable() ? "unavailable" : sources(),
      // Only the bounded retry tests supply the optional wake hook. Scroll tests exercise direct dispatch.
      ...(scroll === "none" && {
        withAgentInputInjection: async (_id, run) => {
          if (behavior === "stallInput" && fake.released > 0) await inputGate;
          return run();
        },
      }),
      probeElementState: async () => {
        if (unavailable()) return "unavailable";
        if (behavior === "stallProbe" && fake.clicks > 0) return never();
        if (scroll === "inner") return { exists: true, states: [] };
        return { exists: true, checked: fake.checked, states: fake.checked ? ["checked"] : [] };
      },
      cdp: async () => behavior === "stallLease" && fake.clicks > 0 ? never() : session,
    },
  });
  t.after(() => ports.destroy());
  const port = ports.portFor("env-1:thread-checked-bound");
  const tabRef = await port.openAgentTab({ requestId: reqId(id), url: "https://example.com/" }) as AgentTabRef;

  async function click(mode: Behavior) {
    behavior = mode;
    fake.clicks = 0;
    fake.checked = false;
    const target = mode === "unobservable" ? { kind: "point", point: { x: 400, y: 400 } } : checkbox;
    const pending = serveExtendedTabOp({
      port, op: "click", id: reqId(++id), tabRef, request: { op: "click", tabRef, target, checked: true },
      deadline: Date.now() + (scroll === "none" ? 30_000 : 60_000), now: Date.now, maxReplyBytes: 65_536,
    });
    if (scroll !== "none") return pending;
    const limit = CHECKED_CLICK_VERIFY_MS + 2_000;
    // discipline-allow: test-fixed-sleep watchdog for the checked-click verification budget
    const timeout = new Promise<"hung">((resolve) => setTimeout(() => resolve("hung"), limit).unref());
    const answer = await Promise.race([pending, timeout]);
    assert.ok(answer !== "hung", `checked click still pending after ${limit} ms`);
    return answer;
  }
  async function ok(mode: Behavior) {
    const outcome = await click(mode);
    assert.equal(outcome.kind, "ok");
    return outcome.value as undefined | { _verification?: { verdict: string }; checked?: boolean; pressed?: boolean };
  }
  return { fake, click, ok, releaseInput };
}

test("B097: checkbox_click_settles_and_verifies_checked_state_on_first_attempt and retries once only when unchanged surfaceGeneration and non-human", async (t) => {
  const { fake, ok } = await checkboxTab(t, 400, "root");
  const retried = await ok("retry");
  assert.equal(fake.settles, 1, "settle once after the root scroll");
  assert.equal(fake.clicks, 2, "retry once after the first miss");
  assert.deepEqual(retried?._verification, { verdict: "confirmed", evidence: ["observed:state_changed"] });

  const navigated = await ok("navigate");
  assert.equal(fake.clicks, 1, "no retry after surfaceGeneration changed");
  assert.equal(navigated?._verification, undefined);
  assert.equal(navigated?.checked, false);
  await ok("human");
  assert.equal(fake.clicks, 1, "no retry after human takeover");
});

test("B097 review regressions: no retry without affirmative wrong checked state; inner-container scroll still settles frame", async (t) => {
  const { fake, ok } = await checkboxTab(t, 410, "inner");
  await ok("unavailable");
  assert.equal(fake.clicks, 1, "no retry when post-click probes are unavailable");
  assert.equal(fake.settles, 1, "the quad moved even though root scrollY stayed zero");
  await ok("unobservable");
  assert.equal(fake.clicks, 1, "no retry for a point without checked state");
});

test("checked click on a control that cancels its toggle answers suspected_noop with the state read back", async (t) => {
  const { fake, ok } = await checkboxTab(t, 1);
  const value = await ok("cancel");
  assert.equal(fake.clicks, 2, "one retry, no more");
  assert.deepEqual(value?._verification, unchanged);
  assert.equal(value?.checked, false);
  assert.equal(value?.pressed, true);
});

test("checked click that toggles still confirms with the state read back", async (t) => {
  const { fake, ok } = await checkboxTab(t, 11);
  const value = await ok("toggle");
  assert.equal(fake.clicks, 1);
  assert.equal(value?._verification?.verdict, "confirmed");
  assert.equal(value?.checked, true);
});

test("checked click whose retry cannot get the page in time answers suspected_noop and never clicks late", async (t) => {
  const { fake, ok } = await checkboxTab(t, 21);
  assert.deepEqual((await ok("stallLease"))?._verification, unchanged);
  assert.equal(fake.clicks, 1, "the retry sent nothing");
});

test("checked click whose state read does not come back answers within the budget, unverified", async (t) => {
  const { fake, ok } = await checkboxTab(t, 31);
  assert.equal((await ok("stallProbe"))?._verification, undefined, "no confirmation without a read");
  assert.equal(fake.clicks, 1);
});

test("checked click whose retry input waits past the budget answers without it, and the input never goes out later", async (t) => {
  const { fake, click, releaseInput } = await checkboxTab(t, 41);
  const outcome = await click("stallInput");
  const mouseAtAnswer = fake.mouseEvents;
  // The retry's scroll step went out before its pointer input waited, so the answer cannot rule the retry out.
  assert.deepEqual(outcome, { kind: "unknown", reason: "lost_channel" });
  releaseInput();
  for (let turn = 0; turn < 20; turn += 1) await Promise.resolve();
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(fake.mouseEvents, mouseAtAnswer, "no retry input reached the page after the answer");
  assert.equal(fake.clicks, 1);
});
