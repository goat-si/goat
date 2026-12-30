import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { handleSecretCapture, SecretCaptureGuard } from "../app/SecretCaptureGuard.ts";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import type { DesktopNotificationLike } from "../notifications/desktopNotificationService.ts";
import { installDesktopNotificationIpc, type NotificationContents } from "../notifications/desktopNotificationIpc.ts";
import {
  createBackgroundThrottlingController,
  type BackgroundThrottlingWebContentsLike,
} from "./backgroundThrottling.ts";
import {
  createThreadPopoutManager,
  MAX_THREAD_POPOUTS,
  parsePopoutDock,
  parseThreadPopoutRef,
  parseThreadPopoutRequest,
  threadOpenKey,
  threadPopoutNavigation,
  threadPopoutKey,
  threadPopoutUrl,
  type ThreadPopoutRequest,
} from "./threadPopoutWindow.ts";

class FakeContents implements BackgroundThrottlingWebContentsLike {
  destroyed = false;
  throttled = true;
  readonly listeners = new Map<string, Array<(...args: unknown[]) => void>>();
  readonly id: number;
  constructor(id: number) {
    this.id = id;
  }
  isDestroyed() {
    return this.destroyed;
  }
  getBackgroundThrottling() {
    return this.throttled;
  }
  setBackgroundThrottling(allowed: boolean) {
    if (this.destroyed) throw new Error("Object has been destroyed");
    this.throttled = allowed;
  }
  on(event: string, listener: (...args: unknown[]) => void) {
    this.listeners.set(event, [...(this.listeners.get(event) ?? []), listener]);
    return this;
  }
  once(event: string, listener: (...args: unknown[]) => void) {
    return this.on(event, listener);
  }
  emit(event: string, ...args: unknown[]) {
    for (const listener of this.listeners.get(event) ?? []) listener(...args);
  }
}

let nextContentsId = 1;
class FakeWindow {
  destroyed = false;
  minimized = false;
  focusCount = 0;
  closeCount = 0;
  readonly protection: boolean[] = [];
  readonly webContents = new FakeContents(nextContentsId++);
  readonly listeners = new Map<string, Array<() => void>>();
  readonly request: ThreadPopoutRequest | undefined;
  constructor(request?: ThreadPopoutRequest) {
    this.request = request;
  }
  isDestroyed() {
    return this.destroyed;
  }
  isMinimized() {
    return this.minimized;
  }
  restore() {
    this.minimized = false;
  }
  show() {}
  focus() {
    this.focusCount += 1;
  }
  setContentProtection(enabled: boolean) {
    if (this.destroyed) throw new Error("Object has been destroyed");
    this.protection.push(enabled);
  }
  on(event: string, listener: () => void) {
    this.listeners.set(event, [...(this.listeners.get(event) ?? []), listener]);
    return this;
  }
  once(event: string, listener: () => void) {
    return this.on(event, listener);
  }
  /** Electron's order: the window goes away, then "closed", then its web contents is destroyed. */
  close() {
    this.closeCount += 1;
    if (this.destroyed) return;
    this.destroyed = true;
    for (const listener of this.listeners.get("closed") ?? []) listener();
    this.webContents.destroyed = true;
    this.webContents.emit("destroyed");
  }
}
const asBrowserWindow = (win: FakeWindow) => win as unknown as Electron.BrowserWindow;

function setup(options: { readonly createFails?: boolean } = {}) {
  const main = new FakeWindow();
  const created: FakeWindow[] = [];
  const closed: unknown[] = [];
  const reclaimed: FakeWindow[] = [];
  const guard = new SecretCaptureGuard();
  const manager = createThreadPopoutManager<FakeWindow>({
    createWindow: (request) => {
      if (options.createFails) throw new Error("no display");
      const win = new FakeWindow(request);
      created.push(win);
      return win;
    },
    mainContents: () => (main.isDestroyed() ? undefined : main.webContents),
    secretCapture: { register: (win) => guard.register(asBrowserWindow(win)) },
    idleReclaim: { attach: (win) => reclaimed.push(win) },
    onClosed: (ref) => closed.push(ref),
    log: () => {},
  });
  return { main, created, guard, manager, closed, reclaimed };
}

