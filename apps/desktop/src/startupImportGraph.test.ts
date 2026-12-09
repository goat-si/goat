import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";

// Startup contract for the desktop main process (docs/design/devlog/2026-12-08-desktop-preload-startup-opt.md,
// docs/design/devlog/2026-12-09-p4a2-desktop-bundle-lazy-imports.md). Every module main.ts reaches through static
// imports is in the boot chunk (scripts/bundle-main.ts) and loads before main.ts's first line runs. The subsystems that
// serve windows, the tray, the browser and later requests load through import("./mainSubsystems.ts"), and whenReady
// installs them before the tray, the menu or any window exists, so no renderer can invoke an unregistered channel.
// bootBundle.test.ts checks the same split in the real bundle, with its size budget.

const SRC = dirname(fileURLToPath(import.meta.url));
const MAIN = resolve(SRC, "main.ts");
const SUBSYSTEMS = resolve(SRC, "mainSubsystems.ts");
// import/export ... from "x" and bare import "x"; import type / export type load nothing at runtime.
const STATIC_IMPORT = /^[ \t]*(?:import|export)\b(?![ \t]+type\b)(?:[^;"'`]*?\bfrom[ \t]*)?["']([^"']+)["']/gmu;

function staticGraph(entry: string): Set<string> {
  const seen = new Set<string>();
  const pending = [entry];
  while (pending.length > 0) {
    const file = pending.pop()!;
    if (seen.has(file)) continue;
    seen.add(file);
    for (const match of readFileSync(file, "utf8").matchAll(STATIC_IMPORT)) {
      const specifier = match[1]!;
      if (specifier.startsWith(".")) pending.push(resolve(dirname(file), specifier));
    }
  }
  return seen;
}

const boot = staticGraph(MAIN);
const subsystems = staticGraph(SUBSYSTEMS);
const inBoot = (path: string) => boot.has(resolve(SRC, path));
const inSubsystems = (path: string) => subsystems.has(resolve(SRC, path));

describe("desktop startup import graph", () => {
  it("walks main.ts's and mainSubsystems.ts's real import graphs", () => {
    assert.ok(boot.size > 20, `expected main.ts's boot graph, walked ${boot.size} modules`);
    assert.ok(subsystems.size > 100, `expected the subsystem graph, walked ${subsystems.size} modules`);
    assert.ok(inBoot("hostSupervisor.ts"));
    assert.ok(inSubsystems("screen/ScreenRelay.ts"));
    assert.ok(inSubsystems("passkeys/PasskeyBridgeServer.ts"));
    assert.ok(inSubsystems("updates/desktopUpdateBackend.ts"));
  });

  it("keeps the subsystems out of the boot graph", () => {
    for (const deferred of [
      "mainSubsystems.ts",
      "preview/Manager.ts",
      "preview/ipc.ts",
      "preview/BrowserSession.ts",
      "preview/LocalPreviewProtocol.ts",
      "screen/ScreenRelay.ts",
      "updates/desktopUpdateBackend.ts",
      "updates/DesktopUpdaterIpc.ts",
      "snapShot/index.ts",
      "passkeys/PasskeyBridgeServer.ts",
      "passkeys/DesktopPasskeyIpc.ts",
      "cua/cuaSafetyBridge.ts",
      "permissions/showPermissionGuide.ts",
      "shell/DesktopShellEnvironment.ts",
      "shell/externalLauncher.ts",
      "tray/DesktopTray.ts",
      "cliShim.ts",
    ]) {
      assert.equal(inBoot(deferred), false, `${deferred} is statically imported by main.ts again`);
    }
  });

  it("keeps request-time modules out of startup and out of the subsystem chunk", () => {
    for (const deferred of [
      "screen/ScreenTabOps.ts",
      "screen/ScreenTabVerify.ts",
      "screen/ScreenTabExtras.ts",
      "passkeys/policy.ts",
      "passkeys/publicSuffixList.generated.ts",
      "updates/applyVerifiedUpdate.ts",
    ]) {
      assert.equal(inBoot(deferred), false, `${deferred} is statically imported at startup again`);
      assert.equal(inSubsystems(deferred), false, `${deferred} is statically imported by the subsystems again`);
    }
  });

  it("loads the IPC and bridge modules with the subsystems", () => {
    assert.ok(inBoot("ipcChannels.ts"), "ipcChannels.ts must load with main.ts");
    for (const bridge of ["updates/DesktopUpdaterIpc.ts", "preview/ipc.ts", "passkeys/DesktopPasskeyIpc.ts", "snapShot/ipc.ts"]) {
      assert.ok(inSubsystems(bridge), `${bridge} must load with mainSubsystems.ts`);
    }
  });
});

describe("desktop IPC registration order", () => {
  const source = readFileSync(MAIN, "utf8");
  const lines = source.split("\n");
  const section = (start: string, end: string) => {
    const from = source.indexOf(start);
    assert.notEqual(from, -1, `main.ts lost ${start}`);
    const to = source.indexOf(end, from + start.length);
    assert.notEqual(to, -1, `main.ts lost ${end} after ${start}`);
    return source.slice(from, to);
  };

  it("registers every main.ts IPC handler while main.ts evaluates", () => {
    const registrations = lines.filter((line) => /\bipcMain\.(?:handle|handleOnce|on|once)\(/u.test(line));
    assert.ok(registrations.length > 20);
    for (const line of registrations) {
      assert.match(line, /^ipcMain\./u, `IPC registered outside main.ts's top level: ${line.trim()}`);
    }
  });

  it("starts loading the subsystems at main.ts's top level", () => {
    assert.match(source, /^const subsystemsLoading: Promise<Subsystems> = import\("\.\/mainSubsystems\.ts"\);$/mu);
  });

  it("installs the IPC bridges in installSubsystems, before the first window", () => {
    const install = section("function installSubsystems(m: Subsystems): void {", "\n}\n");
    for (const installer of [
      "createDesktopUpdaterBackend",
      "installMacSnapShotIpc",
      "installDesktopPasskeyIpc",
      "installPreviewIpc",
      "installPreviewEventForwarding",
    ]) {
      assert.match(install, new RegExp(`^  (?:\\w+ = )?${installer}\\(`, "mu"), `${installer} is not called in installSubsystems`);
    }
    assert.match(install, /\n  subsystemsInstalled = true;$/u, "subsystemsInstalled is set after everything is built");
    const ready = section("void app.whenReady().then(async () => {", "\n  app.on(\"activate\"");
    const installed = ready.indexOf("installSubsystems(subsystems);");
    assert.ok(installed > 0, "whenReady does not install the subsystems");
    for (const after of ["lazy.installDesktopTray(", "refreshApplicationMenu();", "createWindow();", "startHost();"]) {
      assert.ok(ready.indexOf(after) > installed, `${after} runs before installSubsystems in whenReady`);
    }
  });

  it("opens windows outside whenReady only once the subsystems are installed", () => {
    assert.doesNotMatch(source, /app\.isReady\(\) \? createWindow|app\.isReady\(\)\) createWindow/u);
    const secondInstance = section("app.on(\"second-instance\"", "\n  });");
    assert.match(secondInstance, /if \(subsystemsInstalled\) onSecondInstance\(argv\);/u);
    const activate = section("app.on(\"activate\"", "\n  });");
    assert.match(activate, /if \(subsystemsInstalled && liveAppWindows\(\)\.length === 0\) createWindow\(\);/u);
  });

  it("evaluates synchronously and creates windows only after ready", () => {
    assert.equal(lines.filter((line) => /^(?:await\b|const \w+ = await\b)/u.test(line)).length, 0, "top-level await in main.ts");
    const windowCalls = lines.filter((line) => /\bcreateWindow\(\)/u.test(line) && !/^function createWindow/u.test(line));
    assert.ok(windowCalls.length > 0);
    for (const line of windowCalls) assert.match(line, /^\s+/u, `createWindow() called at top level: ${line.trim()}`);
  });
});
