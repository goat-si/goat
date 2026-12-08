// Unit tests for AnnotationCapture: picker lifecycle, guest IPC sanitization/redaction,
// redacted cropped screenshot capture, fail-closed redaction refusal, and cleanup on navigation/close/destroy.
import assert from "node:assert/strict";
import { describe, it, mock } from "node:test";
import { sanitizeHtmlPreview } from "./AnnotationCapture.ts";
import {
  ANNOTATION_CAPTURED_CHANNEL,
  ANNOTATION_SEND_ENABLED_CHANNEL,
  ANNOTATION_THEME_CHANNEL,
  CANCEL_PICK_CHANNEL,
  ELEMENT_PICKED_CHANNEL,
  START_PICK_CHANNEL,
} from "./GuestProtocol.ts";
import { createPreviewManager } from "./Manager.ts";
import type {
  DesktopPreviewAnnotationCapturedEvent,
  DesktopPreviewPickStateEvent,
} from "./previewContracts.ts";
import type { PreviewPort } from "./previewPort.ts";
import { makeCaptureGuest, makeFakeCdp, pngImage, TOP_FRAME } from "../test-fixtures/captureTestkit.ts";
import { calls, flush, makeSourcePng } from "../test-fixtures/previewTestkit.ts";

// The capture runs over many awaited CDP commands; wait for its event instead of a fixed number of turns.
const settleUntil = async (done: () => boolean, turns = 2_000) => {
  for (let turn = 0; turn < turns && !done(); turn++) await Promise.resolve();
  await flush();
};

const makeGuestHarness = (options?: {
  readonly id?: number;
  readonly url?: string;
  readonly capturePage?: (rect?: unknown) => Promise<{ toPNG(): Uint8Array }>;
  readonly cdp?: ReturnType<typeof makeFakeCdp>;
  readonly host?: unknown;
}) => {
  const eventListeners = new Map<string, Set<(...args: unknown[]) => void>>();
  const ipcListeners = new Map<string, Set<(...args: unknown[]) => void>>();
  const captureRects: unknown[] = [];
  const samplePng = makeSourcePng(120, 48);
  const base = makeCaptureGuest({
    id: options?.id ?? 42,
    ...(options?.cdp ? { cdp: options.cdp } : {}),
    ...(options?.host ? { host: options.host } : {}),
    capturePage: async (...args: unknown[]) => {
      captureRects.push(args[0]);
      if (options?.capturePage) return options.capturePage(args[0]);
      return pngImage(samplePng);
    },
  });
  let destroyed = false;
  const add = (map: Map<string, Set<(...args: unknown[]) => void>>, key: string, fn: (...args: unknown[]) => void) => {
    const set = map.get(key) ?? new Set();
    set.add(fn);
    map.set(key, set);
  };
  const remove = (map: Map<string, Set<(...args: unknown[]) => void>>, key: string, fn: (...args: unknown[]) => void) => {
    map.get(key)?.delete(fn);
  };
  const wc = Object.assign(base.wc, {
    ...(options?.url !== undefined ? { getURL: () => options.url! } : {}),
    isDestroyed: () => destroyed,
    on: mock.fn((event: string, fn: (...args: unknown[]) => void) => add(eventListeners, event, fn)),
    once: mock.fn((event: string, fn: (...args: unknown[]) => void) => {
      const wrapped = (...args: unknown[]) => {
        remove(eventListeners, event, wrapped);
        fn(...args);
      };
      add(eventListeners, event, wrapped);
    }),
    off: mock.fn((event: string, fn: (...args: unknown[]) => void) => remove(eventListeners, event, fn)),
    ipc: {
      on: mock.fn((channel: string, fn: (...args: unknown[]) => void) => add(ipcListeners, channel, fn)),
      off: mock.fn((channel: string, fn: (...args: unknown[]) => void) => remove(ipcListeners, channel, fn)),
    },
  });
  return {
    wc,
    cdp: base.cdp,
    samplePng,
    captureRects,
    emitEvent: (event: string, ...args: unknown[]) => {
      for (const fn of [...(eventListeners.get(event) ?? [])]) fn(...args);
    },
    emitIpc: (channel: string, event: unknown, payload?: unknown) => {
      for (const fn of [...(ipcListeners.get(channel) ?? [])]) fn(event, payload);
    },
    destroy: () => {
      destroyed = true;
      for (const fn of [...(eventListeners.get("destroyed") ?? [])]) fn();
    },
  };
};