describe("thread popout windows", () => {
  it("opens at most eight popouts and makes room again when one closes", () => {
    const { manager, created } = setup();
    for (let i = 0; i < MAX_THREAD_POPOUTS; i += 1) {
      assert.deepEqual(manager.open({ threadId: "t-" + i, machineId: null }), { ok: true, focused: false });
    }
    assert.deepEqual(manager.open({ threadId: "t-9", machineId: null }), { ok: false, reason: "limit", limit: 8 });
    assert.equal(created.length, 8);
    // A popped-out thread still focuses at the cap.
    assert.deepEqual(manager.open({ threadId: "t-3", machineId: null }), { ok: true, focused: true });

    created[2]!.close();
    assert.deepEqual(manager.open({ threadId: "t-9", machineId: null }), { ok: true, focused: false });
    assert.equal(manager.list().length, 8);
  });

  it("leaves an unrelated screencast hold on the main window intact while popouts open and close", () => {
    const { manager, main } = setup();
    const controller = createBackgroundThrottlingController();
    controller.attachWindow(main);
    const releaseCapture = controller.acquire("preview-frame-capture");
    manager.open({ threadId: "a", machineId: null });
    manager.close({ threadId: "a", machineId: null });
    assert.equal(main.webContents.throttled, false, "the capture still needs the main window");

    manager.open({ threadId: "a", machineId: null });
    releaseCapture();
    assert.equal(main.webContents.throttled, true, "releasing capture lets the main window throttle even with a popout open");
    manager.closeAll();
    assert.equal(main.webContents.throttled, true);
  });

  it("closes every popout when the main window goes, without touching its destroyed contents", () => {
    const { manager, created, main } = setup();
    manager.open({ threadId: "a", machineId: null });
    manager.open({ threadId: "b", machineId: "node-b" });
    main.close();
    manager.closeAll();
    assert.deepEqual(created.map((win) => win.closeCount), [1, 1]);
    assert.deepEqual(manager.list(), []);
    assert.equal(manager.windows().length, 0);
  });

  it("gives each popout its own secret-capture holds and drops them when it closes", () => {
    const { manager, created, main, guard } = setup();
    manager.open({ threadId: "a", machineId: null });
    manager.open({ threadId: "b", machineId: null });
    const [first, second] = created as [FakeWindow, FakeWindow];

    // A reveal in the first popout (the IPC handler resolves the sender's own window).
    assert.deepEqual(handleSecretCapture(guard, true, asBrowserWindow(first), { active: true, token: "reveal-1" }, "darwin"), { applied: true });
    assert.deepEqual(first.protection, [true]);
    assert.deepEqual(second.protection, [], "the other popout is not protected");
    assert.deepEqual(main.protection, [], "the main window is not protected");
    assert.equal(guard.isProtected(asBrowserWindow(first)), true);

    guard.acquire(asBrowserWindow(second), "reveal-2");
    first.close();
    assert.equal(guard.isProtected(asBrowserWindow(first)), false, "closing drops the popout's holds");
    assert.deepEqual(first.protection, [true], "no call reaches the destroyed window");
    assert.equal(guard.isProtected(asBrowserWindow(second)), true);

    guard.release(asBrowserWindow(second), "reveal-2");
    assert.deepEqual(second.protection, [true, false]);
  });

  it("routes a notification click to the popout showing its thread instead of the main window", () => {
    const { manager, created, main } = setup();
    manager.open({ threadId: "local-1", machineId: null });
    manager.open({ threadId: "remote-1", machineId: "node-b" });
    const clicks: Array<() => void> = [];
    const revealed: number[] = [];
    const handlers = new Map<string, (event: never, payload?: unknown) => unknown>();
    const mainWindow = { webContents: main.webContents as unknown as NotificationContents & { sent?: unknown }, isDestroyed: () => false };
    const sent: Array<[string, unknown]> = [];
    Object.assign(main.webContents, {
      getURL: () => "goat2://app/",
      send: (channel: string, payload: unknown) => sent.push([channel, payload]),
    });
    installDesktopNotificationIpc(
      { handle: (channel, listener) => handlers.set(channel, listener), on: (channel, listener) => handlers.set(channel, listener) },
      {
        platform: "darwin",
        trusted: () => true,
        create: () => {
          const n = {
            show() {},
            close() {},
            on(event: string, listener: () => void) {
              if (event === "click") clicks.push(listener);
              return n;
            },
          } as unknown as DesktopNotificationLike;
          return n;
        },
        liveAppWindows: () => [mainWindow],
        isAppUrl: () => true,
        reveal: (win) => revealed.push(win.webContents.id),
        focusThreadWindow: (threadKey) => manager.focusThread(threadKey),
        log: () => {},
        supported: () => true,
        appUserModelId: "si.goat.goat2.dev",
        openExternal: async () => undefined,
      },
    );
    handlers.get(IPC_CHANNELS.NOTIFICATION_CLICK_READY)?.({ sender: main.webContents } as never);
    const show = (id: string, threadId: string) =>
      handlers.get(IPC_CHANNELS.NOTIFICATION_SHOW)?.({ sender: main.webContents } as never, { id, threadId, title: "Done" });

    show("n-remote", threadOpenKey({ threadId: "remote-1", machineId: "node-b" }));
    clicks.at(-1)?.();
    assert.equal(created[1]!.focusCount, 1, "the remote thread's popout came forward");
    assert.deepEqual(revealed, [], "the main window stayed behind");
    assert.deepEqual(sent, [], "the main page did not navigate to the thread");

    show("n-other", "not-popped-out");
    clicks.at(-1)?.();
    assert.deepEqual(revealed, [main.webContents.id]);
    assert.deepEqual(sent, [[IPC_CHANNELS.NOTIFICATION_CLICK, { id: "n-other", threadId: "not-popped-out" }]]);
    assert.equal(created[0]!.focusCount, 0);
  });

  it("keeps mainWindowChanged safe when the main window is replaced while a popout is open", () => {
    let main = new FakeWindow();
    const first = main;
    const manager = createThreadPopoutManager<FakeWindow>({
      createWindow: () => new FakeWindow(),
      mainContents: () => (main.isDestroyed() ? undefined : main.webContents),
      secretCapture: { register: () => {} },
    });
    manager.open({ threadId: "a", machineId: null });
    assert.equal(first.webContents.throttled, true);
    main = new FakeWindow();
    manager.mainWindowChanged();
    assert.equal(first.webContents.throttled, true);
    assert.equal(main.webContents.throttled, true);
    manager.closeAll();
    assert.equal(main.webContents.throttled, true);
  });
});

