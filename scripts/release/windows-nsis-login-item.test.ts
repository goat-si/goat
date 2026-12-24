import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { buildWindowsNsisScript } from "./windows-nsis-script.ts";

describe("Windows NSIS login-item uninstall cleanup", () => {
  it("deletes channel-scoped Run and StartupApproved\\Run values only in goat2_un_owner", () => {
    for (const [channel, appName, exeName, aumid] of [
      ["stable", "GOAT 2", "GOAT 2.exe", "si.goat.goat2"],
      ["nightly", "GOAT 2 (Nightly)", "GOAT 2 (Nightly).exe", "si.goat.goat2.nightly"],
    ] as const) {
      const nsis = buildWindowsNsisScript({
        appName,
        exeName,
        version: "0.2.0",
        channel,
        arch: "x64",
        stageDir: "C:\\stage\\app",
        outputExePath: "C:\\out\\setup.exe",
        uninstallInventory: { files: [exeName], dirs: [] },
      });
      const ownerStart = nsis.indexOf("goat2_un_owner:");
      const ownerEnd = nsis.indexOf("goat2_un_done:", ownerStart);
      assert.ok(ownerStart > 0 && ownerEnd > ownerStart, `missing goat2_un_owner block for ${channel}`);
      const ownerBlock = nsis.slice(ownerStart, ownerEnd);
      assert.ok(
        ownerBlock.includes(`DeleteRegValue HKCU "Software\\Microsoft\\Windows\\CurrentVersion\\Run" "${aumid}"`),
        `missing Run DeleteRegValue for ${channel}`,
      );
      assert.ok(
        ownerBlock.includes(
          `DeleteRegValue HKCU "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run" "${aumid}"`,
        ),
        `missing StartupApproved\\Run DeleteRegValue for ${channel}`,
      );
    }
  });
});
