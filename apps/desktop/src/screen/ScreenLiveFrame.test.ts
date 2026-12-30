// live_frame security boundaries: zero title/URL leak, JPEG/byte caps, local human owner refusal, secret-fill separation from agent screenshot.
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
  tabId, webContentsId: 707, navStatus: { kind: "Success", url, title },
  canGoBack: false, canGoForward: false, zoomFactor: 1, pictureInPicture: false,
  colorScheme: "system", audioMuted: false, audible: false, controller: "agent", capturing: false,
  updatedAt: "2026-12-16T00:00:00.000Z",
});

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
      close: () => true,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (listener) => (listeners.add(listener), () => listeners.delete(listener)),
      navigate: async () => undefined,
      goBack: async () => undefined,
      goForward: async () => undefined,
      cdp: async () => ({ send: async (m) => (m === "DOM.getDocument" ? { root: { nodeId: 1 } } : {}), onEvent: () => () => undefined, onDetach: () => () => undefined, devtoolsOpen: () => false }),
      observeSources: async () => "unavailable",
      captureRedactedPng: async () => ((h.redactedCalls += 1), "redaction_refused"),
      captureLiveJpeg: async () => h.liveAnswer,
      ...extraTabs,
    },
  });
  return { h, ports, port: ports.portFor(THREAD) };
};

test("live_frame: zero title/URL leak, byte/magic/bounds enforcement, and local desktop human owner blocks even allowHumanOwner", async () => {
  const { h, ports, port } = harness();
  const opened = await serveRequest(port, reqId(500), { op: "open", url: "https://nid.naver.com/nidlogin.login" }, 60_000, () => 0);
  assert.equal(opened.kind, "ok");
  const ref = opened.tabRef!;

  const ok = await serveRequest(port, reqId(501), { op: "live_frame", tabRef: ref, maxWidth: 720, quality: 65 }, 60_000, () => 0);
  assert.equal(ok.kind, "ok");
  const val = ok.value as Record<string, unknown>;
  assert.equal("url" in val, false);
  assert.equal("title" in val, false);
  assert.equal(h.redactedCalls, 0);
  assert.deepEqual(await serveRequest(port, reqId(520), { op: "screenshot", tabRef: ref }, 60_000, () => 0), { kind: "refused", reason: "redaction_refused" });
  assert.equal(h.redactedCalls, 1);

  const huge = Buffer.alloc(256 * 1024 + 1, 0xaa);
  huge[0] = 0xff; huge[1] = 0xd8;
  h.liveAnswer = { jpeg: huge, width: 720, height: 450, cssWidth: 1440, cssHeight: 900 };
  assert.deepEqual(await serveRequest(port, reqId(504), { op: "live_frame", tabRef: ref }, 60_000, () => 0), { kind: "refused", reason: "image_too_large" });
  h.liveAnswer = { jpeg: Buffer.from("not a jpeg"), width: 720, height: 450, cssWidth: 1440, cssHeight: 900 };
  assert.deepEqual(await serveRequest(port, reqId(505), { op: "live_frame", tabRef: ref }, 60_000, () => 0), { kind: "refused", reason: "unavailable" });

  // Local desktop human control refuses even with allowHumanOwner === true; remote takeover allows allowHumanOwner === true only.
  h.liveAnswer = { jpeg: validJpeg, width: 720, height: 450, cssWidth: 1440, cssHeight: 900 };
  h.emit(h.runtimeId, { ...h.states.get(h.runtimeId)!, controller: "human" });
  assert.deepEqual(await serveRequest(port, reqId(507), { op: "live_frame", tabRef: ref, allowHumanOwner: true }, 60_000, () => 0), { kind: "refused", reason: "user_in_control" });
  h.emit(h.runtimeId, { ...h.states.get(h.runtimeId)!, controller: "none" });
  assert.equal((await serveRequest(port, reqId(510), { op: "claim", tabRef: ref }, 60_000, () => 0)).kind, "ok");
  assert.equal((await serveRequest(port, reqId(511), { op: "human_take_control", tabRef: ref }, 60_000, () => 0)).kind, "ok");
  assert.deepEqual(await serveRequest(port, reqId(512), { op: "live_frame", tabRef: ref, allowHumanOwner: false }, 60_000, () => 0), { kind: "refused", reason: "user_in_control" });
  assert.equal((await serveRequest(port, reqId(513), { op: "live_frame", tabRef: ref, allowHumanOwner: true }, 60_000, () => 0)).kind, "ok");
  assert.deepEqual(await serveRequest(port, reqId(508), { op: "live_frame", tabRef: ref, maxWidth: 1000 }, 60_000, () => 0), { kind: "refused", reason: "params_not_allowed" });
  ports.destroy();
});

test("live_frame: keeps drawing the person's page after fill_secret while agent screenshot stays fenced", async () => {
  const { h, ports, port } = harness({ mainFrameLoaderId: async () => "L1", mainFrameHistoryEntryId: async () => 1, fillSecretField: async () => "ok" });
  const opened = await serveRequest(port, reqId(600), { op: "open", url: "https://accounts.google.com/signin" }, 60_000, () => 0);
  assert.equal(opened.kind, "ok");
  const ref = opened.tabRef!;
  assert.equal((await serveRequest(port, reqId(601), { op: "fill_secret", tabRef: ref, origin: "https://accounts.google.com", kind: "secret", target: { kind: "ref", elementRef: { backendNodeId: 44 } }, value: "hunter2-owner-password" }, 60_000, () => 0)).kind, "ok");
  assert.deepEqual(await serveRequest(port, reqId(602), { op: "screenshot", tabRef: ref }, 60_000, () => 0), { kind: "refused", reason: "redaction_refused", diagnostic: { rule: "secret_fill_fence", category: "sensitive_field", phase: "prepare", elementRole: "field", frameKind: "none" } });
  assert.equal(h.redactedCalls, 0);
  assert.equal((await serveRequest(port, reqId(603), { op: "live_frame", tabRef: ref, maxWidth: 720 }, 60_000, () => 0)).kind, "ok");
  ports.destroy();
});
