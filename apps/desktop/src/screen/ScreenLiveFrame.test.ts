import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import type { AutomationTabSource } from "../preview/automation/AutomationPortsContract.ts";
import { serveRequest } from "./ScreenRelay.ts";

const EPOCH = "0123456789abcdef0123456789abcdef";
const THREAD = "goat2-local:thread-live-frame";
const reqId = (n: number) => `${EPOCH}.host0123456789abcdef-1:${n}`;

const validJpeg = Buffer.from([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 0xff, 0xd9]);

type LiveAnswer = Awaited<ReturnType<NonNullable<AutomationTabSource["captureLiveJpeg"]>>>;

const tabState = (tabId: string, url: string, title = "Sign in"): DesktopPreviewTabState => ({
  tabId,
  webContentsId: 707,
  navStatus: { kind: "Success", url, title },
  canGoBack: false,
  canGoForward: false,
  zoomFactor: 1,
  pictureInPicture: false,
  colorScheme: "system",
  audioMuted: false,
  audible: false,
  controller: "agent",
  capturing: false,
  updatedAt: "2026-12-16T00:00:00.000Z",
});

/**
 * An agent thread's tab whose live frames come from captureLiveJpeg. captureRedactedPng is the agent screenshot's
 * CaptureRedaction path: it refuses like a page whose masks cannot be verified, and counts its calls.
 */
const harness = (extraTabs: Partial<AutomationTabSource> = {}) => {
  const states = new Map<string, DesktopPreviewTabState>();
  const listeners = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const emit = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const l of listeners) l(id, state);
  };
  const h = {
    runtimeId: "",
    liveAnswer: { jpeg: validJpeg, width: 720, height: 450, cssWidth: 1440, cssHeight: 900 } as LiveAnswer,
    liveOptions: [] as Array<Record<string, unknown>>,
    onLiveCapture: () => undefined as void,
    redactedCalls: 0,
    states,
    emit,
  };
  const ports = createAutomationPorts({
    epoch: EPOCH,
    renderer: {
      open({ threadKey, tabId, url }) {
        h.runtimeId = runtimeTabIdFor(threadKey, tabId)!;
        emit(h.runtimeId, tabState(h.runtimeId, url, "Private Dashboard Title"));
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
        send: async (method) => (method === "DOM.getDocument" ? { root: { nodeId: 1 } } : {}),
        onEvent: () => () => undefined,
        onDetach: () => () => undefined,
        devtoolsOpen: () => false,
      }),
      observeSources: async () => "unavailable",
      captureRedactedPng: async () => {
        h.redactedCalls += 1;
        return "redaction_refused";
      },
      captureLiveJpeg: async (_id, options) => {
        h.liveOptions.push({ ...options });
        h.onLiveCapture();
        return h.liveAnswer;
      },
      ...extraTabs,
    },
  });
  return { h, ports, port: ports.portFor(THREAD) };
};

