import { assert, it } from "@effect/vitest";
import { configureLinuxArchives } from "./desktop-artifact-linux.ts";

it("sorts amd64 deb data for standalone and AppImage release builds", () => {
  for (const target of ["deb", "AppImage"]) {
    const env: NodeJS.ProcessEnv = {};
    configureLinuxArchives(env, "x64", target);
    assert.deepEqual(env, { XZ_DEFAULTS: "-T0", TAR_OPTIONS: "--sort=name" });
  }
});

it("retains caller tar options and limits sorting to amd64 deb builds", () => {
  for (const [arch, target, expected] of [
    ["x64", "deb", "--atime-preserve --sort=name"],
    ["arm64", "AppImage", "--atime-preserve"],
    ["arm64", "deb", "--atime-preserve"],
    ["x64", "rpm", "--atime-preserve"],
  ] as const) {
    const env: NodeJS.ProcessEnv = { TAR_OPTIONS: "--atime-preserve" };
    configureLinuxArchives(env, arch, target);
    assert.deepEqual(env, { TAR_OPTIONS: expected, XZ_DEFAULTS: "-T0" });
  }
});
