import assert from "node:assert/strict";
import { test, type TestContext } from "node:test";
import { resolvePartitionScope } from "../BrowserSession.ts";
import { createPreviewManager } from "../Manager.ts";
import type { DesktopPreviewNavStatus, DesktopPreviewTabState } from "../previewContracts.ts";
import { DispatchExpiredError, type AutomationPort } from "./AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "./AutomationPorts.ts";
import { E, THREAD, flush, harness, id, readyCdpStub, state } from "./testing/automationPorts.test.harness.ts";

const site = "https://example.com/";
const local = "http://localhost:3999/";
const failed = (code: number, url = local, committed = false): DesktopPreviewNavStatus =>
  ({ kind: "LoadFailed", code, url, title: "", description: "", ...(committed ? { committed: true } : {}) });
type Outcome = Awaited<ReturnType<AutomationPort["openAgentTab"]>>;
function expectFailure(result: Outcome, kind: string, reason: string) {
  assert.ok("kind" in result, JSON.stringify(result));
  assert.deepEqual([result.kind, result.reason], [kind, reason]);
}

async function start(t: TestContext, url: string, commitWait = 5_000) {
  const h = harness(1_000, commitWait);
  t.after(() => h.ports.destroy());
  const open = () => h.ports.portFor(THREAD).openAgentTab({ requestId: id(1), url });
  const opening = open();
  await flush();
  return { ...h, opening, open };
}

for (const [name, committed, duringDom] of [
  ["a page that was cut off while it loaded opens: what arrived can be read", true, false],
  ["a load that fails while the open waits for its first page is a failed open", false, false],
  ["a page that never committed and fails during the DOM check is a failed open", false, true],
] as const) {
  test(name, async (t) => {
    const url = committed ? site : local;
    const h = await start(t, url, duringDom ? 20 : 5_000);
    const tab = h.attach(7, { navStatus: { kind: "Loading", url, title: "" } });
    const fail = () => h.set(tab, state(tab, { webContentsId: 7, navStatus: failed(committed ? -354 : -102, local, committed) }));
    if (duringDom) h.setOnSend(fail);
    else {
      await flush();
      fail();
    }
    if (committed) {
      assert.ok(!("kind" in await h.opening));
      assert.deepEqual(h.calls, []);
    } else expectFailure(await h.opening, "unknown", "navigation_failed");
  });
}

test("an open whose first load failed closes the tab and names the failure, also when the id is replayed", async (t) => {
  for (const [code, reason] of [[-102, "navigation_failed"], [-105, "navigation_failed"], [-20, "navigation_blocked"]] as const) {
    const h = await start(t, local);
    h.attach(7, { navStatus: failed(code) });
    expectFailure(await h.opening, "unknown", reason);
    assert.deepEqual(h.calls, ["close tab1"]);
    expectFailure(await h.open(), "unknown", reason);
    assert.equal(h.opens.length, 1);
  }
});

test("a crashed page and a page that failed after it committed keep their tab", async (t) => {
  const crash = await start(t, site);
  crash.attach(7, { navStatus: failed(-1000) });
  assert.ok(!("kind" in await crash.opening));
  const cut = await start(t, site);
  const tab = cut.attach();
  cut.setOnSend((method) => {
    if (method === "DOM.getDocument") cut.set(tab, state(tab, { webContentsId: 7, navStatus: failed(-354) }));
  });
  assert.ok(!("kind" in await cut.opening));
});

// Profile guests attach idle on about:blank. A hidden renderer must finish bootstrapping before it can attach.
function renderer(t: TestContext, mode: "profile" | "wrong" | "unready" | "bootstrap" | "unavailable" = "profile", error?: number | Error) {
  const profile = mode !== "bootstrap" && mode !== "unavailable";
  const calls: string[] = [];
  const listeners = new Set<(id: string, tab: DesktopPreviewTabState) => void>();
  let tab: DesktopPreviewTabState | null = null;
  let ready = profile;
  const ensureReady = t.mock.fn(async () => {
    await Promise.resolve();
    ready = mode === "bootstrap";
    return ready ? { ok: true } as const : { ok: false, reason: "unavailable", diagnostic: "No window" } as const;
  });
  const ports = createAutomationPorts({
    epoch: E, newTabId: () => "tab1", openWaitMs: 30_000, openCommitWaitMs: profile ? 5_000 : 500,
    renderer: {
      ...(profile ? {} : { ensureReady }),
      open({ threadKey, tabId, url }) {
        calls.push(`open ${url}`);
        if (!ready) return "unavailable";
        const runtime = runtimeTabIdFor(threadKey, tabId)!;
        const attached = state(runtime, { webContentsId: 42, navStatus: profile ? { kind: "Idle" } : { kind: "Success", url, title: "OK" } });
        if (!profile) tab = attached;
        queueMicrotask(() => {
          tab = attached;
          for (const listener of listeners) listener(runtime, attached);
        });
        return true;
      },
      close: () => void calls.push("close"),
    },
    tabs: {
      state: (id) => tab?.tabId === id ? tab : null,
      subscribe: (listener) => (listeners.add(listener), () => listeners.delete(listener)),
      guestPartition: (id) => mode === "wrong" ? "persist:goat2-browser" : resolvePartitionScope("env1", "incognito", true, id).partition,
      hasPartition: () => true,
      navigate: async (_, url) => {
        calls.push(`navigate ${url}`);
        if (error instanceof Error) throw error;
        if (error !== undefined) {
          tab = { ...tab!, navStatus: failed(error, url, error === -354) };
          throw new Error("load failed");
        }
      },
      goBack: async () => undefined, goForward: async () => undefined,
      observeSources: async () => "unavailable",
      cdp: async () => mode === "unready" ? { ...readyCdpStub(), send: async () => ({}) } : readyCdpStub(),
    },
  });
  t.after(() => ports.destroy());
  const port = ports.portFor(THREAD);
  const open = (url = site) => port.openAgentTab({ requestId: id(1), url, ...(profile ? { profile: { incognito: true } } : {}) });
  return { open, calls, ensureReady, port };
}

