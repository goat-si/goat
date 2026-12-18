import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";

// SB-01 readback of main.ts's ready handler: the gate itself is unit-tested in app/afterFirstPaint.test.ts; this pins
// that work the first frame does not need stays behind it, and that the tray and system wake follow createWindow().
const main = readFileSync(new URL("./main.ts", import.meta.url), "utf8");
const attachMainWindow = readFileSync(new URL("./window/attachMainWindow.ts", import.meta.url), "utf8");
const body = (start: string, end: string) => {
  const from = main.indexOf(start);
  assert.notEqual(from, -1, `main.ts lost ${start}`);
  const to = main.indexOf(end, from + start.length);
  assert.notEqual(to, -1, `main.ts lost ${end} after ${start}`);
  return main.slice(from, to);
};
const ready = () => body("void app.whenReady().then(async () => {", "\n  app.on(\"activate\"");

describe("desktop boot: post-paint work waits for the first window (SB-01)", () => {
  it("leaves preview partition creation to the first browser operation", () => {
    assert.doesNotMatch(ready(), /browserSessions\.getSession\(/u);
  });

  it("syncs the CLI shims only through the first-paint gate", () => {
    const sync = body("function syncCliShimsOnce(", "\n}\n");
    const gate = sync.indexOf("afterFirstPaint.run(");
    assert.ok(gate > 0, "syncCliShimsOnce must queue the sync on afterFirstPaint");
    assert.ok(sync.indexOf("lazy.syncCliShimsAtStartup(") > gate, "the shim sync runs inside the gated task");
    assert.equal([...main.matchAll(/lazy\.syncCliShimsAtStartup\(/gu)].length, 1);
  });

  it("registers protocol clients only through the gate", () => {
    const handler = ready();
    const at = handler.indexOf("registerProtocolClients({");
    assert.ok(at > 0, "ready handler lost registerProtocolClients");
    const gate = handler.lastIndexOf("afterFirstPaint.run(", at);
    assert.ok(gate > 0 && !handler.slice(gate, at).includes("});\n"), "registerProtocolClients must run inside an afterFirstPaint.run task");
  });

  it("configures the updater before the first window, outside the gate", () => {
    // A renderer's newer-host check may ask the updater to check before the first paint; an unconfigured updater
    // answers "not checked" and that version is never asked again.
    const handler = ready();
    const configure = handler.indexOf("\n    desktopUpdaterBackend.configure();\n");
    assert.ok(configure > 0, "the updater is configured directly in the ready handler");
    assert.ok(configure < handler.indexOf("if (liveAppWindows().length === 0) createWindow();"));
    assert.equal([...main.matchAll(/desktopUpdaterBackend\.configure\(\)/gu)].length, 1);
  });

  it("creates the first window before the tray and the system wake hooks, and starts the host after them", () => {
    const handler = ready();
    const create = handler.indexOf("if (liveAppWindows().length === 0) createWindow();");
    assert.ok(create > 0);
    assert.ok(handler.indexOf("lazy.installDesktopTray(") > create, "the tray installs after the first window exists");
    assert.ok(handler.indexOf("lazy.installDesktopSystemWake(") > create, "system wake installs after the first window exists");
    assert.ok(handler.indexOf("startHost();") > handler.indexOf("lazy.installDesktopTray("), "the host starts after the tray");
  });

  it("reveals the first window once on ready-to-show or a successful Linux app load", () => {
    const create = body("function createWindow(): BrowserWindow {", "\n}\n");
    assert.match(create, /afterFirstPaint\.arm\(\);/u);
    assert.match(create, /const revealOnLaunch = createInitialWindowReveal\(win,/u);
    assert.match(attachMainWindow, /if \(shown \|\| win\.isDestroyed\(\)\) return;\s*shown = true;/u);
    const show = create.slice(create.indexOf('win.once("ready-to-show", () => {'));
    assert.match(show.slice(0, 200), /afterFirstPaint\.painted\("ready-to-show"\);\s*revealOnLaunch\(\);/u);
    const loaded = create.slice(create.indexOf('win.webContents.on("did-finish-load", () => {'));
    assert.match(loaded.slice(0, 600), /isAppUrl\(win\.webContents\.getURL\(\)\)\) return;[\s\S]*if \(process\.platform === "linux"\) \{\s*afterFirstPaint\.painted\("did-finish-load"\);\s*revealOnLaunch\(\);/u);
  });

  it("reads whether a service host runs when the deferred shim sync runs, not when the host first was ready", () => {
    const sync = body("function syncCliShimsOnce(", "\n}\n");
    const task = sync.slice(sync.indexOf("afterFirstPaint.run("));
    assert.match(task, /runningServiceHost: \(\) => \{\s*const current = supervisor\.state;\s*return current\.mode === "attached" && current\.owner === "service";/u);
  });

  it("drops startup work still waiting for the first paint once the quit goes ahead", () => {
    const quit = body('app.on("will-quit", (event) => {', "\n});");
    assert.match(quit.slice(0, 300), /afterFirstPaint\.cancel\(\);/u);
  });

  it("starts host discovery early, builds the menu after createWindow, and defers snapshot shortcut behind first paint", () => {
    const handler = ready();
    const hostDiscovery = handler.indexOf("beginDesktopHostStart(");
    const ua = handler.indexOf("lazy.applyGlobalBrowserUserAgent(");
    const create = handler.indexOf("if (liveAppWindows().length === 0) createWindow();");
    const menu = handler.indexOf("refreshApplicationMenu();");
    const shortcut = handler.indexOf("macSnapShotIpc.syncShortcut()");
    assert.ok(hostDiscovery > 0 && ua > 0 && hostDiscovery < ua, "beginDesktopHostStart kicks off before UA/protocol setup");
    assert.ok(menu > create, "application menu builds after createWindow starts loading the renderer");
    const gate = handler.lastIndexOf("afterFirstPaint.run(", shortcut);
    assert.ok(gate > 0 && !handler.slice(gate, shortcut).includes("});\n"), "snapshot shortcut sync waits for afterFirstPaint");
    assert.match(main, /threadPopoutWindow:\s*\{[\s\S]*idleReclaim/u, "thread popouts receive idle memory reclaim");
  });
});
