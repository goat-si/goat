import { resolve } from "node:path";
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

test("a missing or unknown stamp is Dev, while nightly and stable resolve to their channels", () => {
  for (const stamp of [undefined, null, "", "dev", "Nightly", "Stable", "latest", 1]) {
    assert.equal(resolveDesktopBuildChannel(stamp), "dev");
  }
  assert.equal(resolveDesktopBuildChannel("nightly"), "nightly");
  assert.equal(resolveDesktopBuildChannel("stable"), "stable");
});

test("all three channels share no identity, so dev, nightly, and stable run side by side", () => {
  assert.deepEqual(DESKTOP_BUILD_CHANNELS, ["dev", "nightly", "stable"]);
  const identities = DESKTOP_BUILD_CHANNELS.map(desktopChannelIdentity);
  for (const key of [
    "displayName",
    "runtimeAppName",
    "bundleId",
    "scheme",
    "dataDirName",
    "hostPort",
    "computerUseHelperBundleId",
  ] as const) {
    const unique = new Set(identities.map((identity) => identity[key]));
    assert.equal(unique.size, identities.length, `${key} must be distinct across all channels`);
  }
  // Electron keeps its single-instance lock and user data in <data dir>/desktop (main.ts), so different
  // data folders give each channel its own lock and its own Electron user-data folder.
  const dataDirs = new Set(identities.map((identity) => resolveDesktopDataDir(identity, {}, "/h")));
  assert.equal(dataDirs.size, identities.length);
});

test("GOAT2_DATA_DIR and GOAT2_HOST_PORT still override all channels", () => {
  for (const channel of DESKTOP_BUILD_CHANNELS) {
    const identity = desktopChannelIdentity(channel);
    const env = { GOAT2_DATA_DIR: "/tmp/scratch/n", GOAT2_HOST_PORT: "4999" };
    assert.equal(resolveDesktopDataDir(identity, env, "/Users/u"), resolve("/tmp/scratch/n"));
    assert.equal(resolveDesktopHostPort(identity, env), 4999);
  }
});

test("the Pen channel follows the host rule: only a folder named .goat2-dev is Dev", () => {
  assert.equal(penChannelForDataDir("/Users/u/.goat2-dev"), "dev");
  assert.equal(penChannelForDataDir("/Users/u/.goat2-dev/"), "dev");
  assert.equal(penChannelForDataDir("/Users/u/.goat2"), "release");
  assert.equal(penChannelForDataDir("/Users/u/.goat2-release"), "release");
  assert.equal(penChannelForDataDir("/scratch/x-dev"), "release");
  assert.equal(penChannelForDataDir("/scratch/nightly-data"), "release");
});

test("GOAT2_HOME selects the data root below GOAT2_DATA_DIR", () => {
  const identity = desktopChannelIdentity("stable");
  const env = { GOAT2_HOME: "alias" };
  assert.equal(resolveDesktopDataDir(identity, env, "/h"), resolve("alias"));
  assert.equal(resolveDesktopDataDir(identity, { ...env, GOAT2_DATA_DIR: "data" }, "/h"), resolve("data"));
});

test("Windows profile wins over another tool's HOME", { skip: process.platform !== "win32" }, () => {
  const identity = desktopChannelIdentity("stable");
  const env = { HOME: "C:\\other-tool", HOMEDRIVE: "D:", HOMEPATH: "\\Users\\bob" };
  assert.equal(resolveDesktopDataDir(identity, { ...env, USERPROFILE: "C:\\Users\\alice" }, env.HOME), "C:\\Users\\alice\\" + identity.dataDirName);
  assert.equal(resolveDesktopDataDir(identity, env, env.HOME), "D:\\Users\\bob\\" + identity.dataDirName);
});
