// Regression tests for #7090: hidden background window auto-bootstrap, definite fast-fail refusal,
// ScreenRelay tabs_unavailable capability sync, preload readiness signaling, and desktop.log lifecycle records.
import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { describe, it } from "node:test";
import { runInNewContext } from "node:vm";
import { cancelRelayRequest, settleRelayRequest } from "../preview/automation/AutomationPort.ts";
import { PREVIEW_AGENT_TAB_READY_CHANNEL } from "../preview/channels.ts";
import { createScreenRelay, type RelaySocket } from "../screen/ScreenRelay.ts";
import { preloadRequire } from "../testing/preloadRequire.ts";
import { createAgentTabHost, type AgentTabHostWebContentsLike, type AgentTabHostWindowLike } from "./agentTabHost.ts";

class FakeWebContents extends EventEmitter implements AgentTabHostWebContentsLike {
  readonly id: number;
  destroyed = false;
  crashed = false;
  url: string;
  constructor(id: number, url = "goat2-dev://app/") {
    super();
    this.id = id;
    this.url = url;
  }
  isDestroyed(): boolean {
    return this.destroyed;
  }
  getURL(): string {
    return this.url;
  }
  isCrashed(): boolean {
    return this.crashed;
  }
  destroy(): void {
    if (this.destroyed) return;
    this.destroyed = true;
    this.emit("destroyed");
  }
}

class FakeWindow extends EventEmitter implements AgentTabHostWindowLike {
  readonly id: number;
  destroyed = false;
  visible = false;
  shown = 0;
  shownInactive = 0;
  focused = 0;
  maximized = 0;
  readonly webContents: FakeWebContents;
  constructor(id: number, url = "goat2-dev://app/") {
    super();
    this.id = id;
    this.webContents = new FakeWebContents(id * 10, url);
  }
  isDestroyed(): boolean {
    return this.destroyed;
  }
  isVisible(): boolean {
    return this.visible;
  }
  isMinimized(): boolean {
    return false;
  }
  restore(): void {
    this.visible = true;
  }
  show(): void {
    this.visible = true;
    this.shown += 1;
  }
  showInactive(): void {
    this.visible = true;
    this.shownInactive += 1;
  }
  focus(): void {
    this.focused += 1;
  }
  maximize(): void {
    this.maximized += 1;
  }
  closeNow(): void {
    if (this.destroyed) return;
    this.destroyed = true;
    this.webContents.destroy();
    this.emit("closed");
  }
}

