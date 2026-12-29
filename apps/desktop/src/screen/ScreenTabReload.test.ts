import { strict as assert } from "node:assert";
import { test } from "node:test";
import type { DesktopPreviewTabState } from "../preview/previewContracts.ts";
import { DispatchExpiredError } from "../preview/automation/AutomationPort.ts";
import { createAutomationPorts, runtimeTabIdFor } from "../preview/automation/AutomationPorts.ts";
import { readyCdpStub, state } from "../preview/automation/testing/automationPorts.test.harness.ts";
import { serveRequest } from "./ScreenRelay.ts";

const EPOCH = "0123456789abcdef0123456789abcdef";
const THREAD = "goat2-local:thread-reload";
const reqId = (n: number) => `${EPOCH}.host0123456789abcdef-1:${n}`;

const SOURCES = {
  title: "Reload page",
  snapshot: {
    strings: ["", "BUTTON", "Save"],
    documents: [
      {
        frameId: 0,
        documentURL: 0,
        nodes: { parentIndex: [-1], nodeType: [1], nodeName: [1], backendNodeId: [12], attributes: [[]] },
        layout: { nodeIndex: [0], bounds: [[10, 10, 80, 20]], styles: [[]], text: [0] },
      },
    ],
  },
  ax: [{ nodeId: "1", backendDOMNodeId: 12, role: { value: "button" }, name: { value: "Save" } }],
  frameTree: { frame: { id: "root", url: "https://app.example/form" } },
  cookies: [],
};

