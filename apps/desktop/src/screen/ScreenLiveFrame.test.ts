import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { serveRequest } from "./ScreenRelay.ts";

const EPOCH = "0123456789abcdef0123456789abcdef";
const THREAD = "goat2-local:thread-live-frame";
const reqId = (n: number) => `${EPOCH}.host0123456789abcdef-1:${n}`;

function pngWithSize(width: number, height: number): Buffer {
  const buf = Buffer.alloc(33);
  Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]).copy(buf, 0);
  buf.writeUInt32BE(13, 8);
  buf.write("IHDR", 12, "ascii");
  buf.writeUInt32BE(width, 16);
  buf.writeUInt32BE(height, 20);
  return buf;
}

test("live_frame: fail-closed redaction, human-owner gating, byte/width caps, and zero title/URL", async () => {
  const states = new Map<string, DesktopPreviewTabState>();
  const listeners = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const emit = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const l of listeners) l(id, state);
  };
  const validJpeg = Buffer.from([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0xff, 0xd9]);
  let captureAnswer:
    | {
        readonly png: Uint8Array;
        readonly width: number;
        readonly height: number;
        readonly mimeType?: "image/png" | "image/jpeg";
      }
    | "redaction_refused"
    | "devtools_open"
    | "unavailable" = { png: validJpeg, width: 720, height: 450, mimeType: "image/jpeg" };
  let lastCaptureOpts: Record<string, unknown> | undefined;
  let runtimeId = "";
  const ports = createAutomationPorts({
    epoch: EPOCH,
    renderer: {
      open({ threadKey, tabId, url }) {
        runtimeId = runtimeTabIdFor(threadKey, tabId)!;
        emit(runtimeId, {
          tabId: runtimeId,
          webContentsId: 707,
          navStatus: { kind: "Success", url, title: "Private Dashboard Title" },
          canGoBack: false,
          canGoForward: false,
          zoomFactor: 1,
          pictureInPicture: false,
          colorScheme: "system",
          audioMuted: false,
          audible: false,
          controller: "agent",
          capturing: false,
          updatedAt: "2026-12-06T00:00:00.000Z",
        });
        return true;
      },
      close() {
        return true;
      },
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (listener) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      cdp: async () => ({
        send: async () => ({}),
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        devtoolsOpen: () => false,
      }),
      observeSources: async () => "unavailable",
      captureRedactedPng: async (_id, opts) => {
        lastCaptureOpts = opts as Record<string, unknown> | undefined;
        return captureAnswer;
      },
    },
  });
  const port = ports.portFor(THREAD);
  const opened = await serveRequest(
    port,
    reqId(500),
    { op: "open", url: "https://private.example/secret" },
    60_000,
    () => 0,
  );
  assert.equal(opened.kind, "ok");
  const ref = opened.tabRef!;

  // 1. Returns redacted JPEG with bounded maxWidth/maxBytes and ZERO title/URL fields.
  const ok = await serveRequest(
    port,
    reqId(501),
    { op: "live_frame", tabRef: ref, maxWidth: 720, quality: 65 },
    60_000,
    () => 0,
  );
  assert.equal(ok.kind, "ok");
  assert.equal(lastCaptureOpts?.["format"], "jpeg");
  assert.equal(lastCaptureOpts?.["maxWidth"], 720);
  assert.equal(lastCaptureOpts?.["quality"], 65);
  assert.equal(lastCaptureOpts?.["maxBytes"], 256 * 1024);
  const val = ok.value as Record<string, unknown>;
  assert.equal(val["mimeType"], "image/jpeg");
  assert.equal(val["width"], 720);
  assert.equal(val["height"], 450);
  assert.equal("url" in val, false);
  assert.equal("title" in val, false);

  // 2. Redaction failure and DevTools attachment fail closed.
  captureAnswer = "redaction_refused";
  assert.deepEqual(
    await serveRequest(port, reqId(502), { op: "live_frame", tabRef: ref }, 60_000, () => 0),
    { kind: "refused", reason: "redaction_refused" },
  );
  captureAnswer = "devtools_open";
  assert.deepEqual(
    await serveRequest(port, reqId(503), { op: "live_frame", tabRef: ref }, 60_000, () => 0),
    { kind: "refused", reason: "devtools_open" },
  );

  // 3. Oversized JPEG (> 256 KiB) and non-JPEG bytes fail closed.
  const huge = Buffer.alloc(256 * 1024 + 1, 0xaa);
  huge[0] = 0xff;
  huge[1] = 0xd8;
  captureAnswer = { png: huge, width: 720, height: 450, mimeType: "image/jpeg" };
  assert.deepEqual(
    await serveRequest(port, reqId(504), { op: "live_frame", tabRef: ref }, 60_000, () => 0),
    { kind: "refused", reason: "image_too_large" },
  );
  captureAnswer = { png: pngWithSize(720, 450), width: 720, height: 450, mimeType: "image/png" };
  assert.deepEqual(
    await serveRequest(port, reqId(505), { op: "live_frame", tabRef: ref }, 60_000, () => 0),
    { kind: "refused", reason: "unavailable" },
  );

  // 4. Local desktop human control refuses user_in_control unless allowHumanOwner === true.
  captureAnswer = { png: validJpeg, width: 720, height: 450, mimeType: "image/jpeg" };
  emit(runtimeId, { ...states.get(runtimeId)!, controller: "human" });
  assert.deepEqual(
    await serveRequest(port, reqId(506), { op: "live_frame", tabRef: ref }, 60_000, () => 0),
    { kind: "refused", reason: "user_in_control" },
  );
  const allowedHuman = await serveRequest(
    port,
    reqId(507),
    { op: "live_frame", tabRef: ref, allowHumanOwner: true },
    60_000,
    () => 0,
  );
  assert.equal(allowedHuman.kind, "ok");

  // 5. Out-of-bounds params refused.
  assert.deepEqual(
    await serveRequest(port, reqId(508), { op: "live_frame", tabRef: ref, maxWidth: 1000 }, 60_000, () => 0),
    { kind: "refused", reason: "params_not_allowed" },
  );
  assert.deepEqual(
    await serveRequest(port, reqId(509), { op: "live_frame", tabRef: ref, quality: 0 }, 60_000, () => 0),
    { kind: "refused", reason: "params_not_allowed" },
  );

  ports.destroy();
});