describe("createAgentTabHost (#7090)", () => {
  it("single-flight bootstraps one hidden window when zero windows exist and resolves concurrent waiters on ready", async () => {
    const windows: FakeWindow[] = [];
    const logs: string[] = [];
    const availability: boolean[] = [];
    let holds = 0;
    let released = 0;
    let createdCount = 0;

    const host = createAgentTabHost({
      liveAppWindows: () => windows.filter((w) => !w.isDestroyed()),
      isAppUrl: (url) => url?.startsWith("goat2-dev://app/") === true,
      createHiddenWindow: () => {
        createdCount += 1;
        const win = new FakeWindow(createdCount);
        windows.push(win);
        return win;
      },
      isSubsystemsInstalled: () => true,
      acquireUnthrottleHold: () => {
        holds += 1;
        return () => {
          released += 1;
        };
      },
      onAvailabilityChange: (v) => availability.push(v),
      log: (line) => logs.push(line),
      readyTimeoutMs: 5_000,
    });

    assert.equal(host.hasReadyRenderer(), false);
    assert.equal(host.canHostTabs(), true);

    const p1 = host.ensureReady({ requestId: "req-1" });
    const p2 = host.ensureReady({ requestId: "req-2" });
    assert.equal(createdCount, 1, "concurrent opens must share one hidden bootstrap window");
    assert.equal(windows[0]!.visible, false, "hidden bootstrap window must never show or steal focus");
    assert.equal(windows[0]!.focused, 0);

    host.onRendererReady(windows[0]!.webContents, true);
    const [r1, r2] = await Promise.all([p1, p2]);
    assert.deepEqual(r1, { ok: true });
    assert.deepEqual(r2, { ok: true });
    assert.equal(host.hasReadyRenderer(), true);
    assert.equal(holds, 2);
    assert.equal(released, 2, "unthrottle holds must release once renderer is ready");
    assert.ok(logs.some((line) => line.includes("bootstrapped hidden background window")));
    assert.equal(availability.at(-1), true);
  });

  it("fails fast with definite unavailable refusal when hidden window creation fails or returns null, and updates availability", async () => {
    const availability: boolean[] = [];
    const logs: string[] = [];
    let mode: "null" | "throw" = "null";

    const host = createAgentTabHost({
      liveAppWindows: () => [],
      isAppUrl: () => true,
      createHiddenWindow: () => {
        if (mode === "throw") throw new Error("headless display unavailable");
        return null;
      },
      isSubsystemsInstalled: () => true,
      onAvailabilityChange: (v) => availability.push(v),
      log: (line) => logs.push(line),
      readyTimeoutMs: 15_000,
    });

    const t0 = performance.now();
    const res1 = await host.ensureReady({ requestId: "req-null" });
    assert.ok(performance.now() - t0 < 200);
    assert.equal(res1.ok, false);
    if (!res1.ok) assert.equal(res1.reason, "unavailable");
    assert.equal(host.canHostTabs(), false);
    assert.deepEqual(availability, [false]);

    mode = "throw";
    const res2 = await host.ensureReady({ requestId: "req-throw" });
    assert.equal(res2.ok, false);
    if (!res2.ok) assert.equal(res2.reason, "unavailable");
    assert.ok(logs.some((line) => line.includes("failed to create hidden background window error=Error")));
  });

  it("aborts wait immediately when hidden window closes, crashes (render-process-gone), or app begins quitting", async () => {
    const windows: FakeWindow[] = [];
    const availability: boolean[] = [];
    let nextId = 0;

    const host = createAgentTabHost({
      liveAppWindows: () => windows.filter((w) => !w.isDestroyed()),
      isAppUrl: (url) => url?.startsWith("goat2-dev://app/") === true,
      createHiddenWindow: () => {
        const win = new FakeWindow(++nextId);
        windows.push(win);
        return win;
      },
      isSubsystemsInstalled: () => true,
      onAvailabilityChange: (v) => availability.push(v),
      log: () => undefined,
      readyTimeoutMs: 15_000,
    });

    // 1. Window closes before ready
    const pClose = host.ensureReady({ requestId: "req-close" });
    windows.at(-1)!.closeNow();
    const rClose = await pClose;
    assert.equal(rClose.ok, false);
    if (!rClose.ok) assert.equal(rClose.reason, "unavailable");
    assert.equal(host.canHostTabs(), false);

    // 2. Renderer crashes before ready
    const pCrash = host.ensureReady({ requestId: "req-crash" });
    windows.at(-1)!.webContents.crashed = true;
    windows.at(-1)!.webContents.emit("render-process-gone", {}, { reason: "crashed", exitCode: 11 });
    const rCrash = await pCrash;
    assert.equal(rCrash.ok, false);
    if (!rCrash.ok) assert.equal(rCrash.reason, "unavailable");

    // 3. App quitting while waiting aborts immediately, and cancelled quit restores availability
    windows.length = 0;
    host.noteWindowOpened();
    const pQuit = host.ensureReady({ requestId: "req-quit" });
    host.setQuitting(true);
    const rQuit = await pQuit;
    assert.equal(rQuit.ok, false);
    if (!rQuit.ok) assert.equal(rQuit.reason, "unavailable");
    assert.equal(host.canHostTabs(), false);

    host.setQuitting(false);
    assert.equal(host.canHostTabs(), true);
  });

  it("aborts wait immediately when relay request is cancelled", async () => {
    const windows: FakeWindow[] = [];
    const host = createAgentTabHost({
      liveAppWindows: () => windows.filter((w) => !w.isDestroyed()),
      isAppUrl: (url) => url?.startsWith("goat2-dev://app/") === true,
      createHiddenWindow: () => {
        const win = new FakeWindow(1);
        windows.push(win);
        return win;
      },
      isSubsystemsInstalled: () => true,
      log: () => undefined,
      readyTimeoutMs: 15_000,
    });

    const reqId = `${"a".repeat(32)}.host-1:99`;
    const pending = host.ensureReady({ requestId: reqId });
    cancelRelayRequest(reqId);
    try {
      const res = await pending;
      assert.equal(res.ok, false);
      if (!res.ok) assert.equal(res.reason, "expired");
    } finally {
      settleRelayRequest(reqId);
    }
  });

  it("reserves reply headroom before short request deadlines so refusal reaches host before NoAnswer timeout", async () => {
    let clock = 10_000;
    let scheduledMs: number | null = null;
    let fireTimer: (() => void) | null = null;
    let created = 0;
    const windows: FakeWindow[] = [];
    const host = createAgentTabHost({
      liveAppWindows: () => windows.filter((w) => !w.isDestroyed()),
      isAppUrl: (url) => url?.startsWith("goat2-dev://app/") === true,
      createHiddenWindow: () => {
        created += 1;
        const win = new FakeWindow(created);
        windows.push(win);
        return win;
      },
      isSubsystemsInstalled: () => true,
      log: () => undefined,
      readyTimeoutMs: 15_000,
      deadlineHeadroomMs: 500,
      now: () => clock,
      setTimer: (run, ms) => {
        scheduledMs = ms;
        fireTimer = run;
        return 1;
      },
      clearTimer: () => undefined,
    });

    // 1. Remaining budget <= headroom fails immediately without even spawning a hidden window.
    const tooShort = await host.ensureReady({ requestId: "req-short", deadlineAt: clock + 400 });
    assert.equal(tooShort.ok, false);
    if (!tooShort.ok) assert.equal(tooShort.reason, "expired");
    assert.equal(created, 0, "must not spawn hidden window when remaining budget <= reply headroom");

    // 2. Remaining budget of 3000ms schedules timer for 2500ms (500ms before host deadline).
    const pending = host.ensureReady({ requestId: "req-3s", deadlineAt: clock + 3_000 });
    assert.equal(scheduledMs, 2_500);
    clock += 2_500;
    fireTimer!();
    const res = await pending;
    assert.equal(res.ok, false);
    if (!res.ok) assert.equal(res.reason, "expired");
    assert.ok(clock < 13_000, "refusal must settle strictly before host deadline");
  });
});

