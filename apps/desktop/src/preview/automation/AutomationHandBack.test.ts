// Who has an agent's tab after a takeover ends, through the preview manager the app uses.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import { eventFrame } from "../../screen/ScreenRelay.ts";
import { flush, makeListenedWebContents, makeTestPort } from "../../test-fixtures/previewTestkit.ts";
import { createPreviewManager } from "../Manager.ts";
import {
  COBROWSING_DECAY_ACTION_MS,
  COBROWSING_DECAY_HOLD_MS,
  COBROWSING_DECAY_SCROLL_COPY_MS,
  COBROWSING_DECAY_TYPING_MS,
  isCopyChord,
  isModifierOnlyKey,
} from "./AutomationHandBack.ts";
import { createAutomationCollabGuards } from "./AutomationCollabGuards.ts";
import type { AgentTabRef } from "./AutomationPort.ts";
import { runtimeTabIdFor } from "./AutomationPorts.ts";
import { harness, id, openTab, THREAD } from "./testing/automationPorts.test.harness.ts";

async function agentTab() {
  const kit = makeTestPort("darwin");
  const manager = createPreviewManager(kit.port, { egress: { lookup: async () => [{ address: "93.184.216.34", family: 4 }] } });
  const guests = new Map([[501, makeListenedWebContents(501)], [502, makeListenedWebContents(502)]]);
  kit.setFromId((contentsId) => (guests.get(contentsId)?.webContents as never) ?? null);
  manager.subscribeAgentTabRequests((request) => {
    const runtimeTabId = request.action === "open" ? runtimeTabIdFor(request.threadKey, request.tabId) : null;
    if (runtimeTabId) {
      void manager.createTab(runtimeTabId).then(() => manager.registerWebview(runtimeTabId, 501)).then(() => guests.get(501)?.listeners.get("did-finish-load")?.());
    }
  });
  const port = manager.automation.portFor(THREAD);
  const ref = (await port.openAgentTab({ requestId: manager.automation.epoch + ".host0123456789abcdef-1:1", url: "https://example.com/" })) as AgentTabRef;
  assert.ok(ref.tabId, JSON.stringify(ref));
  /** What the host hears about the owner. */
  const owners: unknown[] = [];
  port.subscribe((event) => { const frame = eventFrame(THREAD, event); if (frame?.["kind"] === "state") owners.push(frame["controller"]); });
  const heard = async () => { await flush(); return owners.splice(0); };
  return { manager, port, ref, heard };
}

test("handing a tab back makes it the agent's, once", async () => {
  const { manager, ref, heard } = await agentTab();
  await manager.setExplicitHumanTakeover(ref.tabId, true);
  assert.deepEqual(await heard(), ["human"]);
  await manager.setExplicitHumanTakeover(ref.tabId, false, true);
  await manager.setExplicitHumanTakeover(ref.tabId, false, true);
  assert.deepEqual(await heard(), ["agent"]);
  await manager.destroy();
});

test("a takeover that the app or a lost page ends leaves the tab with the person until it is handed back", async () => {
  const { manager, ref, heard } = await agentTab();
  await manager.setExplicitHumanTakeover(ref.tabId, true);
  await manager.setExplicitHumanTakeover(ref.tabId, false);
  assert.ok(!(await heard()).includes("agent"), "the app ended it");
  await manager.setExplicitHumanTakeover(ref.tabId, true);
  await manager.registerWebview(ref.tabId, 502);
  assert.ok(!(await heard()).includes("agent"), "the page was replaced");
  await manager.setExplicitHumanTakeover(ref.tabId, false, true);
  assert.deepEqual(await heard(), ["agent"]);
  await manager.destroy();
});

test("a handed back tab needs a fresh look, and is not taken from a person who acts in it, here or on another machine", async (t) => {
  const h = harness();
  t.after(() => h.ports.destroy());
  const port = h.ports.portFor(THREAD);
  const { ref, runtime } = await openTab(h, port);
  const events: unknown[] = [];
  port.subscribe((event) => { if (event.kind === "state" && event.reset === "returned") events.push(event.controller); });
  const handBack = async () => { h.ports.takeoverChanged(runtime, false, true); await flush(); return events.splice(0); };
  const page = h.tabs.get(runtime)!;
  h.set(runtime, { ...page, controller: "human" });
  assert.deepEqual(await handBack(), []);
  h.set(runtime, { ...page, controller: "none" });
  assert.deepEqual(await handBack(), ["agent"]);
  const blind = (await port.navigate(id(4), ref, "https://example.com/next")) as { reason?: string };
  assert.equal(blind.reason, "stale_generation");
  const taken = await port.humanTakeControl?.(ref);
  assert.ok(taken && !("kind" in taken), JSON.stringify(taken));
  assert.deepEqual(await handBack(), []);
});

test("turn-less desktop handback: decay constants, modifier/copy classification, scroll-only raw coord invalidation, and thread chat-send yield", async (t) => {
  assert.equal(COBROWSING_DECAY_ACTION_MS, 10_000);
  assert.equal(COBROWSING_DECAY_TYPING_MS, 20_000);
  assert.equal(COBROWSING_DECAY_SCROLL_COPY_MS, 3_000);
  assert.equal(COBROWSING_DECAY_HOLD_MS, 60_000);
  assert.equal(isModifierOnlyKey("Shift"), true);
  assert.equal(isModifierOnlyKey("Meta"), true);
  assert.equal(isModifierOnlyKey("a"), false);
  assert.equal(isCopyChord("c", { metaKey: true }), true);
  assert.equal(isCopyChord("c", { ctrlKey: true, shiftKey: true }), false);

  // Scroll-only return invalidates raw (x, y) coordinates while preserving DOM ref validity.
  const guards = createAutomationCollabGuards();
  guards.markScrollOnlyReturn?.("tab-1");
  assert.equal(guards.areRawCoordsInvalidated?.("tab-1"), true);
  assert.equal(guards.needsFreshObserve("tab-1"), false);
  guards.markObserved("tab-1");
  assert.equal(guards.areRawCoordsInvalidated?.("tab-1"), false);

  // yieldThread immediately returns human-controlled tabs for the owning thread without touching other threads.
  const h = harness();
  t.after(() => h.ports.destroy());
  const port = h.ports.portFor(THREAD);
  const { runtime } = await openTab(h, port);
  const returned: unknown[] = [];
  port.subscribe((event) => {
    if (event.kind === "state" && event.reset === "returned") returned.push(event.controller);
  });
  const page = h.tabs.get(runtime)!;
  h.set(runtime, { ...page, controller: "human" });
  h.set(runtime, { ...page, controller: "none" });
  await flush();
  returned.length = 0;

  h.set(runtime, { ...page, controller: "human" });
  await flush();
  // Yielding another thread does nothing; yielding the owning thread after human release reclaims immediately.
  h.ports.yieldThread("other-thread");
  await flush();
  assert.deepEqual(returned, []);
  h.set(runtime, { ...page, controller: "none" });
  h.ports.yieldThread(THREAD);
  await flush();
  assert.deepEqual(returned, ["agent"]);
});
