import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { captureWithExponentialBackoff, exponentialBackoffDelayMs } from "./captureBackoff.ts";
import { buildWorkletSafeAutoAttach, isWorkletTargetType, WORKLET_SAFE_AUTO_ATTACH_FILTER } from "./cdpAutoAttach.ts";
import { clearErrorPageScriptMarker, ERROR_PAGE_SCRIPT_MARKER_KEY, installGuestNavigationSchemeGuard } from "./errorPageMarker.ts";
import { createCookieFlushScheduler, INTERACTIVE_LOGIN_COOKIE_FLUSH_DELAY_MS } from "./cookieFlushScheduler.ts";
import { importLocalStorageInIsolatedWorld } from "./automation/localStorageImport.ts";
import { dispatchVirtualClipboardPaste } from "./automation/virtualClipboardPaste.ts";
import { createBackgroundTabLifecycle } from "./backgroundTabLifecycle.ts";
import { normalizeZoomForResize, runEmulationPlan } from "./automation/AutomationEmulation.ts";
import { parseEmulateRequest } from "../screen/ScreenTabEmulate.ts";
import { buildOffMainThreadWaitExpression, waitForDomReadyOffMainThread } from "../screen/offMainThreadWait.ts";

describe("Embedded WebView stability & performance (Workstream 2a-2h)", () => {
  it("2a: offloads DOM readiness & WebView wait commands off main thread", async () => {
    const methods: string[] = [];
    const res = await waitForDomReadyOffMainThread(
      {
        send: async (method, params) => {
          methods.push(method);
          if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "F1" } } };
          if (method === "Page.createIsolatedWorld") return { executionContextId: 12 };
          assert.equal(params?.["awaitPromise"], true);
          assert.equal(params?.["contextId"], 12);
          return { result: { value: { ready: true, state: "interactive" } } };
        },
      },
      500,
    );
    assert.equal(res, "ready");
    assert.deepEqual(methods, ["Page.getFrameTree", "Page.createIsolatedWorld", "Runtime.evaluate"]);
    const selectorExpr = buildOffMainThreadWaitExpression({ kind: "selector", target: "#ready", timeoutMs: 250 });
    assert.match(selectorExpr, /MutationObserver/u);
  });

  it("2b: accepts deviceScaleFactor: 0, normalizes setZoomFactor(1) on resize, and retries Viz capture with exponential backoff", async () => {
    const parsed = parseEmulateRequest({ viewport: { width: 1280, height: 720, deviceScaleFactor: 0 } });
    assert.ok(parsed !== null && !("reset" in parsed));
    assert.equal(parsed.viewport?.deviceScaleFactor, 0);

    let zoomFactor = 1.5;
    const zoomHandle = {
      getZoomFactor: () => zoomFactor,
      setZoomFactor: (f: number) => { zoomFactor = f; },
    };
    const restoreZoom = normalizeZoomForResize(zoomHandle);
    assert.equal(zoomFactor, 1);
    restoreZoom();
    assert.equal(zoomFactor, 1.5);

    const runRes = await runEmulationPlan(
      { send: async () => ({}) },
      [{ method: "Emulation.setDeviceMetricsOverride", params: { width: 800, height: 600, deviceScaleFactor: 0, mobile: false } }],
      () => false,
      500,
      zoomHandle,
    );
    assert.equal(runRes, "ok");
    assert.equal(zoomFactor, 1);

    assert.equal(exponentialBackoffDelayMs(1, 60, 500), 60);
    assert.equal(exponentialBackoffDelayMs(2, 60, 500), 120);
    assert.equal(exponentialBackoffDelayMs(3, 60, 500), 240);
    const delays: number[] = [];
    let attempts = 0;
    const val = await captureWithExponentialBackoff(
      async () => {
        attempts += 1;
        if (attempts < 3) throw new Error("UnknownVizError");
        return "frame-ok";
      },
      {
        maxAttempts: 3,
        baseDelayMs: 50,
        maxDelayMs: 500,
        shouldRetry: () => true,
        sleep: async (ms) => { delays.push(ms); },
      },
    );
    assert.equal(val, "frame-ok");
    assert.deepEqual(delays, [50, 100]);
  });

  it("2c: includes explicit worklet entry in Target.setAutoAttach to prevent AudioWorklet deadlock", () => {
    const params = buildWorkletSafeAutoAttach(true);
    assert.equal(params.autoAttach, true);
    assert.equal(params.flatten, true);
    assert.deepEqual(params.filter, WORKLET_SAFE_AUTO_ATTACH_FILTER);
    assert.ok(params.filter.some((entry) => entry.type === "worklet" && entry.exclude === true));
    assert.equal(isWorkletTargetType("worklet"), true);
    assert.equal(isWorkletTargetType("audio_worklet"), true);
    assert.equal(isWorkletTargetType("iframe"), false);
  });

  it("2d + 1b runtime: clears error-page script marker on did-fail-load and blocks non-web guest navigations", () => {
    const scripts: string[] = [];
    clearErrorPageScriptMarker({
      isDestroyed: () => false,
      executeJavaScriptInIsolatedWorld: async (_worldId, list) => {
        scripts.push(list[0]?.code ?? "");
      },
    });
    assert.equal(scripts.length, 1);
    assert.ok(scripts[0]?.includes(ERROR_PAGE_SCRIPT_MARKER_KEY));

    const handlers = new Map<string, (...args: unknown[]) => void>();
    const blocked: string[] = [];
    const detach = installGuestNavigationSchemeGuard(
      {
        on: (ev, fn) => { handlers.set(ev, fn as (...args: unknown[]) => void); },
        off: (ev) => { handlers.delete(ev); },
      },
      { onBlocked: (_kind, url) => blocked.push(url) },
    );
    let prevented = false;
    handlers.get("will-navigate")?.({ preventDefault: () => { prevented = true; } }, "file:///etc/passwd");
    assert.equal(prevented, true);
    assert.deepEqual(blocked, ["file:///etc/passwd"]);
    let allowedPrevented = false;
    handlers.get("will-navigate")?.({ preventDefault: () => { allowedPrevented = true; } }, "https://example.com");
    assert.equal(allowedPrevented, false);
    detach();
  });

  it("2e: imports localStorage strictly inside an isolated world with exact origin validation", async () => {
    const calls: Array<{ method: string; params: Record<string, unknown> | undefined }> = [];
    const result = await importLocalStorageInIsolatedWorld(
      {
        send: async (method, params) => {
          calls.push({ method, params });
          if (method === "Page.getFrameTree") return { frameTree: { frame: { id: "F1" } } };
          if (method === "Page.createIsolatedWorld") return { executionContextId: 77 };
          if (method === "Runtime.evaluate") return { result: { value: { ok: true, imported: 2, origin: "https://app.example" } } };
          return {};
        },
      },
      {
        expectedOrigin: "https://app.example/dashboard",
        entries: [{ key: "theme", value: "dark" }, { key: "lang", value: "en" }],
      },
    );
    assert.deepEqual(result, { imported: 2, origin: "https://app.example" });
    assert.equal(calls[1]?.method, "Page.createIsolatedWorld");
    assert.equal(calls[2]?.params?.["contextId"], 77);

    await assert.rejects(
      () =>
        importLocalStorageInIsolatedWorld(
          { send: async () => ({}) },
          { expectedOrigin: "file:///etc/passwd", entries: [{ key: "a", value: "b" }] },
        ),
      /non-web origin/i,
    );
  });

  it("2f: debounces 5s cookie flush after interactive login", async () => {
    const scheduled: Array<{ fn: () => void; ms: number }> = [];
    const flushed: string[] = [];
    const scheduler = createCookieFlushScheduler({
      flushPartition: async (p) => { flushed.push(p); },
      setTimeoutFn: (fn, ms) => {
        const entry = { fn, ms };
        scheduled.push(entry);
        return entry as unknown as ReturnType<typeof setTimeout>;
      },
      clearTimeoutFn: () => undefined,
    });
    assert.equal(INTERACTIVE_LOGIN_COOKIE_FLUSH_DELAY_MS, 5_000);
    scheduler.schedule("persist:goat2-browser-local-default");
    assert.equal(scheduled.length, 1);
    assert.equal(scheduled[0]?.ms, 5_000);
    scheduled[0]?.fn();
    assert.deepEqual(flushed, ["persist:goat2-browser-local-default"]);
    scheduler.dispose();
  });

  it("2g: dispatches Shadow DOM / OOPIF virtual clipboard paste without touching host OS clipboard", async () => {
    const routed: Array<{ method: string; frameId: string | undefined }> = [];
    const outcome = await dispatchVirtualClipboardPaste(
      {
        sendForFrame: async (method, _params, frameId) => {
          routed.push({ method, frameId });
          if (method === "Runtime.evaluate") {
            return {
              result: {
                value: {
                  dispatched: true,
                  handledByPage: false,
                  insertedFallback: false,
                  targetTag: "div",
                  inShadowDom: true,
                },
              },
            };
          }
          return {};
        },
      },
      { text: "hello shadow", html: "<b>hello shadow</b>", frameId: "oopif-frame-2" },
    );
    assert.equal(outcome.dispatched, true);
    assert.equal(outcome.inShadowDom, true);
    assert.equal(outcome.insertedFallback, true);
    assert.deepEqual(routed, [
      { method: "Runtime.evaluate", frameId: "oopif-frame-2" },
      { method: "Input.insertText", frameId: "oopif-frame-2" },
    ]);
  });

  it("2h: enforces tiered background tab lifecycle (freeze -> unload -> idle close, LRU, default mute, strict close_tab)", async () => {
    let clock = 1_000;
    const events: string[] = [];
    const mutedState = new Map<string, boolean>();
    const lifecycle = createBackgroundTabLifecycle({
      now: () => clock,
      freezeDelayMs: 10_000,
      unloadDelayMs: 60_000,
      idleCloseDelayMs: 120_000,
      maxWarmTabs: 2,
      defaultMuteBackgroundTabs: true,
      onFreeze: (id) => { events.push(`freeze:${id}`); },
      onResume: (id) => { events.push(`resume:${id}`); },
      onUnload: (id) => { events.push(`unload:${id}`); },
      onIdleClose: (id) => { events.push(`idleClose:${id}`); },
      onApplyAudioMuted: (id, muted) => { mutedState.set(id, muted); },
      onStrictClose: async (id) => { events.push(`close:${id}`); },
    });

    const bg1 = lifecycle.registerTab("bg-1", { isBackgroundOrAgent: true });
    assert.equal(bg1.audioMuted, true);
    assert.equal(mutedState.get("bg-1"), true);

    await lifecycle.activateTab("fg-1");
    lifecycle.registerTab("bg-2", { isBackgroundOrAgent: true });

    // Freeze bg-1 after 15s
    clock += 15_000;
    const s1 = await lifecycle.sweep();
    assert.ok(s1.frozen.includes("bg-1"));
    // LRU warm cap (maxWarmTabs=2) unloads excess background tab
    assert.ok(s1.unloaded.length >= 1);

    // Idle close after 130s
    clock += 120_000;
    const s2 = await lifecycle.sweep();
    assert.ok(s2.closed.includes("bg-1"));

    // Strict close_tab rejects non-existent tab and succeeds on existing tab
    const missing = await lifecycle.closeTabStrict("does-not-exist");
    assert.deepEqual(missing, { closed: false, reason: "not_found" });

    const closed = await lifecycle.closeTabStrict("fg-1");
    assert.deepEqual(closed, { closed: true, reason: "closed" });
    assert.ok(events.includes("close:fg-1"));
  });
});
