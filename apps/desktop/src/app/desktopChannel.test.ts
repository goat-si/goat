import assert from "node:assert/strict";
import { test } from "node:test";

import {
  DESKTOP_BUILD_CHANNELS,
  desktopChannelIdentity,
  penChannelForDataDir,
  resolveDesktopBuildChannel,
  resolveDesktopDataDir,
  resolveDesktopHostPort,
} from "./desktopChannel.ts";

test("a missing or unknown stamp is Dev, so the Dev app is unchanged", () => {
  for (const stamp of [undefined, null, "", "dev", "Nightly", "stable", 1]) {
    assert.equal(resolveDesktopBuildChannel(stamp), "dev");
  }
  assert.equal(resolveDesktopBuildChannel("nightly"), "nightly");
});

test("Dev keeps its existing identity", () => {
  const dev = desktopChannelIdentity("dev");
  assert.equal(dev.displayName, "GOAT 2 (Dev)");
  assert.equal(dev.runtimeAppName, "GOAT 2 Dev");
  assert.equal(dev.bundleId, "si.goat.goat2.dev");
  assert.equal(dev.scheme, "goat2-dev");
  assert.equal(dev.hostPort, 3873);
  assert.equal(dev.computerUseHelperBundleId, "si.goat.goat2.dev.computer-use");
  assert.equal(resolveDesktopDataDir(dev, {}, "/Users/u"), "/Users/u/.goat2-dev");
  assert.equal(resolveDesktopHostPort(dev, {}), 3873);
  assert.equal(penChannelForDataDir(resolveDesktopDataDir(dev, {}, "/Users/u")), "dev");
});

test("Nightly has its own name, ids, scheme, data folder and port, and the Release Pen channel", () => {
  const nightly = desktopChannelIdentity("nightly");
  assert.equal(nightly.displayName, "GOAT 2 (Nightly)");
  assert.equal(nightly.runtimeAppName, "GOAT 2 Nightly");
  assert.doesNotMatch(nightly.runtimeAppName, /[()]/);
  assert.equal(nightly.bundleId, "si.goat.goat2.nightly");
  assert.equal(nightly.scheme, "goat2-nightly");
  assert.equal(nightly.hostPort, 3874);
  assert.equal(nightly.computerUseHelperBundleId, "si.goat.goat2.nightly.computer-use");
  const dataDir = resolveDesktopDataDir(nightly, {}, "/Users/u");
  assert.equal(dataDir, "/Users/u/.goat2");
  assert.equal(penChannelForDataDir(dataDir), "release");
});

test("the channels share no identity, so both apps run at once", () => {
  const [dev, nightly] = DESKTOP_BUILD_CHANNELS.map(desktopChannelIdentity);
  assert.ok(dev !== undefined && nightly !== undefined);
  for (const key of ["displayName", "runtimeAppName", "bundleId", "scheme", "dataDirName", "hostPort"] as const) {
    assert.notEqual(dev[key], nightly[key], key);
  }
  // Electron keeps its single-instance lock and user data in <data dir>/desktop (main.ts), so different
  // data folders give each channel its own lock and its own Electron user-data folder.
  assert.notEqual(resolveDesktopDataDir(dev, {}, "/h"), resolveDesktopDataDir(nightly, {}, "/h"));
});

test("GOAT2_DATA_DIR and GOAT2_HOST_PORT still override both channels", () => {
  for (const channel of DESKTOP_BUILD_CHANNELS) {
    const identity = desktopChannelIdentity(channel);
    const env = { GOAT2_DATA_DIR: "/tmp/scratch/n", GOAT2_HOST_PORT: "4999" };
    assert.equal(resolveDesktopDataDir(identity, env, "/Users/u"), "/tmp/scratch/n");
    assert.equal(resolveDesktopHostPort(identity, env), 4999);
  }
});

test("the Pen channel follows the host rule: only a folder named .goat2-dev is Dev", () => {
  assert.equal(penChannelForDataDir("/Users/u/.goat2-dev"), "dev");
  assert.equal(penChannelForDataDir("/Users/u/.goat2-dev/"), "dev");
  assert.equal(penChannelForDataDir("/Users/u/.goat2"), "release");
  assert.equal(penChannelForDataDir("/scratch/x-dev"), "release");
  assert.equal(penChannelForDataDir("/scratch/nightly-data"), "release");
});