test("live_frame: the person's JPEG without CaptureRedaction, human-owner gating, byte/width caps, zero title/URL", async () => {
  const { h, ports, port } = harness();
  const opened = await serveRequest(port, reqId(500), { op: "open", url: "https://nid.naver.com/nidlogin.login" }, 60_000, () => 0);
  assert.equal(opened.kind, "ok");
  const ref = opened.tabRef!;

  // 1. A bounded JPEG of the page with ZERO title/URL fields, taken without the screenshot's redaction.
  const ok = await serveRequest(port, reqId(501), { op: "live_frame", tabRef: ref, maxWidth: 720, quality: 65 }, 60_000, () => 0);
  assert.equal(ok.kind, "ok", JSON.stringify(ok));
  // The relay's deadline travels with the capture (it bounds the wait behind another capture too).
  assert.deepEqual(h.liveOptions.at(-1), { maxWidth: 720, quality: 65, maxBytes: 256 * 1024, deadlineAt: 60_000 });
  assert.equal(h.redactedCalls, 0, "live_frame must not run the agent screenshot's CaptureRedaction");
  const val = ok.value as Record<string, unknown>;
  assert.equal(val["mimeType"], "image/jpeg");
  assert.equal(val["width"], 720);
  assert.equal(val["height"], 450);
  assert.equal(val["viewportWidth"], 1440);
  assert.equal(val["viewportHeight"], 900);
  assert.ok(
    typeof val["capturedAt"] === "number" && val["capturedAt"] >= 1_700_000_000_000,
    `expected Unix epoch ms capturedAt, got ${String(val["capturedAt"])}`,
  );
  assert.equal("url" in val, false);
  assert.equal("title" in val, false);
  // The agent's screenshot of the same tab still goes through CaptureRedaction and fails closed.
  assert.deepEqual(await serveRequest(port, reqId(520), { op: "screenshot", tabRef: ref }, 60_000, () => 0), {
    kind: "refused",
    reason: "redaction_refused",
  });
  assert.equal(h.redactedCalls, 1);

  // 2. Capture failures are capture failures, never a privacy refusal.
  for (const [answer, reason] of [
    ["capture_timeout", "capture_timeout"],
    ["capture_surface_unavailable", "capture_surface_unavailable"],
    ["unavailable", "unavailable"],
    ["image_too_large", "image_too_large"],
    [null, "tab_closed"],
  ] as const) {
    h.liveAnswer = answer;
    assert.deepEqual(await serveRequest(port, reqId(502), { op: "live_frame", tabRef: ref }, 60_000, () => 0), { kind: "refused", reason });
  }

  // 3. Oversized JPEG (> 256 KiB) and non-JPEG bytes are refused.
  const huge = Buffer.alloc(256 * 1024 + 1, 0xaa);
  huge[0] = 0xff;
  huge[1] = 0xd8;
  h.liveAnswer = { jpeg: huge, width: 720, height: 450, cssWidth: 1440, cssHeight: 900 };
  assert.deepEqual(await serveRequest(port, reqId(504), { op: "live_frame", tabRef: ref }, 60_000, () => 0), { kind: "refused", reason: "image_too_large" });
  h.liveAnswer = { jpeg: Buffer.from("not a jpeg"), width: 720, height: 450, cssWidth: 1440, cssHeight: 900 };
  assert.deepEqual(await serveRequest(port, reqId(505), { op: "live_frame", tabRef: ref }, 60_000, () => 0), { kind: "refused", reason: "unavailable" });

  // 4. Local desktop human control refuses user_in_control EVEN with allowHumanOwner === true.
  h.liveAnswer = { jpeg: validJpeg, width: 720, height: 450, cssWidth: 1440, cssHeight: 900 };
  h.emit(h.runtimeId, { ...h.states.get(h.runtimeId)!, controller: "human" });
  assert.deepEqual(await serveRequest(port, reqId(506), { op: "live_frame", tabRef: ref }, 60_000, () => 0), { kind: "refused", reason: "user_in_control" });
  assert.deepEqual(
    await serveRequest(port, reqId(507), { op: "live_frame", tabRef: ref, allowHumanOwner: true }, 60_000, () => 0),
    { kind: "refused", reason: "user_in_control" },
  );
  // Once the local person goes idle, the agent re-claims and the remote person takes control: allowHumanOwner
  // === true is served while allowHumanOwner === false stays refused.
  h.emit(h.runtimeId, { ...h.states.get(h.runtimeId)!, controller: "none" });
  assert.equal((await serveRequest(port, reqId(510), { op: "claim", tabRef: ref }, 60_000, () => 0)).kind, "ok");
  assert.equal((await serveRequest(port, reqId(511), { op: "human_take_control", tabRef: ref }, 60_000, () => 0)).kind, "ok");
  assert.deepEqual(
    await serveRequest(port, reqId(512), { op: "live_frame", tabRef: ref, allowHumanOwner: false }, 60_000, () => 0),
    { kind: "refused", reason: "user_in_control" },
  );
  assert.equal((await serveRequest(port, reqId(513), { op: "live_frame", tabRef: ref, allowHumanOwner: true }, 60_000, () => 0)).kind, "ok");

  // 5. Out-of-bounds params refused.
  assert.deepEqual(await serveRequest(port, reqId(508), { op: "live_frame", tabRef: ref, maxWidth: 1000 }, 60_000, () => 0), { kind: "refused", reason: "params_not_allowed" });
  assert.deepEqual(await serveRequest(port, reqId(509), { op: "live_frame", tabRef: ref, quality: 0 }, 60_000, () => 0), { kind: "refused", reason: "params_not_allowed" });
  assert.equal(h.redactedCalls, 1);
  ports.destroy();
});

