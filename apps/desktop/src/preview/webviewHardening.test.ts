import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { buildWorkletSafeAutoAttach, isWorkletTargetType, WORKLET_SAFE_AUTO_ATTACH_FILTER } from "./cdpAutoAttach.ts";
import { clearErrorPageScriptMarker, ERROR_PAGE_SCRIPT_MARKER_KEY, installGuestNavigationSchemeGuard } from "./errorPageMarker.ts";
import { importLocalStorageInIsolatedWorld } from "./automation/localStorageImport.ts";

describe("Embedded WebView security guards", () => {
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
});