test("an incognito agent tab loads its page as soon as its guest attached, without the 5 s commit wait", async (t) => {
  const h = renderer(t);
  const started = performance.now();
  assert.ok(!("kind" in await h.open()));
  // discipline-allow: test-wall-clock verifies non-blocking fast-open budget on fake renderer
  assert.ok(performance.now() - started < 1_000);
  assert.deepEqual(h.calls, ["open about:blank", `navigate ${site}`]);
});

test("the fast landing keeps the profile and readiness guarantees", async (t) => {
  const wrong = renderer(t, "wrong");
  expectFailure(await wrong.open(), "refused", "method_not_allowed");
  assert.deepEqual(wrong.calls, ["open about:blank", "close"]);
  const unready = renderer(t, "unready");
  const lost = await unready.open();
  assert.ok("kind" in lost && lost.kind === "unknown");
  assert.equal(unready.calls.at(-1), "close");
});

test("a profile tab keeps a page that was cut off while it loaded", async (t) => {
  const h = renderer(t, "profile", -354);
  assert.ok(!("kind" in await h.open()));
  assert.ok(!h.calls.includes("close"));
});

test("a profile tab says why its page did not load", async (t) => {
  for (const [error, kind, reason] of [
    [-102, "unknown", "navigation_failed"], [-20, "unknown", "navigation_blocked"],
    [new Error("navigation did not commit before the deadline"), "unknown", "lost_channel"],
    [new DispatchExpiredError(), "refused", "expired"],
  ] as const) {
    const h = renderer(t, "profile", error);
    expectFailure(await h.open(local), kind, reason);
    expectFailure(await h.open(local), kind, reason);
    assert.deepEqual(h.calls, ["open about:blank", `navigate ${local}`, "close"]);
  }
});

function unavailable(outcome: Outcome) {
  assert.ok(typeof outcome === "object" && "kind" in outcome && outcome.kind === "refused", JSON.stringify(outcome));
  assert.equal(outcome.reason, "unavailable");
  assert.equal(outcome.nothingSent, true);
}

test("openAgentTab fails fast with definite nothingSent refusal when no renderer can receive open", async (t) => {
  const h = renderer(t, "unavailable");
  const started = performance.now();
  unavailable(await h.open());
  // discipline-allow: test-wall-clock verifies fast fail-closed budget when browser is unavailable
  assert.ok(performance.now() - started < 500);
  assert.deepEqual(h.calls, []);
  const replayed = h.port.receipt(id(1));
  assert.equal(replayed.kind, "refused");
  assert.equal(replayed.nothingSent, true);
});

test("createPreviewManager fails fast with definite nothingSent refusal when no renderer window is attached", async (t) => {
  const timer = t.mock.fn((_cb: () => void, ms: number) => ms);
  const manager = createPreviewManager({
    fromId: () => undefined, platform: "darwin", now: Date.now, setTimeout: timer,
    clearTimeout: () => undefined, log: () => undefined,
  });
  t.after(() => manager.destroy());
  const port = manager.automation.portFor(THREAD);
  unavailable(await port.openAgentTab({ requestId: `${manager.automation.epoch}.host-1:1`, url: site }));
  assert.equal(timer.mock.callCount(), 0);
});

test("openAgentTab bootstraps hidden renderer via ensureReady and succeeds without hanging", async (t) => {
  const h = renderer(t, "bootstrap");
  const outcome = await h.open();
  assert.equal(h.ensureReady.mock.callCount(), 1);
  assert.deepEqual(h.calls, [`open ${site}`]);
  assert.ok(typeof outcome === "object" && "tabId" in outcome && !("kind" in outcome), JSON.stringify(outcome));
  assert.equal(outcome.generation, 1);
});
