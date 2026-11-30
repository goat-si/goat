import { assert, it } from "@effect/vitest";
import { configureLinuxArchives } from "./desktop-artifact-linux.ts";

it("sorts standalone and bundled Debian archives while retaining caller tar options", () => {
  for (const target of ["deb", "AppImage"]) {
    const env: NodeJS.ProcessEnv = { TAR_OPTIONS: "--atime-preserve" };
    configureLinuxArchives(env, "arm64", target);
    assert.deepEqual(env, { XZ_DEFAULTS: "-T0", TAR_OPTIONS: "--atime-preserve --sort=name" });
  }
});

it("keeps the existing tar order for other architectures and targets", () => {
  for (const [arch, target] of [
    ["x64", "deb"],
    ["x64", "AppImage"],
    ["arm64", "dir"],
  ] as const) {
    const env: NodeJS.ProcessEnv = {};
    configureLinuxArchives(env, arch, target);
    assert.deepEqual(env, { XZ_DEFAULTS: "-T0" });
  }
});
