import * as NodeFs from "node:fs";
import * as NodeOs from "node:os";
import * as NodePath from "node:path";
import { describe, expect, it, vi } from "vitest";
import { REDACTION_REPLACEMENT, finalizeObservation, type Observation } from "../src/observation.ts";
import type { BrowserContextLike, PageLike } from "../src/pageAdapter.ts";
import { ThreadReceiptLedger } from "../src/receiptLedger.ts";
import { DEFAULT_IDLE_TIMEOUT_MS, TabManager } from "../src/tabManager.ts";
import { trackTabUploadStaging } from "../src/uploadSecurity.ts";
import { FakePage, createFakeBrowserHarness, createManager } from "./fakeBrowserFixture.ts";

describe("TabManager", () => {
  it("cleans staging, context and browser after an external page close", async () => {
    const harness = createFakeBrowserHarness();
    let contextCloses = 0;
    let stagingCloses = 0;
    const manager = new TabManager({
      sweepIntervalMs: 0,
      discoveryOptions: { executablePath: "/fake/chromium", existsSync: () => true, playwrightExecutablePath: () => undefined },
      browserLauncher: async (options) => {
        const browser = await harness.launcher(options);
        return { ...browser, newContext: async (contextOptions) => {
          const context = await browser.newContext(contextOptions);
          return { ...context, close: async () => { contextCloses += 1; await context.close(); } };
        } };
      },
    });
    const opened = await manager.handleTabRequest({ id: "external-open", threadKey: "t", request: { op: "open", url: "https://example.test" } });
    const ref = opened.outcome.kind === "ok" ? opened.outcome.tabRef : undefined;
    if (!ref || !harness.pages[0]) throw new Error("missing tab");
    trackTabUploadStaging(ref.tabId, () => { stagingCloses += 1; });
    await harness.pages[0].close();
    await vi.waitFor(() => expect(harness.browserCloses).toBe(1));
    expect(stagingCloses).toBe(1);
    expect(contextCloses).toBe(1);
    await manager.shutdown();
  });
  it("bounds history from page events and helper navigation while retaining its cursor", async () => {
    const { manager, harness } = createManager();
    const opened = await manager.handleTabRequest({ id: "history-open", threadKey: "t", request: { op: "open", url: "https://example.test/" } });
    const ref = opened.outcome.kind === "ok" ? opened.outcome.tabRef : undefined;
    const page = harness.pages[0];
    if (!page || !ref) throw new Error("missing tab");
    for (let i = 0; i < 520; i++) page.emitNav(`https://example.test/${i}`);
    const internals = manager as unknown as { tabs: Map<string, { history: string[]; historyIndex: number }> };
    const tab = internals.tabs.get(ref.tabId);
    expect(tab?.history).toHaveLength(512);
    expect(tab?.historyIndex).toBe(511);
    const navigate = await manager.handleTabRequest({ id: "history-nav", threadKey: "t", request: { op: "navigate", tabRef: ref, url: "https://example.test/final" } });
    expect(navigate.outcome.kind).toBe("ok");
    expect(tab?.history).toHaveLength(512);
    expect(tab?.historyIndex).toBe(511);
    expect(tab?.history[511]).toBe("https://example.test/final");
    await manager.shutdown();
  });
  it("evicts a context's old receipts while preserving an in-flight request", () => {
    const ledger = new ThreadReceiptLedger();
    ledger.record("t", "old", "old", { kind: "unknown", reason: "lost_channel" });
    ledger.markInFlight("t", "pending", "fingerprint");
    ledger.evictThread("t");
    expect(ledger.getRecorded("t", "old")).toBeUndefined();
    expect(ledger.getInFlight("t", "pending")).toBe("fingerprint");
    expect(ledger.lookupReceipt("t", "pending")).toEqual({ kind: "unknown", reason: "lost_channel" });
    ledger.clearInFlight("t", "pending");
    ledger.record("t", "pending", "fingerprint", { kind: "unknown", reason: "lost_channel" });
    expect(ledger.getRecorded("t", "pending")?.fingerprint).toBe("fingerprint");
  });
  it("waits for browser shutdown before opening a replacement", async () => {
    let wall = 1000;
    const harness = createFakeBrowserHarness();
    let release: () => void = () => undefined;
    let signal: () => void = () => undefined;
    const started = new Promise<void>((resolve) => { signal = resolve; });
    const gate = new Promise<void>((resolve) => { release = resolve; });
    let first = true;
    const manager = new TabManager({
      idleTimeoutMs: 10, wallNow: () => wall, sweepIntervalMs: 0,
      discoveryOptions: { executablePath: "/fake/chromium", existsSync: () => true, playwrightExecutablePath: () => undefined },
      browserLauncher: async (options) => {
        const browser = await harness.launcher(options);
        if (!first) return browser;
        first = false;
        return { ...browser, close: async () => { signal(); await gate; await browser.close(); } };
      },
    });
    expect((await manager.handleTabRequest({ id: "first", threadKey: "t", request: { op: "open", url: "https://example.test" } })).outcome.kind).toBe("ok");
    wall += 20;
    const sweep = manager.sweepIdle();
    await started;
    const opening = manager.handleTabRequest({ id: "second", threadKey: "t", request: { op: "open", url: "https://example.test" } });
    await Promise.resolve();
    expect(harness.launches).toBe(1);
    release();
    await sweep;
    expect((await opening).outcome.kind).toBe("ok");
    expect(harness.launches).toBe(2);
    await manager.shutdown();
  });
  it("reschedules its timer when idle or kept limits change", async () => {
    const manager = new TabManager();
    const internal = manager as unknown as { sweepTimer: ReturnType<typeof setInterval> | null };
    const initial = internal.sweepTimer;
    manager.configure({ idleTimeoutMs: 2000 });
    expect(internal.sweepTimer).not.toBe(initial);
    const changed = internal.sweepTimer;
    manager.configure({ maxKeptTtlMs: 1000 });
    expect(internal.sweepTimer).not.toBe(changed);
    await manager.shutdown();
  });
  it("closes its proxy after launch failure and browser disconnect", async () => {
    const harness = createFakeBrowserHarness();
    let closes = 0;
    let fail = true;
    const manager = new TabManager({
      sweepIntervalMs: 0,
      discoveryOptions: { executablePath: "/fake/chromium", existsSync: () => true, playwrightExecutablePath: () => undefined },
      egressProxyFactory: async () => ({ port: 1, proxyUrl: "socks5://127.0.0.1:1", close: async () => { closes += 1; } }),
      browserLauncher: async (options) => { if (fail) throw new Error("launch failed"); return harness.launcher(options); },
    });
    expect((await manager.handleTabRequest({ id: "fail", threadKey: "t", request: { op: "open", url: "https://example.test" } })).outcome.kind).toBe("refused");
    expect(closes).toBe(1);
    fail = false;
    expect((await manager.handleTabRequest({ id: "success", threadKey: "t", request: { op: "open", url: "https://example.test" } })).outcome.kind).toBe("ok");
    harness.simulateCrash();
    await Promise.resolve();
    expect(closes).toBe(2);
    await manager.shutdown();
  });
  it("does not reap a tab while its operation is in flight", async () => {
    let wall = 1000;
    const { manager, harness } = createManager({ idleTimeoutMs: 100, wallNow: () => wall });
    const opened = await manager.handleTabRequest({ id: "open-race", threadKey: "t", request: { op: "open", url: "https://example.test/" } });
    const ref = opened.outcome.kind === "ok" ? opened.outcome.tabRef : undefined;
    const page = harness.pages[0];
    if (!page) throw new Error("missing page");
    let release: () => void = () => undefined;
    let started: () => void = () => undefined;
    const ready = new Promise<void>((resolve) => { started = resolve; });
    const gate = new Promise<void>((resolve) => { release = resolve; });
    page.mouseClickHook = async () => { started(); await gate; };
    const operation = manager.handleTabRequest({ id: "click-race", threadKey: "t", request: { op: "click", tabRef: ref, target: { kind: "point", point: { x: 10, y: 10 } } } });
    await ready;
    wall += 200;
    const sweep = manager.sweepIdle();
    await Promise.resolve();
    expect(page.closed).toBe(false);
    release();
    expect((await operation).outcome.kind).toBe("ok");
    expect((await sweep).closedTabs).toBe(0);
    await manager.shutdown();
  });
  it("expires kept tabs at their maximum lifetime and refuses opens after shutdown", async () => {
    expect(DEFAULT_IDLE_TIMEOUT_MS).toBe(5 * 60_000);
    let wall = 1000;
    const { manager } = createManager({ wallNow: () => wall, maxKeptTtlMs: 2000 });
    const opened = await manager.handleTabRequest({ id: "open", threadKey: "t", request: { op: "open", url: "https://example.test/" } });
    const tabRef = opened.outcome.kind === "ok" ? opened.outcome.tabRef : undefined;
    expect(tabRef).toBeDefined();
    expect((await manager.handleTabRequest({ id: "keep", threadKey: "t", request: { op: "keep", tabRef, reason: "test" } })).outcome.kind).toBe("ok");
    wall += 1999;
    expect((await manager.sweepIdle()).closedTabs).toBe(0);
    wall += 1;
    expect((await manager.sweepIdle()).closedTabs).toBe(1);
    await manager.shutdown();
    expect((await manager.handleTabRequest({ id: "after", threadKey: "t", request: { op: "open", url: "https://example.test/" } })).outcome).toEqual({ kind: "refused", reason: "disconnected" });
  });
  it("opens, navigates, tracks history truthfully, enforces URL scheme policy, and never emits value:null", async () => {
    const { manager } = createManager();

    // Disallowed URL schemes refused cleanly
    for (const badUrl of ["file:///etc/passwd", "javascript:alert(1)", "chrome://settings"]) {
      const bad = await manager.handleTabRequest({
        id: `bad-${badUrl}`,
        threadKey: "env:t1",
        request: { op: "open", url: badUrl },
      });
      expect(bad.outcome).toEqual({ kind: "refused", reason: "params_not_allowed" });
    }

    const opened = await manager.handleTabRequest({
      id: "req-open-1",
      threadKey: "env:t1",
      request: { op: "open", url: "https://example.test/start" },
    });
    expect(opened.outcome.kind).toBe("ok");
    const tabRef = opened.outcome.kind === "ok" ? opened.outcome.tabRef : undefined;
    expect(tabRef).toEqual({
      threadId: "env:t1",
      tabId: `tab-${manager.epoch.slice(0, 8)}-1`,
      generation: 1,
    });

    // History back with no prior entry refuses no_history_entry
    const noBack = await manager.handleTabRequest({
      id: "req-back-0",
      threadKey: "env:t1",
      request: { op: "history", tabRef, direction: "back" },
    });
    expect(noBack.outcome).toEqual({ kind: "refused", reason: "no_history_entry" });

    // Navigate -> back -> forward
    const nav = await manager.handleTabRequest({
      id: "req-nav-1",
      threadKey: "env:t1",
      request: { op: "navigate", tabRef, url: "https://example.test/second" },
    });
    // The URL moved, so the navigation is confirmed; the value is the verification, never null.
    expect(nav.outcome).toEqual({
      kind: "ok",
      receipt: { kind: "dispatched", requestId: "req-nav-1" },
      value: { _verification: { verdict: "confirmed", evidence: ["observed:url_changed"] } },
    });

    const back = await manager.handleTabRequest({
      id: "req-back-1",
      threadKey: "env:t1",
      request: { op: "history", tabRef, direction: "back" },
    });
    expect(back.outcome.kind).toBe("ok");

    const fwd = await manager.handleTabRequest({
      id: "req-fwd-1",
      threadKey: "env:t1",
      request: { op: "history", tabRef, direction: "forward" },
    });
    expect(fwd.outcome.kind).toBe("ok");

    // Evaluate returning undefined wraps in { result: null } object (never top-level value: null)
    const ev = await manager.handleTabRequest({
      id: "req-eval-1",
      threadKey: "env:t1",
      request: { op: "evaluate", tabRef, expression: "undef" },
    });
    expect(ev.outcome).toEqual({
      kind: "ok",
      value: { result: null },
      receipt: { kind: "dispatched", requestId: "req-eval-1" },
    });

    await manager.shutdown();
  });

  it("enforces cross-thread not_owner, stale_generation, and tab_closed invariants", async () => {
    const { manager } = createManager();
    const opened = await manager.handleTabRequest({
      id: "open-1",
      threadKey: "env:t1",
      request: { op: "open", url: "https://example.test/" },
    });
    const tabRef = opened.outcome.kind === "ok" ? opened.outcome.tabRef : undefined;
    expect(tabRef).toBeDefined();

    // Cross-thread access refused not_owner
    const cross = await manager.handleTabRequest({
      id: "status-cross",
      threadKey: "env:t2",
      request: { op: "status", tabRef },
    });
    expect(cross.outcome).toEqual({ kind: "refused", reason: "not_owner" });

    // Forged threadId on tabId owned by t1 refused not_owner
    const forged = await manager.handleTabRequest({
      id: "status-forged",
      threadKey: "env:t2",
      request: { op: "status", tabRef: { threadId: "env:t2", tabId: tabRef?.tabId ?? "", generation: 1 } },
    });
    expect(forged.outcome).toEqual({ kind: "refused", reason: "not_owner" });

    // Stale generation refused stale_generation
    const stale = await manager.handleTabRequest({
      id: "status-stale",
      threadKey: "env:t1",
      request: { op: "status", tabRef: { threadId: "env:t1", tabId: tabRef?.tabId ?? "", generation: 99 } },
    });
    expect(stale.outcome).toEqual({ kind: "refused", reason: "stale_generation" });

    // Close -> subsequent calls refused tab_closed
    const closed = await manager.handleTabRequest({
      id: "close-1",
      threadKey: "env:t1",
      request: { op: "close", tabRef },
    });
    expect(closed.outcome.kind).toBe("ok");

    const afterClose = await manager.handleTabRequest({
      id: "status-after",
      threadKey: "env:t1",
      request: { op: "status", tabRef },
    });
    expect(afterClose.outcome).toEqual({ kind: "refused", reason: "tab_closed" });

    await manager.shutdown();
  });

  it("enforces per-thread (8) and global (32) tab limits", async () => {
    const { manager } = createManager({ maxTabsPerThread: 8, maxTabsTotal: 32 });

    // 8 tabs for thread 1 succeed, 9th fails tab_limit
    for (let i = 1; i <= 8; i += 1) {
      const res = await manager.handleTabRequest({
        id: `t1-open-${i}`,
        threadKey: "env:t1",
        request: { op: "open", url: `https://example.test/${i}` },
      });
      expect(res.outcome.kind).toBe("ok");
    }
    const ninth = await manager.handleTabRequest({
      id: "t1-open-9",
      threadKey: "env:t1",
      request: { op: "open", url: "https://example.test/9" },
    });
    expect(ninth.outcome).toEqual({ kind: "refused", reason: "tab_limit" });

    // Fill remaining 24 across 3 more threads (total 32), then 33rd fails globally
    for (let t = 2; t <= 4; t += 1) {
      for (let i = 1; i <= 8; i += 1) {
        const res = await manager.handleTabRequest({
          id: `t${t}-open-${i}`,
          threadKey: `env:t${t}`,
          request: { op: "open", url: `https://example.test/${t}/${i}` },
        });
        expect(res.outcome.kind).toBe("ok");
      }
    }
    expect(manager.openTabCount).toBe(32);

    const overGlobal = await manager.handleTabRequest({
      id: "t5-open-1",
      threadKey: "env:t5",
      request: { op: "open", url: "https://example.test/33" },
    });
    expect(overGlobal.outcome).toEqual({ kind: "refused", reason: "tab_limit" });

    await manager.shutdown();
  });

  it("enforces requestId ledger idempotency, request_id_reused, receipt lookup, and expired memory", async () => {
    let wall = 1_000_000;
    let mono = 10_000;
    const { manager, harness } = createManager({
      wallNow: () => wall,
      monotonicNow: () => mono,
    });

    // Expired request refused and remembered even if retried with fresh budget
    const expiredRes = await manager.handleTabRequest({
      id: "req-expired-1",
      threadKey: "env:t1",
      budgetMs: 5000,
      deadlineAtMs: wall - 10,
      request: { op: "open", url: "https://example.test/" },
    });
    expect(expiredRes.outcome).toEqual({ kind: "refused", reason: "expired" });

    const retryExpired = await manager.handleTabRequest({
      id: "req-expired-1",
      threadKey: "env:t1",
      budgetMs: 5000,
      deadlineAtMs: wall + 5000,
      request: { op: "open", url: "https://example.test/" },
    });
    expect(retryExpired.outcome).toEqual({ kind: "refused", reason: "expired" });

    // Idempotent open replay does not create a second page
    const first = await manager.handleTabRequest({
      id: "req-idem-1",
      threadKey: "env:t1",
      budgetMs: 5000,
      deadlineAtMs: wall + 5000,
      request: { op: "open", url: "https://example.test/a" },
    });
    const second = await manager.handleTabRequest({
      id: "req-idem-1",
      threadKey: "env:t1",
      budgetMs: 5000,
      deadlineAtMs: wall + 5000,
      request: { op: "open", url: "https://example.test/a" },
    });
    expect(second.outcome).toEqual(first.outcome);
    expect(harness.pages).toHaveLength(1);

    // Same id with different payload -> request_id_reused
    const reused = await manager.handleTabRequest({
      id: "req-idem-1",
      threadKey: "env:t1",
      budgetMs: 5000,
      deadlineAtMs: wall + 5000,
      request: { op: "open", url: "https://example.test/b" },
    });
    expect(reused.outcome).toEqual({ kind: "refused", reason: "request_id_reused" });

    // Receipt lookup returns stored outcome or unknown/not_in_ledger / epoch_changed
    const receiptHit = await manager.handleTabRequest({
      id: "rcpt-1",
      threadKey: "env:t1",
      request: { op: "receipt", requestId: "req-idem-1" },
    });
    expect(receiptHit.outcome).toEqual(first.outcome);

    const receiptMiss = await manager.handleTabRequest({
      id: "rcpt-2",
      threadKey: "env:t1",
      request: { op: "receipt", requestId: "never-seen" },
    });
    expect(receiptMiss.outcome).toEqual({ kind: "unknown", reason: "not_in_ledger" });

    const wrongEpoch = await manager.handleTabRequest({
      id: "rcpt-3",
      threadKey: "env:t1",
      request: { op: "receipt", requestId: "00000000000000000000000000000000.host0123456789abcdef-1:1" },
    });
    expect(wrongEpoch.outcome).toEqual({ kind: "unknown", reason: "epoch_changed" });

    mono += 100;
    wall += 100;
    await manager.shutdown();
  });

  it("reaps idle tabs and shuts down Chromium when 0 tabs remain", async () => {
    let wall = 1_000_000;
    const { manager, harness } = createManager({
      idleTimeoutMs: 60_000,
      wallNow: () => wall,
    });

    await manager.handleTabRequest({
      id: "open-idle",
      threadKey: "env:t1",
      request: { op: "open", url: "https://example.test/" },
    });
    expect(manager.openTabCount).toBe(1);
    expect(manager.isBrowserRunning).toBe(true);

    // Before timeout: stays alive
    wall += 30_000;
    const mid = await manager.sweepIdle(wall);
    expect(mid).toEqual({ closedTabs: 0, browserClosed: false });
    expect(manager.openTabCount).toBe(1);

    // Past timeout: closes tab and shuts down browser
    wall += 35_000;
    const reaped = await manager.sweepIdle(wall);
    expect(reaped).toEqual({ closedTabs: 1, browserClosed: true });
    expect(manager.openTabCount).toBe(0);
    expect(manager.isBrowserRunning).toBe(false);
    expect(harness.browserCloses).toBe(1);

    await manager.shutdown();
  });

  it("returns truthful browser_not_installed when no Chromium exists and recovers after browser crash", async () => {
    const missing = createManager({ available: false });
    const refusedOpen = await missing.manager.handleTabRequest({
      id: "open-missing",
      threadKey: "env:t1",
      request: { op: "open", url: "https://example.test/" },
    });
    expect(refusedOpen.outcome).toEqual({ kind: "refused", reason: "browser_not_installed" });
    expect(refusedOpen.detail?.installHint).toContain("chrome-headless-shell");
    expect(refusedOpen.detail?.installHint).toContain("GOAT2_BROWSER_HELPER_EXECUTABLE");
    await missing.manager.shutdown();

    const live = createManager({ available: true });
    const first = await live.manager.handleTabRequest({
      id: "open-before-crash",
      threadKey: "env:t1",
      request: { op: "open", url: "https://example.test/1" },
    });
    expect(live.harness.launches).toBe(1);
    const firstRef = first.outcome.kind === "ok" ? first.outcome.tabRef : undefined;

    // Simulate Chromium process crash
    live.harness.simulateCrash();
    expect(live.manager.isBrowserRunning).toBe(false);
    expect(live.manager.openTabCount).toBe(0);

    const oldTabStatus = await live.manager.handleTabRequest({
      id: "status-crashed",
      threadKey: "env:t1",
      request: { op: "status", tabRef: firstRef },
    });
    expect(oldTabStatus.outcome).toEqual({ kind: "refused", reason: "tab_closed" });

    // Next open relaunches Chromium cleanly
    const relaunched = await live.manager.handleTabRequest({
      id: "open-after-crash",
      threadKey: "env:t1",
      request: { op: "open", url: "https://example.test/2" },
    });
    expect(relaunched.outcome.kind).toBe("ok");
    expect(live.harness.launches).toBe(2);
    await live.manager.shutdown();
  });

  it("redacts secrets in observations/logs/URLs and omits sensitive field details", async () => {
    const { manager, harness } = createManager();
    const opened = await manager.handleTabRequest({
      id: "open-redact",
      threadKey: "env:t1",
      request: { op: "open", url: "https://user:pass@example.test/login?token=secret123&ok=1" },
    });
    expect(opened.outcome.kind).toBe("ok");
    const tabRef = opened.outcome.kind === "ok" ? opened.outcome.tabRef : undefined;
    if (opened.outcome.kind === "ok" && opened.outcome.value && typeof opened.outcome.value === "object") {
      const val = opened.outcome.value as { url?: string };
      expect(val.url).not.toContain("pass");
      expect(val.url).not.toContain("secret123");
    }

    const page = harness.pages[0];
    page?.emitConsole("console.log", "leaked ghp_1234567890abcdefghij1234567890 and AKIAIOSFODNN7EXAMPLE");

    const obsRes = await manager.handleTabRequest({
      id: "obs-1",
      threadKey: "env:t1",
      request: { op: "observe", tabRef },
    });
    expect(obsRes.outcome.kind).toBe("ok");
    const obs = obsRes.outcome.kind === "ok" ? (obsRes.outcome.value as Observation) : undefined;
    expect(obs).toBeDefined();
    if (obs) {
      const pw = obs.elements.find((e) => e.backendNodeId === 2);
      expect(pw?.omitted).toBe("sensitive");
      expect(pw?.name).toBeUndefined();
      expect(pw?.text).toBeUndefined();
      expect(pw?.field).toEqual({ kind: "password", filled: true, required: true });

      const para = obs.elements.find((e) => e.backendNodeId === 3);
      expect(para?.text).not.toContain("supersecret1234567890");
      expect(para?.text).not.toContain("sk-proj-abcdefghijklmnopqrstuv");
      expect(para?.text).toContain(REDACTION_REPLACEMENT);
      expect(obs.omitted.byReason.sensitive).toBe(1);
    }

    const logsRes = await manager.handleTabRequest({
      id: "logs-1",
      threadKey: "env:t1",
      request: { op: "logs", tabRef, since: 0 },
    });
    expect(logsRes.outcome.kind).toBe("ok");
    if (logsRes.outcome.kind === "ok") {
      const text = JSON.stringify(logsRes.outcome.value);
      expect(text).not.toContain("ghp_1234567890");
      expect(text).not.toContain("AKIAIOSFODNN7EXAMPLE");
    }

    // Verify finalizeObservation cap enforcement directly
    const capped = finalizeObservation(
      {
        ref: { threadId: "env:t1", tabId: "tab-1", generation: 1 },
        surfaceGeneration: 1,
        url: "https://example.test",
        title: "Test",
        frames: [{ frameId: "main", parentFrameId: null, url: "https://example.test" }],
        elements: [
          { frameId: "main", backendNodeId: 1, parentBackendNodeId: null, role: "button", name: "One" },
          { frameId: "main", backendNodeId: 2, parentBackendNodeId: null, role: "button", name: "Two" },
        ],
      },
      {
        maxElements: 1,
        maxFrames: 8,
        maxSelected: 8,
        maxTextChars: 1000,
        maxNameChars: 100,
        maxRunChars: 100,
        maxUrlChars: 100,
      },
    );
    expect(capped.truncated).toBe(true);
    expect(capped.elements).toHaveLength(1);
    expect(capped.omitted.byReason.cap).toBe(1);

    await manager.shutdown();
  });

  it("P1-1: never returns refused after a page effect has started (type_text, click scroll, evaluate, history)", async () => {
    let mono = 1_000;
    const { manager, harness } = createManager({ monotonicNow: () => mono });
    const opened = await manager.handleTabRequest({
      id: "p1-open",
      threadKey: "env:t1",
      request: { op: "open", url: "https://example.test/start" },
    });
    const tabRef = opened.outcome.kind === "ok" ? opened.outcome.tabRef : undefined;
    const page = harness.pages[0];
    expect(tabRef).toBeDefined();
    expect(page).toBeDefined();
    if (!tabRef || !page) return;

    // type_text: deadline expires right after focus mouseClick -> unknown/lost_channel, never refused
    page.mouseClickHook = () => {
      mono += 10_000;
    };
    const typeRes = await manager.handleTabRequest({
      id: "p1-type-expire",
      threadKey: "env:t1",
      budgetMs: 500,
      request: { op: "type_text", tabRef, target: { kind: "point", point: { x: 20, y: 20 } }, text: "hello" },
    });
    expect(typeRes.outcome).toEqual({ kind: "unknown", reason: "lost_channel" });
    page.mouseClickHook = null;
    await manager.handleTabRequest({ id: "p1-obs-1", threadKey: "env:t1", request: { op: "observe", tabRef } });

    // click: deadline expires after scrollIntoView (getElementCenterByBackendId) -> unknown/lost_channel
    page.getElementCenterHook = () => {
      mono += 10_000;
    };
    const clickRes = await manager.handleTabRequest({
      id: "p1-click-expire",
      threadKey: "env:t1",
      budgetMs: 500,
      request: { op: "click", tabRef, target: { kind: "ref", elementRef: { backendNodeId: 1 } } },
    });
    expect(clickRes.outcome).toEqual({ kind: "unknown", reason: "lost_channel" });
    page.getElementCenterHook = null;
    await manager.handleTabRequest({ id: "p1-obs-2", threadKey: "env:t1", request: { op: "observe", tabRef } });

    // evaluate: passes full remaining budget (> 5s) and timeout returns unknown/lost_channel
    let observedEvalTimeout = 0;
    page.evaluateHook = async (_expr, timeoutMs) => {
      observedEvalTimeout = timeoutMs;
      return { ok: false, reason: "expired" };
    };
    const evalTimeoutRes = await manager.handleTabRequest({
      id: "p1-eval-timeout",
      threadKey: "env:t1",
      budgetMs: 12_000,
      request: { op: "evaluate", tabRef, expression: "while(true){}" },
    });
    expect(observedEvalTimeout).toBe(12_000);
    expect(evalTimeoutRes.outcome).toEqual({ kind: "unknown", reason: "lost_channel" });
    page.evaluateHook = null;
    await manager.handleTabRequest({ id: "p1-obs-3", threadKey: "env:t1", request: { op: "observe", tabRef } });

    // history: same-document pushState updates history; goBack returning false + URL change succeeds;
    // goBack returning false with unchanged URL returns unknown/lost_channel (never refused)
    page.emitNav("https://example.test/spa-step-2");
    page.goBackHook = () => {
      page.currentUrl = "https://example.test/start";
      return false;
    };
    const spaBack = await manager.handleTabRequest({
      id: "p1-spa-back",
      threadKey: "env:t1",
      request: { op: "history", tabRef, direction: "back" },
    });
    expect(spaBack.outcome).toEqual({
      kind: "ok",
      receipt: { kind: "dispatched", requestId: "p1-spa-back" },
      value: { _verification: { verdict: "confirmed", evidence: ["observed:url_changed"] } },
    });

    page.emitNav("https://example.test/spa-step-3");
    page.goBackHook = () => false; // URL does not change after dispatch
    const stuckBack = await manager.handleTabRequest({
      id: "p1-stuck-back",
      threadKey: "env:t1",
      request: { op: "history", tabRef, direction: "back" },
    });
    expect(stuckBack.outcome).toEqual({ kind: "unknown", reason: "lost_channel" });

    await manager.shutdown();
  });

  it("P2-1: scopes receipt ledger per thread without cross-thread leakage or eviction", async () => {
    const { manager } = createManager();
    const openA = await manager.handleTabRequest({
      id: "shared-req-1",
      threadKey: "env:threadA",
      request: { op: "open", url: "https://example.test/a" },
    });
    expect(openA.outcome.kind).toBe("ok");

    // Cross-thread receipt lookup returns unknown/not_in_ledger
    const crossReceipt = await manager.handleTabRequest({
      id: "rcpt-cross",
      threadKey: "env:threadB",
      request: { op: "receipt", requestId: "shared-req-1" },
    });
    expect(crossReceipt.outcome).toEqual({ kind: "unknown", reason: "not_in_ledger" });

    // Same requestId on thread B executes independently without request_id_reused
    const openB = await manager.handleTabRequest({
      id: "shared-req-1",
      threadKey: "env:threadB",
      request: { op: "open", url: "https://example.test/b" },
    });
    expect(openB.outcome.kind).toBe("ok");

    // Thread A's receipt still returns Thread A's outcome
    const ownReceiptA = await manager.handleTabRequest({
      id: "rcpt-a",
      threadKey: "env:threadA",
      request: { op: "receipt", requestId: "shared-req-1" },
    });
    expect(ownReceiptA.outcome).toEqual(openA.outcome);

    // Filling Thread A's bounded ledger does not evict Thread B's entries
    const ledger = new ThreadReceiptLedger({ maxEntriesPerThread: 3 });
    ledger.record("env:threadB", "b-1", "fp-b", { kind: "ok", receipt: { kind: "dispatched", requestId: "b-1" } });
    for (let i = 1; i <= 6; i += 1) {
      ledger.record("env:threadA", `a-${i}`, `fp-a-${i}`, { kind: "ok", receipt: { kind: "dispatched", requestId: `a-${i}` } });
    }
    expect(ledger.lookupReceipt("env:threadA", "a-1")).toEqual({ kind: "unknown", reason: "not_in_ledger" });
    expect(ledger.lookupReceipt("env:threadA", "a-6").kind).toBe("ok");
    expect(ledger.lookupReceipt("env:threadB", "b-1").kind).toBe("ok");

    await manager.shutdown();
  });

  it("P2-4: failed browser launch returns refused(unavailable), passes bounded timeout, and retries cleanly", async () => {
    const harness = createFakeBrowserHarness();
    let shouldFail = true;
    let receivedTimeout: number | undefined;
    const manager = new TabManager({
      sweepIntervalMs: 0,
      discoveryOptions: {
        executablePath: "/fake/chromium",
        existsSync: (p) => p === "/fake/chromium",
        playwrightExecutablePath: () => undefined,
      },
      browserLauncher: async (opts) => {
        receivedTimeout = opts.timeoutMs;
        if (shouldFail) throw new Error("chromium launch crashed");
        return harness.launcher(opts);
      },
    });

    const failed = await manager.handleTabRequest({
      id: "launch-fail-1",
      threadKey: "env:t1",
      budgetMs: 4200,
      request: { op: "open", url: "https://example.test/" },
    });
    expect(failed.outcome).toEqual({ kind: "refused", reason: "unavailable" });
    expect(receivedTimeout).toBeGreaterThanOrEqual(100);
    expect(receivedTimeout).toBeLessThanOrEqual(4200);

    shouldFail = false;
    const recovered = await manager.handleTabRequest({
      id: "launch-ok-2",
      threadKey: "env:t1",
      request: { op: "open", url: "https://example.test/" },
    });
    expect(recovered.outcome.kind).toBe("ok");
    await manager.shutdown();
  });

  it("P2-5: serializes concurrent ops on the same tab while allowing concurrent ops across different tabs", async () => {
    const { manager, harness } = createManager();
    const o1 = await manager.handleTabRequest({ id: "ser-o1", threadKey: "env:t1", request: { op: "open", url: "https://example.test/1" } });
    const o2 = await manager.handleTabRequest({ id: "ser-o2", threadKey: "env:t1", request: { op: "open", url: "https://example.test/2" } });
    const ref1 = o1.outcome.kind === "ok" ? o1.outcome.tabRef : undefined;
    const ref2 = o2.outcome.kind === "ok" ? o2.outcome.tabRef : undefined;
    const p1 = harness.pages[0];
    const p2 = harness.pages[1];
    expect(ref1 && ref2 && p1 && p2).toBeTruthy();
    if (!ref1 || !ref2 || !p1 || !p2) return;

    const events: string[] = [];
    let releaseFirst: (() => void) | undefined;
    let firstEntered = false;
    p1.mouseClickHook = async (x) => {
      events.push(`p1-start-${x}`);
      if (x === 10) {
        firstEntered = true;
        await new Promise<void>((resolve) => {
          releaseFirst = resolve;
        });
      }
      events.push(`p1-end-${x}`);
    };
    p2.mouseClickHook = (x) => {
      events.push(`p2-${x}`);
    };

    const op1 = manager.handleTabRequest({
      id: "ser-c1",
      threadKey: "env:t1",
      request: { op: "click", tabRef: ref1, target: { kind: "point", point: { x: 10, y: 10 } } },
    });
    const op2 = manager.handleTabRequest({
      id: "ser-c2",
      threadKey: "env:t1",
      request: { op: "click", tabRef: ref1, target: { kind: "point", point: { x: 20, y: 20 } } },
    });
    await new Promise<void>((resolve) => setTimeout(resolve, 10));
    expect(firstEntered).toBe(true);
    expect(events).toEqual(["p1-start-10"]);

    // Concurrent op on tab 2 finishes while tab 1 op1 is still blocked
    const opTab2 = await manager.handleTabRequest({
      id: "ser-t2",
      threadKey: "env:t1",
      request: { op: "click", tabRef: ref2, target: { kind: "point", point: { x: 30, y: 30 } } },
    });
    expect(opTab2.outcome.kind).toBe("ok");
    expect(events).toEqual(["p1-start-10", "p2-30"]);

    releaseFirst?.();
    const [r1, r2] = await Promise.all([op1, op2]);
    expect(r1.outcome.kind).toBe("ok");
    expect(r2.outcome.kind).toBe("ok");
    expect(events).toEqual(["p1-start-10", "p2-30", "p1-end-10", "p1-start-20", "p1-end-20"]);
    await manager.shutdown();
  });

  it("P3: enforces atomic tab cap reservation, deduplicates concurrent ensureContext, and respects keep() in sweepIdle", async () => {
    let contextCreates = 0;
    let wall = 1_000_000;
    const manager = new TabManager({
      maxTabsPerThread: 3,
      maxTabsTotal: 5,
      idleTimeoutMs: 60_000,
      sweepIntervalMs: 0,
      wallNow: () => wall,
      discoveryOptions: {
        executablePath: "/fake/chromium",
        existsSync: (p) => p === "/fake/chromium",
        playwrightExecutablePath: () => undefined,
      },
      browserLauncher: async () => ({
        async newContext(): Promise<BrowserContextLike> {
          contextCreates += 1;
          await new Promise<void>((resolve) => setTimeout(resolve, 15));
          return {
            async newPage(): Promise<PageLike> {
              await new Promise<void>((resolve) => setTimeout(resolve, 10));
              return new FakePage();
            },
            async close(): Promise<void> {
              return undefined;
            },
          };
        },
        async close(): Promise<void> {
          return undefined;
        },
        isConnected: () => true,
        onDisconnected(): void {
          return undefined;
        },
      }),
    });

    // 8 concurrent opens on thread 1 with maxTabsPerThread=3 -> 3 ok, 5 tab_limit, 1 context created
    const burstT1 = await Promise.all(
      Array.from({ length: 8 }, (_, idx) =>
        manager.handleTabRequest({
          id: `burst-t1-${idx}`,
          threadKey: "env:t1",
          request: { op: "open", url: `https://example.test/t1/${idx}` },
        }),
      ),
    );
    const okT1 = burstT1.filter((r) => r.outcome.kind === "ok");
    const limitT1 = burstT1.filter((r) => r.outcome.kind === "refused" && r.outcome.reason === "tab_limit");
    expect(okT1).toHaveLength(3);
    expect(limitT1).toHaveLength(5);
    expect(contextCreates).toBe(1);

    // 5 concurrent opens on thread 2 with maxTabsTotal=5 (3 already open) -> 2 ok, 3 tab_limit
    const burstT2 = await Promise.all(
      Array.from({ length: 5 }, (_, idx) =>
        manager.handleTabRequest({
          id: `burst-t2-${idx}`,
          threadKey: "env:t2",
          request: { op: "open", url: `https://example.test/t2/${idx}` },
        }),
      ),
    );
    expect(burstT2.filter((r) => r.outcome.kind === "ok")).toHaveLength(2);
    expect(burstT2.filter((r) => r.outcome.kind === "refused" && r.outcome.reason === "tab_limit")).toHaveLength(3);
    expect(manager.openTabCount).toBe(5);
    expect(contextCreates).toBe(2);

    // keep() protects tab from sweepIdle while unkept tabs are reaped
    const keptRef = okT1[0]?.outcome.kind === "ok" ? okT1[0].outcome.tabRef : undefined;
    expect(keptRef).toBeDefined();
    const keptRes = await manager.handleTabRequest({
      id: "keep-tab-1",
      threadKey: "env:t1",
      request: { op: "keep", tabRef: keptRef, reason: "user watching" },
    });
    expect(keptRes.outcome.kind).toBe("ok");

    wall += 120_000;
    const sweep = await manager.sweepIdle(wall);
    expect(sweep).toEqual({ closedTabs: 4, browserClosed: false });
    expect(manager.openTabCount).toBe(1);

    await manager.shutdown();
  });

  it("R2-P2-1 & R2-P2-2: scopes tabIds by helper epoch and validates upload file paths", async () => {
    const first = createManager();
    const second = createManager();
    expect(first.manager.epoch).not.toBe(second.manager.epoch);

    const open1 = await first.manager.handleTabRequest({
      id: "epoch-open-1",
      threadKey: "env:t1",
      request: { op: "open", url: "https://example.test/a" },
    });
    const open2 = await second.manager.handleTabRequest({
      id: "epoch-open-2",
      threadKey: "env:t1",
      request: { op: "open", url: "https://example.test/b" },
    });
    const ref1 = open1.outcome.kind === "ok" ? open1.outcome.tabRef : undefined;
    const ref2 = open2.outcome.kind === "ok" ? open2.outcome.tabRef : undefined;
    expect(ref1).toBeDefined();
    expect(ref2).toBeDefined();
    expect(ref1?.tabId).not.toBe(ref2?.tabId);

    // Old ref from helper generation 1 sent to respawned helper 2 is cleanly refused tab_closed
    const staleCrossRestart = await second.manager.handleTabRequest({
      id: "epoch-stale-1",
      threadKey: "env:t1",
      request: { op: "status", tabRef: ref1 },
    });
    expect(staleCrossRestart.outcome).toEqual({ kind: "refused", reason: "tab_closed" });

    // Upload rejects relative paths, nonexistent paths, and directories before touching the page
    const tmpDir = NodeFs.mkdtempSync(NodePath.join(NodeOs.tmpdir(), "goat2-bh-upload-check-"));
    try {
      const missingPath = NodePath.join(tmpDir, "does-not-exist.txt");
      for (const badFiles of [["relative.txt"], [missingPath], [tmpDir]]) {
        const res = await first.manager.handleTabRequest({
          id: `bad-upload-${badFiles[0]}`,
          threadKey: "env:t1",
          request: {
            op: "upload",
            tabRef: ref1,
            target: { kind: "selector", selector: "#file" },
            files: badFiles,
          },
        });
        expect(res.outcome).toEqual({ kind: "refused", reason: "params_not_allowed" });
      }
    } finally {
      NodeFs.rmSync(tmpDir, { recursive: true, force: true });
    }

    await first.manager.shutdown();
    await second.manager.shutdown();
  });

  it("B012: headless scroll falls back to Shadow-DOM-piercing scrollAtPoint when mouseWheel moves 0px", async () => {
    const { manager, harness } = createManager();
    const opened = await manager.handleTabRequest({
      id: "b012-open",
      threadKey: "env:t1",
      request: { op: "open", url: "https://example.test/shadow" },
    });
    const tabRef = opened.outcome.kind === "ok" ? opened.outcome.tabRef : undefined;
    const page = harness.pages[0];
    expect(tabRef).toBeDefined();
    expect(page).toBeDefined();
    if (!tabRef || !page) return;

    // Wheel moves 0px -> triggers scrollAtPoint fallback once
    let innerTop = 0;
    page.scrollOffsetsHook = async () => ({ windowX: 0, windowY: 0, innerLeft: 0, innerTop });
    page.scrollAtPointHook = async (_x, _y, _dx, dy) => {
      innerTop += dy;
      return true;
    };
    const res1 = await manager.handleTabRequest({
      id: "b012-scroll-fallback",
      threadKey: "env:t1",
      request: { op: "scroll", tabRef, target: { kind: "point", point: { x: 200, y: 150 } }, deltaY: 280 },
    });
    expect(res1.outcome.kind).toBe("ok");
    expect(page.actions).toContain("wheel:200,150,0,280");
    expect(page.actions).toContain("scrollBy:200,150,0,280");
    expect(innerTop).toBe(280);

    // When wheel already scrolled the container -> must NOT stack scrollAtPoint fallback
    page.actions.length = 0;
    let reads = 0;
    page.scrollOffsetsHook = async () => ({ windowX: 0, windowY: 0, innerLeft: 0, innerTop: reads++ === 0 ? 280 : 560 });
    const res2 = await manager.handleTabRequest({
      id: "b012-scroll-wheel-moved",
      threadKey: "env:t1",
      request: { op: "scroll", tabRef, target: { kind: "point", point: { x: 200, y: 150 } }, deltaY: 280 },
    });
    expect(res2.outcome.kind).toBe("ok");
    expect(page.actions).toContain("wheel:200,150,0,280");
    expect(page.actions.some((a) => a.startsWith("scrollBy:"))).toBe(false);

    await manager.shutdown();
  });
});
