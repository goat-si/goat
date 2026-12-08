import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { hostLaunch, hostLauncherPath } from "./hostLaunch.ts";

const APP_EXEC = "/Applications/GOAT 2 (Nightly).app/Contents/MacOS/GOAT 2 (Nightly)";
const HOST = "/Applications/GOAT 2 (Nightly).app/Contents/Resources/bin/goat2-host";
const LAUNCHER = "/Applications/GOAT 2 (Nightly).app/Contents/Frameworks/GOAT 2 (Nightly) Host.app/Contents/MacOS/GOAT 2 (Nightly) Host";

describe("host launch", () => {
  it("names the launcher of the nested background Host.app next to the app's own helpers", () => {
    assert.equal(hostLauncherPath(APP_EXEC), LAUNCHER);
    assert.equal(hostLauncherPath("/usr/local/bin/electron"), null);
  });

  it("packaged macOS: starts goat2-host through the launcher, which execs it with no other arguments", () => {
    const launch = hostLaunch({ platform: "darwin", packaged: true, hostBinary: HOST, execPath: APP_EXEC, isExecutable: (p) => p === LAUNCHER });
    assert.deepEqual(launch, { command: LAUNCHER, args: [HOST], launcherMissing: false });
  });

  it("packaged macOS without the launcher: starts goat2-host directly and says the launcher is missing", () => {
    const launch = hostLaunch({ platform: "darwin", packaged: true, hostBinary: HOST, execPath: APP_EXEC, isExecutable: () => false });
    assert.deepEqual(launch, { command: HOST, args: [], launcherMissing: true });
  });

  it("unpackaged runs, Linux and Windows start goat2-host directly", () => {
    for (const [platform, packaged] of [["darwin", false], ["linux", true], ["win32", true]] as const) {
      const launch = hostLaunch({ platform, packaged, hostBinary: HOST, execPath: APP_EXEC, isExecutable: () => true });
      assert.deepEqual(launch, { command: HOST, args: [], launcherMissing: false }, platform);
    }
  });
});
