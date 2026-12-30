// Live retro 2026-12-11 (B2-1): a click on a ref that is clipped by its scroll container, outside the viewport or
// covered never sends a mouse event. Covered in place: refused before anything goes out (nothing sent). Still blocked
// after the scroll into view: refused as scrolled_* (the scroll went out, no click), never an unknown outcome.
import assert from "node:assert/strict";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { createTabStore } from "../preview/TabLife.ts";
import { newAutomationEpoch, type AgentTabRef } from "../preview/automation/AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { makeTestPort } from "../test-fixtures/previewTestkit.ts";
import { serveExtendedTabOp } from "./ScreenTabOps.ts";

const EPOCH = newAutomationEpoch();
const THREAD = "env-1:thread-click-target";
const reqId = (n: number) => `${EPOCH}.click-target:${n}`;

type ProbeAnswer = "visible" | "via_label" | "not_in_viewport" | "occluded" | "unknown" | "unavailable";

/** probe: one answer for every probe, or one for each (the last one repeats). */
async function setup(opts: { readonly probe?: ProbeAnswer | readonly ProbeAnswer[]; readonly quadTop?: number; readonly frameId?: string }) {
  const store = createTabStore(makeTestPort("darwin").port);
  const sent: Array<{ readonly method: string; readonly params: Record<string, unknown> }> = [];
  const probes: Array<{ readonly backendNodeId: number; readonly point?: { readonly x: number; readonly y: number }; readonly frameId?: string }> = [];
  const top = opts.quadTop ?? 100;
  let leaseCount = 0;
  const answers = opts.probe === undefined ? [] : typeof opts.probe === "string" ? [opts.probe, opts.probe] : [...opts.probe];
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => "t-click",
    renderer: {
      open({ threadKey, tabId, url }) {
        const runtimeTabId = runtimeTabIdFor(threadKey, tabId) ?? "";
        const state: DesktopPreviewTabState = {
          tabId: runtimeTabId, webContentsId: 701, navStatus: { kind: "Success", url, title: "List" },
          canGoBack: false, canGoForward: false, zoomFactor: 1, pictureInPicture: false, colorScheme: "system",
          audioMuted: false, audible: false, controller: "none", capturing: false, updatedAt: "2026-12-11T00:00:00.000Z",
        };
        store.set(runtimeTabId, state);
        store.emitIfCurrent(runtimeTabId, state);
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
      ...(opts.probe !== undefined
        ? {
            probeClickTarget: async (_tabId: string, backendNodeId: number, probeOpts?: { readonly frameId?: string; readonly point?: { readonly x: number; readonly y: number } }) => {
              probes.push({ backendNodeId, ...(probeOpts?.point ? { point: probeOpts.point } : {}), ...(probeOpts?.frameId ? { frameId: probeOpts.frameId } : {}) });
              return answers[Math.min(probes.length - 1, answers.length - 1)] as ProbeAnswer;
            },
          }
        : {}),
      cdp: async () => ((leaseCount += 1), {
        devtoolsOpen: () => false,
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        send: async (method: string, params: Record<string, unknown>) => {
          sent.push({ method, params });
          if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
          if (method === "Page.getLayoutMetrics") return { cssLayoutViewport: { pageX: 0, pageY: 0, clientWidth: 800, clientHeight: 600 } };
          if (method === "DOM.getContentQuads") return { quads: [[10, top, 110, top, 110, top + 20, 10, top + 20]] };
          return {};
        },
      }),
    },
  });
  const port = ports.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: reqId(1), url: "https://example.com/list" })) as AgentTabRef;
  const leasesAtOpen = leaseCount;
  const click = (n: number, extra: Record<string, unknown> = {}) =>
    serveExtendedTabOp({
      port, op: "click", id: reqId(n), tabRef: ref,
      request: { op: "click", tabRef: ref, target: { kind: "ref", elementRef: { backendNodeId: 77, ...(opts.frameId ? { frameId: opts.frameId } : {}) } }, ...extra },
      deadline: Date.now() + 60_000, now: () => Date.now(), maxReplyBytes: 65_536,
    });
  const count = (method: string) => sent.filter((each) => each.method === method).length;
  const mouseEvents = () => count("Input.dispatchMouseEvent");
  const leases = () => leaseCount - leasesAtOpen;
  const scrolls = () => count("DOM.scrollIntoViewIfNeeded");
  return { click, mouseEvents, scrolls, leases, probes, destroy: () => ports.destroy() };
}

