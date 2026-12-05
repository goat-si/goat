import { describe, expect, it } from "vitest";
import { ThreadReceiptLedger } from "../src/receiptLedger.ts";
import { TabManager } from "../src/tabManager.ts";
import { FakePage, createManager } from "./fakeBrowserFixture.ts";

describe("browser lifecycle final regressions", () => {
  it("closes a page created after shutdown begins and never adopts it", async () => {
    let release: () => void = () => undefined;
    let signal: () => void = () => undefined;
    const started = new Promise<void>((resolve) => { signal = resolve; });
    const gate = new Promise<void>((resolve) => { release = resolve; });
    const page = new FakePage();
    let contextCloses = 0;
    const manager = new TabManager({
      sweepIntervalMs: 0,
      discoveryOptions: { executablePath: "/fake/chromium", existsSync: () => true, playwrightExecutablePath: () => undefined },
      browserLauncher: async () => ({
        isConnected: () => true, onDisconnected: () => undefined, close: async () => undefined,
        newContext: async () => ({
          newPage: async () => { signal(); await gate; return page; },
          close: async () => { contextCloses += 1; },
        }),
      }),
    });
    const opening = manager.handleTabRequest({ id: "open", threadKey: "t", request: { op: "open", url: "https://example.test/" } });
    await started;
    await manager.shutdown();
    release();
    expect((await opening).outcome.kind).not.toBe("ok");
    expect(page.closed).toBe(true);
    expect(contextCloses).toBeGreaterThan(0);
    expect(manager.openTabCount).toBe(0);
    const internals = manager as unknown as { contexts: Map<string, unknown>; tabs: Map<string, unknown> };
    expect(internals.contexts.size).toBe(0);
    expect(internals.tabs.size).toBe(0);
  });

  it("retires receipts when one context closes while retaining another thread's receipts", async () => {
    const { manager } = createManager();
    const openA = { id: "req-1", threadKey: "a", request: { op: "open", url: "https://example.test/a" } };
    const a = await manager.handleTabRequest(openA);
    const b = await manager.handleTabRequest({ id: "open-b", threadKey: "b", request: { op: "open", url: "https://example.test/b" } });
    if (a.outcome.kind !== "ok" || b.outcome.kind !== "ok") throw new Error("open failed");
    const expiredRequest = { id: "already-expired", threadKey: "a", budgetMs: 0, request: { op: "open", url: "https://example.test/expired" } };
    expect((await manager.handleTabRequest(expiredRequest)).outcome).toEqual({ kind: "refused", reason: "expired" });
    const closed = await manager.handleTabRequest({ id: "close-a", threadKey: "a", request: { op: "close", tabRef: a.outcome.tabRef } });
    expect(closed.outcome.kind).toBe("ok");
    const receiptA = await manager.handleTabRequest({ id: "lookup-a", threadKey: "a", request: { op: "receipt", requestId: "req-1" } });
    const receiptB = await manager.handleTabRequest({ id: "lookup-b", threadKey: "b", request: { op: "receipt", requestId: "open-b" } });
    expect.soft(receiptA.outcome).toEqual({ kind: "refused", reason: "expired" });
    expect.soft(receiptB.outcome).toEqual(b.outcome);
    expect.soft((await manager.handleTabRequest({ ...expiredRequest, budgetMs: 1000 })).outcome).toEqual({ kind: "refused", reason: "expired" });
    expect.soft((await manager.handleTabRequest(openA)).outcome).toEqual({ kind: "refused", reason: "expired" });
    expect.soft(manager.openTabCount).toBe(1);
    expect.soft((await manager.handleTabRequest({ ...openA, request: { ...openA.request, url: "https://example.test/different" } })).outcome).toEqual({ kind: "refused", reason: "request_id_reused" });
    expect.soft((await manager.handleTabRequest({ id: "open-b", threadKey: "b", request: { op: "open", url: "https://example.test/b" } })).outcome).toEqual(b.outcome);
    await manager.shutdown();
  });

  it("preserves back and forward cursor semantics after history is capped", async () => {
    const { manager } = createManager();
    const opened = await manager.handleTabRequest({ id: "history-open", threadKey: "t", request: { op: "open", url: "https://example.test/start" } });
    if (opened.outcome.kind !== "ok" || !opened.outcome.tabRef) throw new Error("open failed");
    const tabRef = opened.outcome.tabRef;
    for (let i = 0; i < 520; i++) {
      const result = await manager.handleTabRequest({ id: `nav-${i}`, threadKey: "t", request: { op: "navigate", tabRef, url: `https://example.test/${i}` } });
      expect(result.outcome.kind).toBe("ok");
    }
    const internal = manager as unknown as { tabs: Map<string, { history: string[]; historyIndex: number }> };
    const tab = internal.tabs.get(tabRef.tabId);
    expect(tab?.history).toHaveLength(512);
    expect(tab?.history[0]).toBe("https://example.test/8");
    expect(tab?.historyIndex).toBe(511);
    const step = (id: string, direction: "back" | "forward") => manager.handleTabRequest({ id, threadKey: "t", request: { op: "history", tabRef, direction } });
    expect((await step("back", "back")).outcome.kind).toBe("ok");
    expect(tab?.historyIndex).toBe(510);
    expect(tab?.history[510]).toBe("https://example.test/518");
    expect((await step("forward", "forward")).outcome.kind).toBe("ok");
    expect(tab?.historyIndex).toBe(511);
    expect(tab?.history[511]).toBe("https://example.test/519");
    await manager.shutdown();
  });

  it("preserves expired ids across unrelated global payload pressure", () => {
    const ledger = new ThreadReceiptLedger({ maxTotalEntries: 2 });
    ledger.rememberExpired("a", "one");
    ledger.rememberExpired("b", "two");
    ledger.rememberExpired("c", "three");
    const outcome = { kind: "unknown", reason: "lost_channel" } as const;
    ledger.record("b", "payload-b", "b", outcome);
    ledger.record("c", "payload-c", "c", outcome);
    ledger.record("b", "payload-d", "d", outcome);
    expect(ledger.hasExpired("a", "one")).toBe(true);
    expect(ledger.hasExpired("b", "two")).toBe(true);
    expect(ledger.hasExpired("c", "three")).toBe(true);
  });

  it("caps recorded receipts globally while retaining in-flight requests", () => {
    const ledger = new ThreadReceiptLedger({ maxTotalEntries: 2 });
    const outcome = { kind: "unknown", reason: "lost_channel" } as const;
    ledger.markInFlight("a", "pending", "p");
    ledger.record("a", "one", "1", outcome);
    ledger.record("b", "two", "2", outcome);
    ledger.record("c", "three", "3", outcome);
    expect(ledger.getRecorded("a", "one")).toEqual({ fingerprint: "1", outcome: { kind: "refused", reason: "expired" } });
    expect((ledger as unknown as { payloadEntries: Map<string, unknown> }).payloadEntries.size).toBeLessThanOrEqual(2);
    expect(ledger.getRecorded("b", "two")).toBeDefined();
    expect(ledger.getRecorded("c", "three")).toBeDefined();
    expect(ledger.getInFlight("a", "pending")).toBe("p");
  });

  it("fails closed on a lost open response after unrelated receipt pressure", async () => {
    const { manager, harness } = createManager();
    const ledger = new ThreadReceiptLedger({ maxTotalEntries: 1 });
    (manager as unknown as { receiptLedger: ThreadReceiptLedger }).receiptLedger = ledger;
    const request = { id: "a-open", threadKey: "a", request: { op: "open", url: "https://example.test/a" } } as const;
    expect((await manager.handleTabRequest(request)).outcome.kind).toBe("ok");
    for (let i = 0; i < 3; i += 1) {
      ledger.record("b", `b-${i}`, `${i}`, { kind: "unknown", reason: "lost_channel" });
    }
    expect((await manager.handleTabRequest(request)).outcome).toEqual({ kind: "refused", reason: "expired" });
    expect((await manager.handleTabRequest({ ...request, request: { ...request.request, url: "https://example.test/other" } })).outcome).toEqual({ kind: "refused", reason: "request_id_reused" });
    expect(harness.pages).toHaveLength(1);
    await manager.shutdown();
  });

  it("compacts the caller's oldest payload before another thread's payload", () => {
    const ledger = new ThreadReceiptLedger({ maxTotalEntries: 2 });
    const outcome = { kind: "unknown", reason: "lost_channel" } as const;
    ledger.record("a", "one", "1", outcome);
    ledger.record("b", "two", "2", outcome);
    ledger.record("b", "three", "3", outcome);
    expect(ledger.getRecorded("a", "one")?.outcome).toEqual(outcome);
    expect(ledger.getRecorded("b", "two")?.outcome).toEqual({ kind: "refused", reason: "expired" });
    expect(ledger.getRecorded("b", "three")?.outcome).toEqual(outcome);
  });

  it("reclaims retired threads before active threads and removes their payloads", () => {
    const ledger = new ThreadReceiptLedger({ maxTrackedThreads: 2, maxTotalEntries: 2 });
    const outcome = { kind: "unknown", reason: "lost_channel" } as const;
    ledger.markThreadActive("active");
    ledger.record("active", "one", "1", outcome);
    ledger.markThreadActive("retired");
    ledger.record("retired", "two", "2", outcome);
    ledger.retireContext("retired");
    expect(ledger.getRecorded("retired", "two")?.outcome).toEqual({ kind: "refused", reason: "expired" });
    ledger.markThreadActive("new");
    ledger.record("new", "three", "3", outcome);
    expect(ledger.getRecorded("active", "one")?.outcome).toEqual(outcome);
    expect(ledger.getRecorded("retired", "two")).toBeUndefined();
    expect((ledger as unknown as { payloadEntries: Map<string, unknown> }).payloadEntries.size).toBe(2);
    ledger.evictThread("new");
    expect((ledger as unknown as { payloadEntries: Map<string, unknown> }).payloadEntries.size).toBe(1);
  });

  it("never evicts an active non-retired thread's receipts or expired ids when other threads exceed maxTrackedThreads", () => {
    const ledger = new ThreadReceiptLedger({ maxTrackedThreads: 2, maxTotalEntries: 10 });
    const outcome = { kind: "unknown", reason: "lost_channel" } as const;
    ledger.markThreadActive("victim");
    ledger.record("victim", "req-v", "fp-v", outcome);
    ledger.rememberExpired("victim", "exp-v");
    for (let i = 0; i < 5; i += 1) {
      ledger.record(`other-${i}`, `req-${i}`, `fp-${i}`, outcome);
    }
    expect(ledger.getRecorded("victim", "req-v")).toEqual({ fingerprint: "fp-v", outcome });
    expect(ledger.hasExpired("victim", "exp-v")).toBe(true);
  });

  it("bounds tracked threads in O(1) across explicit close churn and contextless expired requests", async () => {
    const { manager } = createManager();
    const ledger = new ThreadReceiptLedger({ maxTrackedThreads: 2, maxTotalEntries: 16 });
    (manager as unknown as { receiptLedger: ThreadReceiptLedger }).receiptLedger = ledger;
    for (let i = 0; i < 20; i += 1) {
      const threadKey = `churn-${i}`;
      const opened = await manager.handleTabRequest({ id: `open-${i}`, threadKey, request: { op: "open", url: "https://example.test/" } });
      if (opened.outcome.kind !== "ok" || !opened.outcome.tabRef) throw new Error("open failed");
      const closed = await manager.handleTabRequest({ id: `close-${i}`, threadKey, request: { op: "close", tabRef: opened.outcome.tabRef } });
      expect(closed.outcome.kind).toBe("ok");
    }
    for (let i = 0; i < 20; i += 1) {
      const res = await manager.handleTabRequest({ id: `exp-${i}`, threadKey: `expired-${i}`, budgetMs: 0, request: { op: "open", url: "https://example.test/" } });
      expect(res.outcome).toEqual({ kind: "refused", reason: "expired" });
    }
    const internal = ledger as unknown as { threads: Map<string, unknown>; retiredThreads: Set<string> };
    expect(internal.threads.size).toBeLessThanOrEqual(2);
    expect(internal.retiredThreads.size).toBeLessThanOrEqual(2);
    await manager.shutdown();
  });

  it("closes empty contexts and retires ledger entries when newPage throws after ensureContext", async () => {
    let contextCloses = 0;
    const manager = new TabManager({
      sweepIntervalMs: 0,
      discoveryOptions: { executablePath: "/fake/chromium", existsSync: () => true, playwrightExecutablePath: () => undefined },
      browserLauncher: async () => ({
        isConnected: () => true,
        onDisconnected: () => undefined,
        close: async () => undefined,
        newContext: async () => ({
          newPage: async () => { throw new Error("newPage boom"); },
          close: async () => { contextCloses += 1; },
        }),
      }),
    });
    const ledger = new ThreadReceiptLedger({ maxTrackedThreads: 2, maxTotalEntries: 16 });
    (manager as unknown as { receiptLedger: ThreadReceiptLedger }).receiptLedger = ledger;
    for (let i = 0; i < 6; i += 1) {
      const res = await manager.handleTabRequest({ id: `fail-open-${i}`, threadKey: `fail-t-${i}`, request: { op: "open", url: "https://example.test/" } });
      expect(res.outcome.kind).not.toBe("ok");
    }
    const internals = manager as unknown as { contexts: Map<string, unknown> };
    const ledgerInternals = ledger as unknown as { threads: Map<string, unknown>; retiredThreads: Set<string> };
    expect(contextCloses).toBe(6);
    expect(internals.contexts.size).toBe(0);
    expect(ledgerInternals.threads.size).toBeLessThanOrEqual(2);
    expect(ledgerInternals.retiredThreads.size).toBeLessThanOrEqual(2);
    await manager.shutdown();
  });

  it("enforces maxTrackedThreads when simultaneous in-flight retired threads settle", () => {
    const ledger = new ThreadReceiptLedger({ maxTrackedThreads: 2, maxTotalEntries: 16 });
    for (let i = 0; i < 6; i += 1) {
      ledger.markInFlight(`sim-${i}`, `req-${i}`, `fp-${i}`);
    }
    for (let i = 0; i < 6; i += 1) {
      ledger.clearInFlight(`sim-${i}`, `req-${i}`);
    }
    const internal = ledger as unknown as { threads: Map<string, unknown> };
    expect(internal.threads.size).toBeLessThanOrEqual(2);
  });
});
