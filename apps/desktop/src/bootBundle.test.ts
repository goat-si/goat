import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { bootChunk, bundleMain } from "../scripts/bundle-main.ts";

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
      "cliShim.ts",
    ]) {
      assert.equal(boot.modules.has(lazy), false, lazy + " is in the boot chunk again");
    }
  });

  it("puts the subsystems in a chunk main.ts imports dynamically", () => {
    const chunk = output.output.find((item) => item.type === "chunk" && item.moduleIds.some((id) => id.endsWith("/src/mainSubsystems.ts")));
    assert.ok(chunk !== undefined && chunk.type === "chunk" && chunk.isDynamicEntry, "mainSubsystems.ts is not a dynamic chunk");
    assert.ok(!boot.files.includes(chunk.fileName));
  });
});