test("a covered ref in view is refused occluded before anything is sent, not even the scroll", async () => {
  const h = await setup({ probe: "occluded" });
  assert.deepEqual(await h.click(2), { kind: "refused", reason: "occluded" });
  assert.equal(h.scrolls(), 0, "nothing went out");
  assert.equal(h.mouseEvents(), 0);
  assert.deepEqual(h.probes, [{ backendNodeId: 77, point: { x: 60, y: 110 } }], "probed at the exact point the click would use");
  h.destroy();
});

test("a ref its scroll container still clips after the scroll into view reports the scroll and no click", async () => {
  const h = await setup({ probe: "not_in_viewport" });
  assert.deepEqual(await h.click(2), { kind: "refused", reason: "scrolled_not_in_viewport" });
  assert.equal(h.scrolls(), 1, "the scroll went out");
  assert.equal(h.mouseEvents(), 0, "no mousemove, press or release");
  assert.equal(h.probes.length, 2, "probed before and after the scroll");
  h.destroy();
});

test("a ref the scroll moved under an overlay is refused scrolled_occluded with no mouse event", async () => {
  const h = await setup({ probe: ["visible", "occluded"] });
  assert.deepEqual(await h.click(2), { kind: "refused", reason: "scrolled_occluded" });
  assert.equal(h.mouseEvents(), 0);
  h.destroy();
});

test("with timeoutMs a covered target is probed again on the ladder, and nothing goes out while it is covered", async () => {
  const clears = await setup({ probe: ["occluded", "occluded", "occluded", "visible"] });
  const started = performance.now();
  assert.equal((await clears.click(2, { timeoutMs: 5_000 })).kind, "ok");
  assert.ok(performance.now() - started >= 215, "waited 20, 100 and 100 ms");
  assert.equal(clears.probes.length, 6, "four until the layer left, then the click's own two");
  assert.equal(clears.mouseEvents(), 3);
  clears.destroy();

  const stays = await setup({ probe: "occluded" });
  const asked = performance.now();
  assert.deepEqual(await stays.click(2, { timeoutMs: 150 }), { kind: "refused", reason: "occluded" });
  assert.ok(performance.now() - asked < 1_500, "the refusal comes when timeoutMs ends");
  assert.ok(stays.probes.length >= 2 && stays.probes.length <= 4, `at most at 0, 20, 120 and 150 ms: ${stays.probes.length}`);
  assert.equal(stays.leases(), 1, "one lease for the whole wait");
  assert.equal(stays.mouseEvents() + stays.scrolls(), 0, "nothing went out");
  stays.destroy();
});

test("without a usable probe, a click point outside the layout viewport is never clicked", async () => {
  const below = await setup({ quadTop: 900 });
  assert.deepEqual(await below.click(2), { kind: "refused", reason: "scrolled_not_in_viewport" });
  assert.equal(below.mouseEvents(), 0);
  below.destroy();
  const unknown = await setup({ probe: "unavailable", quadTop: -300, frameId: "frame-a" });
  assert.deepEqual(await unknown.click(2), { kind: "refused", reason: "scrolled_not_in_viewport" }, "frames too: their quads are top-level");
  unknown.destroy();
  const inside = await setup({ probe: "unknown", quadTop: 100 });
  assert.equal((await inside.click(2)).kind, "ok", "an unknown hit test inside the viewport keeps today's click");
  assert.equal(inside.mouseEvents(), 3);
  inside.destroy();
});
