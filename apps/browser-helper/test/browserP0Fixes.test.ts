import { describe, expect, it, vi } from "vitest";
import vm from "node:vm";
import { DOM_OBSERVE_SCRIPT } from "../src/domScripts.ts";
import { executeTabOp, type LiveTabHandle } from "../src/tabActions.ts";
import type { PageLike } from "../src/pageAdapter.ts";

function makeFakeTab(overrides?: Partial<LiveTabHandle>): LiveTabHandle {
  const page = {
    url: () => "https://example.test/dialog?token=secret99999",
    title: async () => {
      throw new Error("page.title() must not be called while a dialog is open");
    },
    isClosed: () => false,
    collectObservationDraft: vi.fn(async () => {
      throw new Error("collectObservationDraft must not be called while a dialog is open");
    }),
    collectDynamicSecrets: vi.fn(async () => {
      throw new Error("collectDynamicSecrets must not be called while a dialog is open");
    }),
  } as unknown as PageLike;

  return {
    ref: { threadId: "thr-1", tabId: "tab-1", generation: 1 },
    page,
    surfaceGeneration: 1,
    navPhase: "loaded",
    canGoBack: false,
    canGoForward: false,
    kept: false,
    keptReason: undefined,
    pendingDialog: null,
    logs: [],
    droppedLogs: 0,
    touch: () => undefined,
    setNavState: () => undefined,
    recordNavigation: () => undefined,
    stepHistory: () => undefined,
    setKept: () => undefined,
    clearPendingDialog: () => undefined,
    getSummary: async () => ({
      tabId: "tab-1",
      url: "https://example.test/dialog",
      title: "Cached Dialog Title",
      loading: false,
      canGoBack: false,
      canGoForward: false,
      controller: "agent",
      navPhase: "loaded",
      surfaceGeneration: 1,
      kept: false,
    }),
    ...overrides,
  };
}

describe("B1b: browser-helper observe fast-path with pendingDialog", () => {
  it("returns redacted dialog, url, title, and elements: [] immediately without running DOM_OBSERVE_SCRIPT", async () => {
    const tab = makeFakeTab({
      pendingDialog: {
        type: "prompt",
        message: "Paste key Bearer sk-proj-abcdef1234567890abcdef1234567890",
        accept: async () => undefined,
        dismiss: async () => undefined,
      },
    });
    const out = await executeTabOp({
      tab,
      op: "observe",
      requestId: "req-1",
      request: {},
      deadline: 10_000,
      monotonicNow: () => 0,
    });
    expect(out.kind).toBe("ok");
    if (out.kind === "ok") {
      const value = out.value as {
        url: string;
        title: string;
        elements: unknown[];
        dialog?: { type: string; message: string };
      };
      expect(value.elements).toEqual([]);
      expect(value.dialog?.type).toBe("prompt");
      expect(value.dialog?.message).not.toContain("sk-proj-abcdef1234567890abcdef1234567890");
      expect(value.dialog?.message).toContain("[REDACTED]");
      expect(value.url).not.toContain("secret99999");
    }
    expect(tab.page.collectObservationDraft).not.toHaveBeenCalled();
    expect(tab.page.collectDynamicSecrets).not.toHaveBeenCalled();
  });

  it("P1-1: redacts opaque session cookies echoed in dialog.message via non-blocking page.collectCookies() without touching renderer", async () => {
    const collectCookies = vi.fn(async () => [
      { name: "sid", value: "opaqueSessionVal9876543210xyz", httpOnly: true },
    ]);
    const tab = makeFakeTab({
      pendingDialog: {
        type: "confirm",
        message: "Confirm session opaqueSessionVal9876543210xyz?",
        accept: async () => undefined,
        dismiss: async () => undefined,
      },
    });
    (tab.page as unknown as { collectCookies: typeof collectCookies }).collectCookies = collectCookies;

    const out = await executeTabOp({
      tab,
      op: "observe",
      requestId: "req-cookie-dialog",
      request: {},
      deadline: 10_000,
      monotonicNow: () => 0,
    });
    expect(out.kind).toBe("ok");
    if (out.kind === "ok") {
      const value = out.value as { dialog?: { type: string; message: string }; elements: unknown[] };
      expect(value.elements).toEqual([]);
      expect(value.dialog?.type).toBe("confirm");
      expect(value.dialog?.message).not.toContain("opaqueSessionVal9876543210xyz");
      expect(value.dialog?.message).toContain("[REDACTED]");
    }
    expect(collectCookies).toHaveBeenCalledTimes(1);
    expect(tab.page.collectObservationDraft).not.toHaveBeenCalled();
    expect(tab.page.collectDynamicSecrets).not.toHaveBeenCalled();
  });
});

