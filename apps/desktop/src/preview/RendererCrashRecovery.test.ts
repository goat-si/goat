// A guest whose renderer died: the tab says so, nothing waits for the dead process, and a reload brings everything back.
import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { describe, it } from "node:test";
import { createControlSessions } from "./ControlSession.ts";
import { isRendererGone, RENDERER_GONE_CODE } from "./RendererCrashRecovery.ts";
import { createTabLife, createTabStore } from "./TabLife.ts";
import { harness, state, THREAD } from "./automation/testing/automationPorts.test.harness.ts";
import { flush, makeTestPort, makeTestPreviewWebContents } from "../test-fixtures/previewTestkit.ts";

const URL_A = "https://app.example/page";

/** A guest with real event semantics whose debugger answers nothing while its renderer is dead. */
const makeGuest = () => {
  const events = new EventEmitter();
  const debuggerEvents = new EventEmitter();
  const guest = { alive: true, loading: false, attached: false, attaches: 0, waiting: new Set<(error: Error) => void>() };
  const wc = Object.assign(makeTestPreviewWebContents(42), {
    getURL: () => URL_A,
    getTitle: () => "Page",
    isCrashed: () => !guest.alive,
    isLoadingMainFrame: () => guest.loading,
    on: (event: string, listener: () => void) => void events.on(event, listener),
    off: (event: string, listener: () => void) => void events.off(event, listener),
    once: (event: string, listener: () => void) => void events.once(event, listener),
    reload: () => {
      guest.alive = true;
      queueMicrotask(() => events.emit("did-navigate", {}, URL_A));
    },
    debugger: {
      isAttached: () => guest.attached,
      attach: () => { guest.attached = true; guest.attaches += 1; },
      detach: () => {
        guest.attached = false;
        for (const reject of guest.waiting) reject(new Error("target closed while handling command"));
        guest.waiting.clear();
      },
      sendCommand: () => (guest.alive ? Promise.resolve({}) : new Promise((_resolve, reject) => guest.waiting.add(reject))),
      on: (event: string, listener: () => void) => void debuggerEvents.on(event, listener),
      off: (event: string, listener: () => void) => void debuggerEvents.off(event, listener),
    },
  });
  const crash = (reason = "crashed", detachFirst = false) => {
    guest.alive = false;
    if (detachFirst) {
      // Electron 45: the debugger's detach arrives before render-process-gone.
      guest.attached = false;
      debuggerEvents.emit("detach", {}, "target closed");
    }
    events.emit("render-process-gone", {}, { reason, exitCode: 5 });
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
    port: kit.port,
    store,
    control,
    input: { attach: () => () => undefined, syncMenuShortcuts: () => undefined } as never,
    screencast: { keepFrameCaptureWebContentsUnthrottled: async () => undefined, restoreRecordingCursor: () => undefined, withIdleSession: async (_tabId, work) => work() },
    mainWindow: () => undefined,
  });
  await life.createTab("tab");
  await life.prepareWebview(page.wc as never);
  await life.registerWebview("tab", 42);
  await flush();
  const status = () => store.get().get("tab")?.navStatus;
  return { ...page, store, control, life, status };
};

