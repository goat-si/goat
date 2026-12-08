import assert from "node:assert/strict";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import type { CommandResult, CommandRunner } from "./release-types.ts";
import { type SignedCtx, verifyHostLauncherBundle } from "./verify-mac-signing.ts";

const TEAM = "U9ATA49N28";

function ctxFor(plist: string): SignedCtx {
  const runner: CommandRunner = async (program, args): Promise<CommandResult> => {
    if (program === "plutil") return { exitCode: 0, stdout: plist, stderr: "" };
    if (program === "codesign" && args[0] === "-dvvv") {
      return { exitCode: 0, stdout: "", stderr: `Authority=Developer ID Application: GOAT Inc. (${TEAM})\nTeamIdentifier=${TEAM}\n` };
    }
    return { exitCode: 0, stdout: "", stderr: "" };
  };
  return { channel: "nightly", version: "0.1.0", sha: "0".repeat(40), team: TEAM, requireSigning: true, runner, problems: [], checks: [] };
}

const plist = (id: string, background: string) =>
  `<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>${id}</string>${background}</dict></plist>`;

describe("host launcher bundle (Contents/Frameworks/<App> Host.app)", () => {
  it("accepts a team-signed background-only bundle with the app's id + .host, and rejects a missing, misnamed or foreground one", async () => {
    const work = await mkdtemp(join(tmpdir(), "goat2-verify-host-app-"));
    try {
      const app = join(work, "GOAT 2 (Nightly).app");
      const missing = ctxFor(plist("si.goat.goat2.nightly.host", "<key>LSBackgroundOnly</key><true/>"));
      await verifyHostLauncherBundle(missing, app, "app");
      assert.deepEqual(missing.problems, ["app: Contents/Frameworks/GOAT 2 (Nightly) Host.app: missing (the host launcher bundle)"]);

      await mkdir(join(app, "Contents", "Frameworks", "GOAT 2 (Nightly) Host.app", "Contents"), { recursive: true });
      const ok = ctxFor(plist("si.goat.goat2.nightly.host", "<key>LSBackgroundOnly</key><true/>"));
      await verifyHostLauncherBundle(ok, app, "app");
      assert.deepEqual(ok.problems, []);
      assert.ok(ok.checks.includes("app: Contents/Frameworks/GOAT 2 (Nightly) Host.app: CFBundleIdentifier and LSBackgroundOnly"));
      assert.ok(ok.checks.includes("app: Contents/Frameworks/GOAT 2 (Nightly) Host.app codesign"));

      const wrongId = ctxFor(plist("si.goat.goat2.host", "<key>LSBackgroundOnly</key><true/>"));
      await verifyHostLauncherBundle(wrongId, app, "app");
      assert.match(wrongId.problems.join("\n"), /CFBundleIdentifier mismatch \(expected si\.goat\.goat2\.nightly\.host, got si\.goat\.goat2\.host\)/u);

      const foreground = ctxFor(plist("si.goat.goat2.nightly.host", ""));
      await verifyHostLauncherBundle(foreground, app, "app");
      assert.match(foreground.problems.join("\n"), /LSBackgroundOnly is not true/u);
    } finally {
      await rm(work, { recursive: true, force: true });
    }
  });
});
