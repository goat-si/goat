// Recovery & security guards for crashed renderers: debugger cleanup, secret fence preservation, and stale ref invalidation.
import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { describe, it } from "node:test";
import { createControlSessions } from "./ControlSession.ts";
import { RENDERER_GONE_CODE } from "./RendererCrashRecovery.ts";
import { createTabLife, createTabStore } from "./TabLife.ts";
import { harness, state, THREAD } from "./automation/testing/automationPorts.test.harness.ts";
import { flush, makeTestPort, makeTestPreviewWebContents } from "../test-fixtures/previewTestkit.ts";

const URL_A = "https://app.example/page";

const makeGuest = () => {
  const events = new EventEmitter();
  const debuggerEvents = new EventEmitter();
  const guest = { alive: true, attached: false, attaches: 0, waiting: new Set<(error: Error) => void>() };
  const wc = Object.assign(makeTestPreviewWebContents(42), {
    getURL: () => URL_A,
    getTitle: () => "Page",
    isCrashed: () => !guest.alive,
    isLoadingMainFrame: () => false,
    on: (event: string, listener: () => void) => void events.on(event, listener),
    off: (event: string, listener: () => void) => void events.off(event, listener),
    once: (event: string, listener: () => void) => void events.once(event, listener),
    reload: () => { guest.alive = true; queueMicrotask(() => events.emit("did-navigate", {}, URL_A)); },
    debugger: {
      isAttached: () => guest.attached,
      attach: () => { guest.attached = true; guest.attaches += 1; },
      detach: () => {
        guest.attached = false;
        for (const reject of guest.waiting) reject(new Error("target closed"));
        guest.waiting.clear();
      },
      sendCommand: () => (guest.alive ? Promise.resolve({}) : new Promise((_resolve, reject) => guest.waiting.add(reject))),
      on: (event: string, listener: () => void) => void debuggerEvents.on(event, listener),
      off: (event: string, listener: () => void) => void debuggerEvents.off(event, listener),
    },
  });
  const crash = (detachFirst = false) => {
    guest.alive = false;
    if (detachFirst) { guest.attached = false; debuggerEvents.emit("detach", {}, "target closed"); }
    events.emit("render-process-gone", {}, { reason: "oom", exitCode: 5 });
  };
  return { wc, guest, events, crash };
};

const setup = async () => {
  const kit = makeTestPort();
  const store = createTabStore(kit.port);
  const page = makeGuest();
  kit.setFromId((id) => (id === 42 ? page.wc : null));
  const control = createControlSessions({ port: kit.port, store });
  const life = createTabLife({
    port: kit.port, store, control,
    input: { attach: () => () => undefined, syncMenuShortcuts: () => undefined } as never,
    screencast: { keepFrameCaptureWebContentsUnthrottled: async () => undefined, restoreRecordingCursor: () => undefined, withIdleSession: async (_tabId, work) => work() },
    mainWindow: () => undefined,
  });
  await life.createTab("tab");
  await life.prepareWebview(page.wc as never);
  await life.registerWebview("tab", 42);
  await flush();
  return { ...page, store, control, life, status: () => store.get().get("tab")?.navStatus };
};

describe("a crashed renderer", () => {
  it("drops debugger, frees in-flight control session, refuses dead attach, and recovers on reload", async () => {
    const { crash, control, guest, life, status, wc } = await setup();
    const lease = control.get(42)!.autoAttach.acquire();
    crash(true);
    assert.equal(status()?.kind, "LoadFailed");
    assert.equal(control.get(42), undefined);
    assert.equal(lease.active(), false);
    await assert.rejects(control.ensureControlSession(wc as never), /ensureControlSession/);
    await life.reloadAndWait("tab", false);
    await flush();
    assert.equal(status()?.kind, "Success");
    assert.ok(control.get(42));

    await control.detachControlSession(42);
    guest.alive = false;
    const opening = control.ensureControlSession(wc as never);
    await flush();
    crash(false);
    await assert.rejects(opening);
    const other = makeGuest();
    Object.assign(other.wc, { id: 43 });
    assert.ok(await control.ensureControlSession(other.wc as never));
  });

  it("keeps the secret fence across crash/reload and invalidates agent refs", async () => {
    const h = harness(1000, 5_000, { fillSecretField: async () => "ok" });
    const port = h.ports.portFor(THREAD);
    const opening = port.openAgentTab({ requestId: `${h.ports.epoch}.host-crash:1`, url: URL_A });
    await flush();
    const id = h.attach();
    const ref = await opening;
    assert.ok("generation" in ref);
    assert.equal((await port.fillSecret(`${h.ports.epoch}.host-crash:2`, ref, { origin: "https://app.example" }, "correct horse battery")).kind, "dispatched");
    assert.equal(h.ports.posterSecretGuard(id).fenced, true);
    h.set(id, state(id, { webContentsId: 7, controller: "agent", navStatus: { kind: "LoadFailed", url: URL_A, title: "", code: RENDERER_GONE_CODE, description: "ERR_RENDERER_CRASHED" } }));
    await flush();
    const stale = await port.reload?.(`${h.ports.epoch}.host-crash:3`, ref, {});
    assert.equal(stale && "reason" in stale ? stale.reason : stale?.kind, "stale_generation");
    h.set(id, state(id, { webContentsId: 7, controller: "agent", navStatus: { kind: "Success", url: URL_A, title: "" } }));
    assert.equal(h.ports.posterSecretGuard(id).fenced, true);
    h.set(id, state(id, { webContentsId: 8, controller: "agent", navStatus: { kind: "Success", url: URL_A, title: "" } }));
    assert.equal(h.ports.posterSecretGuard(id).fenced, false);
  });
});