describe("thread popout requests and placement", () => {
  it("accepts a thread reference with optional bounds and refuses anything else", () => {
    assert.deepEqual(parseThreadPopoutRequest({ threadId: "t-1" }), { threadId: "t-1", machineId: null });
    assert.deepEqual(parseThreadPopoutRequest({ threadId: "t-1", machineId: "node-b", bounds: { width: 600.4, height: 700 } }), {
      threadId: "t-1",
      machineId: "node-b",
      bounds: { width: 600, height: 700 },
    });
    for (const bad of [
      null,
      "t-1",
      {},
      { threadId: "" },
      { threadId: ".." },
      { threadId: "a/b" },
      { threadId: "a b" },
      { threadId: "a%2F" },
      { threadId: "x".repeat(257) },
      { threadId: "t", machineId: 3 },
      { threadId: "t", bounds: { width: Number.NaN, height: 10 } },
      { threadId: "t", bounds: { width: 10, height: 10, x: 5 } },
      // A remote reference whose cards key is longer than the main window's deep-link handler takes.
      { threadId: "t".repeat(200), machineId: "n".repeat(60) },
    ]) {
      assert.equal(parseThreadPopoutRequest(bad), null, JSON.stringify(bad));
    }
    assert.notEqual(parseThreadPopoutRequest({ threadId: "t".repeat(200) }), null, "a local id up to 256 characters");
  });

  it("keeps a popout on its own page: other app pages open in the main window, other popouts never, the rest in the browser", () => {
    const own = "goat2://app/popout/thread/t-1?machine=node-b";
    const isAppUrl = (url: string) => url.startsWith("goat2://app/");
    assert.equal(threadPopoutNavigation(own, own, isAppUrl), "stay");
    assert.equal(threadPopoutNavigation("goat2://app/popout/thread/t-1", own, isAppUrl), "refuse", "same id, another machine");
    assert.equal(threadPopoutNavigation("goat2://app/", own, isAppUrl), "main-window", "the full app never loads in a popout");
    assert.equal(threadPopoutNavigation("goat2://app/popout/thread/t-2", own, isAppUrl), "refuse", "never in the main window");
    assert.equal(threadPopoutNavigation("https://example.com/", own, isAppUrl), "external");
  });

  it("parses, validates, keys, builds URLs, and isolates standalone file, diff, and terminal surface popouts", () => {
    const base = { threadId: "thr_1", machineId: null, environmentId: "local" };
    const file = { ...base, machineId: "node-b", surface: "file", targetPath: "src/app/hello world.ts" };
    const diff = { ...base, surface: "diff", diffScope: "turn", turnId: "run_42", targetPath: "src/index.ts" };
    const terminal = { ...base, surface: "terminal", terminalId: "term_9", cwd: "/Users/dev/project" };
    const fileRef = parseThreadPopoutRequest({ ...file });
    const diffRef = parseThreadPopoutRequest({ ...diff });
    const termRef = parseThreadPopoutRequest({ ...terminal });
    assert.deepEqual(fileRef, file);
    assert.deepEqual(diffRef, diff);
    assert.deepEqual(termRef, terminal);

    // Fail-closed validation: bad surface, missing required fields, traversal, control chars, raw :remote: threadId.
    for (const bad of [
      { threadId: "thr_1", surface: "settings" },
      { threadId: "thr_1", surface: "file" },
      { threadId: "thr_1", surface: "file", targetPath: "../secret.env" },
      { threadId: "thr_1", surface: "file", targetPath: "a/.. /b" },
      { threadId: "thr_1", surface: "file", targetPath: "/etc/passwd" },
      { threadId: "thr_1", surface: "file", targetPath: "C:\\Windows\\win.ini" },
      { threadId: "thr_1", surface: "file", targetPath: "~/id_rsa" },
      { threadId: "thr_1", surface: "file", targetPath: "src/a.ts\u0000" },
      { threadId: "thr_1", surface: "file", targetPath: "." },
      { threadId: "thr_1", surface: "file", targetPath: " src/a.ts" },
      { threadId: "thr_1", surface: "terminal" },
      { threadId: "thr_1", surface: "terminal", terminalId: "bad id" },
      { threadId: "thr_1", surface: "terminal", terminalId: "term_1", cwd: "/tmp/\u0007" },
      { threadId: "thr_1", surface: "diff", diffScope: "evil" },
      { threadId: ':remote:["node-b","thr_1"]', surface: "diff" },
      { threadId: ':remote:["node-b","thr_1"]' },
    ]) {
      assert.equal(parseThreadPopoutRequest(bad), null, JSON.stringify(bad));
    }

    // URL building preserves surface query params and safeAppearance.
    assert.equal(
      threadPopoutUrl("goat2://app/?safeAppearance=1", fileRef!),
      "goat2://app/popout/thread/thr_1?machine=node-b&surface=file&env=local&path=src%2Fapp%2Fhello+world.ts&safeAppearance=1",
    );
    assert.equal(
      threadPopoutUrl("goat2://app/", diffRef!),
      "goat2://app/popout/thread/thr_1?surface=diff&env=local&path=src%2Findex.ts&scope=turn&turnId=run_42",
    );
    assert.equal(
      threadPopoutUrl("goat2://app/", termRef!),
      "goat2://app/popout/thread/thr_1?surface=terminal&env=local&terminalId=term_9&cwd=%2FUsers%2Fdev%2Fproject",
    );

    // Navigation guard enforces exact canonical query params (rejects v1fixture, fake, duplicate params, other /popout/*).
    const ownFile = threadPopoutUrl("goat2://app/", fileRef!);
    const isAppUrl = (url: string) => url.startsWith("goat2://app/");
    assert.equal(threadPopoutNavigation(ownFile, ownFile, isAppUrl), "stay");
    assert.equal(threadPopoutNavigation(ownFile + "&v1fixture=1", ownFile, isAppUrl), "refuse");
    assert.equal(threadPopoutNavigation(ownFile + "&fake=demo", ownFile, isAppUrl), "refuse");
    assert.equal(threadPopoutNavigation(ownFile + "&path=other.ts", ownFile, isAppUrl), "refuse");
    assert.equal(threadPopoutNavigation("goat2://app/popout/other", ownFile, isAppUrl), "refuse");
    assert.equal(threadPopoutNavigation("goat2://app/", ownFile, isAppUrl), "main-window");
    assert.equal(threadPopoutNavigation("https://example.com/", ownFile, isAppUrl), "external");

    // Manager: thread + file + diff + terminal coexist for the same thread; dedupe focuses; focusThread/list/onClosed isolate surface popouts.
    const { manager, created: windows, closed: closedRefs } = setup();

    assert.deepEqual(manager.open({ threadId: "thr_1", machineId: null }), { ok: true, focused: false });
    assert.deepEqual(manager.open(diffRef!), { ok: true, focused: false });
    assert.deepEqual(manager.open(termRef!), { ok: true, focused: false });
    assert.deepEqual(manager.open(diffRef!), { ok: true, focused: true });
    assert.equal(windows.length, 3);
    assert.equal(windows[1]!.focusCount, 1);

    // list() only reports thread popouts (so outbox ownership is never polluted by surface popouts).
    assert.deepEqual(manager.list(), [{ threadId: "thr_1", machineId: null }]);
    // focusThread() focuses the thread popout, NOT a surface popout.
    assert.equal(manager.focusThread("thr_1"), true);
    assert.equal(windows[0]!.focusCount, 1);
    assert.equal(windows[2]!.focusCount, 0);

    // Closing a surface popout closes ONLY that surface window and does NOT emit onClosed thread-outbox adoption.
    assert.equal(manager.close(diffRef!), true);
    assert.equal(windows[1]!.destroyed, true);
    assert.equal(windows[0]!.destroyed, false);
    assert.deepEqual(closedRefs, []);

    // Closing the thread popout still emits onClosed.
    assert.equal(manager.close({ threadId: "thr_1", machineId: null }), true);
    assert.deepEqual(closedRefs, [{ threadId: "thr_1", machineId: null }]);
    // focusThread returns false when only a terminal surface popout remains open.
    assert.equal(manager.focusThread("thr_1"), false);

    // Surface popout opened without environmentId still closes cleanly when docked with default "goat2-local".
    const implicit = { threadId: "thr_2", machineId: null, surface: "file", targetPath: "README.md" } as const;
    assert.deepEqual(manager.open(parseThreadPopoutRequest(implicit)!), { ok: true, focused: false });
    assert.equal(manager.close({ ...implicit, environmentId: "goat2-local" }), true);
  });
});

