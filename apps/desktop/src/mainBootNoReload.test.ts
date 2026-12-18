import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { describe, it } from "node:test";

// P4-A readback of main.ts's boot path: the pieces are unit-tested in app/shippedHostVersion.test.ts,
// window/appWindowLoader.test.ts and preload.hostEndpoint.test.ts; this pins how main.ts wires them, so the boot
// stalls and the host reload cannot come back unnoticed.
const main = readFileSync(new URL("./main.ts", import.meta.url), "utf8");
const body = (start: string, end: string) => {
  const from = main.indexOf(start);
  assert.notEqual(from, -1, `main.ts lost ${start}`);
  const to = main.indexOf(end, from + start.length);
  assert.notEqual(to, -1, `main.ts lost ${end} after ${start}`);
  return main.slice(from, to);
};

describe("desktop boot without blocking stalls or reloads (P4-A)", () => {
  it("never runs the host binary synchronously for its version", () => {
    assert.doesNotMatch(main, /execFileSync\(\s*hostBinary/u);
    assert.doesNotMatch(main, /spawnSync\(\s*hostBinary/u);
    assert.match(main, /resolveShippedHostVersion\(\{ build, hostBinary \}\)/u);
  });

  it("runs no synchronous child process while main.ts loads, git's checkout description included", () => {
    // main.ts's module body runs before Electron's ready event; readBuildInfo runs in it. A synchronous child there
    // (git status in an unpackaged checkout: tens of ms warm, much more on a cold disk) holds back the first window.
    const buildInfo = readFileSync(new URL("./app/readBuildInfo.ts", import.meta.url), "utf8");
    for (const [name, source] of [["main.ts", main], ["app/readBuildInfo.ts", buildInfo]] as const) {
      assert.doesNotMatch(source, /\b(?:execFileSync|execSync|spawnSync)\b/u, `${name} runs a synchronous child process`);
    }
    // git's later answer reaches the title, About and goat2:host-info (which reads the current build).
    const described = body("let build = readBuildInfo(REPO_ROOT, app.getAppPath(), (described) => {", "\n});");
    assert.match(described, /build = described;/u);
    assert.match(described, /versionLabel = versionLabelOf\(described\);/u);
    assert.match(described, /updateTitles\(supervisor\.state\);/u);
    assert.match(described, /setDesktopAboutPanel\(DISPLAY_NAME, versionLabel\)/u);
  });

  it("loads a window in createWindow without waiting for the host", () => {
    const create = body("function createWindow(): BrowserWindow {", "\n}\n");
    assert.match(create, /windowLoader\.load\(win\);\s*return win;/u);
    assert.doesNotMatch(create, /hostReady|LOAD_WAIT_MS|setTimeout\(loadWindows/u);
  });

  it("pushes host changes to loaded pages and never reloads them for the host", () => {
    const onState = body("onState: (state) => {", "\n  },\n});");
    assert.match(onState, /windowLoader\.publish\(hostEndpointOf\(state\)\)/u);
    assert.doesNotMatch(onState, /\.reload\(/u);
    assert.doesNotMatch(main, /reloadStaleWindows|loadedWith/u);
    // The only reloads left: the person's menu command and the renderer crash recovery.
    const reloads = [...main.matchAll(/\.reload\(\)/gu)].length;
    assert.equal(reloads, 2, "a new reload() call was added to main.ts");
  });

  it("starts the first window before priming the browser session, the login shell or the passkey bridge settle", () => {
    const ready = body("void app.whenReady().then(async () => {", "\n  app.on(\"activate\"");
    // The one await is the subsystem chunk (SB-02), whose import main.ts starts at its first line: windows need the
    // browser and the IPC bridges it installs. Nothing else in the ready handler may hold the first window back.
    const awaits = [...ready.matchAll(/\bawait\b[^;]*/gu)].map((match) => match[0]);
    assert.deepEqual(awaits, ["await subsystemsLoading"], "nothing else in the ready handler may hold the first window back");
    assert.match(main, /^const subsystemsLoading: Promise<Subsystems> = import\("\.\/mainSubsystems\.ts"\);$/mu);
    const create = ready.indexOf("if (liveAppWindows().length === 0) createWindow();");
    assert.ok(create > 0);
    assert.ok(ready.indexOf("startHost();") > create, "the host starts after the window exists");
    // beginDesktopHostStart in mainReady.ts owns the wait; the ready handler calls it before createWindow.
    const hostStart = readFileSync(new URL("./mainReady.ts", import.meta.url), "utf8");
    assert.match(hostStart, /shippedHostVersionReady,\s*\]\);/u, "host starts wait for the version; windows do not");
    assert.ok(ready.indexOf("beginDesktopHostStart(") < create, "the version wait is armed before the first window");
  });

  it("answers goat2:host-info with the authenticated endpoint only", () => {
    const info = body("ipcMain.on(IPC_CHANNELS.HOST_INFO", "\n});");
    assert.match(info, /const endpoint = hostEndpointOf\(supervisor\.state\);/u);
    assert.match(info, /wsUrl: null, token: null, build: null/u);
    // The window's full screen goes with the answer so the first paint after a reload in full screen is right.
    assert.match(info, /windowFullscreen: BrowserWindow\.fromWebContents\(event\.sender\)\?\.isFullScreen\(\) === true/u);
  });
});