describe("a crashed renderer", () => {
  for (const detachFirst of [false, true])
    it(`shows a failed tab, drops the debugger and recovers on reload (debugger detach ${detachFirst ? "before" : "after"} the crash event)`, async () => {
      const { crash, control, guest, life, status, events, wc } = await setup();
      assert.equal(status()?.kind, "Success");
      const before = control.get(42);
      assert.ok(before);
      const lease = before.autoAttach.acquire();
      crash("oom", detachFirst);
      assert.deepEqual(status(), { kind: "LoadFailed", url: URL_A, title: "Page", code: RENDERER_GONE_CODE, description: "ERR_RENDERER_OUT_OF_MEMORY" });
      assert.equal(control.get(42), undefined);
      assert.equal(guest.attached, false);
      assert.equal(lease.active(), false);
      // Late loading events must not turn it back into a loaded page.
      events.emit("did-stop-loading");
      events.emit("page-title-updated");
      assert.equal(status()?.kind, "LoadFailed");
      const attaches = guest.attaches;
      await assert.rejects(control.ensureControlSession(wc as never), /ensureControlSession/);
      assert.equal(guest.attaches, attaches, "nothing attaches to a dead renderer: its commands never answer");
      await life.reloadAndWait("tab", false);
      await flush();
      assert.equal(status()?.kind, "Success");
      assert.ok(control.get(42));
      assert.equal(guest.attached, true);
    });

  it("frees a control session that was being opened when the renderer died", async () => {
    const { crash, control, guest, wc } = await setup();
    await control.detachControlSession(42);
    guest.alive = false;
    const opening = control.ensureControlSession(wc as never);
    await flush();
    crash();
    await assert.rejects(opening);
    // The lock is free again: another guest's session is not held up by the dead one.
    const other = makeGuest();
    Object.assign(other.wc, { id: 43 });
    assert.ok(await control.ensureControlSession(other.wc as never));
  });

  for (const [what, aborted] of [["was stopped", true], ["was answered without a page", false]] as const)
    it(`keeps showing the crash after a load that ${what}, with a working debugger`, async () => {
      const { crash, control, events, guest, life, status } = await setup();
      crash();
      const failed = status();
      guest.loading = true;
      events.emit("did-start-loading");
      assert.equal(status()?.kind, "Loading");
      guest.alive = true;
      if (aborted) events.emit("did-fail-load", {}, -3, "ERR_ABORTED", URL_A, true);
      guest.loading = false;
      events.emit("did-stop-loading");
      await flush();
      assert.deepEqual(status(), failed);
      assert.ok(control.get(42), "the new renderer has a control session");
      events.emit("page-title-updated");
      assert.deepEqual(status(), failed);
      await life.reloadAndWait("tab", false);
      await flush();
      assert.equal(status()?.kind, "Success");
      events.emit("did-stop-loading");
      assert.equal(status()?.kind, "Success");
    });

  it("attaches nothing while an aborted reload left the renderer dead, and recovers on an error page's renderer", async () => {
    const { crash, control, events, guest } = await setup();
    crash();
    events.emit("did-fail-load", {}, -3, "ERR_ABORTED", URL_A, true);
    events.emit("did-stop-loading");
    await flush();
    assert.equal(control.get(42), undefined);
    guest.alive = true;
    events.emit("did-fail-load", {}, -106, "ERR_INTERNET_DISCONNECTED", URL_A, true);
    await flush();
    assert.ok(control.get(42));
  });

  it("is remembered for a guest that crashed before its tab registered it", async () => {
    const { crash, life, store } = await setup();
    await life.closeTab("tab");
    crash();
    await life.createTab("late");
    await life.registerWebview("late", 42);
    const navStatus = store.get().get("late")?.navStatus;
    assert.ok(navStatus && isRendererGone(navStatus), JSON.stringify(navStatus));
  });

  it("keeps the fence of a secret whose document could not be told", async () => {
    // The harness knows no document identity, so the fill fences the tab until it closes or gets another guest.
    const h = harness(1000, 5_000, { fillSecretField: async () => "ok" });
    const port = h.ports.portFor(THREAD);
    const opening = port.openAgentTab({ requestId: `${h.ports.epoch}.host-crash:1`, url: URL_A });
    await flush();
    const id = h.attach();
    const ref = await opening;
    assert.ok("generation" in ref);
    const filled = await port.fillSecret(`${h.ports.epoch}.host-crash:2`, ref, { origin: "https://app.example" }, "correct horse battery");
    assert.equal(filled.kind, "dispatched");
    assert.equal(h.ports.posterSecretGuard(id).fenced, true);
    h.set(id, state(id, { webContentsId: 7, controller: "agent", navStatus: { kind: "LoadFailed", url: URL_A, title: "", code: RENDERER_GONE_CODE, description: "ERR_RENDERER_CRASHED" } }));
    h.set(id, state(id, { webContentsId: 7, controller: "agent", navStatus: { kind: "Success", url: URL_A, title: "" } }));
    await flush();
    assert.equal(h.ports.posterSecretGuard(id).fenced, true);
    h.set(id, state(id, { webContentsId: 8, controller: "agent", navStatus: { kind: "Success", url: URL_A, title: "" } }));
    assert.equal(h.ports.posterSecretGuard(id).fenced, false, "another guest never held the secret");
  });

  it("makes the agent's refs stale, once per crash", async () => {
    const h = harness();
    const port = h.ports.portFor(THREAD);
    const opening = port.openAgentTab({ requestId: `${h.ports.epoch}.host-crash:1`, url: URL_A });
    await flush();
    const id = h.attach();
    const ref = await opening;
    assert.ok("generation" in ref);
    const events: Array<{ reset?: string; surfaceGeneration?: number; generation?: number }> = [];
    port.subscribe((event) => {
      if (event.kind === "state") events.push({ ...(event.reset ? { reset: event.reset } : {}), surfaceGeneration: event.surfaceGeneration, generation: event.ref.generation });
    });
    const gone = state(id, { webContentsId: 7, controller: "agent", navStatus: { kind: "LoadFailed", url: URL_A, title: "", code: RENDERER_GONE_CODE, description: "ERR_RENDERER_CRASHED" } });
    h.set(id, gone);
    h.set(id, { ...gone, updatedAt: "again" });
    await flush();
    assert.equal(events[0]?.reset, "guest_replaced");
    assert.equal(events[0]?.generation, ref.generation + 1);
    assert.equal(events[1]?.reset, undefined, "the same crash is one new surface");
    assert.equal(events[1]?.generation, ref.generation + 1);
    const stale = await port.reload?.(`${h.ports.epoch}.host-crash:2`, ref, {});
    assert.equal(stale && "reason" in stale ? stale.reason : stale?.kind, "stale_generation");
    const surface = events[1]?.surfaceGeneration ?? 0;
    h.set(id, state(id, { webContentsId: 7, controller: "agent", navStatus: { kind: "Loading", url: URL_A, title: "" } }));
    h.set(id, gone);
    await flush();
    assert.equal(events.at(-1)?.generation, ref.generation + 2, "a second crash is another one");
    assert.ok((events.at(-1)?.surfaceGeneration ?? 0) > surface);
  });
});