describe("hidden background window reveal & preload readiness (#7090)", () => {
  it("attachMainWindow.createInitialWindowReveal keeps stayHidden windows invisible and unfocused", () => {
    const attachSrc = readFileSync(new URL("./attachMainWindow.ts", import.meta.url), "utf8");
    const revealFnStart = attachSrc.indexOf("export function createInitialWindowReveal(");
    const revealFnEnd = attachSrc.indexOf("\nexport function attachPreviewWebviews(", revealFnStart);
    assert.ok(revealFnStart > 0 && revealFnEnd > revealFnStart);
    const snippet = stripTypeScriptTypes(
      `${attachSrc.slice(revealFnStart, revealFnEnd).replace("export function ", "function ")}\nmodule.exports = { createInitialWindowReveal };`,
      { mode: "strip" },
    );
    const mod = { exports: {} as { createInitialWindowReveal: (...args: any[]) => () => void } };
    runInNewContext(snippet, {
      module: mod,
      reveal: () => {
        throw new Error("stayHidden must never call reveal()");
      },
    });
    const win = new FakeWindow(1);
    let reconciled = 0;
    const revealOnLaunch = mod.exports.createInitialWindowReveal(
      win,
      true,
      () => false,
      () => {
        reconciled += 1;
      },
      true,
    );
    revealOnLaunch();
    assert.equal(win.visible, false);
    assert.equal(win.shown, 0);
    assert.equal(win.shownInactive, 0);
    assert.equal(win.focused, 0);
    assert.equal(win.maximized, 0);
    assert.equal(reconciled, 1);
  });

  it("preload.cts signals PREVIEW_AGENT_TAB_READY_CHANNEL active true on subscribe and false on last unsubscribe", () => {
    const sent: Array<[string, unknown]> = [];
    const exposed: Record<string, any> = {};
    const ipcRenderer = {
      sendSync: () => ({ wsUrl: null, token: null, build: { commit: "a", branch: "b", builtAt: null, dirty: false } }),
      send: (channel: string, payload: unknown) => sent.push([channel, payload]),
      invoke: () => Promise.resolve(),
      on: () => undefined,
      removeListener: () => undefined,
    };
    const source = readFileSync(new URL("../preload.cts", import.meta.url), "utf8");
    runInNewContext(stripTypeScriptTypes(source, { mode: "strip" }), {
      require: preloadRequire(() => ({
        ipcRenderer,
        contextBridge: { exposeInMainWorld: (name: string, value: unknown) => (exposed[name] = value) },
        webUtils: {},
      })),
      process,
      Date,
    });

    const off1 = exposed.goat2Desktop.preview.onAgentTab(() => undefined);
    const off2 = exposed.goat2Desktop.preview.onAgentTab(() => undefined);
    assert.deepEqual(JSON.parse(JSON.stringify(sent)), [[PREVIEW_AGENT_TAB_READY_CHANNEL, { active: true }]]);
    off1();
    off1(); // idempotent
    assert.equal(sent.length, 1, "must stay active while a second listener remains");
    off2();
    assert.deepEqual(JSON.parse(JSON.stringify(sent)), [
      [PREVIEW_AGENT_TAB_READY_CHANNEL, { active: true }],
      [PREVIEW_AGENT_TAB_READY_CHANNEL, { active: false }],
    ]);
  });
});

