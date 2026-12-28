import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { desktopChannelIdentity } from "../../apps/desktop/src/app/desktopChannel.ts";
import { desktopAppUserModelId, desktopToastActivatorClsid } from "../../apps/desktop/src/notifications/desktopPlatformIdentity.ts";
import { buildWindowsNsisScript } from "./windows-nsis-script.ts";
import { isolateInstallerScript } from "./windows-probe-installer.ts";

const PROBE = { regKey: "GOAT2UpdateProbe", id: "goat2-update-probe", clsid: "{5E0B9C52-7B0D-4E0C-9D55-60A7E2E20001}" };

describe("isolateInstallerScript", () => {
  for (const channel of ["nightly", "stable"] as const) {
    it("leaves no name of a real " + channel + " install in the probe installer", () => {
      const nsi = buildWindowsNsisScript({
        appName: "GOAT 2 Probe (E2E)", exeName: "GOAT 2 Probe (E2E).exe", version: "1.0.0", channel, arch: "x64",
        stageDir: "C:\\stage", outputExePath: "C:\\out.exe", uninstallInventory: { files: ["GOAT 2 Probe (E2E).exe"], dirs: [] },
      });
      const identity = desktopChannelIdentity(channel);
      const isolated = isolateInstallerScript(nsi, PROBE);
      for (const live of [desktopToastActivatorClsid(identity), "GOAT2Nightly", "\\" + desktopAppUserModelId(identity) + '"', '"' + desktopAppUserModelId(identity) + '"']) {
        assert.ok(!isolated.includes(live), live);
      }
      // Every registry key the installer writes or removes is the probe's or one all programs share.
      const keys = [...isolated.matchAll(/(?:WriteReg\w+|DeleteReg\w+) HKCU "([^"]+)"/gu)].map((match) => match[1] ?? "");
      assert.ok(keys.length > 10);
      for (const key of keys) assert.ok(/GOAT2UpdateProbe|goat2-update-probe|\{5E0B9C52|CurrentVersion\\Run$|StartupApproved\\Run$/u.test(key), key);
      assert.ok(!/Call (?:un\.)?goat2_path_(?:add|remove)$/mu.test(isolated), "the user PATH is left alone");
      assert.ok(isolated.includes("Global\\goat2-update-probe.setup."), "the setup lock is the probe's");
    });
  }
});
