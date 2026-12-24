import assert from "node:assert/strict";
import { lstat, mkdtemp, readFile, realpath, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, it } from "node:test";
import { performForceQuitAndRelaunch } from "./forceQuitRelaunch.ts";

const cleanups: Array<() => Promise<void> | void> = [];
afterEach(async () => {
  while (cleanups.length > 0) await cleanups.pop()?.();
});

async function tempDir(prefix: string): Promise<string> {
  const dir = await realpath(await mkdtemp(join(tmpdir(), prefix)));
  cleanups.push(() => rm(dir, { recursive: true, force: true }));
  return dir;
}

describe("performForceQuitAndRelaunch: data folder and host port", () => {
  it("#5946: force-quit relaunch keeps an absolute custom GOAT2_DATA_DIR and host port, and nothing else from GOAT2_", async () => {
    if (process.platform === "win32") return;
    const root = await tempDir("goat2-5946-");
    const dataDir = join(root, "custom data $(touch PWNED) [QA]");
    const marker = join(root, "relaunch-env");
    const appImage = join(root, "GOAT2.AppImage");
    await writeFile(
      appImage,
      `#!/bin/sh\nprintf '%s|%s|%s\\n' "\${GOAT2_DATA_DIR-unset}" "\${GOAT2_HOST_PORT-unset}" "\${GOAT2_HOST_TOKEN-unset}" > '${marker}.tmp' && mv '${marker}.tmp' '${marker}'\nsleep 1\n`,
      { mode: 0o755 },
    );
    const spawns: Array<{ args: readonly string[]; env: NodeJS.ProcessEnv }> = [];
    await performForceQuitAndRelaunch({
      platform: "darwin",
      isPackaged: true,
      execPath: join("/", "Applications", "GOAT 2.app", "Contents", "MacOS", "GOAT 2"),
      processId: 7777,
      env: { PATH: "/usr/bin:/bin", GOAT2_DATA_DIR: dataDir, GOAT2_HOST_PORT: "3975", GOAT2_HOST_TOKEN: "secret" },
      isTargetLaunchable: async () => true,
      spawnDetached: async (_file, args, env) => { spawns.push({ args, env }); },
      relaunchApp: () => assert.fail("should use the detached helper"),
      exitApp: () => undefined,
    });
    assert.deepEqual(spawns[0]?.args.slice(-2), [dataDir, "3975"]);
    assert.deepEqual(Object.keys(spawns[0]!.env).filter((key) => key.startsWith("GOAT2_")), []);

    const dropped: Array<readonly string[]> = [];
    await performForceQuitAndRelaunch({
      platform: "linux",
      isPackaged: true,
      execPath: join(root, "unused-exec"),
      processId: 99999999,
      env: { APPIMAGE: appImage, PATH: "/usr/bin:/bin", GOAT2_DATA_DIR: "relative/data", GOAT2_HOST_PORT: "70000" },
      isTargetLaunchable: async () => true,
      spawnDetached: async (_file, args) => { dropped.push(args); },
      relaunchApp: () => undefined,
      exitApp: () => undefined,
    });
    assert.deepEqual(dropped[0]?.slice(-2), ["", ""], "a relative folder or a bad port is not carried over");

    const withCa: Array<readonly string[]> = [];
    await performForceQuitAndRelaunch({
      platform: "linux",
      isPackaged: true,
      execPath: join(root, "unused-exec"),
      processId: 99999999,
      env: { APPIMAGE: appImage, PATH: "/usr/bin:/bin", GOAT2_PRESERVED_NODE_EXTRA_CA_CERTS: "/etc/corp ca.pem" },
      isTargetLaunchable: async () => true,
      spawnDetached: async (_file, args) => { withCa.push(args); },
      relaunchApp: () => undefined,
      exitApp: () => undefined,
    });
    assert.deepEqual(withCa[0]?.slice(-3), ["", "", "/etc/corp ca.pem"], "the saved CA path is carried over");

    await performForceQuitAndRelaunch({
      platform: "linux",
      isPackaged: true,
      execPath: join(root, "unused-exec"),
      processId: 99999999,
      env: { APPIMAGE: appImage, PATH: "/usr/bin:/bin", GOAT2_DATA_DIR: dataDir, GOAT2_HOST_PORT: "3975", GOAT2_HOST_TOKEN: "secret" },
      relaunchLogPath: join(root, "relaunch.log"),
      relaunchApp: () => undefined,
      exitApp: () => undefined,
    });
    let seen = "";
    for (let i = 0; i < 400; i += 1) {
      seen = await readFile(marker, "utf8").catch(() => "");
      if (seen.length > 0) break;
      // discipline-allow: test-fixed-sleep bounded poll waiting for the detached relaunch helper
      await new Promise((r) => setTimeout(r, 25));
    }
    assert.equal(seen.trim(), dataDir + "|3975|unset");
    assert.equal(await lstat(join(root, "PWNED")).then(() => true, () => false), false);
  });
});