// The guest of a <webview> as Electron 45 runs it: a CDP Page.reload on the guest's debugger reloads the embedding
// window and destroys the guest (TabLife then clears its webContentsId and keeps the last nav status), while the
// guest's own webContents.reload() keeps it and commits the same URL again.
async function fakeDesktop(seq: number, mode: "available" | "missing" | "timeout" | "expired" = "available") {
  const states = new Map<string, DesktopPreviewTabState>();
  const listeners = new Set<(id: string, state: DesktopPreviewTabState) => void>();
  const cdpMethods: string[] = [];
  const reloads: Array<{ readonly tabId: string; readonly ignoreCache: boolean }> = [];
  let guestAlive = true;
  const emit = (id: string, state: DesktopPreviewTabState) => {
    states.set(id, state);
    for (const listener of [...listeners]) listener(id, state);
  };
  const ports = createAutomationPorts({
    epoch: EPOCH,
    renderer: {
      open({ threadKey, tabId, url }) {
        const runtimeId = runtimeTabIdFor(threadKey, tabId) as string;
        emit(runtimeId, state(runtimeId, {
          webContentsId: 801, controller: "agent", navStatus: { kind: "Success", url, title: "Reload page" },
        }));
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
      ...(mode !== "missing"
        ? {
            reload: async (id: string, ignoreCache: boolean) => {
              if (mode === "expired") throw new DispatchExpiredError();
              reloads.push({ tabId: id, ignoreCache });
              if (mode === "timeout") throw new Error("reload did not commit within 5000ms");
              const current = states.get(id) as DesktopPreviewTabState;
              const url = current.navStatus.kind === "Success" ? current.navStatus.url : "";
              emit(id, { ...current, navStatus: { kind: "Loading", url, title: "" } });
              emit(id, { ...current, navStatus: { kind: "Success", url, title: "Reload page" } });
            },
          }
        : {}),
      cdp: async () =>
        guestAlive
          ? {
              ...readyCdpStub(),
              send: async (method: string) => {
                if (method === "DOM.getDocument") return { root: { nodeId: 1 } };
                cdpMethods.push(method);
                if (method === "Page.reload") {
                  guestAlive = false;
                  for (const [id, current] of states) emit(id, { ...current, webContentsId: null });
                }
                return {};
              },
            }
          : null,
      observeSources: async () => (guestAlive ? (SOURCES as never) : null),
    },
  });
  const port = ports.portFor(THREAD);
  const opened = await serveRequest(port, reqId(seq), { op: "open", url: "https://app.example/form" }, 60_000, () => 0);
  assert.equal(opened.kind, "ok");
  return { ports, port, ref: opened.tabRef!, cdpMethods, reloads, states, emit };
}

test("reload: the guest reloads itself, so observe works afterwards and the surface generation moves on", async () => {
  const desktop = await fakeDesktop(1);
  const { port, ref } = desktop;
  const firstObserve = await port.observe(ref);
  assert.ok(!("kind" in firstObserve && firstObserve.kind === "refused"), "observe works before the reload");
  const surfaceBefore = (firstObserve as { surfaceGeneration: number }).surfaceGeneration;

  const reloaded = await serveRequest(port, reqId(2), { op: "reload", tabRef: ref, ignoreCache: true }, 60_000, () => 0);
  assert.equal(reloaded.kind, "ok");
  const afterObserve = await port.observe(ref);
  assert.ok(!("kind" in afterObserve && afterObserve.kind === "refused"), `observe after reload: ${JSON.stringify(afterObserve)}`);
  assert.deepEqual(desktop.reloads.map((r) => r.ignoreCache), [true], "the reload went to the guest's own reload");
  assert.ok(!desktop.cdpMethods.includes("Page.reload"), "no CDP Page.reload reaches the guest");
  assert.ok((afterObserve as { surfaceGeneration: number }).surfaceGeneration > surfaceBefore, "a reload is a new document");
  const status = await port.tabStatus(ref);
  assert.ok(!("kind" in status && status.kind === "refused"));
  desktop.ports.destroy();
});

test("reload: a desktop build without the guest reload refuses with nothing sent", async () => {
  const desktop = await fakeDesktop(11, "missing");
  const { port, ref } = desktop;
  assert.deepEqual(await serveRequest(port, reqId(12), { op: "reload", tabRef: ref }, 60_000, () => 0), { kind: "refused", reason: "unavailable" });
  assert.ok(!desktop.cdpMethods.includes("Page.reload"));
  const observed = await port.observe(ref);
  assert.ok(!("kind" in observed && observed.kind === "refused"));
  desktop.ports.destroy();
});

test("reload: the CDP lease refuses Page.reload", async () => {
  const desktop = await fakeDesktop(21);
  const { port, ref } = desktop;
  const lease = await port.cdp(ref);
  assert.ok(!("kind" in lease));
  const answer = await (lease as Exclude<typeof lease, { kind: "refused" }>).send("Page.reload", {}, reqId(22));
  assert.equal((answer as { kind?: string; reason?: string }).kind, "refused");
  assert.ok(!desktop.cdpMethods.includes("Page.reload"));
  (lease as Exclude<typeof lease, { kind: "refused" }>).end();
  desktop.ports.destroy();
});

test("reload: a reload whose commit wait gives up answers unknown and still retires the old document's references", async () => {
  const desktop = await fakeDesktop(31, "timeout");
  const { port, ref } = desktop;
  const before = await port.tabStatus(ref);
  assert.ok(!("kind" in before && before.kind === "refused"));
  const reloaded = await serveRequest(port, reqId(32), { op: "reload", tabRef: ref }, 60_000, () => 0);
  assert.deepEqual(reloaded, { kind: "unknown", reason: "lost_channel" });
  const after = await port.tabStatus(ref);
  assert.ok(!("kind" in after && after.kind === "refused"));
  assert.ok((after as { surfaceGeneration: number }).surfaceGeneration > (before as { surfaceGeneration: number }).surfaceGeneration);
  desktop.ports.destroy();
});

test("reload: a reload the page or the person starts moves the surface generation on once", async () => {
  const desktop = await fakeDesktop(41);
  const { port, ref } = desktop;
  const surface = async () => ((await port.tabStatus(ref)) as { surfaceGeneration: number }).surfaceGeneration;
  const before = await surface();
  const [id, settled] = [...desktop.states.entries()][0] as [string, DesktopPreviewTabState];
  const url = "https://app.example/form";
  // location.reload() in the page: the main frame loads the same URL again, with two Loading updates on the way.
  desktop.emit(id, { ...settled, navStatus: { kind: "Loading", url, title: "" } });
  desktop.emit(id, { ...settled, navStatus: { kind: "Loading", url, title: "Reload page" } });
  desktop.emit(id, { ...settled, navStatus: { kind: "Success", url, title: "Reload page" } });
  assert.equal(await surface(), before + 1);
  desktop.ports.destroy();
});

test("reload: a reload refused before the guest reloaded keeps the current surface", async () => {
  const desktop = await fakeDesktop(51, "expired");
  const { port, ref } = desktop;
  const surface = async () => ((await port.tabStatus(ref)) as { surfaceGeneration: number }).surfaceGeneration;
  const before = await surface();
  assert.deepEqual(await serveRequest(port, reqId(52), { op: "reload", tabRef: ref }, 60_000, () => 0), { kind: "refused", reason: "expired" });
  assert.deepEqual(desktop.reloads, []);
  assert.equal(await surface(), before);
  desktop.ports.destroy();
});