describe("B3: browser-helper pre-execution cookie evaluate guard", () => {
  it("refuses document.cookie and cookieStore expressions before calling page.evaluateExpression", async () => {
    const evaluateExpression = vi.fn(async () => ({ ok: true as const, value: "secret" }));
    const tab = makeFakeTab();
    (tab.page as unknown as { evaluateExpression: typeof evaluateExpression }).evaluateExpression = evaluateExpression;
    (tab.page as unknown as { mainFrameLoaderId: () => Promise<string | null> }).mainFrameLoaderId = async () => "loader-1";

    for (const expr of ["document.cookie", "document['coo' + 'kie']", "cookieStore.getAll()"]) {
      const out = await executeTabOp({
        tab,
        op: "evaluate",
        requestId: `req-${expr}`,
        request: { expression: expr },
        deadline: 10_000,
        monotonicNow: () => 0,
      });
      expect(out).toEqual({ kind: "refused", reason: "redaction_refused" });
    }
    expect(evaluateExpression).not.toHaveBeenCalled();
  });
});

describe("B4: browser-helper DOM_OBSERVE_SCRIPT maps <input type=file> to button with Choose File fallback", () => {
  it("emits role='button' and name='Choose File' for unnamed file input without exposing file path", () => {
    const fileInput = {
      tagName: "INPUT",
      childNodes: [],
      isConnected: true,
      tabIndex: 0,
      required: false,
      disabled: false,
      checked: false,
      value: "C:\\fakepath\\private.pdf",
      files: [{ name: "private.pdf" }],
      labels: [],
      parentElement: null,
      getAttribute: (name: string) => (name === "type" ? "file" : null),
      hasAttribute: (name: string) => name === "type",
      getBoundingClientRect: () => ({ left: 10, top: 20, width: 100, height: 30, right: 110, bottom: 50 }),
      closest: () => null,
    };
    let walked = false;
    const sandbox = {
      window: {
        innerWidth: 1280,
        innerHeight: 720,
        getComputedStyle: () => ({
          display: "inline-block",
          visibility: "visible",
          opacity: "1",
          cursor: "pointer",
          getPropertyValue: () => "",
        }),
      },
      document: {
        title: "Upload",
        contentType: "text/html",
        activeElement: null,
        body: fileInput,
        documentElement: fileInput,
        querySelector: () => null,
        getElementById: () => null,
        createTreeWalker: () => ({
          nextNode: () => {
            if (!walked) {
              walked = true;
              return null;
            }
            return null;
          },
        }),
      },
      location: { href: "https://example.test/upload" },
      NodeFilter: { SHOW_ELEMENT: 1 },
      globalThis: {} as Record<string, unknown>,
    };
    sandbox.globalThis = sandbox;
    const fn = vm.runInNewContext(DOM_OBSERVE_SCRIPT, sandbox) as (opts: Record<string, unknown>) => {
      elements: Array<{ role: string; name?: string; field?: { kind: string; filled: boolean } }>;
    };
    const res = fn({ maxElements: 100 });
    expect(res.elements).toHaveLength(1);
    expect(res.elements[0]?.role).toBe("button");
    expect(res.elements[0]?.field).toEqual({ kind: "file", filled: true });
    expect(res.elements[0]?.name).toBe("Choose File");
    expect(res.elements[0]?.name).not.toContain("private.pdf");
  });
});
