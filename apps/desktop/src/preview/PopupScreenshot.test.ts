// Regression tests for managed popup (:popup:<n>) screenshots, Retina CDP region crops,
// and sanitized redaction diagnostics (kept separate from Screencast.test.ts to respect 1000-line budget).
import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { createPreviewManager } from "./Manager.ts";
import { runtimeTabIdFor } from "./automation/AutomationPorts.ts";
import type { PreviewPort } from "./previewPort.ts";
import {
  makeArtifactPort,
  makeCaptureGuest,
  makeFakeCdp,
  pngImage,
  TOP_FRAME,
} from "../test-fixtures/captureTestkit.ts";
import { calls, flush } from "../test-fixtures/previewTestkit.ts";

// Agent opens re-check DNS (Manager.ts egress.dnsCheck); a fixed public answer keeps these tests off the host resolver,
// which may hand back a fake-IP proxy address (198.18.0.0/15) that the egress guard rightly refuses.
const PUBLIC_DNS_EGRESS = { lookup: async () => [{ address: "93.184.216.34", family: 4 as const }] };

const makePngHeader = (width: number, height: number): Buffer => {
  const buf = Buffer.alloc(33);
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]).copy(buf, 0);
  buf.writeUInt32BE(13, 8);
  buf.write("IHDR", 12, "ascii");
  buf.writeUInt32BE(width, 16);
  buf.writeUInt32BE(height, 20);
  return buf;
};
const makeJpegHeader = (width: number, height: number): Buffer => {
  const buf = Buffer.alloc(20);
  buf[0] = 0xff;
  buf[1] = 0xd8;
  buf[2] = 0xff;
  buf[3] = 0xc0;
  buf.writeUInt16BE(11, 4);
  buf[6] = 8;
  buf.writeUInt16BE(height, 7);
  buf.writeUInt16BE(width, 9);
  buf[18] = 0xff;
  buf[19] = 0xd9;
  return buf;
};

const makeManager = () => {
  const logs: string[] = [];
  const byId = new Map<number, Electron.WebContents>();
  const croppedRects: Electron.Rectangle[] = [];
  const makeNative = (width: number, height: number, pngBytes: Uint8Array = makePngHeader(width, height)) => ({
    isEmpty: () => false,
    toPNG: () => pngBytes,
    toJPEG: () => makeJpegHeader(width, height),
    getSize: () => ({ width, height }),
    crop: (rect: Electron.Rectangle) => {
      croppedRects.push(rect);
      return makeNative(rect.width, rect.height);
    },
    resize: ({ width: w, height: h }: { width?: number; height?: number }) => makeNative(w ?? width, h ?? height),
  });
  const port: PreviewPort = {
    fromId: (id) => byId.get(id) ?? null,
    platform: "darwin",
    now: () => Date.UTC(2026, 10, 29, 12),
    setTimeout,
    clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
    log: (line) => logs.push(line),
    imageFromBuffer: (buf) => {
      const view = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
      return makeNative(view.getUint32(16, false), view.getUint32(20, false), buf);
    },
  };
  const manager = createPreviewManager(port, { artifacts: makeArtifactPort(), egress: PUBLIC_DNS_EGRESS });
  const add = (guest: ReturnType<typeof makeCaptureGuest>) => {
    byId.set(guest.wc.id, guest.wc as unknown as Electron.WebContents);
  };
  async function open(guest: ReturnType<typeof makeCaptureGuest>) {
    add(guest);
    const autoPort = manager.automation.portFor("goat2-local:thread-popup-cap");
    manager.subscribeAgentTabRequests((req) => {
      if (req.action !== "open") return;
      const runtime = runtimeTabIdFor(req.threadKey, req.tabId)!;
      void manager.createTab(runtime).then(() => manager.registerWebview(runtime, guest.wc.id));
    });
    const ref = await autoPort.openAgentTab({ requestId: `${autoPort.epoch}.c:1`, url: "https://example.com" });
    assert.ok("tabId" in ref);
    await flush();
    return { autoPort, ref };
  }
  return { manager, add, open, makeNative, croppedRects, logs };
};

describe("Preview managed popup screenshots and redaction diagnostics", () => {
  it("maps no-control-session with DevTools open to devtools_open and logs sanitized redaction metadata", async () => {
    const kit = makeManager();
    let devToolsOpened = false;
    const cdpBadVerify = makeFakeCdp({
      frames: [
        {
          ...TOP_FRAME,
          verify: [
            { ok: true, forced: 0, failures: 0 },
            { ok: false, forced: 1, failures: 1 },
          ],
        },
      ],
    });
    const guest = makeCaptureGuest({
      id: 54,
      cdp: cdpBadVerify,
      capturePage: async () => pngImage(Buffer.from("png")),
    });
    Object.assign(guest.wc, {
      getURL: () => "https://secret.example.com/private?token=super_secret_token_value",
      isDevToolsOpened: () => devToolsOpened,
    });
    const { autoPort, ref } = await kit.open(guest);

    const refused = await autoPort.capturePng(ref);
    assert.equal("kind" in refused && refused.kind, "refused");
    if ("kind" in refused) assert.equal(refused.reason, "redaction_refused");
    const redactionLog = kit.logs.find((line) => line.includes("verification-mismatch"));
    assert.ok(redactionLog, `expected sanitized redaction log, got: ${JSON.stringify(kit.logs)}`);
    assert.equal(redactionLog.includes("super_secret_token_value"), false, "diagnostic log must never include URLs or secrets");

    const detachAndOpenDevTools = () => {
      devToolsOpened = true;
      kit.manager.controlSession(54)?.close();
    };
    guest.wc.setBackgroundThrottling.mock.mockImplementationOnce(() => {
      detachAndOpenDevTools();
      const detachListeners = calls(cdpBadVerify.debuggee.on)
        .filter(([ev]) => ev === "detach")
        .map(([, fn]) => fn as () => void);
      for (const fn of detachListeners) fn();
    });
    devToolsOpened = false;
    const dtRes = await autoPort.capturePng(ref);
    assert.equal("kind" in dtRes && dtRes.kind, "refused");
    if ("kind" in dtRes) assert.equal(dtRes.reason, "devtools_open");

    autoPort.dispose();
    await kit.manager.destroy();
  });
});
