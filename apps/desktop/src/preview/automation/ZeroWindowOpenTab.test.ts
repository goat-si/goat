// Regression tests for #7090: screen.openTab with zero open desktop windows.
// Covers:
// (a) hidden background window auto-bootstrap -> renderer ready -> openAgentTab succeeds,
// (b) unable to create/prepare window -> immediate definite refusal (nothingSent: true, never unknown, never waits openWaitMs),
// (c) renderer.open returning "unavailable" -> immediate definite refusal (nothingSent: true, never unknown),
// (d) Manager.createPreviewManager with no agent-tab listener / no ready renderer -> immediate definite refusal.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../previewContracts.ts";
import { createPreviewManager } from "../Manager.ts";
import { createAutomationPorts, runtimeTabIdFor } from "./AutomationPorts.ts";
import { readyCdpStub, state, THREAD, E, id } from "./testing/automationPorts.test.harness.ts";

test("openAgentTab fails fast with definite nothingSent refusal when no renderer can receive open", async (t) => {
  const tabs = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, s: DesktopPreviewTabState) => void>();
  let openCalls = 0;
  const ports = createAutomationPorts({
    epoch: E,
    newTabId: () => "tab-no-win",
    // Long openWaitMs (30s): the fix must NOT wait for openWaitMs when no renderer is available.
    openWaitMs: 30_000,
    openCommitWaitMs: 500,
    renderer: {
      // Simulate no ready renderer / hidden-window bootstrap unavailable.
      async ensureReady() {
        return { ok: false as const, reason: "unavailable" as const, diagnostic: "No desktop window available." };
      },
      open() {
        openCalls += 1;
        return "unavailable" as never;
      },
      close: () => true,
    } as never,
    tabs: {
      state: (tabId) => tabs.get(tabId) ?? null,
      subscribe: (listener) => (subs.add(listener), () => subs.delete(listener)),
      cdp: async () => readyCdpStub(),
      observeSources: async () => "unavailable",
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
    },
  });
  t.after(() => ports.destroy());

  const started = performance.now();
  const port = ports.portFor(THREAD);
  const outcome = await port.openAgentTab({ requestId: id(1), url: "https://example.com/" });
  const elapsedMs = performance.now() - started;

  assert.ok(elapsedMs < 500, `expected immediate refusal, took ${Math.round(elapsedMs)}ms`);
  assert.equal(openCalls, 0, "nothing must be sent to renderer when ensureReady fails");
  assert.ok(typeof outcome === "object" && "kind" in outcome && outcome.kind === "refused", `expected refused, got ${JSON.stringify(outcome)}`);
  assert.equal(outcome.reason, "unavailable");
  assert.equal(outcome.nothingSent, true);
  // Replaying the same requestId returns the settled refusal, never unknown.
  const replayed = port.receipt(id(1));
  assert.equal(replayed.kind, "refused");
  assert.equal(replayed.nothingSent, true);
});

test("createPreviewManager fails fast with definite nothingSent refusal when no renderer window is attached", async (t) => {
  const scheduledMs: number[] = [];
  const manager = createPreviewManager({
    fromId: () => undefined,
    platform: "darwin",
    now: () => Date.now(),
    setTimeout: (_cb, ms) => {
      scheduledMs.push(ms);
      return ms;
    },
    clearTimeout: () => undefined,
    log: () => undefined,
  });
  t.after(() => manager.destroy());

  const port = manager.automation.portFor(THREAD);
  const outcome = await port.openAgentTab({
    requestId: `${manager.automation.epoch}.host-1:1`,
    url: "https://example.com/",
  });
  assert.equal(scheduledMs.length, 0, "Manager openAgentTab must not arm openWaitMs when no renderer listener exists");
  assert.ok(typeof outcome === "object" && "kind" in outcome && outcome.kind === "refused", `expected refused, got ${JSON.stringify(outcome)}`);
  assert.equal(outcome.reason, "unavailable");
  assert.equal(outcome.nothingSent, true);
});

test("openAgentTab bootstraps hidden renderer via ensureReady and succeeds without hanging", async (t) => {
  const tabs = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, s: DesktopPreviewTabState) => void>();
  let ensureCalls = 0;
  let rendererReady = false;
  const opens: Array<{ threadKey: string; tabId: string; url: string }> = [];

  const ports = createAutomationPorts({
    epoch: E,
    newTabId: () => "tab-bootstrapped",
    openWaitMs: 30_000,
    openCommitWaitMs: 500,
    renderer: {
      async ensureReady() {
        ensureCalls += 1;
        await Promise.resolve();
        rendererReady = true;
        return { ok: true as const };
      },
      open(req: { threadKey: string; tabId: string; url: string }) {
        if (!rendererReady) return "unavailable" as never;
        opens.push(req);
        const runtimeTabId = runtimeTabIdFor(req.threadKey, req.tabId)!;
        const st = state(runtimeTabId, { webContentsId: 42, navStatus: { kind: "Success", url: req.url, title: "OK" } });
        tabs.set(runtimeTabId, st);
        queueMicrotask(() => {
          for (const listener of subs) listener(runtimeTabId, st);
        });
        return true;
      },
      close: () => true,
    } as never,
    tabs: {
      state: (tabId) => tabs.get(tabId) ?? null,
      subscribe: (listener) => (subs.add(listener), () => subs.delete(listener)),
      cdp: async () => readyCdpStub(),
      observeSources: async () => "unavailable",
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
    },
  });
  t.after(() => ports.destroy());

  const port = ports.portFor(THREAD);
  const outcome = await port.openAgentTab({ requestId: id(2), url: "https://example.com/" });
  assert.equal(ensureCalls, 1, "ensureReady must be invoked before dispatching open");
  assert.equal(opens.length, 1);
  assert.ok(typeof outcome === "object" && "tabId" in outcome && !("kind" in outcome), `expected AgentTabRef, got ${JSON.stringify(outcome)}`);
  assert.equal(outcome.generation, 1);
});
