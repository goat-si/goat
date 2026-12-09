import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";

// SB-01 readback of main.ts's ready handler: the gate itself is unit-tested in app/afterFirstPaint.test.ts; this pins
// that work the first frame does not need stays behind it, and that the tray and system wake follow createWindow().
const main = readFileSync(new URL("./main.ts", import.meta.url), "utf8");
const body = (start: string, end: string) => {
  const from = main.indexOf(start);
  assert.notEqual(from, -1, `main.ts lost ${start}`);
  const to = main.indexOf(end, from + start.length);
  assert.notEqual(to, -1, `main.ts lost ${end} after ${start}`);
  return main.slice(from, to);
};
const ready = () => body("void app.whenReady().then(async () => {", "\n  app.on(\"activate\"");

describe("desktop boot: post-paint work waits for the first window (SB-01)", () => {
  it("syncs the CLI shims only through the first-paint gate", () => {
    const sync = body("function syncCliShimsOnce(", "\n}\n");
    const gate = sync.indexOf("afterFirstPaint.run(");
    assert.ok(gate > 0, "syncCliShimsOnce must queue the sync on afterFirstPaint");
    assert.ok(sync.indexOf("lazy.syncCliShimsAtStartup(") > gate, "the synchronous shim sync runs inside the gated task");
    assert.equal([...main.matchAll(/lazy\.syncCliShimsAtStartup\(/gu)].length, 1);
  });

  it("configures the updater and registers protocol clients only through the gate", () => {
    const handler = ready();
    for (const call of ["desktopUpdaterBackend.configure()", "registerDefaultProtocolClients(app,"]) {
      const at = handler.indexOf(call);
      assert.ok(at > 0, `ready handler lost ${call}`);
      const gate = handler.lastIndexOf("afterFirstPaint.run(", at);
      assert.ok(gate > 0 && !handler.slice(gate, at).includes("});\n"), `${call} must run inside an afterFirstPaint.run task`);
    }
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

  it("arms the gate when a window is created and opens it on that window's first paint", () => {
    const create = body("function createWindow(): BrowserWindow {", "\n}\n");
    assert.match(create, /afterFirstPaint\.arm\(\);/u);
    const show = create.slice(create.indexOf('win.once("ready-to-show", () => {'));
    assert.match(show.slice(0, 200), /afterFirstPaint\.painted\(\);/u);
  });
});

