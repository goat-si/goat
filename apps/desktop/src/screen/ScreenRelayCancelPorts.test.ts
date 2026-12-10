// P0-01.2 (GOAT 1 #1303), review R1 P1: a host cancel reaches effects the automation port runs itself (navigate,
// fill_secret, ...), whose own checks read a numeric deadlineAt, including one that lands while a port call awaits.
import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { cancelRelayRequest, settleRelayRequest } from "../preview/automation/AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { readyCdpStub } from "../preview/automation/testing/automationPorts.test.harness.ts";
import { serveRequest } from "./ScreenRelay.ts";

const EPOCH = "fedcba9876543210fedcba9876543210";
const THREAD = "goat2-local:thread-cancel";
const reqId = (n: number) => `${EPOCH}.host0123456789abcdef-1:${n}`;
const ORIGIN = "https://app.example.test";

function makeState(tabId: string, url: string): DesktopPreviewTabState {
  return {
    tabId,
    webContentsId: 88,
    navStatus: { kind: "Success", url, title: "Auth" },
    canGoBack: true,
    canGoForward: false,
    zoomFactor: 1,
    pictureInPicture: false,
    colorScheme: "system",
    audioMuted: false,
    audible: false,
    controller: "agent",
    capturing: false,
    updatedAt: "2026-12-05T00:00:00.000Z",
  };
}

function observeSources(url: string) {
  const strings = ["", "#document", "BODY", url, "frame-1"];
  return {
    snapshot: {
      strings,
      documents: [
        {
          documentURL: 3,
          frameId: 4,
          nodes: { parentIndex: [-1, 0], nodeType: [9, 1], nodeName: [1, 2], backendNodeId: [1, 2], attributes: [[], []] },
          layout: { nodeIndex: [], bounds: [], styles: [], text: [] },
        },
      ],
    },
    ax: [],
    frameTree: { frame: { id: "frame-1", url }, childFrames: [] },
    title: "Auth",
    cookies: [],
  };
}

function harness() {
  const states = new Map<string, DesktopPreviewTabState>();
  const subs = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const page: string[] = [];
  let duringReadDoc: (() => void) | null = null;
  let nextTab = 0;
  const setState = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const l of [...subs]) l(id, state);
  };
  const ports = createAutomationPorts({
    epoch: EPOCH,
    newTabId: () => `c-${++nextTab}`,
    renderer: {
      open: ({ threadKey, tabId, url }) => {
        const rt = runtimeTabIdFor(threadKey, tabId)!;
        queueMicrotask(() => setState(rt, makeState(rt, url)));
      },
      close: () => undefined,
    },
    tabs: {
      state: (id) => states.get(id) ?? null,
      subscribe: (l) => (subs.add(l), () => subs.delete(l)),
      navigate: async (_id, url) => void page.push(`navigate ${url}`),
      goBack: async () => undefined,
      goForward: async () => undefined,
      mainFrameLoaderId: async () => {
        duringReadDoc?.();
        return "L-1";
      },
      observeSources: async () => observeSources(`${ORIGIN}/login`),
      cdp: async () => readyCdpStub(),
      fillSecretField: async () => {
        page.push("fill_secret");
        return "ok";
      },
    },
  });
  return { port: ports.portFor(THREAD), page, onReadDoc: (run: () => void) => (duringReadDoc = run) };
}

test("a request the host cancelled is refused before the port navigates", async () => {
  const h = harness();
  const opened = await serveRequest(h.port, reqId(1), { op: "open", url: `${ORIGIN}/login` }, 60_000, () => 0);
  assert.equal(opened.kind, "ok");
  cancelRelayRequest(reqId(2));
  try {
    const nav = await serveRequest(h.port, reqId(2), { op: "navigate", tabRef: opened.tabRef!, url: `${ORIGIN}/next` }, 60_000, () => 0);
    assert.deepEqual(nav, { kind: "refused", reason: "expired" });
    assert.deepEqual(h.page, [], "the page was never told anything");
  } finally {
    settleRelayRequest(reqId(2));
  }
});

test("a cancel that lands while fill_secret reads the document keeps the secret out of the page", async () => {
  const h = harness();
  const opened = await serveRequest(h.port, reqId(1), { op: "open", url: `${ORIGIN}/login` }, 60_000, () => 0);
  assert.equal(opened.kind, "ok");
  h.onReadDoc(() => cancelRelayRequest(reqId(3)));
  try {
    const filled = await serveRequest(
      h.port,
      reqId(3),
      { op: "fill_secret", tabRef: opened.tabRef!, origin: ORIGIN, kind: "secret", value: "top-secret-pw-42" },
      60_000,
      () => 0,
    );
    assert.deepEqual(h.page, [], "no secret reached the page after the cancel");
    assert.equal(filled.kind, "refused");
  } finally {
    settleRelayRequest(reqId(3));
  }
});

test("on a tab fenced by a secret fill, a cancel during navigate's document read keeps the tab from navigating", async () => {
  const h = harness();
  const opened = await serveRequest(h.port, reqId(1), { op: "open", url: `${ORIGIN}/login` }, 60_000, () => 0);
  assert.equal(opened.kind, "ok");
  const filled = await serveRequest(
    h.port,
    reqId(2),
    { op: "fill_secret", tabRef: opened.tabRef!, origin: ORIGIN, kind: "secret", value: "top-secret-pw-42" },
    60_000,
    () => 0,
  );
  assert.equal(filled.kind, "ok");
  h.page.length = 0;
  h.onReadDoc(() => cancelRelayRequest(reqId(4)));
  try {
    const nav = await serveRequest(h.port, reqId(4), { op: "navigate", tabRef: opened.tabRef!, url: `${ORIGIN}/next` }, 60_000, () => 0);
    assert.deepEqual(h.page, [], "the fenced tab did not navigate after the cancel");
    assert.deepEqual(nav, { kind: "refused", reason: "expired" });
  } finally {
    settleRelayRequest(reqId(4));
  }
});