test("live_frame: a frameCap unlocks HD widths and its DPR reaches the capture; without it 960 px stays the limit", async () => {
  const { h, ports, port } = harness();
  const opened = await serveRequest(port, reqId(700), { op: "open", url: "https://example.com/" }, 60_000, () => 0);
  const ref = opened.kind === "ok" ? opened.tabRef! : assert.fail(JSON.stringify(opened));
  const live = (n: number, request: Record<string, unknown>) =>
    serveRequest(port, reqId(n), { op: "live_frame", tabRef: ref, ...request }, 60_000, () => 0);
  h.liveAnswer = { jpeg: validJpeg, width: 1920, height: 1200, cssWidth: 960, cssHeight: 600 };
  const hd = await live(701, { quality: 70, frameCap: { maxWidth: 1920, dpr: 2, maxBytes: 200 * 1024 } });
  assert.equal(hd.kind, "ok", JSON.stringify(hd));
  assert.deepEqual(h.liveOptions.at(-1), { maxWidth: 1920, quality: 70, maxBytes: 200 * 1024, dpr: 2, deadlineAt: 60_000 });
  const value = (hd.kind === "ok" ? hd.value : undefined) as Record<string, unknown>;
  assert.deepEqual([value["width"], value["viewportWidth"], value["viewportHeight"]], [1920, 960, 600]);
  const refusedParams = { kind: "refused", reason: "params_not_allowed" };
  assert.deepEqual(await live(702, { maxWidth: 1920 }), refusedParams);
  for (const [at, frameCap] of [null, [], "hd", { dpr: 0 }, { dpr: 4 }, { maxWidth: 4000 }].entries()) {
    assert.deepEqual(await live(710 + at, { frameCap }), refusedParams, JSON.stringify(frameCap));
  }
  ports.destroy();
});

test("live_frame: keeps drawing the person's page after an agent fills a secret and across a navigation, while the agent screenshot stays fenced", async () => {
  let loaderId = "L1";
  const { h, ports, port } = harness({
    mainFrameLoaderId: async () => loaderId,
    mainFrameHistoryEntryId: async () => 1,
    fillSecretField: async () => "ok",
  });
  const opened = await serveRequest(port, reqId(600), { op: "open", url: "https://accounts.google.com/signin" }, 60_000, () => 0);
  assert.equal(opened.kind, "ok");
  const ref = opened.tabRef!;
  const filled = await serveRequest(
    port,
    reqId(601),
    {
      op: "fill_secret",
      tabRef: ref,
      origin: "https://accounts.google.com",
      kind: "secret",
      target: { kind: "ref", elementRef: { backendNodeId: 44 } },
      value: "hunter2-owner-password",
    },
    60_000,
    () => 0,
  );
  assert.equal(filled.kind, "ok", JSON.stringify(filled));
  // The agent's screenshot is fenced on the filled document without even trying CaptureRedaction.
  assert.deepEqual(await serveRequest(port, reqId(602), { op: "screenshot", tabRef: ref }, 60_000, () => 0), { kind: "refused", reason: "redaction_refused", diagnostic: { rule: "secret_fill_fence", category: "sensitive_field", phase: "prepare", elementRole: "field", frameKind: "none" } });
  assert.equal(h.redactedCalls, 0);
  // The person's own view keeps drawing the filled page (their own sign-in).
  const live = await serveRequest(port, reqId(603), { op: "live_frame", tabRef: ref, maxWidth: 720 }, 60_000, () => 0);
  assert.equal(live.kind, "ok", JSON.stringify(live));
  assert.equal(h.liveOptions.length, 1);
  // A sign-in redirect lands on another origin while the frame is taken (accounts.google.com -> mail.google.com):
  // the frame is still the person's to see.
  h.onLiveCapture = () => {
    loaderId = "L2";
    h.emit(h.runtimeId, tabState(h.runtimeId, "https://mail.google.com/mail/u/0/"));
  };
  const redirected = await serveRequest(port, reqId(604), { op: "live_frame", tabRef: ref, maxWidth: 720 }, 60_000, () => 0);
  assert.equal(redirected.kind, "ok", JSON.stringify(redirected));
  assert.equal(h.redactedCalls, 0);
  ports.destroy();
});
