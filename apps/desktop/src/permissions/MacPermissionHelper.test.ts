// Tests for MacPermissionHelper floating guide window, IPC routing, and grant read logging.
import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { it } from "node:test";
import {
  createDefaultGrantReadLogger,
  MacPermissionHelper,
  type GrantReadLogEntry,
} from "./MacPermissionHelper.ts";
import { createGuideController } from "./guideController.ts";
import { IPC_CHANNELS } from "../ipcChannels.ts";
import type { SettingsWindow } from "./MacSettingsWindow.ts";
function fixture(onIcon: () => void = () => {}, executable = "/Applications/GOAT.app/Contents/MacOS/GOAT") {
  const ipc = new EventEmitter(), windows: FakeWindow[] = [], drags: unknown[] = [], finder: string[] = [], messages: unknown[][] = [];
  let tick = () => {}, settings: (state: SettingsWindow) => void = () => {}, unavailable = () => {}, stopped = 0;
  const icon = { isEmpty: () => false, resize: () => icon, toDataURL: () => "data:image/png;base64,abc" };
  class FakeWindow extends EventEmitter {
    destroyed = false; visible = false; url = ""; bounds = { x: 0, y: 0, width: 560, height: 140 };
    webContents = Object.assign(new EventEmitter(), { mainFrame: {}, startDrag: (v: unknown) => drags.push(v), send: (...v: unknown[]) => messages.push(v), setWindowOpenHandler: () => {} });
    constructor(_options: unknown) { super(); windows.push(this); }
    isDestroyed() { return this.destroyed; } destroy() { if (!this.destroyed) { this.destroyed = true; this.emit("closed"); } } close() { this.destroy(); }
    async loadURL(url: string) { this.url = url; } hide() { this.visible = false; } showInactive() { this.visible = true; }
    isVisible() { return this.visible; } isFocused() { return false; } getBounds() { return this.bounds; } setBounds(v: typeof this.bounds) { this.bounds = v; }
  }
  const electron = { app: { getPath: () => executable }, BrowserWindow: FakeWindow, ipcMain: ipc,
    shell: { showItemInFolder: (path: string) => finder.push(path) }, screen: { getDisplayMatching: () => ({ workArea: { x: 0, y: 0, width: 1600, height: 1000 } }) },
    nativeImage: { createFromPath: () => icon, createThumbnailFromPath: async () => { onIcon(); return icon; } } } as unknown as typeof import("electron");
  const watch = (change: typeof settings, error: typeof unavailable) => { settings = change; unavailable = error; return () => { stopped++; }; };
  const timers = { setInterval: ((fn: () => void) => { tick = fn; return 1; }) as unknown as typeof setInterval, clearInterval: (() => {}) as typeof clearInterval };
  const defaultLogLines: string[] = [];
  return { helper: new MacPermissionHelper(electron, watch, timers, createDefaultGrantReadLogger((line) => defaultLogLines.push(line))), defaultLogLines, windows, ipc, drags, finder, messages, tick: async () => { tick(); await Promise.resolve(); await Promise.resolve(); }, settings: (v: SettingsWindow) => settings(v), unavailable: () => unavailable(), stopped: () => stopped };
}
const target = { bundlePath: "/Applications/GOAT.app/Contents/Helpers/Helper.app", name: `Helper <&"'` };
const open = (f: ReturnType<typeof fixture>, grant: () => boolean | Promise<boolean> = () => false) => f.helper.show("accessibility", "/preload.cjs", null, ["/icon.png"], grant, target);
it("escapes the name and routes only trusted frame drag, finder and close", async () => {
  const f = fixture(); await open(f); const w = f.windows[0]!; assert.match(decodeURIComponent(w.url), /Helper &lt;&amp;&quot;&#39;/);
  const event = { sender: w.webContents, senderFrame: w.webContents.mainFrame };
  f.ipc.emit(IPC_CHANNELS.MAC_PERMISSION_HELPER, { ...event, senderFrame: {} }, "drag"); assert.equal(f.drags.length, 0);
  f.ipc.emit(IPC_CHANNELS.MAC_PERMISSION_HELPER, event, "drag"); assert.equal((f.drags[0] as { file: string }).file, target.bundlePath);
  f.ipc.emit(IPC_CHANNELS.MAC_PERMISSION_HELPER, event, "finder"); assert.deepEqual(f.finder, [target.bundlePath]);
  f.ipc.emit(IPC_CHANNELS.MAC_PERMISSION_HELPER, event, "close"); assert.equal(w.destroyed, true); assert.equal(f.stopped(), 1);
});
it("switches to unanswered after two failures and back after recovery", async () => {
  const f = fixture(); let failing = false; await open(f, () => { if (failing) throw new Error("unanswered"); return false; });
  failing = true; await f.tick(); assert.equal(f.messages.length, 0); await f.tick(); assert.deepEqual(f.messages, [[IPC_CHANNELS.MAC_PERMISSION_HELPER, "unanswered"]]);
  failing = false; await f.tick(); assert.deepEqual(f.messages[1], [IPC_CHANNELS.MAC_PERMISSION_HELPER, "waiting"]); f.helper.close();
});
it("follows Settings, hides when unavailable, and closes with Settings", async () => {
  const f = fixture(); await open(f); const w = f.windows[0]!;
  f.settings({ x: 300, y: 100, width: 740, height: 600, frontmost: true }); assert.deepEqual(w.bounds, { x: 498, y: 708, width: 560, height: 140 }); assert.equal(w.visible, true);
  f.unavailable(); assert.equal(w.visible, false); f.settings({ x: 300, y: 100, width: 740, height: 600, frontmost: false }); assert.equal(w.visible, false);
  f.settings(null); assert.equal(w.destroyed, true);
});
it("closes when granted and suppresses superseded opens", async () => {
  const f = fixture(); let granted = false; await open(f, () => granted); granted = true; await f.tick(); assert.equal(f.windows[0]!.destroyed, true);
  let release!: (v: boolean) => void; const pending = new Promise<boolean>(resolve => { release = resolve; });
  const first = open(f, () => pending); await open(f); release(false); assert.equal(await first, false); assert.equal(f.windows.length, 2); f.helper.close();
});

it("does not create a window when deadline passes during helper grant check", async () => {
  const f = fixture(); let expired = false;
  const show = f.helper.show.bind(f.helper) as (...args: any[]) => Promise<boolean>;
  assert.equal(await show("accessibility", "/preload", null, ["/icon"], async () => { expired = true; return false; }, target, () => expired), false);
  assert.equal(f.windows.length, 0);
});

it("refuses expired without creating a window when icon lookup crosses the deadline", async () => {
  let now = 0;
  const f = fixture(() => { now = 100; });
  const controller = createGuideController({ helper: f.helper, platform: "darwin", packaged: true,
    executable: "/Applications/GOAT.app/Contents/MacOS/GOAT", preload: "/preload", icons: ["/icon"],
    granted: () => false, resolveTarget: (path) => path, targetAvailable: () => true });
  const result = await controller.showPermissionGuide("id", "accessibility", "host", { target, expired: () => now >= 100 });
  assert.deepEqual(result, { refused: true, reason: "expired" });
  assert.equal(f.windows.length, 0);
});

it("renders helper target name and drags/reveals the helper bundle", async () => {
  const f = fixture(() => {}, "/Applications/GOAT 2 (Dev).app/Contents/MacOS/GOAT 2 (Dev)");
  const helperTarget = {
    bundlePath: "/Users/test/.goat2-dev/computer-use-helper/GOAT Computer Use.app",
    name: "GOAT Computer Use",
  };
  await f.helper.show("accessibility", "/preload.cjs", null, ["/icon.png"], () => false, helperTarget);
  const w = f.windows[0]!;
  const html = decodeURIComponent(w.url);
  assert.match(html, /Drag GOAT Computer Use into the list, then turn it on/);
  assert.doesNotMatch(html, /Drag GOAT into the list/);
  const event = { sender: w.webContents, senderFrame: w.webContents.mainFrame };
  f.ipc.emit(IPC_CHANNELS.MAC_PERMISSION_HELPER, event, "drag");
  assert.equal((f.drags[0] as { file: string }).file, helperTarget.bundlePath);
  f.ipc.emit(IPC_CHANNELS.MAC_PERMISSION_HELPER, event, "finder");
  assert.deepEqual(f.finder, [helperTarget.bundlePath]);
  f.helper.close();
});

it("derives display name from bundle basename when target is omitted or target name is blank", async () => {
  const f = fixture(() => {}, "/Applications/GOAT 2 (Dev).app/Contents/MacOS/GOAT 2 (Dev)");
  await f.helper.show("screen-recording", "/preload.cjs", null, ["/icon.png"], () => false);
  const ownHtml = decodeURIComponent(f.windows[0]!.url);
  assert.match(ownHtml, /Drag GOAT 2 \(Dev\) into the list, then turn it on/);

  await f.helper.show("screen-recording", "/preload.cjs", null, ["/icon.png"], () => false, {
    bundlePath: "/Users/test/.goat2-dev/computer-use-helper/GOAT Computer Use.app",
    name: "   ",
  });
  const blankTargetHtml = decodeURIComponent(f.windows[1]!.url);
  assert.match(blankTargetHtml, /Drag GOAT Computer Use into the list, then turn it on/);
  f.helper.close();
});

it("emits structured, secret-free grant read logs and auto-closes cleanly on zero-restart recovery", async () => {
  const f = fixture();
  const logs: GrantReadLogEntry[] = [];
  let mode: "missing" | "unanswered" | "granted" = "missing";
  let focused = 0;
  let shown = 0;
  const owner = Object.assign(new EventEmitter(), {
    isDestroyed: () => false,
    show: () => { shown++; },
    focus: () => { focused++; },
  }) as unknown as import("electron").BrowserWindow;

  const helperTarget = {
    bundlePath: "/Applications/GOAT.app/Contents/Helpers/GOAT 2 Computer Use (Dev).app",
    name: "GOAT 2 Computer Use (Dev)",
  };
  await f.helper.show(
    "accessibility",
    "/preload.cjs",
    owner,
    ["/icon.png"],
    () => {
      if (mode === "unanswered") throw new Error("helper pipe closed");
      return mode === "granted";
    },
    helperTarget,
    undefined,
    (entry) => logs.push(entry),
  );
  const w = f.windows[0]!;
  assert.equal(w.destroyed, false);
  assert.equal(logs.length, 1);
  assert.equal(logs[0]!.outcome, "missing");
  assert.equal(logs[0]!.permission, "accessibility");
  assert.equal(logs[0]!.targetName, "GOAT 2 Computer Use (Dev)");
  assert.equal(logs[0]!.consecutiveFailures, 0);

  mode = "unanswered";
  await f.tick();
  await f.tick();
  assert.equal(logs[1]!.outcome, "unanswered");
  assert.equal(logs[1]!.consecutiveFailures, 1);
  assert.equal(logs[2]!.outcome, "unanswered");
  assert.equal(logs[2]!.consecutiveFailures, 2);
  assert.deepEqual(f.messages, [[IPC_CHANNELS.MAC_PERMISSION_HELPER, "unanswered"]]);

  // Grant turns on without app restart: guide auto-closes and restores owner focus.
  mode = "granted";
  await f.tick();
  assert.equal(logs[3]!.outcome, "granted");
  assert.equal(logs[3]!.consecutiveFailures, 0);
  assert.equal(w.destroyed, true);
  assert.equal(shown, 1);
  assert.equal(focused, 1);
});

it("wires createDefaultGrantReadLogger through formatGrantReadLog for missing, unanswered, and granted reads", async () => {
  const f = fixture();
  let mode: "missing" | "unanswered" | "granted" = "missing";
  const helperTarget = {
    bundlePath: "/Applications/GOAT.app/Contents/Helpers/GOAT 2 Computer Use (Dev).app",
    name: "GOAT 2 Computer Use (Dev)",
  };
  await f.helper.show(
    "screen-recording",
    "/preload.cjs",
    null,
    ["/icon.png"],
    () => {
      if (mode === "unanswered") throw new Error("timeout");
      return mode === "granted";
    },
    helperTarget,
  );
  mode = "unanswered";
  await f.tick();
  mode = "granted";
  await f.tick();

  assert.equal(f.defaultLogLines.length, 3);
  assert.match(
    f.defaultLogLines[0]!,
    /^cua-grant-read bundle=GOAT 2 Computer Use \(Dev\) kind=missing_permission accessibility=true screenRecording=false waitedMs=\d+$/,
  );
  assert.match(
    f.defaultLogLines[1]!,
    /^cua-grant-read bundle=GOAT 2 Computer Use \(Dev\) kind=helper_unanswered summary="Helper did not answer \(consecutive_failures=1\)"$/,
  );
  assert.match(
    f.defaultLogLines[2]!,
    /^cua-grant-read bundle=GOAT 2 Computer Use \(Dev\) kind=ready accessibility=true screenRecording=true waitedMs=\d+$/,
  );
});

it("deduplicates repeated steady grant-read polls while logging state transitions and unreachable probes", async () => {
  const lines: string[] = [];
  const log = createDefaultGrantReadLogger((line) => lines.push(line));

  // Repeated missing polls with varying durations only log once.
  log({ permission: "accessibility", targetName: "GOAT Computer Use", outcome: "missing", consecutiveFailures: 0, durationMs: 2 });
  log({ permission: "accessibility", targetName: "GOAT Computer Use", outcome: "missing", consecutiveFailures: 0, durationMs: 7 });
  log({ permission: "accessibility", targetName: "GOAT Computer Use", outcome: "missing", consecutiveFailures: 0, durationMs: 4 });
  assert.equal(lines.length, 1);

  // Unreachable / unanswered probes always log.
  log({ permission: "accessibility", targetName: "GOAT Computer Use", outcome: "unanswered", consecutiveFailures: 1, durationMs: 50 });
  log({ permission: "accessibility", targetName: "GOAT Computer Use", outcome: "unanswered", consecutiveFailures: 2, durationMs: 65 });
  assert.equal(lines.length, 3);
  assert.match(lines[1]!, /kind=helper_unanswered.*consecutive_failures=1/);
  assert.match(lines[2]!, /kind=helper_unanswered.*consecutive_failures=2/);

  // Recovery back to missing logs once; subsequent duplicate missing polls stay suppressed.
  log({ permission: "accessibility", targetName: "GOAT Computer Use", outcome: "missing", consecutiveFailures: 0, durationMs: 3 });
  log({ permission: "accessibility", targetName: "GOAT Computer Use", outcome: "missing", consecutiveFailures: 0, durationMs: 5 });
  assert.equal(lines.length, 4);
  assert.match(lines[3]!, /kind=missing_permission/);

  // Transition to granted logs once; repeated healthy polls do not spam.
  log({ permission: "accessibility", targetName: "GOAT Computer Use", outcome: "granted", consecutiveFailures: 0, durationMs: 1 });
  log({ permission: "accessibility", targetName: "GOAT Computer Use", outcome: "granted", consecutiveFailures: 0, durationMs: 2 });
  assert.equal(lines.length, 5);
  assert.match(lines[4]!, /kind=ready/);

  // Also verify steady polls inside MacPermissionHelper.show do not spam defaultLogLines.
  const f = fixture();
  let mode: "missing" | "unanswered" | "granted" = "missing";
  await f.helper.show(
    "accessibility",
    "/preload.cjs",
    null,
    ["/icon.png"],
    () => {
      if (mode === "unanswered") throw new Error("unreachable");
      return mode === "granted";
    },
    { bundlePath: "/Applications/GOAT.app/Contents/Helpers/Helper.app", name: "Helper" },
  );
  await f.tick();
  await f.tick();
  await f.tick();
  assert.equal(f.defaultLogLines.length, 1);

  mode = "unanswered";
  await f.tick();
  await f.tick();
  assert.equal(f.defaultLogLines.length, 3);

  mode = "granted";
  await f.tick();
  assert.equal(f.defaultLogLines.length, 4);
});
it("escapes localized guide text before embedding it in HTML", async () => {
  const { setDesktopUiStrings } = await import("../i18n/desktopText.ts");
  assert.equal(setDesktopUiStrings({ locale: "ko", strings: { permissionDrag: "<b>{name}</b>" } }), true);
  const f = fixture();
  try {
    await open(f);
    const html = decodeURIComponent(f.windows[0]!.url);
    assert.match(html, /&lt;b&gt;Helper/);
    assert.doesNotMatch(html, /<b>Helper/);
  } finally {
    f.helper.close();
    setDesktopUiStrings({ locale: "en", strings: {} });
  }
});
