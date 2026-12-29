// Security guards for AnnotationCapture: fail-closed redaction, secret scrubbing, and URL trust/redaction.
import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { describe, it } from "node:test";
import {
  ANNOTATION_CAPTURED_CHANNEL,
  ELEMENT_PICKED_CHANNEL,
} from "./GuestProtocol.ts";
import { createPreviewManager } from "./Manager.ts";
import type { DesktopPreviewAnnotationCapturedEvent } from "./previewContracts.ts";
import { makeCaptureGuest, makeFakeCdp, pngImage, TOP_FRAME } from "../test-fixtures/captureTestkit.ts";
import { calls, flush, makeSourcePng } from "../test-fixtures/previewTestkit.ts";

const settleUntil = async (done: () => boolean, turns = 2_000) => {
  for (let turn = 0; turn < turns && !done(); turn++) await Promise.resolve();
  await flush();
};

const makeGuestHarness = (options?: {
  readonly id?: number;
  readonly url?: string;
  readonly cdp?: ReturnType<typeof makeFakeCdp>;
}) => {
  const events = new EventEmitter();
  const ipc = new EventEmitter();
  const samplePng = makeSourcePng(120, 48);
  const base = makeCaptureGuest({
    id: options?.id ?? 42,
    ...(options?.cdp ? { cdp: options.cdp } : {}),
    capturePage: async () => pngImage(samplePng),
  });
  let destroyed = false;
  const wc = Object.assign(base.wc, {
    ...(options?.url !== undefined ? { getURL: () => options.url! } : {}),
    isDestroyed: () => destroyed,
    on: events.on.bind(events),
    once: events.once.bind(events),
    off: events.off.bind(events),
    ipc,
  });
  return { wc, emitIpc: ipc.emit.bind(ipc) };
};

async function registerPicker(tabId: string, options?: Parameters<typeof makeGuestHarness>[0]) {
  const guest = makeGuestHarness(options);
  const manager = createPreviewManager({
    fromId: (id) => id === guest.wc.id ? guest.wc as unknown as Electron.WebContents : null,
    platform: "darwin",
    now: () => Date.UTC(2026, 11, 2, 14, 30),
    setTimeout,
    clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
    log: () => undefined,
  });
  await manager.createTab(tabId);
  await manager.registerWebview(tabId, guest.wc.id);
  await flush();
  const captured: DesktopPreviewAnnotationCapturedEvent[] = [];
  manager.subscribeAnnotationCaptured((event) => captured.push(event));
  return { manager, guest, captured };
}

describe("AnnotationCapture security", () => {
  it("fails closed without leaking unredacted pixels when redaction refuses", async () => {
    const { manager, guest, captured } = await registerPicker("tab_redaction", {
      cdp: makeFakeCdp({ frames: [{ ...TOP_FRAME, verify: [{ ok: false, forced: 0, failures: 1 }] }] }),
    });
    await manager.startPick("tab_redaction");
    guest.emitIpc(ELEMENT_PICKED_CHANNEL, { senderFrame: guest.wc.mainFrame }, {
      rect: { x: 10, y: 10, width: 80, height: 24 },
      element: { pageUrl: "https://example.com/secret", pageTitle: "Secrets", tagName: "button", selector: "button.save", htmlPreview: "<button>Save</button>", styles: "" },
    });
    await settleUntil(() => captured.length === 1);
    assert.equal(captured[0]!.annotation.screenshot, null);
    assert.equal(captured[0]!.screenshotFailed, true);
    assert.equal(calls(guest.wc.capturePage).length, 0);
    await manager.destroy();
  });

  it("redacts secrets in HTML/comments, downgrades guest send when sendEnabled is false, and prefers redacted wc.getURL()", async () => {
    const { manager, guest, captured } = await registerPicker("tab_hardened", {
      url: "https://alice:topsecret@example.com/app?page=2&token=tok_live_123#access_token=jwt_abc",
    });
    await manager.startPick("tab_hardened", { theme: "light", sendEnabled: false });
    guest.emitIpc(ANNOTATION_CAPTURED_CHANNEL, { senderFrame: guest.wc.mainFrame }, {
      submission: "send",
      comment: "Fix spacing near ghp_123456789012345678901234567890123456",
      rect: { x: 10, y: 10, width: 60, height: 24 },
      element: {
        pageUrl: "https://spoofed.evil.test/",
        tagName: "FORM",
        selector: "#login-form",
        htmlPreview: '<form id="login-form"><input type="password" value="hunter2"></form>',
        styles: "",
      },
    });
    await settleUntil(() => captured.length === 1);
    const ev = captured[0]!;
    assert.equal(ev.submission, "attach");
    assert.ok(!ev.annotation.elements[0]!.element.htmlPreview.includes("hunter2"));
    assert.ok(!ev.annotation.comment.includes("ghp_123456789012345678901234567890123456"));
    assert.ok(ev.annotation.pageUrl.startsWith("https://example.com/app"));
    for (const leaked of ["spoofed.evil.test", "alice", "topsecret", "tok_live_123", "jwt_abc"]) {
      assert.ok(!ev.annotation.pageUrl.includes(leaked), leaked);
    }
    await manager.destroy();
  });
});
