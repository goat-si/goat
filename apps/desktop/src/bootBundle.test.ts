import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { Script } from "node:vm";
import { bootChunk, bundleMain, bundlePreloads } from "../scripts/bundle-main.ts";

// SB-02 (P4-A2) budget for the desktop boot chunk: dist/main.js and every chunk it imports statically, which Electron
// loads and evaluates before main.ts's first line and before the ready event. It bundles in memory with the same
// rolldown config as the build (scripts/bundle-main.ts), so a subsystem that re-enters main.ts's static imports fails
// here even when the source graph check in startupImportGraph.test.ts is fooled (a re-export, a shared helper module).
const BOOT_BUDGET_BYTES = 200_000;

describe("desktop boot bundle", async () => {
  const output = await bundleMain(false);
  const boot = bootChunk(output);

  it("keeps the boot chunk within its budget", () => {
    assert.ok(boot.modules.has("main.ts"), "the boot chunk lost main.ts");
    assert.ok(
      boot.bytes <= BOOT_BUDGET_BYTES,
      "boot chunk " + boot.files.join(", ") + " is " + boot.bytes + " bytes, over the " + BOOT_BUDGET_BYTES + " byte budget",
    );
  });

  it("leaves the heavy subsystems out of the boot chunk", () => {
    for (const lazy of [
      "mainSubsystems.ts",
      "preview/Manager.ts",
      "preview/ipc.ts",
      "preview/automation/AutomationPorts.ts",
      "preview/BrowserSession.ts",
      "screen/ScreenRelay.ts",
      "updates/desktopUpdateBackend.ts",
      "updates/ElectronUpdaterAdapter.ts",
      "snapShot/index.ts",
      "passkeys/PasskeyBridgeServer.ts",
      "cua/cuaSafetyBridge.ts",
      "permissions/showPermissionGuide.ts",
      "shell/DesktopShellEnvironment.ts",
      "shell/externalLauncher.ts",
      "tray/DesktopTray.ts",
      // Built once the subsystems are installed (main.ts installSubsystems), after the first window opens.
      "window/DesktopApplicationMenu.ts",
      "cliShim.ts",
      // Reached only through the installed tray or renderer IPC (P4-A): the tray emergency stop, the tray menu payload
      // parser and file drags.
      "tray/stopComputerUse.ts",
      "tray/trayMenuPayload.ts",
      "shell/fileDrag.ts",
      // Reached only through an ended host's cleanup (hostSupervisor.ts loads it with import()).
      "hostEngineGroups.ts",
      // Reached only through the Restart GOAT host command on an attached host (mainReady.ts).
      "app/restartAttachedHost.ts",
      // Reached only through Settings › Notifications' status row and its Open settings button (mainIpcHandlers.ts).
      "notifications/desktopNotificationStatus.ts",
      "notifications/macNotificationSettings.ts",
      // Reached only through a thread window (window/threadPopouts.ts) and the guests of the browser and document viewer.
      "window/keepOnTop.ts",
      "preview/backgroundPointerGuard.ts",
      "updates/updateRollout.ts",
      // Windows Start Menu upkeep, loaded once the app is ready (mainReady.ts).
      "notifications/windowsStartMenu.ts",
      // Reached only through Settings > General's Open at login row (mainSettingsBridge.ts -> mainSubsystems.ts).
      "settings/loginItemSettings.ts",
      "settings/loginItemIpc.ts",
      // Watches app windows, which open after the subsystems are installed (main.ts installSubsystems).
      "window/idleMemoryReclaim.ts",
      "window/idleMemoryReclaimWindow.ts",
      // Reached only through the first Office or Hangul document (ElectronProtocol.ts loads it with import()).
      "electron/officePackRelay.ts",
      "electron/officePackProtocol.ts",
      // Reached only through Help › Copy Diagnostics (app/startupDiagnostics.ts loads it with import()).
      "app/desktopDiagnostics.ts",
    ]) {
      assert.equal(boot.modules.has(lazy), false, lazy + " is in the boot chunk again");
    }
  });

  it("keeps @goat2/secret-redaction out of the boot chunk", () => {
    // An external package the boot chunk imports loads before main.ts runs: a broken copy would stop main.ts before it
    // can show any dialog (#5639), and every launch would pay for it.
    for (const file of boot.files) {
      const chunk = output.output.find((item) => item.type === "chunk" && item.fileName === file);
      assert.ok(chunk !== undefined && chunk.type === "chunk");
      assert.doesNotMatch(chunk.code, /\bfrom\s*["']@goat2\/secret-redaction["']/u, file + " imports @goat2/secret-redaction");
    }
  });

  it("keeps the data folder's credential path guard and its startup error in the boot chunk", () => {
    // main.ts runs it before it creates the data folder, so it can wait for no other chunk and no package. The same goes for
    // the startup error a refused or unusable folder leads to (#5639).
    for (const guard of ["app/desktopDataDir.ts", "app/sensitivePath.ts", "app/startupDiagnostics.ts", "app/fatalStartupDialog.ts"]) {
      assert.ok(boot.modules.has(guard), guard + " is not in the boot chunk");
    }
  });

  for (const module of ["mainSubsystems.ts", "notifications/windowsStartMenu.ts"]) {
    it("puts " + module + " in a chunk main.ts imports dynamically", () => {
      const isModule = (id: string) => id.replaceAll("\\", "/").endsWith("/src/" + module);
      const chunk = output.output.find((item) => item.type === "chunk" && item.moduleIds.some(isModule));
      assert.ok(chunk !== undefined && chunk.type === "chunk" && chunk.isDynamicEntry, module + " is not a dynamic chunk");
      assert.ok(!boot.files.includes(chunk.fileName));
    });
  }

  it("emits pure ASCII across every main chunk so V8 keeps source strings in 1-byte Latin-1", () => {
    for (const item of output.output) {
      if (item.type !== "chunk") continue;
      const nonAscii = item.code.match(/[^\x00-\x7f]/gu);
      assert.equal(
        nonAscii,
        null,
        item.fileName + " contains " + (nonAscii?.length ?? 0) + " non-ASCII character(s): " + [...new Set(nonAscii ?? [])].slice(0, 8).join(" "),
      );
    }
  });

  it("imports @goat2/secret-redaction as a package and never inlines it", () => {
    // dist/node_modules/@goat2/secret-redaction is the copy the app ships (scripts/emit-secret-redaction.ts).
    const chunks = output.output.filter((item) => item.type === "chunk");
    assert.ok(chunks.some((chunk) => /\bfrom\s*["']@goat2\/secret-redaction["']/u.test(chunk.code)), "no chunk imports @goat2/secret-redaction");
    for (const chunk of chunks) {
      assert.ok(!chunk.moduleIds.some((id) => id.includes("packages/secret-redaction")), chunk.fileName + " inlines @goat2/secret-redaction");
    }
  });
});

describe("desktop preload bundles", async () => {
  const preloads = await bundlePreloads(false);

  it("builds the four preloads at the paths main.ts and the permission guide load", () => {
    assert.deepEqual(preloads.map(([file]) => file), ["preload.cjs", "mac-permission-preload.cjs", "preview/guestPreload.cjs", "preview/popupPreload.cjs"]);
  });

  it("emits pure ASCII across every preload bundle", () => {
    for (const [file, code] of preloads) {
      const nonAscii = code.match(/[^\x00-\x7f]/gu);
      assert.equal(
        nonAscii,
        null,
        file + " contains " + (nonAscii?.length ?? 0) + " non-ASCII character(s): " + [...new Set(nonAscii ?? [])].slice(0, 8).join(" "),
      );
    }
  });

  it("parses each preload as Electron runs a sandboxed preload: the body of a function with these parameters", () => {
    // A top-level declaration named like one of them would be a SyntaxError and the window would never load.
    const parameters = "exports, require, module, __filename, __dirname, process, global, Buffer, setImmediate, clearImmediate";
    for (const [file, code] of preloads) {
      assert.ok(code.startsWith('"use strict";'), file + " lost strict mode");
      assert.doesNotThrow(() => new Script("(function (" + parameters + ") {\n" + code + "\n})", { filename: file }), file);
      const requires = [...code.matchAll(/\brequire\(\s*["']([^"']+)["']\s*\)/gu)].map((match) => match[1]);
      assert.deepEqual([...new Set(requires)], ["electron"], file + " requires more than electron");
    }
  });
});