describe("file windows at a line and diff windows per turn", () => {
  const file = { threadId: "t1", machineId: null, surface: "file", targetPath: "src/a.ts" };
  const diff = { threadId: "t1", machineId: null, surface: "diff", diffScope: "turn" };

  it("takes a line for a file, puts it in the page's address and refuses anything else", () => {
    const ref = parseThreadPopoutRef({ ...file, line: 20 });
    assert.equal(ref?.line, 20);
    assert.equal(new URL(threadPopoutUrl("goat2://app/", ref!)).searchParams.get("line"), "20");
    for (const line of [0, -1, 1.5, "20", 1e9, Number.NaN]) assert.equal(parseThreadPopoutRef({ ...file, line }), null);
  });

  it("gives another line, turn or base its own window, and the same one its open window", () => {
    const key = (raw: object) => threadPopoutKey(parseThreadPopoutRef(raw)!);
    assert.notEqual(key({ ...file, line: 10 }), key({ ...file, line: 200 }));
    assert.equal(key({ ...file, line: 10 }), key({ ...file, line: 10 }));
    assert.notEqual(key({ ...diff, turnId: "run-1" }), key({ ...diff, turnId: "run-2" }));
    assert.notEqual(key({ ...diff, diffScope: "branch", baseRef: "main" }), key({ ...diff, diffScope: "branch", baseRef: "dev" }));
  });
});

describe("handing a tab from a popout to the main window", () => {
  it("keeps the popout only while docking, and takes a tab only as bounded text", () => {
    const ref = { threadId: "t 1", machineId: "node-b" };
    const link = { kind: "thread", threadId: threadOpenKey(ref), url: "goat-thread://v1/t%201" };
    assert.deepEqual(parsePopoutDock({ dock: true }, ref), { keepOpen: false, link });
    assert.deepEqual(parsePopoutDock({ keepOpen: true, panelTab: "{}" }, ref), { keepOpen: false, link: null });
    assert.deepEqual(parsePopoutDock({ dock: true, keepOpen: true, panelTab: "{}" }, ref), { keepOpen: true, link: { ...link, panelTab: "{}" } });
    for (const panelTab of [{}, 1, "x".repeat(16_385)]) assert.deepEqual(parsePopoutDock({ dock: true, panelTab }, ref).link, link);
  });
});