describe("ScreenRelay tabs_unavailable capability alignment (#7090)", () => {
  it("advertises tabs_unavailable when tab hosting is unavailable and clears it on recovery", async () => {
    const EPOCH = "0123456789abcdef0123456789abcdef";
    const CREDENTIAL = "C".repeat(43);
    let canHost = false;
    const sockets: Array<RelaySocket & { sent: Array<Record<string, unknown>>; receive(f: Record<string, unknown>): void }> = [];
    const relay = createScreenRelay({
      permissionGuideAvailable: true,
      canHostTabs: () => canHost,
      automation: {
        epoch: EPOCH,
        portFor: () =>
          ({
            openAgentTab: async () => ({ kind: "refused", reason: "unavailable", nothingSent: true, message: "no window" }),
            subscribe: () => () => undefined,
            dispose: () => undefined,
          }) as never,
      },
      connect: () => {
        const sock = {
          sent: [] as Array<Record<string, unknown>>,
          onopen: null as ((event: unknown) => void) | null,
          onmessage: null as ((event: { readonly data: unknown }) => void) | null,
          onclose: null as ((event: unknown) => void) | null,
          onerror: null as ((event: unknown) => void) | null,
          send(text: string) {
            this.sent.push(JSON.parse(text) as Record<string, unknown>);
          },
          close() {},
          receive(frame: Record<string, unknown>) {
            this.onmessage?.({ data: JSON.stringify(frame) });
          },
        };
        sockets.push(sock);
        return sock;
      },
      machine: "mac",
      log: () => undefined,
    });

    relay.update({ wsUrl: "ws://127.0.0.1:3873/ws", token: "tok", credential: CREDENTIAL });
    const sock = sockets[0]!;
    sock.onopen?.({});
    sock.receive({ type: "host_status", subId: "screen-relay-status", screenRelay: true, screenRelayCapUpdate: true });
    const attach1 = sock.sent.at(-1)!;
    assert.equal(attach1["type"], "desktop_screen_attach");
    assert.deepEqual(attach1["capabilities"], ["blocked_browser_hosts", "browser_capture_redaction", "permission_guide", "tabs_unavailable"]);
    sock.receive({ type: "command_result", reqId: attach1["reqId"], ok: true });

    // Recovery: desktop can host tabs again -> re-attaches without tabs_unavailable.
    canHost = true;
    relay.setTabHostAvailable(true);
    const attach2 = sock.sent.at(-1)!;
    assert.equal(attach2["type"], "desktop_screen_attach");
    assert.deepEqual(attach2["capabilities"], ["blocked_browser_hosts", "browser_capture_redaction", "permission_guide"]);
    sock.receive({ type: "command_result", reqId: attach2["reqId"], ok: true });

    // Unavailable again -> re-attaches with tabs_unavailable.
    canHost = false;
    relay.setTabHostAvailable(false);
    const attach3 = sock.sent.at(-1)!;
    assert.equal(attach3["type"], "desktop_screen_attach");
    assert.deepEqual(attach3["capabilities"], ["blocked_browser_hosts", "browser_capture_redaction", "permission_guide", "tabs_unavailable"]);
    relay.stop();
  });

  it("flushes availability transition that occurred before initial attach acknowledgment (!attached)", () => {
    const EPOCH = "0123456789abcdef0123456789abcdef";
    const CREDENTIAL = "C".repeat(43);
    let canHost = true;
    const sockets: Array<RelaySocket & { sent: Array<Record<string, unknown>>; receive(f: Record<string, unknown>): void }> = [];
    const relay = createScreenRelay({
      canHostTabs: () => canHost,
      automation: {
        epoch: EPOCH,
        portFor: () => ({ subscribe: () => () => undefined, dispose: () => undefined }) as never,
      },
      connect: () => {
        const sock = {
          sent: [] as Array<Record<string, unknown>>,
          onopen: null as ((event: unknown) => void) | null,
          onmessage: null as ((event: { readonly data: unknown }) => void) | null,
          onclose: null as ((event: unknown) => void) | null,
          onerror: null as ((event: unknown) => void) | null,
          send(text: string) {
            this.sent.push(JSON.parse(text) as Record<string, unknown>);
          },
          close() {},
          receive(frame: Record<string, unknown>) {
            this.onmessage?.({ data: JSON.stringify(frame) });
          },
        };
        sockets.push(sock);
        return sock;
      },
      machine: "mac",
      log: () => undefined,
    });

    relay.update({ wsUrl: "ws://127.0.0.1:3873/ws", token: "tok", credential: CREDENTIAL });
    const sock = sockets[0]!;
    sock.onopen?.({});
    sock.receive({ type: "host_status", subId: "screen-relay-status", screenRelay: true, screenRelayCapUpdate: true });
    const attach1 = sock.sent.at(-1)!;
    assert.deepEqual(attach1["capabilities"], ["blocked_browser_hosts", "browser_capture_redaction"]);
    // Transition happens BEFORE command_result arrives (!attached).
    canHost = false;
    relay.setTabHostAvailable(false);
    assert.equal(sock.sent.filter((f) => f["type"] === "desktop_screen_attach").length, 1);
    // Once command_result confirms attach1, relay immediately syncs the new tabs_unavailable state.
    sock.receive({ type: "command_result", reqId: attach1["reqId"], ok: true });
    const attach2 = sock.sent.at(-1)!;
    assert.equal(attach2["type"], "desktop_screen_attach");
    assert.deepEqual(attach2["capabilities"], ["blocked_browser_hosts", "browser_capture_redaction", "tabs_unavailable"]);
    relay.stop();
  });

  it("does not re-send desktop_screen_attach to an older host without screenRelayCapUpdate", () => {
    const EPOCH = "0123456789abcdef0123456789abcdef";
    const CREDENTIAL = "C".repeat(43);
    let canHost = true;
    const sockets: Array<RelaySocket & { sent: Array<Record<string, unknown>>; receive(f: Record<string, unknown>): void }> = [];
    const relay = createScreenRelay({
      canHostTabs: () => canHost,
      automation: {
        epoch: EPOCH,
        portFor: () => ({ subscribe: () => () => undefined, dispose: () => undefined }) as never,
      },
      connect: () => {
        const sock = {
          sent: [] as Array<Record<string, unknown>>,
          onopen: null as ((event: unknown) => void) | null,
          onmessage: null as ((event: { readonly data: unknown }) => void) | null,
          onclose: null as ((event: unknown) => void) | null,
          onerror: null as ((event: unknown) => void) | null,
          send(text: string) {
            this.sent.push(JSON.parse(text) as Record<string, unknown>);
          },
          close() {},
          receive(frame: Record<string, unknown>) {
            this.onmessage?.({ data: JSON.stringify(frame) });
          },
        };
        sockets.push(sock);
        return sock;
      },
      machine: "mac",
      log: () => undefined,
    });

    relay.update({ wsUrl: "ws://127.0.0.1:3873/ws", token: "tok", credential: CREDENTIAL });
    const sock = sockets[0]!;
    sock.onopen?.({});
    // Older host omits screenRelayCapUpdate.
    sock.receive({ type: "host_status", subId: "screen-relay-status", screenRelay: true });
    const attach1 = sock.sent.at(-1)!;
    assert.equal(attach1["type"], "desktop_screen_attach");
    sock.receive({ type: "command_result", reqId: attach1["reqId"], ok: true });

    // Availability changes must NOT trigger a destructive re-attach on an older host.
    canHost = false;
    relay.setTabHostAvailable(false);
    canHost = true;
    relay.setTabHostAvailable(true);
    assert.equal(sock.sent.filter((f) => f["type"] === "desktop_screen_attach").length, 1);
    relay.stop();
  });
});

describe("desktop.log main window close & renderer exit observability (#7090)", () => {
  it("main.ts and attachMainWindow.ts log structured main window create, closed, webContents destroyed, and render-process-gone events", () => {
    const main = readFileSync(new URL("../main.ts", import.meta.url), "utf8");
    const attach = readFileSync(new URL("./attachMainWindow.ts", import.meta.url), "utf8");
    assert.match(main, /attachMainWindowLifecycleLogs\(win,/u);
    assert.match(main, /win\.webContents\.on\("render-process-gone",/u);
    assert.match(attach, /main window \$\{event\}: id=\$\{winId\} contentsId=\$\{contentsId\} hidden=\$\{deps\.stayHidden\} liveWindows=\$\{deps\.liveWindowCount\(\)\}/u);
    assert.match(attach, /logWin\("created"\)/u);
    assert.match(attach, /win\.webContents\.once\("destroyed", \(\) => logWin\("webContents destroyed"\)\)/u);
    assert.match(attach, /logWin\("closed"\)/u);
  });
});
