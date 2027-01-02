import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { it } from "node:test";
import { finishSyllableBeforeCommandKeys } from "./openSyllable.ts";

it("says so in the log when the add-on cannot do its work, and never throws", () => {
  const run = (load: (path: string) => unknown, isPackaged = true) => {
    const lines: string[] = [];
    finishSyllableBeforeCommandKeys({ isPackaged, resourcesPath: "/App/Contents/Resources", load, log: (line) => lines.push(line) });
    return lines.map((line) => line.replace("command keys: an open syllable still takes the first one: ", ""));
  };
  const paths: string[] = [];
  assert.deepEqual(run((path) => { paths.push(path); return { watch: () => true }; }), []);
  assert.deepEqual(paths, ["/App/Contents/Resources/bin/goat2-open-syllable.node"]);
  assert.deepEqual(run(() => assert.fail("a run without the packaged app has no add-on"), false), []);
  const unknown = ["this Chromium has no view with the name that the add-on knows"];
  assert.deepEqual(run(() => ({ watch: () => false })), unknown);
  assert.deepEqual(run(() => ({})), unknown);
  assert.deepEqual(run(() => { throw new Error("not signed"); }), ["Error: not signed"]);
});

it("the real add-on compiles as in scripts/build-dev-app.sh, and a program without Chromium gets false", { skip: process.platform !== "darwin" }, () => {
  const dir = mkdtempSync(join(tmpdir(), "goat2-open-syllable-"));
  try {
    const addon = join(dir, "open-syllable.node");
    execFileSync("xcrun", [
      "clang", "-bundle", "-fobjc-arc", "-fvisibility=hidden", "-O2", "-Wall", "-Werror", "-mmacosx-version-min=13.0",
      "-framework", "AppKit", "-framework", "Carbon", "-undefined", "dynamic_lookup",
      join(import.meta.dirname, "../../native/open-syllable/OpenSyllable.m"), "-o", addon,
    ]);
    const target: { exports: { watch?: () => unknown } } = { exports: {} };
    process.dlopen(target, addon);
    assert.equal(target.exports.watch?.(), false);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