const makeManager = () => {
  const logs: string[] = [];
  let fromId: (id: number) => unknown = () => null;
  const port: PreviewPort = {
    fromId: (id) => fromId(id) as Electron.WebContents | null,
    platform: "darwin",
    now: () => Date.UTC(2026, 11, 2, 14, 30),
    setTimeout: (cb, ms) => setTimeout(cb, ms),
    clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
    log: (line) => logs.push(line),
  };
  const manager = createPreviewManager(port);
  return {
    manager,
    logs,
    setFromId: (fn: (id: number) => unknown) => {
      fromId = fn;
    },
  };
};

describe("AnnotationCapture", () => {
  it("starts and cancels picking, forwards theme and sendEnabled, and captures redacted cropped screenshot", async () => {
    const kit = makeManager();
    const guest = makeGuestHarness();
    kit.setFromId((id) => (id === guest.wc.id ? guest.wc : null));
    await kit.manager.createTab("tab_1");
    await kit.manager.registerWebview("tab_1", guest.wc.id);
    await flush();

    const pickStates: DesktopPreviewPickStateEvent[] = [];
    const captured: DesktopPreviewAnnotationCapturedEvent[] = [];
    kit.manager.subscribePickState((event) => pickStates.push(event));
    kit.manager.subscribeAnnotationCaptured((event) => captured.push(event));

    await kit.manager.startPick("tab_1", { theme: "dark", sendEnabled: true });
    assert.equal(kit.manager.isPicking("tab_1"), true);
    assert.deepEqual(pickStates, [{ tabId: "tab_1", active: true }]);
    assert.deepEqual(calls(guest.wc.send), [
      [ANNOTATION_THEME_CHANNEL, "dark"],
      [ANNOTATION_SEND_ENABLED_CHANNEL, true],
      [START_PICK_CHANNEL, { theme: "dark", sendEnabled: true }],
    ]);

    // Guest submits annotation with sensitive input value & token that must be sanitized.
    guest.emitIpc(
      ANNOTATION_CAPTURED_CHANNEL,
      { senderFrame: guest.wc.mainFrame },
      {
        submission: "attach",
        comment: "Fix spacing near ghp_123456789012345678901234567890123456",
        rect: { x: 40, y: 60, width: 100, height: 30 },
        element: {
          pageUrl: "https://example.com/login",
          pageTitle: "Login",
          tagName: "FORM",
          selector: "#login-form",
          htmlPreview: '<form id="login-form"><input type="password" value="hunter2"></form>',
          styles: "display: flex;\ncolor: red;",
          pickedAt: "2026-12-02T14:30:00.000Z",
        },
      },
    );

    await settleUntil(() => captured.length === 1);
    assert.equal(kit.manager.isPicking("tab_1"), false);
    assert.deepEqual(pickStates, [
      { tabId: "tab_1", active: true },
      { tabId: "tab_1", active: false },
    ]);
    assert.equal(captured.length, 1);
    const event = captured[0]!;
    assert.equal(event.tabId, "tab_1");
    assert.equal(event.submission, "attach");
    assert.equal(event.screenshotFailed, undefined);
    assert.ok(event.annotation.screenshot !== null);
    assert.match(event.annotation.screenshot.dataUrl, /^data:image\/png;base64,/u);
    assert.equal(event.annotation.screenshot.width, 120);
    assert.equal(event.annotation.screenshot.height, 48);
    // Cropped around rect with 16px padding.
    assert.deepEqual(guest.captureRects.at(-1), { x: 24, y: 44, width: 132, height: 62 });
    // Password and GitHub PAT token are redacted.
    const el = event.annotation.elements[0]!.element;
    assert.equal(el.tagName, "form");
    assert.ok(!el.htmlPreview.includes("hunter2"));
    assert.ok(!event.annotation.comment.includes("ghp_123456789012345678901234567890123456"));

    await kit.manager.destroy();
  });

  it("fails closed without leaking unredacted pixels when control session is missing or redaction refuses", async () => {
    const kit = makeManager();
    // Redaction verification fails in top frame -> must refuse pixels cleanly.
    const cdp = makeFakeCdp({
      frames: [{ ...TOP_FRAME, verify: [{ ok: false, forced: 0, failures: 1 }] }],
    });
    const guest = makeGuestHarness({ cdp });
    kit.setFromId((id) => (id === guest.wc.id ? guest.wc : null));
    await kit.manager.createTab("tab_redaction");
    await kit.manager.registerWebview("tab_redaction", guest.wc.id);
    await flush();

    const captured: DesktopPreviewAnnotationCapturedEvent[] = [];
    kit.manager.subscribeAnnotationCaptured((event) => captured.push(event));

    await kit.manager.startPick("tab_redaction");
    guest.emitIpc(
      ELEMENT_PICKED_CHANNEL,
      { senderFrame: guest.wc.mainFrame },
      {
        rect: { x: 10, y: 10, width: 80, height: 24 },
        element: {
          pageUrl: "https://example.com/secret",
          pageTitle: "Secrets",
          tagName: "button",
          selector: "button.save",
          htmlPreview: "<button>Save</button>",
          styles: "",
        },
      },
    );

    await settleUntil(() => captured.length === 1);
    assert.equal(captured.length, 1);
    assert.equal(captured[0]!.annotation.screenshot, null);
    assert.equal(captured[0]!.screenshotFailed, true);
    // capturePage was never called because redaction.verify failed first.
    assert.equal(calls(guest.wc.capturePage).length, 0);

    await kit.manager.destroy();
  });

  it("cancels picker automatically on navigation, guest Escape, webContents destroy, and tab close", async () => {
    const kit = makeManager();
    const guest = makeGuestHarness();
    kit.setFromId((id) => (id === guest.wc.id ? guest.wc : null));
    await kit.manager.createTab("tab_nav");
    await kit.manager.registerWebview("tab_nav", guest.wc.id);
    await flush();

    const states: boolean[] = [];
    kit.manager.subscribePickState((event) => {
      if (event.tabId === "tab_nav") states.push(event.active);
    });

    // 1. Main-frame navigation cancels picking and notifies guest.
    await kit.manager.startPick("tab_nav");
    guest.emitEvent("did-start-navigation", { isMainFrame: true, isSameDocument: false });
    assert.equal(kit.manager.isPicking("tab_nav"), false);
    assert.deepEqual(states, [true, false]);

    // 2. Guest Escape (CANCEL_PICK_CHANNEL) cancels picking.
    await kit.manager.startPick("tab_nav");
    guest.emitIpc(CANCEL_PICK_CHANNEL, { senderFrame: guest.wc.mainFrame });
    assert.equal(kit.manager.isPicking("tab_nav"), false);
    assert.deepEqual(states, [true, false, true, false]);

    // 3. closeTab cancels picking and sends CANCEL_PICK_CHANNEL to guest.
    await kit.manager.startPick("tab_nav");
    await kit.manager.closeTab("tab_nav");
    assert.equal(kit.manager.isPicking("tab_nav"), false);
    assert.deepEqual(states, [true, false, true, false, true, false]);
    assert.ok(calls(guest.wc.send).some((args) => args[0] === CANCEL_PICK_CHANNEL));

    // 4. Destroyed webContents cancels picking cleanly.
    const guest2 = makeGuestHarness({ id: 99 });
    kit.setFromId((id) => (id === guest2.wc.id ? guest2.wc : null));
    await kit.manager.createTab("tab_destroy");
    await kit.manager.registerWebview("tab_destroy", guest2.wc.id);
    await flush();
    await kit.manager.startPick("tab_destroy");
    assert.equal(kit.manager.isPicking("tab_destroy"), true);
    guest2.destroy();
    assert.equal(kit.manager.isPicking("tab_destroy"), false);

    await kit.manager.destroy();
  });

  it("supports direct programmatic captureElementAnnotation and clamps oversized HTML previews", async () => {
    const kit = makeManager();
    const guest = makeGuestHarness();
    kit.setFromId((id) => (id === guest.wc.id ? guest.wc : null));
    await kit.manager.createTab("tab_direct");
    await kit.manager.registerWebview("tab_direct", guest.wc.id);
    await flush();

    const longHtml = `<div>${"x".repeat(5000)}</div>`;
    assert.equal(sanitizeHtmlPreview(longHtml).length, 4000);

    const event = await kit.manager.captureElementAnnotation("tab_direct", {
      rect: { x: 0, y: 0, width: 100, height: 50 },
      comment: "Check header layout",
      element: { tagName: "header", selector: "header.top", htmlPreview: "<header>Top</header>" },
    });
    assert.equal(event.tabId, "tab_direct");
    assert.equal(event.annotation.comment, "Check header layout");
    assert.equal(event.annotation.elements.length, 1);
    assert.ok(event.annotation.screenshot !== null);

    await kit.manager.destroy();
  });

  it("downgrades guest send when sendEnabled is false, prefers and redacts wc.getURL(), and clears pick on render-process-gone", async () => {
    const kit = makeManager();
    const guest = makeGuestHarness({
      url: "https://alice:topsecret@example.com/app?page=2&token=tok_live_123#access_token=jwt_abc",
    });
    kit.setFromId((id) => (id === guest.wc.id ? guest.wc : null));
    await kit.manager.createTab("tab_hardened");
    await kit.manager.registerWebview("tab_hardened", guest.wc.id);
    await flush();

    const captured: DesktopPreviewAnnotationCapturedEvent[] = [];
    kit.manager.subscribeAnnotationCaptured((event) => captured.push(event));

    await kit.manager.startPick("tab_hardened", { theme: "light", sendEnabled: false });
    guest.emitIpc(
      ANNOTATION_CAPTURED_CHANNEL,
      { senderFrame: guest.wc.mainFrame },
      {
        submission: "send",
        comment: "Inspect button",
        rect: { x: 10, y: 10, width: 60, height: 24 },
        element: {
          pageUrl: "https://spoofed.evil.test/",
          tagName: "button",
          selector: "button.ok",
          htmlPreview: "<button>OK</button>",
          styles: "",
        },
      },
    );

    await settleUntil(() => captured.length === 1);
    assert.equal(captured.length, 1);
    assert.equal(captured[0]!.submission, "attach");
    const pageUrl = captured[0]!.annotation.pageUrl;
    assert.ok(pageUrl.startsWith("https://example.com/app"));
    assert.ok(!pageUrl.includes("spoofed.evil.test"));
    assert.ok(!pageUrl.includes("alice"));
    assert.ok(!pageUrl.includes("topsecret"));
    assert.ok(!pageUrl.includes("tok_live_123"));
    assert.ok(!pageUrl.includes("jwt_abc"));
    assert.ok(pageUrl.includes("page=2"));

    // render-process-gone clears active pick state cleanly.
    await kit.manager.startPick("tab_hardened", { theme: "dark", sendEnabled: false });
    assert.equal(kit.manager.isPicking("tab_hardened"), true);
    guest.emitEvent("render-process-gone", {});
    assert.equal(kit.manager.isPicking("tab_hardened"), false);

    await kit.manager.destroy();
  });
});
